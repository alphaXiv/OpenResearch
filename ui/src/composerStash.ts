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
  failed: boolean;
  error: string | null;
  count: number;
  activeCount: number;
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

interface UploadRecord {
  attachment: ComposerAttachment;
  state: AttachmentUploadState;
  promise: Promise<UploadedAttachment>;
  controller: AbortController | null;
}

export function createAttachmentUploads() {
  const records = new Map<number, UploadRecord>();
  const listeners = new Set<() => void>();
  let snapshot = 0;

  const notify = () => {
    snapshot += 1;
    listeners.forEach((listener) => listener());
  };

  const launch = (record: UploadRecord, upload: AttachmentUploadFn) => {
    const controller = new AbortController();
    record.controller = controller;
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
          record.state = {
            status: "done",
            loaded: uploaded.size,
            total: uploaded.size,
            uploaded,
            error: null,
          };
          notify();
        }
        return uploaded;
      },
      (error: unknown) => {
        if (record.controller === controller) {
          record.controller = null;
          record.state = {
            ...record.state,
            status: "error",
            error: error instanceof Error ? error.message : String(error),
          };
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
    };
    records.set(attachment.id, record);
    void launch(record, upload);
    return attachment;
  }

  function get(id: number): ComposerAttachment | undefined {
    return records.get(id)?.attachment;
  }

  function stateOf(id: number): AttachmentUploadState | undefined {
    return records.get(id)?.state;
  }

  function awaitUpload(id: number, upload: AttachmentUploadFn): Promise<UploadedAttachment> {
    const record = records.get(id);
    if (!record) return Promise.reject(new Error("Attachment is no longer available"));
    if (record.state.status === "done" && record.state.uploaded) {
      return Promise.resolve(record.state.uploaded);
    }
    if (record.state.status === "error") {
      return launch(record, upload);
    }
    return record.promise;
  }

  function summary(ids: readonly number[]): UploadAggregate {
    let uploading = false;
    let failed = false;
    let error: string | null = null;
    let activeCount = 0;
    let loaded = 0;
    let total = 0;
    for (const id of ids) {
      const state = records.get(id)?.state;
      if (!state) continue;
      total += state.total;
      loaded += state.status === "done" ? state.total : Math.min(state.loaded, state.total);
      if (state.status === "uploading") {
        uploading = true;
        activeCount += 1;
      } else if (state.status === "error") {
        failed = true;
        error ??= state.error;
      }
    }
    const rawPercent = total > 0 ? Math.round((loaded / total) * 100) : uploading ? 0 : 100;
    const finishing = uploading && total > 0 && loaded >= total;
    const percent = uploading ? Math.min(99, rawPercent) : Math.min(100, rawPercent);
    return {
      uploading,
      failed,
      error,
      count: ids.length,
      activeCount,
      loaded,
      total,
      percent,
      finishing,
    };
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

  return { start, get, stateOf, awaitUpload, summary, subscribe, version, dispose };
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
  pendingClientTurn: { signature: string; id: string; mode: "steer" | null; options: TurnOptions; invalidated?: boolean } | null;
}

export const EMPTY_COMPOSER_STASH: ComposerStash = {
  draft: "",
  attachments: [],
  annotations: [],
  unconfirmedSend: null,
  pendingClientTurn: null,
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
    pendingClientTurn: current.pendingClientTurn ?? failed.pendingClientTurn,
  };
}

export function createComposerState() {
  const composerSeeds = new Map<string, string>();
  const uploads = createAttachmentUploads();
  return {
    uploads,
    composerStashes: new Map<string, ComposerStash>(),
    mountedComposers: new Map<string, (failed: ComposerStash) => void>(),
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
