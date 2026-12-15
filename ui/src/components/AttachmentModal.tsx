import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { FILE_PREVIEW_BYTES } from "../api";
import {
  isAudioType,
  isPdfType,
  isPictureType,
  isVideoType,
  readAttachmentText,
  type ComposerAttachment,
} from "../composerStash";
import { fmtBytes, ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { FileTypeIcon } from "./FileTypeIcon";
import { ImageModal } from "./ImageModal";
import { MediaPreview, type MediaPreviewKind } from "./MediaPreview";
import { MediaDownloadButton } from "./mediaToolbar";
import { Dialog, DialogContent, DialogTitle, IconButton, Spinner, Tooltip } from "./ui";

export type AttachmentModalSource =
  | { kind: "composer"; attachment: ComposerAttachment }
  | { kind: "sent"; url: string; name: string; mediaKind: MediaPreviewKind | "file"; size?: number };

function previewKindFor(source: AttachmentModalSource): MediaPreviewKind | null {
  if (source.kind === "sent") {
    return source.mediaKind === "file" ? null : source.mediaKind;
  }
  const { mediaType, name } = source.attachment;
  if (isPictureType(mediaType)) return "image";
  if (isVideoType(mediaType, name)) return "video";
  if (isAudioType(mediaType, name)) return "audio";
  if (isPdfType(mediaType, name)) return "pdf";
  return null;
}

export function AttachmentModal({
  attachment,
  sent,
  onClose,
}: {
  attachment?: ComposerAttachment;
  sent?: { url: string; name: string; mediaKind: MediaPreviewKind | "file"; size?: number };
  onClose: () => void;
}) {
  const source: AttachmentModalSource | null = attachment
    ? { kind: "composer", attachment }
    : sent
      ? { kind: "sent", ...sent }
      : null;
  const dialog = useRef<HTMLDivElement>(null);
  const name = source
    ? source.kind === "composer"
      ? (source.attachment.name ?? m.chat_pasted_image())
      : source.name
    : "";
  const url = source
    ? source.kind === "composer"
      ? source.attachment.previewUrl
      : source.url
    : "";
  const size = source
    ? source.kind === "composer"
      ? source.attachment.size
      : source.size
    : undefined;
  const mediaKind = source ? previewKindFor(source) : null;
  const composerFile = attachment?.file ?? null;
  const sentUrl = attachment ? null : (sent?.url ?? null);
  const needsText = Boolean(source) && mediaKind === null;
  const [textState, setTextState] = useState<{
    loading: boolean;
    text: string | null;
    truncated: boolean;
  }>({ loading: needsText, text: null, truncated: false });

  useEffect(() => {
    if ((!composerFile && !sentUrl) || mediaKind !== null) {
      setTextState({ loading: false, text: null, truncated: false });
      return;
    }
    let cancelled = false;
    setTextState({ loading: true, text: null, truncated: false });
    if (composerFile) {
      void readAttachmentText(composerFile, FILE_PREVIEW_BYTES).then(
        (text) => {
          if (!cancelled) {
            setTextState({ loading: false, text, truncated: composerFile.size > FILE_PREVIEW_BYTES });
          }
        },
        () => {
          if (!cancelled) setTextState({ loading: false, text: null, truncated: false });
        },
      );
      return () => { cancelled = true; };
    }
    if (!sentUrl) return;
    const controller = new AbortController();
    void fetch(sentUrl, {
      headers: { Range: `bytes=0-${FILE_PREVIEW_BYTES - 1}` },
      signal: controller.signal,
    }).then(async (response) => {
      if (!response.ok) return { text: null, truncated: false };
      const bytes = new Uint8Array(await response.arrayBuffer());
      let text: string | null = null;
      try {
        const decoded = new TextDecoder("utf-8", { fatal: true }).decode(bytes, { stream: true });
        text = decoded.includes("\0") ? null : decoded;
      } catch {
        text = null;
      }
      const range = response.headers.get("content-range");
      const total = range ? Number(range.slice(range.lastIndexOf("/") + 1)) : bytes.length;
      return { text, truncated: Number.isFinite(total) && total > FILE_PREVIEW_BYTES };
    }).then(
      (result) => {
        if (!cancelled) setTextState({ loading: false, ...result });
      },
      () => {
        if (!cancelled) setTextState({ loading: false, text: null, truncated: false });
      },
    );
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [composerFile, sentUrl, mediaKind]);

  if (!source) return null;
  if (mediaKind === "image") {
    return <ImageModal src={url} alt={name} name={name} onClose={onClose} />;
  }

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogContent ref={dialog} initialFocus={dialog} className="flex h-[85vh] w-[min(64rem,100%)] flex-col gap-0 overflow-hidden p-0">
        <div className="flex shrink-0 items-center gap-2 border-b border-border-variant py-2 ps-4 pe-2">
          <FileTypeIcon name={name} />
          <DialogTitle className="min-w-0 flex-1 truncate text-sm">{ltr(name)}</DialogTitle>
          {size !== undefined && <span className="shrink-0 text-xs text-subtext">{fmtBytes(size)}</span>}
          <MediaDownloadButton url={url} name={name} />
          <Tooltip interactive content={m.tour_close()}>
            <IconButton size="small" aria-label={m.tour_close()} onClick={onClose}><X size={14} /></IconButton>
          </Tooltip>
        </div>
        {mediaKind !== null ? (
          <div className="min-h-0 flex-1"><MediaPreview kind={mediaKind} url={url} name={name} download={false} /></div>
        ) : textState.loading ? (
          <div className="flex min-h-0 flex-1 items-center justify-center"><Spinner /></div>
        ) : textState.text === null ? (
          <p className="m-0 p-4 text-sm text-muted">{m.file_viewer_binary_file_no_inline_preview()}</p>
        ) : (
          <>
            <pre dir="auto" tabIndex={0} role="region" aria-label={ltr(name)} className="m-0 min-h-0 flex-1 overflow-auto p-4 font-mono text-xs text-text whitespace-pre-wrap wrap-anywhere">{textState.text}</pre>
            {textState.truncated && (
              <p className="m-0 shrink-0 border-t border-border-variant px-4 py-2.5 text-sm text-muted">
                {m.file_viewer_file_truncated({ size: fmtBytes(FILE_PREVIEW_BYTES) })}
              </p>
            )}
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
