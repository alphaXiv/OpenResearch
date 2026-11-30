import { m } from "../paraglide/messages.js";
import { ltr } from "../i18n";
import { lazy, Suspense, useContext, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { FilePresentation } from "../api";
import { ImageMenu } from "./ImageMenu";
import { VideoPlayer } from "./InlineVideo";
import { MediaCopyButton, MediaDownloadButton, MediaToolbarSlot } from "./mediaToolbar";
import { MediaUnavailable, mediaUnavailable } from "./MediaUnavailable";
import { Spinner } from "./ui";

// PDF.js is large, so it loads with the first PDF rather than the dashboard. A
// tab left open across an update asks for a chunk the new build doesn't have.
const PdfPreview = lazy(() =>
  import("./PdfPreview").catch((error: unknown) => {
    console.error("PDF viewer failed to load", error);
    return { default: DownloadFallback };
  }),
);

export type MediaPreviewKind = Exclude<FilePresentation, "text" | "unknown" | "download">;

export function mediaPreviewKind(
  presentation: FilePresentation | undefined,
): MediaPreviewKind | null {
  if (
    presentation === "image" ||
    presentation === "audio" ||
    presentation === "video" ||
    presentation === "pdf"
  ) {
    return presentation;
  }
  return null;
}

function DownloadFallback({ url, name, explain = true }: { url: string; name: string; explain?: boolean }) {
  return (
    <div className="file-view-note py-2.5 px-4 text-sm text-muted">
      {explain && <>{m.media_preview_this_browser_can_t_preview_this_media_format()}{" "}</>}
      <a href={url} download={name}>{m.media_preview_download()} {ltr(name)}</a>
    </div>
  );
}

export function MediaPreview({
  kind,
  url,
  name,
  download = true,
}: {
  kind: MediaPreviewKind;
  url: string;
  name: string;
  /** Off where the surrounding view already offers its own download control. */
  download?: boolean;
}) {
  const [failed, setFailed] = useState(false);
  const toolbarSlot = useContext(MediaToolbarSlot);
  const image = useRef<HTMLImageElement>(null);

  useEffect(() => {
    setFailed(false);
  }, [kind, url]);

  if ((kind === "video" || kind === "audio") && mediaUnavailable()) return <div>
    <MediaUnavailable /><DownloadFallback url={url} name={name} explain={false} />
  </div>;

  if (failed) return <DownloadFallback url={url} name={name} />;

  let preview;
  if (kind === "image") {
    preview = (
      <div className="fpreview-image flex min-h-0 flex-1 items-start justify-center overflow-auto p-6 [&_img]:max-w-full [&_img]:h-auto [&_img]:border [&_img]:border-border [&_img]:rounded-sm">
        <ImageMenu src={url} name={name}><img ref={image} src={url} alt={name} onError={() => setFailed(true)} /></ImageMenu>
      </div>
    );
  } else if (kind === "audio") {
    preview = (
      <div className="flex min-h-0 flex-1 items-center justify-center p-6">
        <audio
          className="w-full max-w-160"
          controls
          preload="metadata"
          src={url}
          aria-label={name}
          onError={() => setFailed(true)}
       />
      </div>
    );
  } else if (kind === "video") {
    preview = (
      <div className="flex min-h-0 flex-1 items-center justify-center p-6">
        <VideoPlayer
          key={url}
          urls={[url]}
          name={name}
          label={name}
          initialPreload="metadata"
          className="group/video relative flex max-h-full max-w-full items-center justify-center rounded-sm border border-border bg-surface focus-visible:outline-2 focus-visible:outline-accent"
          videoClassName="max-h-full max-w-full object-contain"
          onAllFailed={() => setFailed(true)}
        />
      </div>
    );
  } else {
    preview = (
      <Suspense
        fallback={
          <div className="flex min-h-0 flex-1 items-center justify-center">
            <Spinner />
          </div>
        }
      >
        <PdfPreview key={url} url={url} name={name} download={download} onError={() => setFailed(true)} />
      </Suspense>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      {preview}
      {/* PdfPreview renders its own so the button stays after its lazily mounted controls. */}
      {download && kind !== "pdf" && toolbarSlot &&
        createPortal(<>
          {kind === "image" && <MediaCopyButton image={image} />}
          <MediaDownloadButton url={url} name={name} />
        </>, toolbarSlot)}
    </div>
  );
}
