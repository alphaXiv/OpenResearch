import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { useLocale } from "@/utils/locale";

import { Check, CodeXml, Copy, Network, ScrollText } from "lucide-react";
import { Children, cloneElement, createContext, Fragment, isValidElement, memo, useContext, useEffect, useMemo, useRef, useState, type ComponentProps, type ImgHTMLAttributes, type ReactNode } from "react";
import type { Components, ExtraProps } from "react-markdown";
import { Markdown as StreamingMarkdown } from "@clo/react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import { unified } from "unified";
import { resolveSyntaxLanguage } from "@/utils/files/syntaxLanguage";
import { highlight } from "./syntaxHighlight";
import { remarkFigures } from "@/utils/files/remarkFigures";
import { healKatexSource, rehypeKatexHealing, renderKatex } from "@/utils/files/katexHealing";
import { looksLikeFilePath } from "@/utils/files/fileReferences";
import { normalizeMarkdownForRendering } from "@/utils/files/markdownNormalization";
import { tabOpenGestureHandlers, type TabOpenIntent } from "@/utils/tabPreview";
import { IconButton, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";

import { RunFigure } from "@/components/runs/RunFigure";
import { InlineHtmlFigure } from "./InlineHtmlFigure";
import { ImageCarousel, ImageCarouselContext } from "./ImageCarousel";
import { FileChip, FileReference, FileScopeContext, type OpenFile } from "./FileReference";
import { ImageModal } from "./ImageModal";
import { ImageMenu } from "./ImageMenu";
import { Picture } from "./Picture";
import { fileNameOf } from "@/utils/download";
import { CITED_ID } from "@/utils/chat/agentMessages";
import { CitedRef } from "@/components/chat/ChatLinks";
import { chatImageTarget, chatImageTargets, citedFilePath, documentAssetTarget, encodeMarkdownPath, firstCitedLine, isFileHref, rehypeNetworkImages, rehypeSafeUrls, splitLineSuffix, type ImageCandidate } from "@/utils/files/markdownTarget";
import { writeClipboard } from "@/utils/clipboard";

const ImageResolverContext = createContext<((src: string) => ImageCandidate[]) | undefined>(undefined);

export const MentionContext = createContext<((token: string) => ReactNode) | null>(null);

export function ChatImageScope({ projectId, sessionId, children }: {
  projectId: string;
  sessionId?: string | null;
  children: ReactNode;
}) {
  const { absoluteFileUrl, absoluteFileViewUrl, artifactUrl, artifactViewUrl, projectFileUrl, projectFileViewUrl } = useWorkspace().api;

  const resolver = useMemo(() => {
    const checkout = { sessionId: sessionId ?? undefined };
    return (src: string): ImageCandidate[] => chatImageTargets(src).map(target => ({
      url: (target.source === "absolute" ? absoluteFileUrl(target.path)
        : target.source === "artifact" ? artifactUrl(projectId, target.path)
        : projectFileUrl(projectId, target.path, checkout)) + target.hash,
      viewUrl: (target.source === "absolute" ? absoluteFileViewUrl(target.path)
        : target.source === "artifact" ? artifactViewUrl(projectId, target.path)
        : projectFileViewUrl(projectId, target.path, checkout)) + target.hash,
      resolveLink: (href: string) => {
        const linked = documentAssetTarget(target.path, href, target.source === "absolute");
        return linked && (target.source === "artifact" ? `artifacts/${linked.path}` : linked.path);
      },
    }));
  }, [projectId, sessionId, absoluteFileUrl, absoluteFileViewUrl, artifactUrl, artifactViewUrl, projectFileUrl, projectFileViewUrl]);
  const files = useMemo(() => ({ projectId, sessionId }), [projectId, sessionId]);
  return <ImageResolverContext value={resolver}><FileScopeContext value={files}>{children}</FileScopeContext></ImageResolverContext>;
}

export function MarkdownImage({ sources, downloadName, alt = "", ...props }: ImgHTMLAttributes<HTMLImageElement> & { sources: string[]; downloadName: string }) {
  const [attempt, setAttempt] = useState(0);
  const [expanded, setExpanded] = useState(false);
  const carousel = useContext(ImageCarouselContext);
  const changeExpanded = carousel?.setExpanded ?? setExpanded;
  const displayedSrc = sources.at(attempt);
  return <>
    <ImageMenu src={displayedSrc ?? ""} name={downloadName}><Picture {...props} src={displayedSrc} alt={alt} role="button" tabIndex={0} aria-haspopup="dialog"
      onClick={(event) => { event.preventDefault(); event.stopPropagation(); changeExpanded(true); }}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault(); event.stopPropagation(); changeExpanded(true);
        }
      }}
      onError={attempt + 1 < sources.length ? () => setAttempt(attempt + 1) : undefined} /></ImageMenu>
    {(carousel?.expanded ?? expanded) && displayedSrc && <ImageModal key={displayedSrc} src={displayedSrc} alt={alt} name={downloadName} onClose={() => changeExpanded(false)} />}
  </>;
}

