import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { EscapeScope } from "@/components/ui/EscapeScope";
import { m } from "@/paraglide/messages.js";
import { MessageSquareQuote, X } from "lucide-react";
import { fmtNumber } from "@/api/api";
import type { ComposerAnnotation } from "@/utils/chat/composerStash";
import { Md } from "@/components/files/Md";
import { usePopover } from "@/hooks/usePopover";
import {
  escapeMarkdownText,
  fencedCodeMarkdown,
  formatMath,
  headingMarkdown,
  isLegacyFingerprintMatch,
  inlineCodeMarkdown,
  listItemMarkdown,
  shouldRecoverLegacyMath,
  tableMarkdown,
} from "@/utils/chat/annotationMarkdown";
import { IconButton, Tooltip } from "@/components/ui";

const SELECTION_ACTION_GAP_PX = 8;

export interface SelectionAction {
  text: string;
  range: Range;
  x: number;
  top: number;
}

function elementForNode(node: Node): Element | null {
  return node instanceof Element ? node : node.parentElement;
}

interface DomPoint {
  container: Node;
  offset: number;
}

function pointRange(point: DomPoint): Range {
  const range = document.createRange();
  range.setStart(point.container, point.offset);
  range.collapse(true);
  return range;
}

function pointBefore(left: DomPoint, right: DomPoint): boolean {
  return pointRange(left).compareBoundaryPoints(Range.START_TO_START, pointRange(right)) < 0;
}

function cloneBetween(start: DomPoint, end: DomPoint): DocumentFragment {
  const range = document.createRange();
  range.setStart(start.container, start.offset);
  range.setEnd(end.container, end.offset);
  return range.cloneContents();
}

const INLINE_MARKDOWN_TAGS = new Set(["A", "B", "CODE", "EM", "I", "STRONG"]);

function preservePartialInlineContext(range: Range, container: HTMLElement): void {
  const end = elementForNode(range.endContainer);
  if (Array.from(container.childNodes).every((node) => node.nodeType === Node.TEXT_NODE)) {
    let ancestor = elementForNode(range.startContainer);
    while (ancestor?.matches(".md *") && ancestor.contains(end)) {
      if (INLINE_MARKDOWN_TAGS.has(ancestor.tagName)) {
        const wrapper = ancestor.cloneNode(false);
        if (wrapper instanceof HTMLElement) {
          wrapper.replaceChildren(...Array.from(container.childNodes));
          container.replaceChildren(wrapper);
        }
      }
      ancestor = ancestor.parentElement;
    }
  }
  const sourcePre = elementForNode(range.startContainer)?.closest("pre");
  if (sourcePre?.contains(end)) {
    const code = sourcePre.querySelector("code")?.cloneNode(false);
    const pre = sourcePre.cloneNode(false);
    if (pre instanceof HTMLElement && code instanceof HTMLElement) {
      code.replaceChildren(...Array.from(container.childNodes));
      pre.replaceChildren(code);
      container.replaceChildren(pre);
    }
  }
}

function pruneAnnotationSelection(container: HTMLElement): void {
  container.querySelectorAll("button").forEach((button) => {
    button.replaceWith(document.createTextNode(button.textContent));
  });
  container
    .querySelectorAll("script, style, iframe, object, embed, input, textarea, select")
    .forEach((element) => element.remove());
  container.querySelectorAll("*").forEach((element) => {
    for (const attribute of Array.from(element.attributes)) {
      if (
        attribute.name.toLowerCase().startsWith("on") ||
        attribute.name === "contenteditable" ||
        attribute.name === "tabindex"
      ) {
        element.removeAttribute(attribute.name);
      }
    }
  });
}

function selectionContent(range: Range, root: HTMLElement): HTMLDivElement {
  const container = document.createElement("div");
  const selectionEnd = { container: range.endContainer, offset: range.endOffset };
  let cursor = { container: range.startContainer, offset: range.startOffset };
  const katexNodes = Array.from(root.querySelectorAll<HTMLElement>(".katex")).filter((katex) =>
    range.intersectsNode(katex),
  );
  for (const katex of katexNodes) {
    const math = katex.closest<HTMLElement>(".katex-display") ?? katex;
    const mathRange = document.createRange();
    mathRange.selectNode(math);
    const mathStart = { container: mathRange.startContainer, offset: mathRange.startOffset };
    const mathEnd = { container: mathRange.endContainer, offset: mathRange.endOffset };
    if (pointBefore(cursor, mathStart)) container.append(cloneBetween(cursor, mathStart));
    container.append(math.cloneNode(true));
    cursor = mathEnd;
    if (!pointBefore(cursor, selectionEnd)) break;
  }
  if (katexNodes.length === 0) {
    container.append(range.cloneContents());
  } else if (pointBefore(cursor, selectionEnd)) {
    container.append(cloneBetween(cursor, selectionEnd));
  }
  preservePartialInlineContext(range, container);
  pruneAnnotationSelection(container);
  return container;
}

