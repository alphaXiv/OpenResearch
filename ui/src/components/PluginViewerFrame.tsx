import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
import type { PluginInfo, PluginViewerInfo } from "../api";
import { ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { useWorkspace } from "../workspace";
import { LoadingRow, Spinner } from "./ui";

export interface MatchedPluginViewer {
  pluginId: string;
  pluginName: string;
  viewer: PluginViewerInfo;
}

/** Match an enabled plugin viewer by longest file-extension suffix (e.g. `.notes.md` wins over `.md`). */
export function matchPluginViewer(
  plugins: PluginInfo[] | undefined,
  fileName: string,
): MatchedPluginViewer | null {
  if (!plugins?.length) return null;
  const clean = (fileName.split(/[?#]/, 1)[0] ?? "").toLowerCase();
  let best: (MatchedPluginViewer & { extLen: number }) | null = null;
  for (const plugin of plugins) {
    if (!plugin.enabled) continue;
    for (const viewer of plugin.viewers) {
      for (const rawExt of viewer.extensions) {
        const ext = rawExt.startsWith(".") ? rawExt.toLowerCase() : `.${rawExt.toLowerCase()}`;
        if (clean.endsWith(ext) && clean.length > ext.length) {
          if (!best || ext.length > best.extLen) {
            best = {
              pluginId: plugin.id,
              pluginName: plugin.displayName,
              viewer,
              extLen: ext.length,
            };
          }
        }
      }
    }
  }
  return best ? { pluginId: best.pluginId, pluginName: best.pluginName, viewer: best.viewer } : null;
}

const VIEWER_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:;";

function injectViewerCsp(html: string): string {
  const meta = `<meta http-equiv="Content-Security-Policy" content="${VIEWER_CSP}">`;
  const headMatch = /<head(?:\s[^>]*)?>/i.exec(html);
  if (headMatch) {
    const at = headMatch.index + headMatch[0].length;
    return `${html.slice(0, at)}${meta}${html.slice(at)}`;
  }
  return `<!doctype html><html><head>${meta}</head><body>${html}</body></html>`;
}

function currentTheme(): "light" | "dark" {
  return document.documentElement.dataset.theme === "dark" ? "dark" : "light";
}

export function PluginViewerFrame({
  pluginId,
  viewer,
  fileUrl,
  fileName,
  textContent,
}: {
  pluginId: string;
  viewer: PluginViewerInfo;
  fileUrl: string;
  fileName: string;
  textContent?: string | null;
}) {
  const workspace = useWorkspace();
  const { getPluginViewerQuery } = workspace.queries;
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const [ready, setReady] = useState(false);
  const [theme, setTheme] = useState<"light" | "dark">(currentTheme);

  const bundleQuery = useQuery(getPluginViewerQuery(pluginId, viewer.id));

  const rawPayloadQuery = useQuery({
    queryKey: workspace.workspaceKey("pluginViewerPayload", fileUrl, textContent ?? null),
    enabled: textContent == null,
    queryFn: async ({ signal }) => {
      const response = await workspace.request(fileUrl, { signal });
      if (!response.ok) throw new Error(`${response.status}`);
      const buffer = await response.arrayBuffer();
      const text = new TextDecoder("utf-8", { fatal: false }).decode(buffer);
      return { bytes: buffer, text };
    },
  });

  useEffect(() => {
    setReady(false);
  }, [pluginId, viewer.id, bundleQuery.data?.html]);

  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      if (event.source !== iframeRef.current?.contentWindow) return;
      if (event.data && typeof event.data === "object" && event.data.type === "orx:viewer-ready") {
        setReady(true);
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  useEffect(() => {
    const observer = new MutationObserver(() => setTheme(currentTheme()));
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    return () => observer.disconnect();
  }, []);

  const payload = useMemo(() => {
    if (textContent != null) {
      return { text: textContent, bytes: null as ArrayBuffer | null };
    }
    return rawPayloadQuery.data ?? null;
  }, [textContent, rawPayloadQuery.data]);

  useEffect(() => {
    if (!ready || !payload) return;
    iframeRef.current?.contentWindow?.postMessage(
      {
        type: "orx:file",
        fileName,
        text: payload.text,
        bytes: payload.bytes,
        theme,
      },
      "*",
    );
  }, [ready, payload, fileName, theme]);

  const srcDoc = useMemo(
    () => (bundleQuery.data ? injectViewerCsp(bundleQuery.data.html) : null),
    [bundleQuery.data],
  );

  if (bundleQuery.error || rawPayloadQuery.error) {
    const err = bundleQuery.error?.message ?? rawPayloadQuery.error?.message ?? "";
    return (
      <div className="file-view-note py-2.5 px-4 text-sm text-muted">
        {m.file_viewer_failed_to_load_file()} {ltr(err)}{" "}
        <a href={fileUrl} download={fileName}>{m.file_viewer_download()}</a>
      </div>
    );
  }

  if (!srcDoc || !payload) {
    return (
      <LoadingRow className="p-5">
        <Spinner /> {m.file_viewer_loading()}
      </LoadingRow>
    );
  }

  return (
    <iframe
      ref={iframeRef}
      title={viewer.name}
      sandbox="allow-scripts"
      srcDoc={srcDoc}
      className="block h-full w-full min-h-96 border-0 bg-background"
    />
  );
}
