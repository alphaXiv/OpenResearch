import { useQuery } from "@tanstack/react-query";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import type { ImageCandidate } from "@/utils/files/markdownTarget";
import { HtmlPreview } from "./HtmlPreview";

export function InlineHtmlFigure({
  image,
  name,
  onOpenFile,
}: {
  image: ImageCandidate;
  name: string;
  onOpenFile: (path: string) => void;
}) {
  const { workspaceKey, request } = useWorkspace();
  const found = useQuery({
    queryKey: workspaceKey("inlineHtml", image.viewUrl),
    refetchOnMount: false,
    queryFn: async ({ signal }) => {
      const response = await request(image.viewUrl, { method: "HEAD", signal });
      if (!response.ok || !response.headers.get("content-type")?.startsWith("text/html")) throw new Error(m.file_viewer_failed_to_load_file());
      const url = new URL(image.viewUrl, window.location.href);
      url.searchParams.set("v", response.headers.get("etag") ?? response.headers.get("content-length") ?? "");
      return url.href;
    },
  });
  return (
    <div className="my-2 w-full min-w-0">
      {found.data ? (
        <HtmlPreview
          url={found.data}
          name={name}
          onOpenLink={(href) => {
            const path = image.resolveLink(href);
            if (path) onOpenFile(path);
          }}
          fitContent
        />
      ) : (
        <div className="flex h-90 items-center justify-center text-sm text-subtext">
          {found.isError ? (
            <a
              href={image.url}
              target="_blank"
              rel="noopener noreferrer"
            >
              {m.file_viewer_failed_to_load_file()}
            </a>
          ) : (
            m.file_viewer_loading()
          )}
        </div>
      )}
    </div>
  );
}