function markdownTable(table: HTMLElement): string {
  const rows = Array.from(table.querySelectorAll("tr")).map((row) =>
    Array.from(row.querySelectorAll(":scope > th, :scope > td"))
      .map((cell) => markdownFromSelectionNode(cell).trim().replaceAll("|", "\\|")),
  ).filter((row) => row.length > 0);
  return rows.length > 0
    ? `\n\n${tableMarkdown(rows, Boolean(table.querySelector("tr:first-child th")))}\n\n`
    : "";
}

function markdownList(list: HTMLElement): string {
  const ordered = list.tagName === "OL";
  const startAttribute = list.getAttribute("start");
  const parsedStart = startAttribute === null ? 1 : Number(startAttribute);
  let next = Number.isFinite(parsedStart) ? parsedStart : 1;
  const lines: string[] = [];
  for (const item of Array.from(list.children).filter(
    (child): child is HTMLElement => child instanceof HTMLElement && child.tagName === "LI",
  )) {
    const explicitValue = item.getAttribute("value");
    const parsedValue = explicitValue === null ? next : Number(explicitValue);
    const value = Number.isFinite(parsedValue) ? parsedValue : next;
    next = value + 1;
    const content = Array.from(item.childNodes)
      .map((child) => child instanceof HTMLElement && child.matches("UL, OL")
        ? `\n${markdownList(child).trim()}\n`
        : markdownFromSelectionNode(child))
      .join("")
      .trim();
    lines.push(listItemMarkdown(ordered ? `${value}.` : "-", content));
  }
  return `\n\n${lines.join("\n")}\n\n`;
}

function markdownFromSelectionNode(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return escapeMarkdownText(node.textContent ?? "");
  if (!(node instanceof HTMLElement)) {
    return Array.from(node.childNodes).map(markdownFromSelectionNode).join("");
  }
  if (node.matches(".katex-display")) {
    const tex = node.querySelector("annotation[encoding='application/x-tex']")?.textContent.trim();
    return tex ? formatMath(tex, true) : "";
  }
  if (node.matches(".katex")) {
    const tex = node.querySelector("annotation[encoding='application/x-tex']")?.textContent.trim();
    return tex ? formatMath(tex, false) : "";
  }
  if (node.tagName === "BR") return "\n";
  if (node.tagName === "TABLE") return markdownTable(node);
  if (node.matches("UL, OL")) return markdownList(node);
  if (node.tagName === "CODE" && node.parentElement?.tagName !== "PRE") {
    return inlineCodeMarkdown(node.textContent);
  }
  if (node.tagName === "PRE") return fencedCodeMarkdown(node.textContent);
  const inner = Array.from(node.childNodes).map(markdownFromSelectionNode).join("");
  if (!inner) return "";
  if (node.matches("strong, b")) return `**${inner}**`;
  if (node.matches("em, i")) return `*${inner}*`;
  if (node.tagName === "A") {
    const href = node.getAttribute("href");
    return href ? `[${inner}](${href})` : inner;
  }
  if (node.tagName === "LI") return `${inner.trim()}\n`;
  if (node.matches("TH, TD")) return `${inner.trim()} | `;
  if (node.tagName === "TR") return `${inner.replace(/ \| $/, "")}\n`;
  if (node.tagName === "BLOCKQUOTE") {
    return `\n\n${inner.trim().split("\n").map((line) => `> ${line}`).join("\n")}\n\n`;
  }
  const heading = headingMarkdown(node.tagName, inner);
  if (heading) return `\n\n${heading}\n\n`;
  if (node.matches("P, DIV, UL, OL, TABLE")) {
    return `\n\n${inner.trim()}\n\n`;
  }
  return inner;
}

