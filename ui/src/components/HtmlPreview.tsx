import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { m } from "../paraglide/messages.js";
import { ltr } from "../i18n";
import { isExternalMarkdownTarget } from "../markdownTarget";
import { MediaUnavailable, mediaUnavailable } from "./MediaUnavailable";
import { Spinner } from "./ui";
import { OptionPicker } from "./ModelPicker";
import { inlineHtmlHeight } from "../htmlPreviewSizing";

/** What WebKit refuses to play once the desktop app disables media. */
const MEDIA_MARKUP = /<(video|audio)\b|\bnew Audio\b|createElement\(\s*["'`](video|audio)\b|AudioContext|MediaSource/i;

/** Elements whose relative URLs name a project file, each with the response
 * types it may legitimately be. The gate is the security boundary: the parent
 * can read every file the backend serves, so without it a document could name a
 * key file and have its own scripts read back the inlined bytes. It rests on the
 * server typing a response by its resolved path, not by the name asked for. */
const INLINABLE: { selector: string; attribute: string; typePrefixes: string[] }[] = [
  { selector: "img[src]", attribute: "src", typePrefixes: ["image/"] },
  { selector: "source[src]", attribute: "src", typePrefixes: ["image/", "audio/", "video/"] },
  { selector: "video[poster]", attribute: "poster", typePrefixes: ["image/"] },
  { selector: "video[src]", attribute: "src", typePrefixes: ["video/"] },
  { selector: "audio[src]", attribute: "src", typePrefixes: ["audio/"] },
  { selector: 'link[rel~="stylesheet"][href]', attribute: "href", typePrefixes: ["text/css"] },
  { selector: "script[src]", attribute: "src", typePrefixes: ["text/javascript"] },
];
/** Total inlined bytes, and how many files are worth fetching at all. */
const MAX_INLINE_BYTES = 4_000_000;
const MAX_INLINE_FILES = 200;
/** Ceiling for the refetch of a body the read cap truncated. */
const MAX_DOCUMENT_BYTES = 16_000_000;

const asDataUrl = (blob: Blob) =>
  new Promise<string | null>((resolve) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : null);
    reader.onerror = () => resolve(null);
    reader.readAsDataURL(blob);
  });

/** `//cdn/x.js` carries no scheme, and the frame's base has none to lend it. */
const withScheme = (value: string) => (value.startsWith("//") ? `https:${value}` : value);

type Asset = { element: Element; attribute: string; url: string; typePrefixes: string[] };

/** Replace each project-local asset with its bytes. The frame renders in an
 * opaque origin, which this browser refuses to let reach a loopback URL — a
 * rewritten URL never even leaves — so the bytes have to travel in the document.
 * Sequential, so the budget spends in the order they were collected rather than
 * by whichever response lands first. */
async function inlineAssets(assets: Asset[], signal: AbortSignal) {
  let budget = MAX_INLINE_BYTES;
  // Keyed by URL, `null` for one that didn't land, so a file costs one attempt
  // however many times the document names it. Past the cap the rest still get
  // whatever is already inlined.
  const inlined = new Map<string, string | null>();
  for (const { element, attribute, url, typePrefixes } of assets) {
    if (inlined.has(url)) {
      const cached = inlined.get(url);
      if (cached) element.setAttribute(attribute, cached);
      continue;
    }
    if (signal.aborted) return;
    if (inlined.size >= MAX_INLINE_FILES) continue;
    inlined.set(url, null);
    const response = await fetch(url, { signal }).catch(() => null);
    if (!response?.ok) continue;
    const type = response.headers.get("content-type") ?? "";
    const size = Number(response.headers.get("content-length"));
    if (
      !typePrefixes.some((prefix) => type.startsWith(prefix)) ||
      !(Number.isFinite(size) && size > 0 && size <= budget)
    ) {
      await response.body?.cancel().catch(() => {});
      continue;
    }
    const blob = await response.blob().catch(() => null);
    const dataUrl = blob && (await asDataUrl(blob));
    if (!blob || !dataUrl) continue;
    budget -= blob.size;
    inlined.set(url, dataUrl);
    element.setAttribute(attribute, dataUrl);
  }
}

/** The document as the frame should receive it. Resolves what it can reach —
 * the elements in `INLINABLE` only, so `srcset`, CSS `url()` and an inlined
 * stylesheet's own references stay unresolved — and defuses the rest. */
