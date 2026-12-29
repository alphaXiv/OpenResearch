import type { AgentSelection, Api, UploadedAttachment } from "@/api/api";
import type { TextAnnotation } from "@/api/api.gen";
import type { WorkspaceClient } from "@/api/client";
import type { WorkspaceEvents } from "@/hooks/useWorkspace";
import { showAlert } from "@/components/ui/Toast";
import { ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { isRecord } from "@/utils/workspaceState";

export interface ComposerAttachment {
  id: number;
  file?: File;
  previewUrl: string;
  mediaType: string;
  name?: string;
  size: number;
}

export interface AttachmentUploadState {
  status: "uploading" | "done" | "error";
  loaded: number;
  total: number;
  uploaded: UploadedAttachment | null;
  error: string | null;
}

export interface UploadAggregate {
  uploading: boolean;
  count: number;
  loaded: number;
  total: number;
  percent: number;
  finishing: boolean;
}

export type AttachmentUploadFn = (
  file: File,
  opts?: { onProgress?: (loaded: number, total: number) => void; signal?: AbortSignal },
) => Promise<UploadedAttachment>;

let lastAttachmentId = 0;

export const PICTURE_FILE = /\.(png|jpe?g|gif|webp)$/i;
export const VIDEO_FILE = /\.(mp4|m4v|mov|webm|mkv|avi|ogv|3gp|mpe?g)$/i;
export const AUDIO_FILE = /\.(mp3|wav|ogg|m4a|flac|aac|opus)$/i;
export const PDF_FILE = /\.pdf$/i;

export const isPictureType = (mediaType: string) => /^image\/(png|jpeg|gif|webp)$/.test(mediaType);
export const isVideoType = (mediaType: string, name?: string) =>
  mediaType.startsWith("video/") || (name ? VIDEO_FILE.test(name) : false);
export const isAudioType = (mediaType: string, name?: string) =>
  mediaType.startsWith("audio/") || (name ? AUDIO_FILE.test(name) : false);
export const isPdfType = (mediaType: string, name?: string) =>
  mediaType === "application/pdf" || (name ? PDF_FILE.test(name) : false);

export async function readAttachmentText({ request }: WorkspaceClient, { file, previewUrl }: ComposerAttachment, limit: number): Promise<string | null> {
  const content = file?.slice(0, limit) ?? await request(previewUrl, { headers: { range: `bytes=0-${limit - 1}` } });
  if (content instanceof Response && !content.ok) throw new Error(`Reading ${previewUrl} failed: ${content.status}`);
  const bytes = new Uint8Array(await content.arrayBuffer());
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes, { stream: true });
    return text.includes("\0") ? null : text;
  } catch {
    return null;
  }
}

export function attachmentToken(attachment: Pick<ComposerAttachment, "id" | "mediaType" | "name">): string {
  const kind = isPdfType(attachment.mediaType, attachment.name)
    ? "PDF"
    : isPictureType(attachment.mediaType)
      ? "Image"
      : isVideoType(attachment.mediaType, attachment.name)
        ? "Video"
        : isAudioType(attachment.mediaType, attachment.name)
          ? "Audio"
          : "File";
  return `[${kind} #${attachment.id}]`;
}

export const ATTACHMENT_KINDS = "Image|Video|Audio|PDF|File";

export const ATTACHMENT_TOKEN = new RegExp(String.raw`\[(?:${ATTACHMENT_KINDS}) #(\d+)\]`, "g");

export function withoutAttachmentTokens(text: string): string {
  const token = ATTACHMENT_TOKEN.source;
  return text.replace(new RegExp(`${token} ?| ?${token}`, "g"), "").replace(/^(?:[ \t]*\n)+/, "").trimEnd();
}

export function citedAttachments(
  draft: string,
  attachments: ComposerAttachment[],
  lookup?: (id: number) => ComposerAttachment | undefined,
): { text: string; attachments: ComposerAttachment[] } {
  const cited: ComposerAttachment[] = [];
  const text = draft.replace(ATTACHMENT_TOKEN, (token, id: string) => {
    const num = Number(id);
    const attachment = attachments.find((candidate) => candidate.id === num) ?? lookup?.(num);
    if (!attachment) return token;
    if (!cited.includes(attachment)) cited.push(attachment);
    return attachmentToken({ ...attachment, id: cited.indexOf(attachment) + 1 });
  });
  return { text, attachments: cited };
}