function semanticSelectionText(content: HTMLElement, fallback: string): string {
  const text = markdownFromSelectionNode(content)
    .replace(/\r\n?/g, "\n")
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return text || fallback;
}

function annotationFingerprint(text: string): string {
  return text.normalize("NFKC").replace(/[\s\u200B-\u200D\u2060\uFEFF]/g, "").toLowerCase();
}

function legacyAnnotationMarkdown(text: string, root: HTMLElement): string | undefined {
  if (!shouldRecoverLegacyMath(text)) return undefined;
  const target = annotationFingerprint(text);
  if (target.length < 8) return undefined;
  let best: { markdown: string; delta: number } | undefined;
  for (const katex of root.querySelectorAll<HTMLElement>(".msg-assistant > .md .katex")) {
    const fingerprints = [
      katex.querySelector(".katex-mathml")?.textContent,
      katex.querySelector(".katex-html")?.textContent,
      katex.textContent,
    ]
      .filter((value): value is string => Boolean(value))
      .map(annotationFingerprint);
    const match = fingerprints.find((candidate) => isLegacyFingerprintMatch(candidate, target));
    if (!match) continue;
    const tex = katex.querySelector("annotation[encoding='application/x-tex']")?.textContent.trim();
    if (!tex) continue;
    const display = Boolean(katex.closest(".katex-display"));
    const candidate = {
      markdown: formatMath(tex, display).trim(),
      delta: Math.abs(match.length - target.length),
    };
    if (!best || candidate.delta < best.delta) best = candidate;
  }
  return best?.markdown;
}

function currentTranscriptSelection(root: HTMLElement): SelectionAction | null {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  const { focusNode } = selection;
  if (!focusNode) return null;
  const commonElement = elementForNode(range.commonAncestorContainer);
  const focusElement = elementForNode(focusNode);
  if (!commonElement || !root.contains(commonElement)) return null;
  if (!focusElement || !root.contains(focusElement)) return null;
  const startElement = elementForNode(range.startContainer);
  const endElement = elementForNode(range.endContainer);
  const startMarkdown = startElement?.closest<HTMLElement>(".md");
  const endMarkdown = endElement?.closest<HTMLElement>(".md");
  const assistant = startMarkdown?.parentElement;
  if (
    !startMarkdown || !endMarkdown || !assistant?.classList.contains("msg-assistant") ||
    endMarkdown.parentElement !== assistant || startMarkdown.dataset.streaming === "true" ||
    endMarkdown.dataset.streaming === "true"
  ) return null;
  const fallbackText = selection
    .toString()
    .replace(/\r\n?/g, "\n")
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  if (!fallbackText) return null;
  const content = selectionContent(range, root);

  const selectionRects = Array.from(range.getClientRects()).filter(
    (rect) => rect.width > 0 && rect.height > 0,
  );
  const firstRect = selectionRects[0] ?? range.getBoundingClientRect();
  const firstLineRects = selectionRects.filter(
    (rect) => rect.top < firstRect.bottom && rect.bottom > firstRect.top,
  );
  const lineRects = firstLineRects.length > 0 ? firstLineRects : [firstRect];
  const left = Math.min(...lineRects.map((rect) => rect.left));
  const right = Math.max(...lineRects.map((rect) => rect.right));
  const selectionTop = Math.min(...lineRects.map((rect) => rect.top));
  const selectionBottom = Math.max(...lineRects.map((rect) => rect.bottom));
  const actionHeight = 34;
  const actionHalfWidth = 74;
  const top = selectionTop >= actionHeight + SELECTION_ACTION_GAP_PX
    ? selectionTop - actionHeight - SELECTION_ACTION_GAP_PX
    : selectionBottom + SELECTION_ACTION_GAP_PX;
  return {
    text: semanticSelectionText(content, fallbackText),
    range: range.cloneRange(),
    x: Math.min(window.innerWidth - actionHalfWidth, Math.max(actionHalfWidth, left + (right - left) / 2)),
    top,
  };
}