async function assembleDocument(
  html: string,
  resolveSrc: (src: string) => string | null,
  signal: AbortSignal,
): Promise<string> {
  const doc = new DOMParser().parseFromString(html, "text/html");

  // One pass over the document so the budget really does spend in document
  // order: grouping by rule would starve the stylesheet behind the figures.
  const assets: Asset[] = [];
  for (const element of doc.querySelectorAll(INLINABLE.map((rule) => rule.selector).join(", "))) {
    for (const { selector, attribute, typePrefixes } of INLINABLE) {
      if (!element.matches(selector)) continue;
      const value = element.getAttribute(attribute);
      if (!value) continue;
      const url = isExternalMarkdownTarget(value) ? value : resolveSrc(value);
      if (!url) continue;
      // Unchanged means external (a CDN script, an https image): the frame
      // fetches that for itself.
      if (url === value) element.setAttribute(attribute, withScheme(value));
      else assets.push({ element, attribute, url, typePrefixes });
    }
  }
  await inlineAssets(assets, signal);

  // For clicks LINK_SCRIPT can't take (a middle click, a CSP that blocks it):
  // followed in place, an outbound link leaves the pane a browser with no way back.
  for (const anchor of doc.querySelectorAll("a[href]")) {
    const href = anchor.getAttribute("href");
    if (!href || !isExternalMarkdownTarget(href)) continue;
    anchor.setAttribute("href", withScheme(href));
    anchor.setAttribute("target", "_blank");
    anchor.setAttribute("rel", "noopener noreferrer");
  }

  // Left to itself a `srcdoc` document inherits the dashboard's base URL, so a
  // report's `#section` link navigates the frame into the SPA and the page is
  // gone. `about:` can't be a base, so what this pass missed resolves to nothing
  // instead. A document's own base counts only when it names an origin — a bare
  // `<base href="/">` would hand it the dashboard's back.
  const authored = doc.querySelector("base[href]")?.getAttribute("href") ?? "";
  if (!/^https?:\/\//i.test(authored)) {
    const base = doc.createElement("base");
    base.setAttribute("href", "about:srcdoc");
    doc.head.prepend(base);
  }
  // `outerHTML` drops the doctype, and a page without one renders in quirks
  // mode. The name alone: no generated report turns on a legacy identifier.
  return `${doc.doctype ? `<!DOCTYPE ${doc.doctype.name}>` : ""}${doc.documentElement.outerHTML}`;
}

const OPENABLE = /^(https?|mailto):/i;

/** Hands link clicks to the dashboard: a popup would inherit the sandbox, and a relative link has no base. */
const LINK_SCRIPT = `<script>
  // Without navigator.userActivation the dashboard refuses every link, so leave them to the browser.
  if (navigator.userActivation) window.addEventListener("click", (event) => {
    const anchor = event.target instanceof Element ? event.target.closest("a[href]") : null;
    if (!anchor || event.defaultPrevented || event.button !== 0 || anchor.hasAttribute("download")) return;
    const raw = anchor.getAttribute("href");
    if (!raw || raw.startsWith("#")) return;
    // Absolute only under the page's own http(s) base; an SVG link's href is an object.
    const href = /^https?:/i.test(anchor.href) ? anchor.href : raw;
    if (/^[a-z][a-z0-9+.-]*:/i.test(href) && !${OPENABLE}.test(href)) return;
    // A page's own \`var parent\` replaces window.parent; the browser then handles the click.
    try {
      // The dashboard takes links only from its focused frame, and a plot's drag layer cancels that focus.
      window.focus();
      window.parent.postMessage({type: "orx-html-link", href}, "*");
      event.preventDefault();
    } catch {}
  });
</script>`;

/** The whole file: the loaded body, or a refetch of it when the read cap
 * truncated it — a self-contained plot easily runs past 512 KB, and half a
 * document renders as a page that just stops. */