const UPLOAD_TTL_MS = 12 * 60 * 60 * 1000;
const MAX_COMPLETED_UPLOADS = 24;

interface FinishedUpload {
  uploaded: UploadedAttachment;
  uploadedAt: number;
}

interface UploadRecord {
  attachment: ComposerAttachment;
  state: AttachmentUploadState;
  promise: Promise<UploadedAttachment>;
  controller: AbortController | null;
  uploadedAt: number;
  lastUsedAt: number;
}

function createAttachmentUploads(isProtected: (id: number) => boolean, onAvailability: (id: number) => void) {
  const records = new Map<number, UploadRecord>();
  const listeners = new Set<() => void>();
  let snapshot = 0;

  const notify = () => {
    snapshot += 1;
    listeners.forEach((listener) => listener());
  };

  const isFresh = (record: UploadRecord) =>
    record.state.status === "done"
    && record.state.uploaded !== null
    && Date.now() - record.uploadedAt < UPLOAD_TTL_MS;

  const pruneCompleted = () => {
    const evictable = Array.from(records.values()).filter(
      (r) => r.state.status !== "uploading" && !isProtected(r.attachment.id),
    );
    if (evictable.length <= MAX_COMPLETED_UPLOADS) return;
    evictable.sort((a, b) => a.lastUsedAt - b.lastUsedAt);
    for (const stale of evictable.slice(0, evictable.length - MAX_COMPLETED_UPLOADS)) {
      records.delete(stale.attachment.id);
      URL.revokeObjectURL(stale.attachment.previewUrl);
    }
  };

  const launch = (record: UploadRecord, upload: AttachmentUploadFn) => {
    const { file } = record.attachment;
    if (!file) return Promise.reject(new Error(m.chat_attach_again({ names: ltr(record.attachment.name || m.chat_pasted_image()) })));
    const controller = new AbortController();
    record.controller = controller;
    record.lastUsedAt = Date.now();
    record.state = {
      status: "uploading",
      loaded: 0,
      total: record.attachment.size,
      uploaded: null,
      error: null,
    };
    const promise = upload(file, {
      signal: controller.signal,
      onProgress: (loaded, total) => {
        if (record.controller !== controller) return;
        record.state = { ...record.state, loaded, total: total || record.attachment.size };
        notify();
      },
    }).then(
      (uploaded) => {
        if (record.controller === controller) {
          record.controller = null;
          record.uploadedAt = Date.now();
          record.lastUsedAt = record.uploadedAt;
          record.state = { status: "done", loaded: uploaded.size, total: uploaded.size, uploaded, error: null };
          pruneCompleted();
          onAvailability(record.attachment.id);
          notify();
        }
        return uploaded;
      },
      (error: unknown) => {
        if (record.controller === controller) {
          record.controller = null;
          record.state = { ...record.state, status: "error", error: error instanceof Error ? error.message : String(error) };
          pruneCompleted();
          notify();
        }
        throw error;
      },
    );
    promise.catch(() => {});
    record.promise = promise;
    notify();
    return promise;
  };

  function start(file: File, upload: AttachmentUploadFn): ComposerAttachment {
    const now = Date.now();
    const attachment: ComposerAttachment = {
      id: ++lastAttachmentId,
      file,
      previewUrl: URL.createObjectURL(file),
      mediaType: file.type || "application/octet-stream",
      name: file.name,
      size: file.size,
    };
    const record: UploadRecord = {
      attachment,
      state: { status: "uploading", loaded: 0, total: file.size, uploaded: null, error: null },
      promise: Promise.resolve({ fileName: "", displayName: file.name, size: file.size }),
      controller: null,
      uploadedAt: 0,
      lastUsedAt: now,
    };
    records.set(attachment.id, record);
    void launch(record, upload);
    return attachment;
  }

  function restore(attachment: ComposerAttachment, { uploaded, uploadedAt }: FinishedUpload): ComposerAttachment {
    records.set(attachment.id, {
      attachment,
      state: { status: "done", loaded: uploaded.size, total: uploaded.size, uploaded, error: null },
      promise: Promise.resolve(uploaded),
      controller: null,
      uploadedAt,
      lastUsedAt: uploadedAt,
    });
    return attachment;
  }

  function get(id: number): ComposerAttachment | undefined {
    const record = records.get(id);
    if (record) record.lastUsedAt = Date.now();
    return record?.attachment;
  }

  function stateOf(id: number): AttachmentUploadState | undefined {
    return records.get(id)?.state;
  }

  function finished(id: number): FinishedUpload | undefined {
    const record = records.get(id);
    if (!record?.state.uploaded || !isFresh(record)) return undefined;
    return { uploaded: record.state.uploaded, uploadedAt: record.uploadedAt };
  }

  function needsUpload(ids: readonly number[]): boolean {
    return ids.some((id) => {
      const record = records.get(id);
      return Boolean(record && !isFresh(record));
    });
  }

  function invalidate(ids: readonly number[]) {
    let changed = false;
    for (const id of ids) {
      const record = records.get(id);
      if (record?.attachment.file && record.state.status === "done") {
        record.state = { ...record.state, status: "error", uploaded: null, error: null };
        record.uploadedAt = 0;
        onAvailability(id);
        changed = true;
      }
    }
    if (changed) notify();
  }

  function awaitUpload(id: number, upload: AttachmentUploadFn): Promise<UploadedAttachment> {
    const record = records.get(id);
    if (!record) return Promise.reject(new Error("Attachment is no longer available"));
    record.lastUsedAt = Date.now();
    if (isFresh(record) && record.state.uploaded) {
      return Promise.resolve(record.state.uploaded);
    }
    if (record.state.status !== "uploading") return launch(record, upload);
    return record.promise;
  }

  function summary(ids: readonly number[]): UploadAggregate {
    let uploading = false;
    let loaded = 0;
    let total = 0;
    for (const id of ids) {
      const state = records.get(id)?.state;
      if (!state) continue;
      total += state.total;
      loaded += state.status === "done" ? state.total : Math.min(state.loaded, state.total);
      if (state.status === "uploading") uploading = true;
    }
    const rawPercent = total > 0 ? Math.round((loaded / total) * 100) : uploading ? 0 : 100;
    const finishing = uploading && total > 0 && loaded >= total;
    const percent = uploading ? Math.min(99, rawPercent) : Math.min(100, rawPercent);
    return { uploading, count: ids.length, loaded, total, percent, finishing };
  }

  function subscribe(listener: () => void) {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  }

  function version() {
    return snapshot;
  }

  function dispose() {
    for (const record of records.values()) {
      record.controller?.abort();
      URL.revokeObjectURL(record.attachment.previewUrl);
    }
    records.clear();
    listeners.clear();
  }

  return { start, restore, get, stateOf, finished, needsUpload, invalidate, awaitUpload, summary, subscribe, version, dispose };
}

