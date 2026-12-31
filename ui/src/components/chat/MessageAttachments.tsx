import { useState } from "react";
import { Play } from "lucide-react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import type { ChatPart } from "@/api/api";
import {
  AUDIO_FILE,
  isAudioType,
  isPdfType,
  isPictureType,
  isVideoType,
  PDF_FILE,
  PICTURE_FILE,
  VIDEO_FILE,
  withoutAttachmentTokens,
  type ComposerAnnotation,
} from "@/utils/chat/composerStash";
import { AttachmentModal } from "./AttachmentModal";
import type { MediaPreviewKind } from "@/components/files/MediaPreview";
import { mediaUnavailable } from "@/components/files/MediaUnavailable";
import { FILE_CARD_CLASS, FileCardContent } from "@/components/files/FileTypeIcon";
import { ImageMenu } from "@/components/files/ImageMenu";
import { Picture } from "@/components/files/Picture";
import { AnnotationsPopover } from "./Annotations";

export type SentAttachmentView = {
  src: string;
  kind: MediaPreviewKind | "file";
  name: string;
};

export function attachmentPartView(p: ChatPart, chatAttachmentUrl: (name: string) => string): SentAttachmentView {
  const raw = p.text ?? "";
  const isInline = raw.startsWith("data:") || raw.startsWith("blob:");
  const src = isInline ? raw : chatAttachmentUrl(raw);
  const leaf = raw.slice(raw.lastIndexOf("/") + 1);
  const derived = isInline
    ? ""
    : raw.includes("/") || !leaf.includes("__")
      ? leaf
      : leaf.slice(leaf.indexOf("__") + 2);
  const name = p.name || derived || "attachment";
  const mime = p.mediaType
    ?? (raw.startsWith("data:") ? raw.slice("data:".length, raw.indexOf(";")) : "");
  const kind: MediaPreviewKind | "file" =
    (mime ? isPictureType(mime) : false) || PICTURE_FILE.test(name) || (!isInline && PICTURE_FILE.test(raw))
      ? "image"
      : isVideoType(mime, name) || (!isInline && VIDEO_FILE.test(raw))
        ? "video"
        : isAudioType(mime, name) || (!isInline && AUDIO_FILE.test(raw))
          ? "audio"
          : isPdfType(mime, name) || (!isInline && PDF_FILE.test(raw))
            ? "pdf"
            : "file";
  return { src, kind, name };
}

export function AttachmentGallery({ attachments }: { attachments: SentAttachmentView[] }) {
  const [previewing, setPreviewing] = useState<{
    src: string;
    name: string;
    kind: MediaPreviewKind;
  } | null>(null);
  const inlineVideo = !mediaUnavailable();
  const images = attachments.filter((a) => a.kind === "image");
  const videos = inlineVideo ? attachments.filter((a) => a.kind === "video") : [];
  const files = attachments.filter((a) => a.kind !== "image" && (!inlineVideo || a.kind !== "video"));
  if (images.length === 0 && videos.length === 0 && files.length === 0) return null;
  return (
    <>
      {images.length > 0 && (
        <div className="msg-images flex flex-wrap gap-1.5 mt-2 first:mt-0 [&_img]:max-w-55 [&_img]:max-h-40 [&_img]:border [&_img]:border-border-variant [&_img]:rounded-xs [&_img]:block">
          {images.map((a, i) => (
            <ImageMenu key={i} src={a.src} name={a.name}>
              <a href={a.src} target="_blank" rel="noreferrer">
                <Picture src={a.src} alt={a.name} />
              </a>
            </ImageMenu>
          ))}
        </div>
      )}
      {videos.length > 0 && (
        <div className="msg-videos flex flex-wrap gap-1.5 mt-2 first:mt-0">
          {videos.map((a, i) => (
            <button
              key={i}
              type="button"
              aria-label={m.run_media_open({ name: ltr(a.name) })}
              onClick={() => setPreviewing({ src: a.src, name: a.name, kind: "video" })}
              className="group relative block max-w-72 cursor-pointer overflow-hidden rounded-xs border border-border-variant bg-canvas p-0 text-start focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
            >
              <video
                src={a.src}
                preload="metadata"
                muted
                playsInline
                className="block max-h-48 max-w-72 object-contain"
              />
              <span
                aria-hidden="true"
                className="pointer-events-none absolute inset-0 flex items-center justify-center bg-modal-backdrop-light opacity-90 motion-safe:transition-opacity motion-safe:duration-120 motion-safe:ease-standard group-hover:opacity-100"
              >
                <span className="flex size-9 items-center justify-center rounded-full bg-background/90 text-text shadow-control">
                  <Play size={16} className="fill-current" />
                </span>
              </span>
            </button>
          ))}
        </div>
      )}
      {files.length > 0 && (
        <div className="msg-files flex flex-wrap gap-1.5 mt-2 first:mt-0">
          {files.map((a, i) => {
            const { kind } = a;
            return kind === "file" ? (
              <a
                key={i}
                href={a.src}
                target="_blank"
                rel="noreferrer"
                className={`msg-file text-inherit no-underline [&:hover]:border-border-hover-strong ${FILE_CARD_CLASS}`}
                title={a.name}
              >
                <FileCardContent name={a.name} />
              </a>
            ) : (
              <button
                key={i}
                type="button"
                className={`msg-file cursor-pointer text-start [&:hover]:border-border-hover-strong focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2 ${FILE_CARD_CLASS}`}
                title={a.name}
                aria-label={m.run_media_open({ name: ltr(a.name) })}
                onClick={() => setPreviewing({ src: a.src, name: a.name, kind })}
              >
                <FileCardContent name={a.name} />
              </button>
            );
          })}
        </div>
      )}
      {previewing && (
        <AttachmentModal
          sent={{
            url: previewing.src,
            name: previewing.name,
            mediaKind: previewing.kind,
          }}
          onClose={() => setPreviewing(null)}
        />
      )}
    </>
  );
}

export function SteerUserBubble({
  text,
  question,
  images,
  annotations,
  className,
  bubbleClassName,
}: {
  text: string;
  question?: string;
  images?: string[];
  annotations?: ComposerAnnotation[];
  className?: string;
  bubbleClassName: string;
}) {
  const { api } = useWorkspace();
  const attachments = (images ?? []).map((name, i) =>
    attachmentPartView({ id: `img${i}`, type: "image", text: name }, api.chatAttachmentUrl),
  );
  const shownText = attachments.length > 0 ? withoutAttachmentTokens(text) : text;
  const hasAnnotations = Boolean(annotations && annotations.length > 0);
  const bubble = (
    <div
      dir="auto"
      role="note"
      aria-label={m.chat_panel_you_mid_task()}
      className={hasAnnotations ? `max-w-full ${bubbleClassName}` : `${className ?? ""} ${bubbleClassName}`}
    >
      {question && <div className="mb-1 truncate text-subtext">{question}</div>}
      {shownText}
      <AttachmentGallery attachments={attachments} />
    </div>
  );
  if (!hasAnnotations || !annotations) return bubble;
  return (
    <div className={`${className ?? ""} flex flex-col items-end gap-1.5`}>
      <AnnotationsPopover annotations={annotations} variant="sent" />
      {bubble}
    </div>
  );
}
