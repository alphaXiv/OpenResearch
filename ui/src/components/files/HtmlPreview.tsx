import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { isExternalMarkdownTarget } from "@/utils/files/markdownTarget";
import { MediaUnavailable, mediaUnavailable } from "./MediaUnavailable";
import { OptionPicker } from "@/components/chat/OptionPicker";
import { inlineHtmlHeight } from "@/utils/files/htmlPreviewSizing";

const withScheme = (value: string) => (value.startsWith("//") ? `https:${value}` : value);

const OPENABLE = /^(https?|mailto):/i;

export function HtmlPreview({
  url,
  name,
  onOpenLink,
  onFind,
  fitContent = false,
}: {
  url: string;
  name: string;
  onOpenLink?: (href: string) => void;
  onFind?: () => void;
  fitContent?: boolean;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState(360);
  const [metricPicker, setMetricPicker] = useState<{
    choices: { id: string; label: string }[]; value: string; left: number; top: number; width: number;
  } | null>(null);
  const [blockedMedia, setBlockedMedia] = useState(false);

  const onOpenLinkRef = useRef(onOpenLink);
  onOpenLinkRef.current = onOpenLink;
  const onFindRef = useRef(onFind);
  onFindRef.current = onFind;
  useEffect(() => {
    const follow = ({ source, data }: MessageEvent<unknown>) => {
      if (source !== frame.current?.contentWindow || typeof data !== "object" || data === null
        || !("type" in data)) return;
      if (data.type === "orx-html-media") { setBlockedMedia(mediaUnavailable()); return; }
      // The frame's scripts can post this unprompted: a click in it both focuses it and activates this page.
      // Older WebKit has no userActivation: refuse rather than trust the frame.
      if (document.activeElement !== frame.current || !("userActivation" in navigator) || !navigator.userActivation.isActive) return;
      if (data.type === "orx-html-find") { onFindRef.current?.(); return; }
      if (data.type !== "orx-html-link" || !("href" in data) || typeof data.href !== "string") return;
      const href = withScheme(data.href);
      if (OPENABLE.test(href)) window.open(href, "_blank", "noopener,noreferrer");
      else if (!isExternalMarkdownTarget(href)) onOpenLinkRef.current?.(href);
    };
    window.addEventListener("message", follow);
    return () => window.removeEventListener("message", follow);
  }, []);

  useEffect(() => {
    if (!fitContent) return undefined;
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
    setMetricPicker(null);
    setBlockedMedia(false);
  }, [url]);

  const src = new URL(url, window.location.href);
  if (fitContent) src.searchParams.set("fit", "");
  if (onFind) src.searchParams.set("find", "");
  if (mediaUnavailable()) src.searchParams.set("media", "");

  useLayoutEffect(() => {
    const element = viewport.current;
    const iframe = frame.current;
    if (!element || !iframe) return undefined;
    const resize = () => {
      const width = element.clientWidth;
      const { height } = iframe.getBoundingClientRect();
      if (width > 0) iframe.style.width = `${width}px`;
      if (!fitContent && height > 0) iframe.style.height = `${height}px`;
    };
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    observer.observe(iframe);
    resize();
    return () => observer.disconnect();
  }, [fitContent]);

  return (
    <div ref={viewport} className={fitContent ? "flex flex-col" : "flex h-full min-h-0 flex-col"}>
      {blockedMedia && <MediaUnavailable />}
      {/* The picker's coordinates come from inside the frame, so it shares the frame's box. */}
      <div className={fitContent ? "relative flex flex-col" : "relative flex min-h-0 flex-1 flex-col"}>
        {metricPicker && metricPicker.choices.length > 1 && <div className="absolute z-10" style={{ left: metricPicker.left, top: metricPicker.top, width: metricPicker.width }}>
          <OptionPicker choices={metricPicker.choices} value={metricPicker.value} variant="field" floating dropDown
            onSelect={(value) => frame.current?.contentWindow?.postMessage({ type: "orx-chart-metric", value }, "*")} />
        </div>}
        <iframe
          ref={frame}
          style={fitContent ? { height } : undefined}
          className={`block min-h-0 w-full border-0 bg-white ${fitContent ? "shrink-0" : "flex-1"}`}
          title={m.file_viewer_html_preview({ name: ltr(name) })}
          // Never allow-same-origin: it would hand a repo's or an agent's HTML
          // this page's origin and the unauthenticated loopback API.
          sandbox="allow-scripts allow-popups allow-downloads"
          referrerPolicy="no-referrer"
          src={src.href}
       />
      </div>
    </div>
  );
}