export type AttachmentUploads = ReturnType<typeof createAttachmentUploads>;

export interface ComposerAnnotation extends TextAnnotation {
  id: string;
  range?: Range;
}

export type ComposerSettings = Partial<AgentSelection> & { planMode?: boolean; pickedFor?: string };

export interface ComposerStash {
  draft: string;
  attachments: ComposerAttachment[];
  annotations: ComposerAnnotation[];
  picked: string[];
  missing: string[];
  goal: boolean;
  settings: ComposerSettings;
  newProject: string | null;
}

export const EMPTY_COMPOSER_STASH: ComposerStash = {
  draft: "", attachments: [], annotations: [], picked: [], missing: [], goal: false, settings: {}, newProject: null,
};

export interface SendAttempt {
  id: string;
  key: string;
  sessionId: string | null;
  stash: ComposerStash;
  status: "sending" | "unchecked" | "unconfirmed" | "refused";
  reason?: string;
}

type SavedAttachment = Omit<ComposerAttachment, "file" | "previewUrl"> & { upload?: FinishedUpload };
type SavedStash = Omit<ComposerStash, "attachments"> & { attachments: SavedAttachment[] };
type SavedAttempt = Omit<SendAttempt, "stash" | "status"> & { stash: Partial<SavedStash>; status: string };

const isText = (value: unknown) => typeof value === "string";
const isTextOrNull = (value: unknown) => value === null || isText(value);
const isNumber = (value: unknown) => typeof value === "number";
const isFlag = (value: unknown) => typeof value === "boolean";
const optional = (value: unknown, check: (value: unknown) => boolean) => value === undefined || check(value);
const isListOf = (value: unknown, check: (item: unknown) => boolean) => Array.isArray(value) && value.every(check);

const isFinishedUpload = (value: unknown): value is FinishedUpload =>
  isRecord(value) && isNumber(value.uploadedAt) && isRecord(value.uploaded)
  && isText(value.uploaded.fileName) && isText(value.uploaded.displayName) && isNumber(value.uploaded.size);

