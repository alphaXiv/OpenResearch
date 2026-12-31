import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { FILE_PREVIEW_BYTES } from "@/api/files";
import {
  isAudioType,
  isPdfType,
  isPictureType,
  isVideoType,
  readAttachmentText,
  type ComposerAttachment,
} from "@/utils/chat/composerStash";
import { fmtBytes, ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { useWorkspace } from "@/hooks/useWorkspace";
import { FileTypeIcon } from "@/components/files/FileTypeIcon";
import { ImageModal } from "@/components/files/ImageModal";
import { MediaPreview, type MediaPreviewKind } from "@/components/files/MediaPreview";
import { MediaDownloadButton } from "@/components/files/mediaToolbar";
import { Dialog, DialogContent, DialogTitle, IconButton, Spinner, Tooltip } from "@/components/ui";

export function AttachmentModal({
  attachment,
  sent,
  onClose,
}: {
  attachment?: ComposerAttachment;
  sent?: { url: string; name: string; mediaKind: MediaPreviewKind };
  onClose: () => void;
}) {
  const workspace = useWorkspace();
  const dialog = useRef<HTMLDivElement>(null);
  const name = attachment ? (attachment.name ?? m.chat_pasted_image()) : (sent?.name ?? "");
  const url = attachment ? attachment.previewUrl : (sent?.url ?? "");
  const size = attachment?.size;
  const mediaKind: MediaPreviewKind | null = sent
    ? sent.mediaKind
    : attachment
      ? isPictureType(attachment.mediaType)
        ? "image"
        : isVideoType(attachment.mediaType, attachment.name)
          ? "video"
          : isAudioType(attachment.mediaType, attachment.name)
            ? "audio"
            : isPdfType(attachment.mediaType, attachment.name)
              ? "pdf"
              : null
      : null;
  const [textState, setTextState] = useState<{ loading: boolean; text: string | null; truncated: boolean }>({
    loading: Boolean(attachment) && mediaKind === null,
    text: null,
    truncated: false,
  });

  useEffect(() => {
    if (!attachment || mediaKind !== null) {
      setTextState({ loading: false, text: null, truncated: false });
      return undefined;
    }
    let cancelled = false;
    setTextState({ loading: true, text: null, truncated: false });
    void readAttachmentText(workspace, attachment, FILE_PREVIEW_BYTES).then(
      (text) => {
        if (!cancelled) setTextState({ loading: false, text, truncated: attachment.size > FILE_PREVIEW_BYTES });
      },
      () => {
        if (!cancelled) setTextState({ loading: false, text: null, truncated: false });
      },
    );
    return () => { cancelled = true; };
  }, [attachment, mediaKind, workspace]);

  if (!attachment && !sent) return null;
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
