import { useQuery } from "@tanstack/react-query";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import type { ImageCandidate } from "@/utils/files/markdownTarget";
import type { OpenFile } from "./FileReference";
import { HtmlPreview } from "./HtmlPreview";

export function InlineHtmlFigure({
  candidates,
  name,
  onOpenFile,
}: {
  candidates: ImageCandidate[];
  name: string;
  onOpenFile: OpenFile;
}) {
  const { workspaceKey, request } = useWorkspace();
  const found = useQuery({
    queryKey: workspaceKey(
      "inlineHtml",
      candidates.map(({ viewUrl }) => viewUrl),
    ),
    refetchOnMount: false,
    queryFn: async ({ signal }) => {
      for (let index = 0; index < candidates.length; index++) {
        try {
          const response = await request(candidates[index].viewUrl, { method: "HEAD", signal });
          if (!response.ok || !response.headers.get("content-type")?.startsWith("text/html")) continue;
          const url = new URL(candidates[index].viewUrl, window.location.href);
          url.searchParams.set("v", response.headers.get("etag") ?? response.headers.get("content-length") ?? "");
          return { index, url: url.href };
        } catch (error) {
          if (signal.aborted) throw error;
        }
      }
      throw new Error(m.file_viewer_failed_to_load_file());
    },
  });
  const candidate = found.data && candidates[found.data.index];
  return (
    <div className="inline-html-figure my-2 w-full min-w-0">
      {candidate ? (
        <HtmlPreview
          url={found.data.url}
          name={name}
          onOpenLink={(href) => {
            const path = candidate.resolveLink(href);
            if (path) onOpenFile(path, undefined, undefined, undefined, "preview");
          }}
          fitContent
        />
      ) : (
        <div className="flex h-90 items-center justify-center text-sm text-subtext">
          {found.isError ? (
            <a
              href={candidates[0]?.url}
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