const isSavedAttachment = (value: unknown): value is SavedAttachment =>
  isRecord(value) && isNumber(value.id) && isText(value.mediaType) && isNumber(value.size)
  && optional(value.name, isText) && optional(value.upload, isFinishedUpload);

const isSavedAnnotation = (value: unknown): value is ComposerAnnotation =>
  isRecord(value) && isText(value.id) && isText(value.text);

const isComposerSettings = (value: unknown): value is ComposerSettings =>
  isRecord(value) && optional(value.harness, isText) && optional(value.pickedFor, isText) && optional(value.planMode, isFlag)
  && [value.profile, value.model, value.serviceTier, value.permissionMode, value.reasoningLevel].every((field) => optional(field, isTextOrNull));

const isSavedStash = (value: unknown): value is Partial<SavedStash> =>
  isRecord(value) && optional(value.draft, isText) && optional(value.goal, isFlag) && optional(value.newProject, isTextOrNull)
  && optional(value.attachments, (list) => isListOf(list, isSavedAttachment))
  && optional(value.annotations, (list) => isListOf(list, isSavedAnnotation))
  && [value.picked, value.missing].every((list) => optional(list, (names) => isListOf(names, isText)))
  && optional(value.settings, isComposerSettings);

const isSavedAttempt = (value: unknown): value is SavedAttempt =>
  isRecord(value) && isText(value.id) && isText(value.key) && isTextOrNull(value.sessionId)
  && isText(value.status) && optional(value.reason, isText) && isSavedStash(value.stash);

const RECHECK_MS = 5_000;

let saveFailed = false;

const readable = <T>(read: () => T[]): T[] => {
  try {
    return read();
  } catch (error) {
    console.error("Could not read a saved draft or message", error);
    return [];
  }
};

export class PendingSendCancelled extends Error {
  constructor() {
    super("Pending send cancelled");
  }
}