export function useTranscriptSelection(
  rootRef: React.RefObject<HTMLDivElement | null>,
  onAdd: (selection: Pick<SelectionAction, "text" | "range">) => void,
) {
  const [action, setAction] = useState<SelectionAction | null>(null);
  const selectingWithPointer = useRef(false);
  const update = useCallback(() => {
    const root = rootRef.current;
    setAction(root ? currentTranscriptSelection(root) : null);
  }, [rootRef]);

  useEffect(() => {
    let updateFrame: number | null = null;
    const selectionChanged = () => {
      if (!selectingWithPointer.current) update();
    };
    const pointerDown = (event: PointerEvent) => {
      const root = rootRef.current;
      const { target } = event;
      if (
        !event.isPrimary ||
        event.button !== 0 ||
        !root ||
        !(target instanceof Node) ||
        !root.contains(target)
      ) {
        return;
      }
      selectingWithPointer.current = true;
      setAction(null);
    };
    const pointerFinished = (event: PointerEvent) => {
      if (!event.isPrimary || !selectingWithPointer.current) return;
      selectingWithPointer.current = false;
      updateFrame = window.requestAnimationFrame(update);
    };

    document.addEventListener("selectionchange", selectionChanged);
    document.addEventListener("pointerdown", pointerDown, true);
    window.addEventListener("pointerup", pointerFinished, true);
    window.addEventListener("pointercancel", pointerFinished, true);
    return () => {
      document.removeEventListener("selectionchange", selectionChanged);
      document.removeEventListener("pointerdown", pointerDown, true);
      window.removeEventListener("pointerup", pointerFinished, true);
      window.removeEventListener("pointercancel", pointerFinished, true);
      if (updateFrame !== null) window.cancelAnimationFrame(updateFrame);
      selectingWithPointer.current = false;
    };
  }, [update, rootRef]);

  useEffect(() => {
    if (!action) return undefined;
    const dismiss = (event: MouseEvent) => {
      const { target } = event;
      if (target instanceof Element && target.closest(".chat-selection-action")) return;
      setAction(null);
    };
    document.addEventListener("mousedown", dismiss, true);
    window.addEventListener("resize", update);
    return () => {
      document.removeEventListener("mousedown", dismiss, true);
      window.removeEventListener("resize", update);
    };
  }, [action, update]);

  const add = useCallback(() => {
    if (!action) return;
    onAdd({ text: action.text, range: action.range });
    setAction(null);
    window.getSelection()?.removeAllRanges();
  }, [action, onAdd]);
  const dismiss = useCallback(() => setAction(null), []);

  return { action, add, dismiss };
}

export function useAnnotationHighlights(annotations: ComposerAnnotation[], name: string) {
  useLayoutEffect(() => {
    if (!("highlights" in CSS) || typeof Highlight === "undefined") return undefined;
    const ranges = annotations.flatMap((annotation) =>
      annotation.range ? [annotation.range] : [],
    );
    if (ranges.length === 0) {
      CSS.highlights.delete(name);
      return undefined;
    }

    const highlight = new Highlight(...ranges);
    CSS.highlights.set(name, highlight);
    return () => {
      if (CSS.highlights.get(name) === highlight) {
        CSS.highlights.delete(name);
      }
    };
  }, [annotations, name]);
}

function AnnotationPreview({ annotation }: { annotation: ComposerAnnotation }) {
  const ref = useRef<HTMLDivElement>(null);
  const [legacyMarkdown, setLegacyMarkdown] = useState<string>();
  useLayoutEffect(() => {
    const root = ref.current?.closest<HTMLElement>(".chat-thread-inner");
    setLegacyMarkdown(root ? legacyAnnotationMarkdown(annotation.text, root) : undefined);
  }, [annotation.id, annotation.text]);
  return <div ref={ref}><Md text={legacyMarkdown ?? annotation.text} /></div>;
}

function AnnotationEntries({
  annotations,
  onRemove,
}: {
  annotations: ComposerAnnotation[];
  onRemove?: (id: string) => void;
}) {
  return annotations.map((annotation, index) => (
    <div
      key={annotation.id}
      className={`annotation-item grid gap-2 py-2 px-1 [&+&]:border-t [&+&]:border-border-variant ${onRemove ? "grid-cols-[24px_minmax(0,_1fr)_28px]" : "grid-cols-[24px_minmax(0,_1fr)]"}`}
    >
      <span className="text-sm text-muted text-end">{index + 1}.</span>
      <div className="min-w-0">
        <div className="text-sm text-muted mb-1">{m.chat_panel_selected_text()}</div>
        <AnnotationPreview annotation={annotation} />
      </div>
      {onRemove && (
        <Tooltip interactive content={m.chat_panel_remove_annotation()}>
          <IconButton
            type="button"
            size="small"
            data-annotation-remove
            aria-label={m.a11y_remove_annotation({ number: fmtNumber(index + 1) })}
            onClick={() => onRemove(annotation.id)}
          >
            <X size={14} />
          </IconButton>
        </Tooltip>
      )}
    </div>
  ));
}

