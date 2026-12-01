import { X } from "lucide-react";
import { useRef } from "react";
import { FILE_PREVIEW_BYTES } from "../api";
import { attachmentText, isPictureType, type ComposerAttachment } from "../composerStash";
import { fmtBytes, ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { FileTypeIcon } from "./FileTypeIcon";
import { ImageModal } from "./ImageModal";
import { MediaPreview } from "./MediaPreview";
import { MediaDownloadButton } from "./mediaToolbar";
import { Dialog, DialogContent, DialogTitle, IconButton, Tooltip } from "./ui";

/** A composer attachment shown large: a picture in the image viewer, anything else as the agent will read it. */
export function AttachmentModal({ attachment, onClose }: { attachment: ComposerAttachment; onClose: () => void }) {
  const dialog = useRef<HTMLDivElement>(null);
  const name = attachment.name ?? m.chat_pasted_image();
  if (isPictureType(attachment.mediaType)) {
    return <ImageModal src={attachment.dataUrl} alt={name} name={name} onClose={onClose} />;
  }

  const pdf = attachment.mediaType === "application/pdf";
  const text = pdf ? null : attachmentText(attachment, FILE_PREVIEW_BYTES);
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogContent ref={dialog} initialFocus={dialog} className="flex h-[85vh] w-[min(64rem,100%)] flex-col gap-0 overflow-hidden p-0">
        <div className="flex shrink-0 items-center gap-2 border-b border-border-variant py-2 ps-4 pe-2">
          <FileTypeIcon name={name} />
          <DialogTitle className="min-w-0 flex-1 truncate text-sm">{ltr(name)}</DialogTitle>
          <span className="shrink-0 text-xs text-subtext">{fmtBytes(attachment.size)}</span>
          <MediaDownloadButton url={attachment.dataUrl} name={name} />
          <Tooltip interactive content={m.tour_close()}>
            <IconButton size="small" aria-label={m.tour_close()} onClick={onClose}><X size={14} /></IconButton>
          </Tooltip>
        </div>
        {pdf ? (
          <div className="min-h-0 flex-1"><MediaPreview kind="pdf" url={attachment.dataUrl} name={name} download={false} /></div>
        ) : text === null ? (
          <p className="m-0 p-4 text-sm text-muted">{m.file_viewer_binary_file_no_inline_preview()}</p>
        ) : (
          <>
            <pre dir="auto" tabIndex={0} role="region" aria-label={ltr(name)} className="m-0 min-h-0 flex-1 overflow-auto p-4 font-mono text-xs text-text whitespace-pre-wrap wrap-anywhere">{text}</pre>
            {attachment.size > FILE_PREVIEW_BYTES && (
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