export function createComposerState(machine: string, api: Pick<Api, "chatAttachmentUrl" | "getChatSubmission">, events: Pick<WorkspaceEvents, "listen">) {
  const storage = `orx:composers:${machine}:`;
  const draftStorage = `${storage}draft:`;
  const attemptStorage = `${storage}attempts`;
  const composerSeeds = new Map<string, string>();
  const drafts = new Map<string, ComposerStash>();
  let attempts: SendAttempt[] = [];
  let disposed = false;
  let checking = false;
  const due = new Set<string>();
  const listeners = new Set<() => void>();
  const sessionSends = new Map<string, Promise<unknown>>();
  const pendingSends = new Map<string, Set<{ idle: boolean; cancel: () => void }>>();

  const cites = ({ draft, attachments }: ComposerStash, id: number) =>
    attachments.some((attachment) => attachment.id === id)
    || Array.from(draft.matchAll(ATTACHMENT_TOKEN)).some(([, cited]) => Number(cited) === id);

  const uploads = createAttachmentUploads(
    (id) => [...drafts.values(), ...attempts.map((attempt) => attempt.stash)].some((stash) => cites(stash, id)),
    (id) => {
      for (const [key, stash] of drafts) if (cites(stash, id)) saveDraft(key);
      if (attempts.some((attempt) => cites(attempt.stash, id))) saveAttempts();
    },
  );

  const pack = (stash: ComposerStash): SavedStash => ({
    ...stash,
    attachments: citedAttachments(stash.draft, stash.attachments, uploads.get).attachments
      .map(({ id, mediaType, name, size }) => ({ id, mediaType, name, size, upload: uploads.finished(id) })),
    annotations: stash.annotations.map(({ id, text }) => ({ id, text })),
  });

  const unpack = ({ draft = "", attachments: files = [], missing: absent = [], ...saved }: Partial<SavedStash>): ComposerStash => {
    const lost = new Set<number>();
    const missing = [...absent];
    const attachments = files.flatMap(({ upload, ...attachment }) => {
      lastAttachmentId = Math.max(lastAttachmentId, attachment.id);
      if (upload && Date.now() - upload.uploadedAt < UPLOAD_TTL_MS) {
        return [uploads.restore({ ...attachment, previewUrl: api.chatAttachmentUrl(upload.uploaded.fileName) }, upload)];
      }
      lost.add(attachment.id);
      missing.push(attachment.name || m.chat_pasted_image());
      return [];
    });
    return {
      ...EMPTY_COMPOSER_STASH,
      ...saved,
      draft: draft.replace(ATTACHMENT_TOKEN, (token, id: string) => lost.has(Number(id)) ? "" : token),
      attachments,
      missing,
    };
  };

  const checkable = ({ id, sessionId, status }: SendAttempt) =>
    sessionId !== null && id.startsWith("ct_") && (status === "unchecked" || status === "unconfirmed");

  for (const name of readable(() => Object.keys(sessionStorage))) {
    if (!name.startsWith(draftStorage)) continue;
    for (const stash of readable(() => {
      const saved: unknown = JSON.parse(sessionStorage.getItem(name) ?? "null");
      if (!isSavedStash(saved)) throw new Error(`${name} is not a saved draft`);
      return [unpack(saved)];
    })) {
      drafts.set(name.slice(draftStorage.length), stash);
    }
  }
  const savedAttempts = readable((): unknown[] => {
    const saved: unknown = JSON.parse(sessionStorage.getItem(attemptStorage) ?? "[]");
    if (!Array.isArray(saved)) throw new Error(`${attemptStorage} is not a list`);
    return saved;
  });
  attempts = savedAttempts.flatMap((saved) => readable(() => {
    if (!isSavedAttempt(saved)) throw new Error(`${attemptStorage} holds an unreadable message`);
    const attempt: SendAttempt = { ...saved, stash: unpack(saved.stash), status: saved.status === "refused" ? "refused" : "unconfirmed" };
    return [checkable(attempt) ? { ...attempt, status: "unchecked" } : attempt];
  }));

  const save = (name: string, value: SavedStash | SavedAttempt[] | undefined) => {
    if (disposed) return;
    try {
      if (value) {
        sessionStorage.setItem(name, JSON.stringify(value));
        saveFailed = false;
      } else sessionStorage.removeItem(name);
    } catch {
      if (!saveFailed) showAlert(m.chat_draft_not_saved(), "warning", { id: "chat-draft-not-saved" });
      saveFailed = true;
    }
  };

  const hasContent = ({ draft, attachments, annotations, picked, missing, goal, newProject }: ComposerStash) =>
    Boolean(draft) || goal || newProject !== null || [attachments, annotations, picked, missing].some((list) => list.length);

  const saveDraft = (key: string) => {
    const stash = drafts.get(key);
    save(draftStorage + key, stash && hasContent(stash) ? pack(stash) : undefined);
  };

  const saveAttempts = () =>
    save(attemptStorage, attempts.length ? attempts.map((attempt) => ({ ...attempt, stash: pack(attempt.stash) })) : undefined);

  const notify = () => listeners.forEach((listener) => listener());

  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };

  const stashOf = (key: string) => drafts.get(key) ?? EMPTY_COMPOSER_STASH;

  const edit = (key: string, change: Partial<ComposerStash>) => {
    const stash = { ...stashOf(key), ...change };
    if (hasContent(stash) || stash.settings.pickedFor) drafts.set(key, stash);
    else drafts.delete(key);
    saveDraft(key);
    notify();
  };

  const setAttempts = (next: SendAttempt[]) => {
    attempts = next;
    saveAttempts();
    notify();
  };

  const find = (id: string) => attempts.find((attempt) => attempt.id === id);

  const update = (id: string, change: Partial<SendAttempt>) => {
    if (find(id)) setAttempts(attempts.map((attempt) => attempt.id === id ? { ...attempt, ...change } : attempt));
  };

  const settle = (id: string) => {
    if (find(id)) setAttempts(attempts.filter((attempt) => attempt.id !== id));
  };

  const putBack = (id: string, into?: string) => {
    const attempt = find(id);
    if (!attempt) return false;
    const key = into ?? attempt.key;
    const { draft, annotations, missing, goal, newProject, picked, settings } = stashOf(key);
    if (draft.trim() || annotations.length || missing.length || goal || newProject !== null) return false;
    settle(id);
    const { pickedFor, ...own } = attempt.stash.settings;
    const keepsPicks = settings.pickedFor && (settings.pickedFor !== pickedFor || !Object.keys(own).length);
    edit(key, {
      ...attempt.stash,
      picked,
      settings: keepsPicks ? settings : attempt.stash.settings,
      newProject: attempt.sessionId ? null : attempt.stash.newProject,
    });
    return true;
  };

  const forget = (sessionId: string) => {
    for (const key of [...drafts.keys()]) if (key.includes(sessionId)) edit(key, EMPTY_COMPOSER_STASH);
    setAttempts(attempts.filter((attempt) => attempt.sessionId !== sessionId && !attempt.key.includes(sessionId)));
  };

  const check = async (wanted: SendAttempt[]) => {
    for (const attempt of wanted) if (checkable(attempt)) due.add(attempt.id);
    if (checking) return;
    checking = true;
    while (due.size && !disposed) {
      const round = attempts.flatMap(({ id, sessionId, status }) => due.has(id) && sessionId !== null ? [{ id, sessionId, status }] : []);
      due.clear();
      await Promise.all(round.map(async ({ id, sessionId, status }) => {
        const accepted = await api.getChatSubmission(sessionId, id);
        if (accepted === undefined) due.add(id);
        if (accepted) settle(id);
        else if (status === "unchecked") update(id, { status: "unconfirmed" });
      }));
      await new Promise((resolve) => setTimeout(resolve, RECHECK_MS));
    }
    checking = false;
  };
  void check(attempts);
  const checkSession = ({ sessionId }: { sessionId: string }) => void check(attempts.filter((attempt) => attempt.sessionId === sessionId));
  events.listen({
    resync({ cause }) {
      if (cause !== "opened") void check(attempts);
    },
    "chat.session.deleted": ({ sessionId }) => forget(sessionId),
    "chat.message": checkSession,
    "chat.queued": checkSession,
  });

  function serializeSession<T>(sessionId: string, fn: () => Promise<T>): Promise<T> {
    const prev = sessionSends.get(sessionId) ?? Promise.resolve();
    const next = prev.then(fn, fn);
    const tail = next.then(() => undefined, () => undefined);
    sessionSends.set(sessionId, tail);
    void tail.then(() => {
      if (sessionSends.get(sessionId) === tail) sessionSends.delete(sessionId);
    });
    return next;
  }
  return {
    uploads,
    stashOf,
    attempts: () => attempts,
    subscribe,
    edit,
    begin(attempt: Omit<SendAttempt, "status">, rest: ComposerStash) {
      edit(attempt.key, rest);
      setAttempts([...attempts, { ...attempt, status: "sending" }]);
    },
    update,
    leave(key: string) {
      if (!hasContent(stashOf(key))) edit(key, { settings: {} });
    },
    settle,
    fail(id: string, status: "refused" | "unconfirmed", reason?: string, returns = status === "refused") {
      if (returns && putBack(id)) return true;
      update(id, { status, reason });
      if (status === "unconfirmed") setTimeout(() => void check(attempts.filter((attempt) => attempt.id === id)), RECHECK_MS);
      return false;
    },
    putBack,
    forget,
    runPendingSend<T>(
      sessionId: string,
      idle: boolean,
      fn: (signal: AbortSignal, markSubmitted: () => void) => Promise<T>,
    ): Promise<T> {
      const controller = new AbortController();
      const entry = { idle, cancel: () => controller.abort() };
      let set = pendingSends.get(sessionId);
      if (!set) {
        set = new Set();
        pendingSends.set(sessionId, set);
      }
      set.add(entry);
      const unregister = () => {
        set.delete(entry);
        if (set.size === 0 && pendingSends.get(sessionId) === set) pendingSends.delete(sessionId);
      };
      return serializeSession(sessionId, async () => {
        if (controller.signal.aborted) throw new PendingSendCancelled();
        return fn(controller.signal, unregister);
      }).finally(unregister);
    },
    cancelPendingSends(sessionId: string): { cancelled: boolean; allIdle: boolean } {
      const set = pendingSends.get(sessionId);
      if (!set || set.size === 0) return { cancelled: false, allIdle: false };
      let allIdle = true;
      for (const entry of set) {
        if (!entry.idle) allIdle = false;
        entry.cancel();
      }
      return { cancelled: true, allIdle };
    },
    seedComposer(projectId: string, prompt: string) {
      const text = prompt.replace(ATTACHMENT_TOKEN, "");
      if (text.trim()) composerSeeds.set(projectId, text);
    },
    composerSeed(projectId: string) {
      return composerSeeds.get(projectId) ?? null;
    },
    forgetComposerSeed(projectId: string) {
      composerSeeds.delete(projectId);
    },
    dispose() {
      disposed = true;
      uploads.dispose();
    },
  };
}

export type ComposerState = ReturnType<typeof createComposerState>;