export function AnnotationsPopover({
  annotations,
  variant,
  onClear,
  onRemove,
}: {
  annotations: ComposerAnnotation[];
  variant: "composer" | "sent";
  onClear?: () => void;
  onRemove?: (id: string) => void;
}) {
  const triggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const dialogId = useId();
  const popover = usePopover(triggerRef);
  const sent = variant === "sent";
  const closeTimer = useRef<number | null>(null);
  const openSent = () => {
    if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
    closeTimer.current = null;
    popover.setOpen(true);
  };
  const closeSent = () => {
    closeTimer.current = window.setTimeout(() => {
      if (!dialogRef.current?.contains(document.activeElement)) popover.setOpen(false);
    }, 160);
  };
  const toggleFromTrigger = () => {
    const opening = sent || !popover.open;
    popover.setOpen(opening);
    if (opening) window.requestAnimationFrame(() => dialogRef.current?.focus());
  };
  const removeAnnotation = (id: string) => {
    onRemove?.(id);
    window.requestAnimationFrame(() => {
      const next = dialogRef.current?.querySelector<HTMLButtonElement>("button[data-annotation-remove]");
      (next ?? dialogRef.current ?? triggerRef.current)?.focus();
    });
  };
  useEffect(
    () => () => {
      if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
    },
    [],
  );
  return (
    <div
      className={sent ? "sent-annotations relative flex w-fit" : "composer-annotations relative flex w-fit pt-2 px-3 pb-0"}
      ref={popover.ref}
      onMouseEnter={sent ? openSent : undefined}
      onMouseLeave={sent ? closeSent : undefined}
    >
      <div className={`inline-flex items-center border border-border bg-background overflow-hidden ${sent ? "rounded-full" : "rounded-sm"}`}>
        <button
          ref={triggerRef}
          type="button"
          className={`inline-flex items-center gap-1.5 py-1 text-sm font-medium text-text [&:hover]:bg-surface ${sent ? "px-2.5" : "ps-2 pe-1.5"}`}
          aria-expanded={popover.open}
          aria-haspopup="dialog"
          aria-controls={dialogId}
          onClick={toggleFromTrigger}
        >
          <MessageSquareQuote size={sent ? 13 : 14} className="text-muted" />
          {annotations.length === 1 ? m.chat_one_annotation() : m.chat_annotation_count({ count: fmtNumber(annotations.length) })}
        </button>
        {onClear && (
          <button
            type="button"
            className="inline-flex items-center justify-center self-stretch w-6.5 text-muted border-s border-border [&:hover]:bg-surface [&:hover]:text-text"
            title={m.chat_panel_clear_annotations()}
            aria-label={m.chat_panel_clear_annotations()}
            onClick={onClear}
          >
            <X size={14} />
          </button>
        )}
      </div>
      {popover.open && (
        <div
          id={dialogId}
          ref={dialogRef}
          tabIndex={-1}
          className={`annotation-menu absolute bottom-[calc(100%_+_8px)] z-50 w-[min(440px,_calc(100vw_-_48px))] max-h-80 overflow-y-auto overscroll-contain bg-background border border-border rounded-lg shadow-popover p-2 text-start ${sent ? "end-0 after:absolute after:top-full after:start-0 after:end-0 after:h-2 after:content-['']" : "start-3"}`}
          role="dialog"
          aria-label={m.chat_panel_selected_chat_text()}
        >
          <AnnotationEntries annotations={annotations} onRemove={onRemove ? removeAnnotation : undefined} />
        </div>
      )}
      <EscapeScope enabled={popover.open} onEscape={() => { popover.setOpen(false); triggerRef.current?.focus(); }} />
    </div>
  );
}

export function ComposerAnnotations(props: Omit<React.ComponentProps<typeof AnnotationsPopover>, "variant">) {
  return <AnnotationsPopover {...props} variant="composer" />;
}
