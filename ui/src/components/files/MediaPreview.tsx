import { m } from "@/paraglide/messages.js";
import { autoDir, ltr } from "@/utils/i18n";
import { lazy, Suspense, useContext, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { FilePresentation } from "@/api/api.gen";
import { useMachines } from "@/hooks/useMachines";
import { isUnreachable } from "@/api/client";
import { useRuntime } from "@/components/layout/RemoteRuntime";
import { useWorkspace } from "@/hooks/useWorkspace";
import { ImageMenu } from "./ImageMenu";
import { MediaCopyButton, MediaDownloadButton, MediaToolbarSlot } from "./mediaToolbar";
import { MediaUnavailable, mediaUnavailable } from "./MediaUnavailable";
import { Picture } from "./Picture";
import { Button, Spinner } from "@/components/ui";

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

async function hasStopped(url: string, signal: AbortSignal) {
  const answer = await fetch(url, { headers: { range: "bytes=0-0" }, cache: "no-store", signal }).catch(() => null);
  void answer?.body?.cancel();
  return answer === null || isUnreachable(answer);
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
  download?: boolean;
}) {
  const [failure, setFailure] = useState<{ url: string; stopped: boolean } | null>(null);
  const toolbarSlot = useContext(MediaToolbarSlot);
  const image = useRef<HTMLImageElement>(null);

  const runtime = useRuntime();
  const { machineName } = useMachines();
  const { storageScope } = useWorkspace();
  const host = runtime.kind === "ssh" && url.startsWith(storageScope) ? machineName(runtime.session.host) : null;

  const shown = useRef(new AbortController());
  useEffect(() => {
    shown.current = new AbortController();
    return () => shown.current.abort();
  }, [url]);

  const fail = async (error?: MediaError | null, status?: number) => {
    const { signal } = shown.current;
    const stopped = host !== null && error?.code !== MediaError.MEDIA_ERR_DECODE
      && (error?.code === MediaError.MEDIA_ERR_NETWORK || (status ? isUnreachable({ status }) : await hasStopped(url, signal)));
    if (!signal.aborted) setFailure({ url, stopped });
  };

  if ((kind === "video" || kind === "audio") && mediaUnavailable()) return <div>
    <MediaUnavailable /><DownloadFallback url={url} name={name} explain={false} />
  </div>;

  if (failure?.url === url) {
    if (host === null || !failure.stopped) return <DownloadFallback url={url} name={name} />;
    return (
      <div role="status" className="file-view-note flex flex-wrap items-center gap-2 py-2.5 px-4 text-sm text-muted">
        {m.media_preview_not_finished({ host: autoDir(host) })}
        <Button size="small" onClick={() => setFailure(null)}>{m.chat_try_again()}</Button>
      </div>
    );
  }

  let preview;
  if (kind === "image") {
    preview = (
      <div className="fpreview-image flex min-h-0 flex-1 items-start justify-center overflow-auto p-6 [&_img]:max-w-full [&_img]:h-auto [&_img]:border [&_img]:border-border [&_img]:rounded-sm">
        <ImageMenu src={url} name={name}><Picture ref={image} src={url} alt={name} onError={() => void fail()} /></ImageMenu>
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
          onError={(event) => void fail(event.currentTarget.error)}
       />
      </div>
    );
  } else if (kind === "video") {
    preview = (
      <div className="flex min-h-0 flex-1 items-center justify-center p-6">
        <video
          className="max-h-full max-w-full rounded-sm border border-border"
          controls
          preload="metadata"
          src={url}
          aria-label={name}
          onError={(event) => void fail(event.currentTarget.error)}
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
        <PdfPreview key={url} url={url} name={name} download={download} onError={(status) => void fail(null, status)} />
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