const HIGHLIGHT_MAX_BYTES = 100_000;

export function CopyCodeButton({ code, className = "md-code-copy absolute top-1.5 end-1.5 opacity-0 focus-within:opacity-100" }: { code: string; className?: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    void writeClipboard(code).then((copied) => {
      if (!copied) return;
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };

  return (
    <Tooltip interactive content={m.md_copy()} className={className}>
      <IconButton size="small" className="bg-background" aria-description={m.md_copy()} aria-label={m.md_copy_code()} onClick={copy}>
        {copied ? <Check size={14} /> : <Copy size={14} />}
      </IconButton>
    </Tooltip>
  );
}

function CodeBlock({ code, lang }: { code: string; lang: string | null }) {
  return (
    <div className="md-code relative my-2.5 mx-0 [&_pre]:m-0 [&:hover_.md-code-copy]:opacity-100">
      <CopyCodeButton code={code} />
      <pre>
        <code>{highlight(code, lang, HIGHLIGHT_MAX_BYTES)}</code>
      </pre>
    </div>
  );
}

const MERMAID_THEME = "[--pele-bg:var(--color-background)] [--pele-fg:var(--color-text)] [--pele-muted:var(--color-subtext)] [--pele-line:var(--color-subtext)] [--pele-surface:var(--color-surface)] [--pele-surface-alt:var(--color-panel)] [--pele-border:var(--color-border)] [--pele-accent:var(--color-accent-blue)] [--pele-font:var(--font-sans)] [--pele-font-mono:var(--font-mono)] [--pele-series-1:var(--color-accent-blue)] [--pele-series-2:var(--color-accent-green)] [--pele-series-3:var(--color-accent-amber)] [--pele-series-4:var(--color-accent-purple)] [--pele-series-5:var(--color-accent-teal)] [--pele-series-6:var(--color-accent-orange)] [--pele-series-7:var(--color-accent-pink)] [--pele-series-8:var(--color-accent-red)] [&_.pele-slice-labels[fill]]:fill-black";

export function MermaidDiagram({ code }: { code: string }) {
  const streaming = useContext(StreamingContext);
  const host = useRef<HTMLDivElement>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [showSource, setShowSource] = useState(false);

  useEffect(() => {
    const element = host.current;
    if (!element) return undefined;

    let cancelled = false;
    let mounted: { destroy: () => void } | undefined;
    const fail = (error: unknown) => {
      if (!cancelled) setFailed(error instanceof Error ? error.message : String(error));
    };

    import("pele/lazy")
      .then(({ mountAsync }) => {
        if (cancelled) return undefined;
        return mountAsync(element, code, {
          images: false,
          links: false,
          responsive: true,
          zoom: { labels: { zoomIn: m.image_zoom_in(), zoomOut: m.image_zoom_out(), reset: m.image_zoom_reset() } },
          onError: fail,
        });
      })
      .then((result) => {
        if (!result) return;
        if (cancelled) result.destroy();
        else mounted = result;
      }, fail);

    return () => {
      cancelled = true;
      mounted?.destroy();
    };
  }, [code, streaming, showSource, failed]);

  if (streaming) return <CodeBlock code={code} lang={null} />;

  const toggle = showSource ? m.md_mermaid_show_diagram() : m.md_mermaid_show_source();
  return (
    <div className="md-mermaid relative my-2.5 mx-0 [&:hover_.md-code-copy]:opacity-100">
      {failed === null && (
        <Tooltip interactive content={toggle} className="md-code-copy absolute top-1.5 end-10 z-1 opacity-0 focus-within:opacity-100">
          <IconButton size="small" className="bg-background" aria-label={toggle} aria-pressed={showSource} onClick={() => setShowSource(!showSource)}>
            {showSource ? <Network size={14} /> : <CodeXml size={14} />}
          </IconButton>
        </Tooltip>
      )}
      {showSource || failed !== null ? (
        <>
          <CodeBlock code={code} lang={null} />
          {failed !== null && <p role="status" className="m-0 font-mono text-xs whitespace-pre-wrap text-subtext">{m.md_mermaid_failed({ error: ltr(failed) })}</p>}
        </>
      ) : (
        <div className="rounded-md border border-border-variant bg-background pt-8">
          <CopyCodeButton code={code} />
          <div ref={host} role="group" aria-label={m.md_mermaid_diagram()} className={cn("min-h-24 overflow-x-auto px-3 pb-4 [&>svg]:mx-auto [&>svg]:block", MERMAID_THEME)} />
        </div>
      )}
    </div>
  );
}

interface MdastNode {
  children?: MdastNode[];
  data?: { hName?: string; hProperties?: Record<string, string> };
  position?: MdastPosition;
  type: string;
  value?: string;
}

interface MdastPoint {
  column: number;
  line: number;
  offset?: number;
}

interface MdastPosition {
  end: MdastPoint;
  start: MdastPoint;
}

function parseTagAttrs(attrs: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const attr of attrs.matchAll(/([\w-]+)(?:=(["'])(.*?)\2)?/g)) {
    const key = attr[1];
    if (key && (attr[2] || key.toLowerCase() === "figure")) out[key.toLowerCase()] = attr.at(3) ?? "";
  }
  return out;
}

function pointAt(value: string, start: MdastPoint, relativeOffset: number): MdastPoint {
  let { line } = start;
  let { column } = start;
  for (let i = 0; i < relativeOffset; i += 1) {
    if (value[i] === "\n") {
      line += 1;
      column = 1;
    } else {
      column += 1;
    }
  }
  return {
    line,
    column,
    ...(start.offset == null ? {} : { offset: start.offset + relativeOffset }),
  };
}

function positionFor(node: MdastNode, start: number, end: number): MdastPosition | undefined {
  if (!node.position || typeof node.value !== "string") return undefined;
  return {
    start: pointAt(node.value, node.position.start, start),
    end: pointAt(node.value, node.position.start, end),
  };
}

function parseMentionHtml(node: MdastNode): MdastNode[] | null {
  const value = node.value ?? "";
  const regex = /<(file|run)\b([^>]*?)\/?>/gi;
  const nodes: MdastNode[] = [];
  let lastIndex = 0;
  let matched = false;

  for (const match of value.matchAll(regex)) {
    const tag = match[1].toLowerCase();
    const attrs = parseTagAttrs(match[2]);
    const required = tag === "run" ? "id" : "path";
    if (!attrs[required]) continue;

    matched = true;
    if (match.index > lastIndex) {
      nodes.push({
        type: "text",
        value: value.slice(lastIndex, match.index),
        position: positionFor(node, lastIndex, match.index),
      });
    }
    const matchEnd = match.index + match[0].length;
    nodes.push({
      children: [],
      data: { hName: tag === "run" ? "run-mention" : "file-mention", hProperties: attrs },
      position: positionFor(node, match.index, matchEnd),
      type: tag === "run" ? "runMention" : "fileMention",
    });
    lastIndex = matchEnd;
  }

  if (!matched) return null;
  if (lastIndex < value.length) {
    nodes.push({
      type: "text",
      value: value.slice(lastIndex),
      position: positionFor(node, lastIndex, value.length),
    });
  }
  return nodes;
}

function citedIdNode(cited: string, kind: "code" | "text", position?: MdastPosition): MdastNode {
  return { type: "citedId", children: [], position, data: { hName: "cited-id", hProperties: { cited, kind } } };
}

function splitCitedIds(node: MdastNode): MdastNode[] | null {
  const value = node.value ?? "";
  const nodes: MdastNode[] = [];
  let lastIndex = 0;
  for (const match of value.matchAll(CITED_ID)) {
    if (match.index > lastIndex) {
      nodes.push({ type: "text", value: value.slice(lastIndex, match.index), position: positionFor(node, lastIndex, match.index) });
    }
    const end = match.index + match[0].length;
    nodes.push(citedIdNode(match[0], "text", positionFor(node, match.index, end)));
    lastIndex = end;
  }
  if (lastIndex === 0) return null;
  if (lastIndex < value.length) {
    nodes.push({ type: "text", value: value.slice(lastIndex), position: positionFor(node, lastIndex, value.length) });
  }
  return nodes;
}

function replaceMentions(parent: MdastNode) {
  const { children } = parent;
  if (!children) return;
  for (let i = 0; i < children.length; i += 1) {
    const child = children[i];
    if (child.type === "text" && parent.type !== "link") {
      const replacement = splitCitedIds(child);
      if (replacement) {
        children.splice(i, 1, ...replacement);
        i += replacement.length - 1;
      }
      continue;
    }
    const code = child.type === "inlineCode" && parent.type !== "link" ? child.value ?? "" : "";
    if (code && code.match(CITED_ID)?.[0] === code) {
      children.splice(i, 1, citedIdNode(code, "code", child.position));
      continue;
    }
    if (child.type === "html" && typeof child.value === "string") {
      const replacement = parseMentionHtml(child);
      if (replacement) {
        children.splice(i, 1, ...replacement);
        i += replacement.length - 1;
        continue;
      }
    }
    if (child.type === "inlineCode" && typeof child.value === "string") {
      const replacement = parseMentionHtml({ ...child, position: undefined });
      if (replacement?.length === 1 && replacement[0]?.type.endsWith("Mention")) {
        children.splice(i, 1, replacement[0]);
        continue;
      }
    }
    replaceMentions(child);
    if (child.type === "paragraph" && child.children?.some((node) => node.type === "runMention" && node.data?.hProperties?.figure !== undefined)) {
      child.data = { hName: "div", hProperties: { className: "my-2.5" } };
    }
  }
}

function remarkMentions() {
  return (tree: MdastNode) => replaceMentions(tree);
}

function markStrongEmphasis(node: MdastNode) {
  const only = node.children?.length === 1 ? node.children[0] : undefined;
  const nested = only != null && ((node.type === "emphasis" && only.type === "strong") || (node.type === "strong" && only.type === "emphasis"));
  if (nested) only.data = { ...only.data, hProperties: { ...only.data?.hProperties, className: "strong-em" } };

  node.children?.forEach(markStrongEmphasis);
}

function remarkStrongEmphasis() {
  return markStrongEmphasis;
}

function RunChip({
  id,
  label,
  onOpenRun,
}: {
  id: string;
  label?: string;
  onOpenRun?: (runId: string, intent: TabOpenIntent) => void;
}) {
  return (
    <button
      className="run-chip group/chip mx-px inline-flex max-w-full items-center gap-1 rounded-xs border border-border-variant bg-panel px-1.5 py-[0.5px] font-mono text-sm font-medium leading-[1.3] text-text not-disabled:hover:bg-surface"
      title={onOpenRun ? m.a11y_open_run_in_panel({ id: ltr(id) }) : m.a11y_run_id({ id: ltr(id) })}
      {...tabOpenGestureHandlers<HTMLButtonElement>((intent) => onOpenRun?.(id, intent))}
      disabled={!onOpenRun}
    >
      <ScrollText size={12} className="flex-none text-subtext" />
      <span className="min-w-0 truncate underline decoration-border-strong decoration-[0.6px] underline-offset-2 group-hover/chip:decoration-text group-focus-visible/chip:decoration-text group-disabled/chip:no-underline">{label || (id.length > 8 ? id.slice(0, 8) : id) || m.tree_view_logs()}</span>
    </button>
  );
}

export const remarkMathOptions = { singleDollarTextMath: true };

const markdownProcessor = unified().use([
  remarkParse,
  remarkGfm,
  [remarkMath, remarkMathOptions],
  remarkFigures,
  remarkMentions,
  remarkStrongEmphasis,
  remarkRehype,
  rehypeNetworkImages,
  rehypeSafeUrls,
  rehypeKatexHealing,
]);

const StreamingContext = createContext(false);
const InsideLinkContext = createContext(false);

function CitedId({ cited, code }: { cited: string; code: boolean }) {
  const insideLink = useContext(InsideLinkContext);
  const asWritten = code ? <code>{cited}</code> : <>{cited}</>;
  return insideLink ? asWritten : <CitedRef cited={cited} fallback={asWritten} />;
}

function InlinePathCode({ text, fallback, onOpenFile }: { text: string; fallback: ReactNode; onOpenFile: OpenFile }) {
  const insideLink = useContext(InsideLinkContext);
  return insideLink ? fallback : <FileReference path={text} optimistic={false} fallback={fallback} onOpenFile={onOpenFile} />;
}

function KatexMath({ code = "", displayMode }: { code?: string; displayMode?: string }) {
  const streaming = useContext(StreamingContext);
  const display = displayMode === "true";
  const html = useMemo(() => {
    const healed = healKatexSource(code, display, streaming ? "trim" : "escape", streaming);
    return healed ? renderKatex(healed, display) : null;
  }, [code, display, streaming]);
  if (html == null) return null;
  return display
    ? <div dangerouslySetInnerHTML={{ __html: html }} />
    : <span dangerouslySetInnerHTML={{ __html: html }} />;
}

function childrenText(children: ReactNode): string {
  if (children == null) return "";
  if (typeof children === "object") {
    return Array.isArray(children) ? children.map((child: ReactNode) => childrenText(child)).join(",") : Object.prototype.toString.call(children);
  }
  return String(children);
}

export const mdCodeComponents = {
  code: ({ node: _node, className, children, ...rest }: ComponentProps<"code"> & ExtraProps) => {
    const cls = className ?? "";
    const match = /language-(\w+)/.exec(cls);
    const raw = childrenText(children).replace(/\n$/, "");
    const isBlock = match != null || raw.includes("\n");
    if (!isBlock) {
      return (
        <code className={cls} {...rest}>
          {children}
        </code>
      );
    }
    if (/(?:^|\s)language-mermaid(?:\s|$)/i.test(cls)) return <MermaidDiagram key={raw} code={raw} />;
    const lang = match ? resolveSyntaxLanguage(match[1]) : null;
    return <CodeBlock code={raw} lang={lang} />;
  },
  pre: ({ children }: ComponentProps<"pre"> & ExtraProps) => <>{children}</>,
} satisfies Components;

function PaperFigure({ children }: { children: ReactNode }) {
  return <figure className="my-6 mx-auto max-w-full text-left [&_img]:mx-auto [&_img]:my-0 [&_img]:w-auto [&_img]:h-auto [&_img]:max-h-[min(480px,60vh)] [&_img]:object-contain [&_img]:border-0 [&_img]:rounded-none">{children}</figure>;
}

const stableComponents = {
  "image-carousel": ({ children }: { children?: ReactNode }) => <ImageCarousel>{children}</ImageCarousel>,
  figure: ({ children }: ComponentProps<"figure"> & ExtraProps) => <PaperFigure>{children}</PaperFigure>,
  figcaption: ({ children }: ComponentProps<"figcaption"> & ExtraProps) => <figcaption className="mt-3 text-sm italic leading-relaxed text-text">{children}</figcaption>,
  th: ({ node: _node, ...rest }: ComponentProps<"th"> & ExtraProps) => <th dir="auto" {...rest} />,
  td: ({ node: _node, ...rest }: ComponentProps<"td"> & ExtraProps) => <td dir="auto" {...rest} />,
};

const MENTION_TOKEN_RE = /(?<![A-Za-z0-9_])@[A-Za-z0-9_.-]+/g;
const MENTION_CONTAINER_TAGS = new Set([
  "p", "li", "strong", "em", "del", "span", "blockquote", "td", "th", "h1", "h2", "h3", "h4", "h5", "h6",
]);

function splitMentionText(text: string, renderMention: (token: string) => ReactNode): ReactNode {
  MENTION_TOKEN_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  let lastIndex = 0;
  const out: ReactNode[] = [];
  while ((match = MENTION_TOKEN_RE.exec(text)) !== null) {
    const raw = match[0];
    const token = raw.replace(/[.,;:!?)]+$/, "");
    if (token.length <= 1) continue;
    if (match.index > lastIndex) out.push(text.slice(lastIndex, match.index));
    out.push(<Fragment key={`m-${match.index}`}>{renderMention(token)}</Fragment>);
    lastIndex = match.index + token.length;
  }
  if (lastIndex === 0) return text;
  if (lastIndex < text.length) out.push(text.slice(lastIndex));
  return out;
}

function decorateMentions(children: ReactNode, renderMention: (token: string) => ReactNode): ReactNode {
  return Children.map(children, (child) => {
    if (typeof child === "string") return splitMentionText(child, renderMention);
    if (!isValidElement<{ children?: ReactNode }>(child)) return child;
    if (child.type === Fragment || (typeof child.type === "string" && MENTION_CONTAINER_TAGS.has(child.type))) {
      if (child.props.children === undefined) return child;
      return cloneElement(child, undefined, decorateMentions(child.props.children, renderMention));
    }
    return child;
  });
}

export const Md = memo(({
  text,
  onOpenFile,
  onOpenRun,
  resolveFilePath,
  resolveImageSrc,
  predict = false,
  partId,
  className,
}: {
  text: string;
  onOpenFile?: OpenFile;
  onOpenRun?: (runId: string, intent: TabOpenIntent) => void;
  resolveFilePath?: (path: string) => string | null;
  resolveImageSrc?: (src: string) => ImageCandidate[];
  predict?: boolean;
  partId?: string;
  className?: string;
}) => {
  useLocale();
  const renderMention = useContext(MentionContext);
  const chatImageSrc = useContext(ImageResolverContext);
  const imageSrc = resolveImageSrc ?? chatImageSrc;
  const onOpenFileRef = useRef(onOpenFile);
  onOpenFileRef.current = onOpenFile;
  const img = useMemo(() => function MarkdownImg({ node: _node, src, alt, className, ...rest }: ComponentProps<"img"> & ExtraProps) {
    const sources = useMemo(() => typeof src === "string" && src ? imageSrc?.(src) ?? [{ url: src, viewUrl: src, resolveLink: () => null }] : [], [src]);
    const resolved = sources[0]?.url;
    if (!resolved || !src) return null;
    if (imageSrc && chatImageTarget(src)?.path.match(/\.html?$/i)) {
      return <InlineHtmlFigure key={resolved} candidates={sources} name={alt || src}
        onOpenFile={(...args) => onOpenFileRef.current?.(...args)} />;
    }
    return (
      <MarkdownImage
        {...rest}
        key={resolved}
        downloadName={fileNameOf(src)}
        sources={sources.map(source => source.url)}
        alt={alt ?? ""}
        loading="lazy"
        className={`block max-w-full h-auto my-3 rounded-sm border border-border cursor-zoom-in focus-visible:outline-2 focus-visible:outline-focus ${className ?? ""}`}
     />
    );
  }, [imageSrc]);
  const components = useMemo(() => ({
    "katex-math": KatexMath,
    "file-mention": (props: { path: string; lines?: string; exp?: string }) => {
      const cited = splitLineSuffix(props.path);
      const line = (props.lines && firstCitedLine(props.lines)) || cited.line;
      return onOpenFile
        ? <FileReference path={cited.path} line={line} exp={props.exp} optimistic fallback={<code>{cited.path}</code>} onOpenFile={onOpenFile} />
        : <FileChip path={cited.path} line={line} exp={props.exp} />;
    },
    "run-mention": (props: { id: string; label?: string; figure?: string }) => (
      props.figure !== undefined
        ? <RunFigure id={props.id}><RunChip id={props.id} label={props.label} onOpenRun={onOpenRun} /></RunFigure>
        : <RunChip id={props.id} label={props.label} onOpenRun={onOpenRun} />
    ),
    "cited-id": (props: { cited: string; kind: string }) => <CitedId cited={props.cited} code={props.kind === "code"} />,
    a: ({ node: _node, href, children, "data-figure-src": figureSrc, "data-cited-href": citedHref, ...rest }: ComponentProps<"a"> & ExtraProps & { "data-figure-src"?: unknown; "data-cited-href"?: unknown }) => {
      const figure = typeof figureSrc === "string" ? chatImageTarget(figureSrc) : null;
      if (figure && onOpenFile) {
        const localPath = figure.source === "artifact" ? `artifacts/${figure.path}` : figure.path;
        const path = resolveFilePath ? resolveFilePath(encodeMarkdownPath(localPath)) : localPath;
        if (path) return <button type="button" className="file-link cursor-pointer text-start"
          {...tabOpenGestureHandlers<HTMLButtonElement>((intent) => onOpenFile(path, undefined, undefined, undefined, intent))}>
          {children}
        </button>;
      }
      const target = typeof citedHref === "string" ? citedHref : href;
      const cited = target ? splitLineSuffix(target) : null;
      if (cited && isFileHref(cited.path)) {
        const path = citedFilePath(cited.path, resolveFilePath);
        return path && onOpenFile
          ? <FileReference path={path} line={cited.line} optimistic fallback={<span>{children}</span>} onOpenFile={onOpenFile} />
          : <span>{children}</span>;
      }
      if (!href) return <span>{children}</span>;
      return (
        <a href={href} target="_blank" rel="noopener noreferrer" {...rest}>
          <InsideLinkContext value>{children}</InsideLinkContext>
        </a>
      );
    },
    ...stableComponents,
    ...(renderMention
      ? {
        p: ({ node: _node, children, ...rest }: ComponentProps<"p"> & ExtraProps) => <p {...rest}>{decorateMentions(children, renderMention)}</p>,
        li: ({ node: _node, children, ...rest }: ComponentProps<"li"> & ExtraProps) => <li {...rest}>{decorateMentions(children, renderMention)}</li>,
        blockquote: ({ node: _node, children, ...rest }: ComponentProps<"blockquote"> & ExtraProps) => <blockquote {...rest}>{decorateMentions(children, renderMention)}</blockquote>,
        th: ({ node: _node, children, ...rest }: ComponentProps<"th"> & ExtraProps) => <th dir="auto" {...rest}>{decorateMentions(children, renderMention)}</th>,
        td: ({ node: _node, children, ...rest }: ComponentProps<"td"> & ExtraProps) => <td dir="auto" {...rest}>{decorateMentions(children, renderMention)}</td>,
        h1: ({ node: _node, children, ...rest }: ComponentProps<"h1"> & ExtraProps) => <h1 {...rest}>{decorateMentions(children, renderMention)}</h1>,
        h2: ({ node: _node, children, ...rest }: ComponentProps<"h2"> & ExtraProps) => <h2 {...rest}>{decorateMentions(children, renderMention)}</h2>,
        h3: ({ node: _node, children, ...rest }: ComponentProps<"h3"> & ExtraProps) => <h3 {...rest}>{decorateMentions(children, renderMention)}</h3>,
        h4: ({ node: _node, children, ...rest }: ComponentProps<"h4"> & ExtraProps) => <h4 {...rest}>{decorateMentions(children, renderMention)}</h4>,
      }
      : {}),
    img,
    ...mdCodeComponents,
    code: (props: ComponentProps<"code"> & ExtraProps) => {
      const code = mdCodeComponents.code(props);
      const text = childrenText(props.children);
      return onOpenFile && !props.className && looksLikeFilePath(text)
        ? <InlinePathCode text={text} fallback={code} onOpenFile={onOpenFile} />
        : code;
    },
  }), [onOpenFile, onOpenRun, resolveFilePath, img, renderMention]);

  return (
    <div dir="auto" data-part-id={partId} data-streaming={predict || undefined} className={cn("md min-w-0 wrap-anywhere text-text leading-relaxed", className)}>
      <StreamingContext value={predict}>
        <StreamingMarkdown
          content={normalizeMarkdownForRendering(text, { predictMath: predict })}
          processor={markdownProcessor}
          components={components}
          predict={predict}
        />
      </StreamingContext>
    </div>
  );
});