async function completeSource(
  html: string,
  truncated: boolean,
  url: string,
  signal: AbortSignal,
): Promise<{ text: string; partial: boolean }> {
  if (!truncated) return { text: html, partial: false };
  const response = await fetch(url, {
    signal,
    headers: { Range: `bytes=0-${MAX_DOCUMENT_BYTES - 1}` },
  }).catch(() => null);
  const body = response?.ok ? await response.text().catch(() => null) : null;
  // Nothing else serves this file, so a failed refetch still shows the capped
  // body — labelled, rather than passing off a page that stops as the whole one.
  if (body === null) return { text: html, partial: true };
  const total = Number(response?.headers.get("content-range")?.split("/").pop());
  return { text: body, partial: Number.isFinite(total) && total > MAX_DOCUMENT_BYTES };
}

/** An HTML file rendered as the page it is, in a frame with no access to the
 * dashboard: its scripts run in an opaque origin, so a generated report can
 * draw itself without reaching the API, this page, or the browser's storage. */
export function HtmlPreview({
  html,
  truncated,
  url,
  name,
  resolveSrc,
  onOpenLink,
  fitContent = false,
}: {
  html: string;
  truncated: boolean;
  /** Raw bytes of this file, for the refetch a truncated body needs. */
  url: string;
  /** Names the frame for a screen reader rotoring between open tabs. */
  name: string;
  resolveSrc: (src: string) => string | null;
  /** Opens a relative link, still as the document wrote it. */
  onOpenLink?: (href: string) => void;
  fitContent?: boolean;
}) {
  const prepared = useMemo<{ inputs: unknown[]; page: { source: string; partial: boolean } | null }>(() => ({ inputs: [html, truncated, url, resolveSrc, fitContent], page: null }), [html, truncated, url, resolveSrc, fitContent]);
  const [page, setPage] = useState<{ source: string; partial: boolean } | null>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState(360);
  const [metricPicker, setMetricPicker] = useState<{
    choices: { id: string; label: string }[]; value: string; left: number; top: number; width: number;
  } | null>(null);

  const onOpenLinkRef = useRef(onOpenLink);
  onOpenLinkRef.current = onOpenLink;
  useEffect(() => {
    const follow = ({ source, data }: MessageEvent<unknown>) => {
      if (source !== frame.current?.contentWindow || typeof data !== "object" || data === null
        || !("type" in data) || data.type !== "orx-html-link" || !("href" in data) || typeof data.href !== "string") return;
      // The frame's scripts can post this unprompted: a click in it both focuses it and activates this page.
      // Older WebKit has no userActivation: refuse rather than trust the frame.
      if (document.activeElement !== frame.current || !("userActivation" in navigator) || !navigator.userActivation.isActive) return;
      const href = withScheme(data.href);
      if (OPENABLE.test(href)) window.open(href, "_blank", "noopener,noreferrer");
      else if (!isExternalMarkdownTarget(href)) onOpenLinkRef.current?.(href);
    };
    window.addEventListener("message", follow);
    return () => window.removeEventListener("message", follow);
  }, []);

  useEffect(() => {
    if (!fitContent) return;
    const resize = (event: MessageEvent<unknown>) => {
      const { data } = event;
      if (event.source !== frame.current?.contentWindow || typeof data !== "object" || data === null) return;
      if ("type" in data && data.type === "orx-html-size" && "height" in data) {
        const nextHeight = inlineHtmlHeight(data.height);
        if (nextHeight !== null) setHeight(nextHeight);
      }
      if ("type" in data && data.type === "orx-chart-picker" && "choices" in data && Array.isArray(data.choices)
        && "value" in data && typeof data.value === "string"
        && "left" in data && typeof data.left === "number" && Number.isFinite(data.left)
        && "top" in data && typeof data.top === "number" && Number.isFinite(data.top)
        && "width" in data && typeof data.width === "number" && Number.isFinite(data.width) && data.width > 0) {
        const choices: { id: string; label: string }[] = [];
        const candidates: unknown[] = data.choices;
        for (const choice of candidates) {
          if (typeof choice !== "object" || choice === null || !("id" in choice) || typeof choice.id !== "string"
            || !("label" in choice) || typeof choice.label !== "string") return;
          choices.push({ id: choice.id, label: choice.label });
        }
        setMetricPicker({ choices, value: data.value, left: data.left, top: data.top, width: data.width });
      }
    };
    window.addEventListener("message", resize);
    return () => window.removeEventListener("message", resize);
  }, [fitContent]);

  useEffect(() => {
    if (prepared.page) { setPage(prepared.page); return; }
    let cancelled = false;
    const controller = new AbortController();
    setPage(null);
    setHeight(360);
    setMetricPicker(null);
    void completeSource(html, truncated, url, controller.signal)
      .then(async ({ text, partial }) => ({
        source: await assembleDocument(text, resolveSrc, controller.signal) + LINK_SCRIPT + (fitContent ? `<script>
          new ResizeObserver(() => parent.postMessage({type: "orx-html-size", height: document.body.scrollHeight}, "*")).observe(document.body);
          const metricSelect = document.querySelector('#metrics');
          if (document.querySelector('#data') && document.querySelector('#chart') && metricSelect instanceof HTMLSelectElement && metricSelect.options.length > 1) {
            metricSelect.style.visibility = 'hidden';
            const publishPicker = () => {
              const rect = metricSelect.getBoundingClientRect();
              parent.postMessage({type: 'orx-chart-picker', choices: [...metricSelect.options].map(option => ({id: option.value, label: option.text})), value: metricSelect.value, left: rect.left, top: rect.top, width: rect.width}, '*');
            };
            new ResizeObserver(publishPicker).observe(document.body);
            metricSelect.addEventListener('change', publishPicker);
            window.addEventListener('message', event => {
              if (event.source !== parent || event.data?.type !== 'orx-chart-metric' || typeof event.data.value !== 'string') return;
              if (![...metricSelect.options].some(option => option.value === event.data.value)) return;
              metricSelect.value = event.data.value;
              metricSelect.dispatchEvent(new Event('change'));
            });
          }
        </script>` : ""),
        partial,
      }))
      .then((next) => {
        if (!cancelled) { prepared.page = next; setPage(next); }
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [html, truncated, url, resolveSrc, fitContent, prepared]);

  useLayoutEffect(() => {
    const element = viewport.current;
    const iframe = frame.current;
    if (!element || !iframe) return;
    const resize = () => {
      const width = element.clientWidth;
      const { height } = iframe.getBoundingClientRect();
      // A hidden workspace keeps the report's last usable viewport.
      if (width > 0) iframe.style.width = `${width}px`;
      if (!fitContent && height > 0) iframe.style.height = `${height}px`;
    };
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    observer.observe(iframe);
    resize();
    return () => observer.disconnect();
  }, [page, fitContent]);

  if (page === null || page !== prepared.page) {
    return (
      <div className="file-view-note flex items-center gap-2 py-2.5 px-4 text-sm text-muted">
        <Spinner /> {m.file_viewer_loading()}
      </div>
    );
  }

  const blockedMedia = mediaUnavailable() && MEDIA_MARKUP.test(page.source);

  return (
    <div ref={viewport} className={fitContent ? "flex flex-col" : "flex h-full min-h-0 flex-col"}>
      {blockedMedia && <MediaUnavailable />}
      {page.partial && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2 px-4 text-sm text-muted">
          {m.file_viewer_html_partial()}
        </div>
      )}
      {/* The picker's coordinates come from inside the frame, so it shares the frame's box. */}
      <div className={fitContent ? "relative flex flex-col" : "relative flex min-h-0 flex-1 flex-col"}>
        {metricPicker && metricPicker.choices.length > 1 && <div className="absolute z-10" style={{ left: metricPicker.left, top: metricPicker.top, width: metricPicker.width }}>
          <OptionPicker choices={metricPicker.choices} value={metricPicker.value} variant="field" floating dropDown
            onSelect={(value) => frame.current?.contentWindow?.postMessage({ type: "orx-chart-metric", value }, "*")} />
        </div>}
        <iframe
          ref={frame}
          style={fitContent ? { height } : undefined}
          // White-backed: an unstyled document assumes the browser default, and
          // the pane's dark ground would leave its black text unreadable.
          className={`block min-h-0 w-full border-0 bg-white ${fitContent ? "shrink-0" : "flex-1"}`}
          title={m.file_viewer_html_preview({ name: ltr(name) })}
          // Never allow-same-origin: it would hand a repo's or an agent's HTML
          // this page's origin and the unauthenticated loopback API. Popups for
          // the links LINK_SCRIPT can't take (they inherit the sandbox),
          // downloads so plot toolbars save.
          sandbox="allow-scripts allow-popups allow-downloads"
          referrerPolicy="no-referrer"
          srcDoc={page.source}
       />
      </div>
    </div>
  );
}
