import type { TurnOptions, UploadedAttachment } from "./api";
import type { TextAnnotation } from "./api.gen";

export interface ComposerAttachment {
  id: number;
  file: File;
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

export function nextAttachmentId(): number {
  return ++lastAttachmentId;
}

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

export async function readAttachmentText(file: File, limit = Infinity): Promise<string | null> {
  const slice = Number.isFinite(limit) ? file.slice(0, limit) : file;
  const bytes = new Uint8Array(await slice.arrayBuffer());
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

interface UploadRecord {
  attachment: ComposerAttachment;
  state: AttachmentUploadState;
  promise: Promise<UploadedAttachment>;
  controller: AbortController | null;
  uploadedAt: number;
  lastUsedAt: number;
}

export function createAttachmentUploads(isProtected?: (id: number) => boolean) {
  const records = new Map<number, UploadRecord>();
  const retainedByOwner = new Map<symbol, Set<number>>();
  const listeners = new Set<() => void>();
  let snapshot = 0;

  const notify = () => {
    snapshot += 1;
    listeners.forEach((listener) => listener());
  };

  const isRetained = (id: number) => {
    for (const set of retainedByOwner.values()) {
      if (set.has(id)) return true;
    }
    return false;
  };

  const isFresh = (record: UploadRecord) =>
    record.state.status === "done"
    && record.state.uploaded !== null
    && Date.now() - record.uploadedAt < UPLOAD_TTL_MS;

  const pruneCompleted = () => {
    const evictable = Array.from(records.values()).filter(
      (r) => r.state.status !== "uploading" && !isRetained(r.attachment.id) && !isProtected?.(r.attachment.id),
    );
    if (evictable.length <= MAX_COMPLETED_UPLOADS) return;
    evictable.sort((a, b) => a.lastUsedAt - b.lastUsedAt);
    for (const stale of evictable.slice(0, evictable.length - MAX_COMPLETED_UPLOADS)) {
      records.delete(stale.attachment.id);
      URL.revokeObjectURL(stale.attachment.previewUrl);
    }
  };

  const launch = (record: UploadRecord, upload: AttachmentUploadFn) => {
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
    const promise = upload(record.attachment.file, {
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
      id: nextAttachmentId(),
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

  function get(id: number): ComposerAttachment | undefined {
    const record = records.get(id);
    if (record) record.lastUsedAt = Date.now();
    return record?.attachment;
  }

  function stateOf(id: number): AttachmentUploadState | undefined {
    return records.get(id)?.state;
  }

  function setRetained(owner: symbol, ids: readonly number[]) {
    if (ids.length === 0) {
      retainedByOwner.delete(owner);
      return;
    }
    const next = new Set(ids);
    const now = Date.now();
    for (const id of next) {
      const record = records.get(id);
      if (record) record.lastUsedAt = now;
    }
    retainedByOwner.set(owner, next);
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
      if (record?.state.status === "done") {
        record.state = { ...record.state, status: "error", uploaded: null, error: null };
        record.uploadedAt = 0;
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
    retainedByOwner.clear();
    listeners.clear();
  }

  return { start, get, stateOf, setRetained, needsUpload, invalidate, awaitUpload, summary, subscribe, version, dispose };
}

export type AttachmentUploads = ReturnType<typeof createAttachmentUploads>;

export interface ComposerAnnotation extends TextAnnotation {
  id: string;
  range?: Range;
}

export interface ComposerStash {
  draft: string;
  attachments: ComposerAttachment[];
  annotations: ComposerAnnotation[];
  unconfirmedSend: string | null;
}

export function turnSignature(text: string, attachments: ComposerAttachment[] = [], annotations: TextAnnotation[] = [], plan = false, goal = false) {
  return JSON.stringify({
    text, plan, goal,
    attachments: attachments.map(({ id, mediaType, name, size }) => ({ id, mediaType, name, size })),
    annotations,
  });
}

export const EMPTY_COMPOSER_STASH: ComposerStash = {
  draft: "",
  attachments: [],
  annotations: [],
  unconfirmedSend: null,
};

export function composerStashContent(
  live: ComposerStash,
  prefillDraft: string | null,
): ComposerStash | null {
  const emptyDraft = live.draft === "" || live.draft === prefillDraft;
  if (emptyDraft && live.attachments.length === 0 && live.annotations.length === 0 && live.unconfirmedSend === null) {
    return null;
  }
  return {
    ...live,
    annotations: live.annotations.map(({ range: _range, ...annotation }) => annotation),
  };
}

export function mergeFailedComposer(current: ComposerStash, failed: ComposerStash): ComposerStash {
  const annotations = [...current.annotations];
  for (const annotation of failed.annotations) {
    if (annotations.some((item) => item.id === annotation.id && item.text === annotation.text)) continue;
    let { id } = annotation;
    while (annotations.some((item) => item.id === id)) id += ":recovered";
    annotations.unshift(id === annotation.id ? annotation : { ...annotation, id });
  }
  return {
    draft: [failed.draft, current.draft].filter(Boolean).join("\n\n"),
    attachments: [...failed.attachments.filter((item) => !current.attachments.includes(item)), ...current.attachments],
    annotations,
    unconfirmedSend: current.unconfirmedSend ?? failed.unconfirmedSend,
  };
}

export class PendingSendCancelled extends Error {
  constructor() {
    super("Pending send cancelled");
  }
}

export function createComposerState() {
  const composerSeeds = new Map<string, string>();
  const composerStashes = new Map<string, ComposerStash>();
  const mountedComposers = new Map<string, (failed: ComposerStash) => void>();
  const sessionSends = new Map<string, Promise<unknown>>();
  const pendingSends = new Map<string, Set<{ idle: boolean; cancel: () => void }>>();
  const uploads = createAttachmentUploads((id) => {
    for (const stash of composerStashes.values()) {
      if (stash.attachments.some((a) => a.id === id)) return true;
      for (const match of stash.draft.matchAll(ATTACHMENT_TOKEN)) {
        if (Number(match[1]) === id) return true;
      }
    }
    return false;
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
    composerStashes,
    mountedComposers,
    pendingClientTurns: new Map<string, { signature: string; id: string; mode: "steer" | "queue" | null; options: TurnOptions }>(),
    restoreFailed(key: string, failed: ComposerStash) {
      const restore = mountedComposers.get(key);
      if (restore) {
        restore(failed);
        return;
      }
      const merged = mergeFailedComposer(composerStashes.get(key) ?? EMPTY_COMPOSER_STASH, failed);
      const stashed = composerStashContent(merged, null);
      if (stashed) composerStashes.set(key, stashed);
    },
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
      uploads.dispose();
    },
  };
}
