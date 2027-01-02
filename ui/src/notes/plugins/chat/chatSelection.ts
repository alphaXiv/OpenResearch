import { useLayoutEffect } from "react";
import {
  escapeMarkdownText,
  fencedCodeMarkdown,
  formatMath,
  headingMarkdown,
  inlineCodeMarkdown,
  listItemMarkdown,
  tableMarkdown,
} from "../../host";

export interface PendingEmbedAnnotation {
  id: string;
  text: string;
  range?: Range;
}

export interface SelectionPopoverState {
  text: string;
  range: Range;
  x: number;
  top: number;
  bottom: number;
}

const HIGHLIGHT_NAME = "notes-chat-annotations";
const SELECTION_ACTION_GAP_PX = 8;
const highlightRegistry = new Map<string, Range[]>();

function syncHighlights() {
  if (typeof CSS === "undefined" || !("highlights" in CSS) || typeof Highlight === "undefined") return;
  const ranges: Range[] = [];
  for (const list of highlightRegistry.values()) {
    for (const r of list) {
      if (r.startContainer.isConnected && r.endContainer.isConnected) ranges.push(r);
    }
  }
  if (ranges.length === 0) CSS.highlights.delete(HIGHLIGHT_NAME);
  else CSS.highlights.set(HIGHLIGHT_NAME, new Highlight(...ranges));
}

export function useEmbedAnnotationHighlights(
  ownerId: string,
  annotations: readonly PendingEmbedAnnotation[],
  activeDialogRange?: Range | null,
) {
  useLayoutEffect(() => {
    const ranges = annotations.flatMap((a) => (a.range ? [a.range] : []));
    if (activeDialogRange) ranges.push(activeDialogRange);
    if (ranges.length === 0) highlightRegistry.delete(ownerId);
    else highlightRegistry.set(ownerId, ranges);
    syncHighlights();
    return () => {
      highlightRegistry.delete(ownerId);
      syncHighlights();
    };
  }, [ownerId, annotations, activeDialogRange]);
}

const elementOf = (node: Node | null): Element | null => (node instanceof Element ? node : node?.parentElement ?? null);

function tableToMd(table: HTMLElement): string {
  const rows = Array.from(table.querySelectorAll("tr")).map((tr) =>
    Array.from(tr.children).map((cell) => nodeToMd(cell).replace(/\s+/g, " ").trim()),
  );
  return rows.length > 0 ? `\n\n${tableMarkdown(rows, Boolean(table.querySelector("tr:first-child th")))}\n\n` : "";
}

function listToMd(list: HTMLElement): string {
  const ordered = list.tagName === "OL";
  let idx = ordered ? Number(list.getAttribute("start") ?? "1") || 1 : 1;
  const lines: string[] = [];
  for (const item of Array.from(list.children)) {
    if (!(item instanceof HTMLElement) || item.tagName !== "LI") continue;
    const val = ordered ? Number(item.getAttribute("value")) || idx : idx;
    idx = val + 1;
    const content = Array.from(item.childNodes)
      .map((c) => (c instanceof HTMLElement && c.matches("UL, OL") ? `\n${listToMd(c).trim()}\n` : nodeToMd(c)))
      .join("")
      .trim();
    lines.push(listItemMarkdown(ordered ? `${val}.` : "-", content));
  }
  return `\n\n${lines.join("\n")}\n\n`;
}

function nodeToMd(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return escapeMarkdownText(node.textContent ?? "");
  if (!(node instanceof HTMLElement)) return Array.from(node.childNodes).map(nodeToMd).join("");
  if (node.matches(".katex-display, .katex")) {
    const tex = node.querySelector("annotation[encoding='application/x-tex']")?.textContent.trim();
    return tex ? formatMath(tex, node.matches(".katex-display")) : "";
  }
  if (node.tagName === "BR") return "\n";
  if (node.tagName === "TABLE") return tableToMd(node);
  if (node.matches("UL, OL")) return listToMd(node);
  if (node.tagName === "CODE" && node.parentElement?.tagName !== "PRE") return inlineCodeMarkdown(node.textContent);
  if (node.tagName === "PRE") return fencedCodeMarkdown(node.textContent);
  const inner = Array.from(node.childNodes).map(nodeToMd).join("");
  if (!inner) return "";
  if (node.matches("strong, b")) return `**${inner}**`;
  if (node.matches("em, i")) return `*${inner}*`;
  if (node.tagName === "A") {
    const href = node.getAttribute("href");
    return href ? `[${inner}](${href})` : inner;
  }
  if (node.tagName === "LI") return `${inner.trim()}\n`;
  if (node.matches("h1, h2, h3, h4, h5, h6")) return headingMarkdown(node.tagName, inner) ?? inner;
  if (node.tagName === "BLOCKQUOTE") return `\n\n${inner.trim().split("\n").map((l) => `> ${l}`).join("\n")}\n\n`;
  if (node.matches("p, div, section, article")) return `${inner.trim()}\n\n`;
  return inner;
}

function extractSelectionMarkdown(range: Range, fallback: string): string {
  try {
    const fragment = range.cloneContents();
    fragment.querySelectorAll("button, [data-embed-ui]").forEach((el) => el.remove());
    const raw = nodeToMd(fragment).replace(/[ \t]+\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
    const base = raw || fallback;
    const host = elementOf(range.commonAncestorContainer);
    if (host?.closest("pre") && !base.startsWith("```")) return fencedCodeMarkdown(base);
    if (host?.closest("code") && !host.closest("pre") && !base.startsWith("`")) return inlineCodeMarkdown(base);
    return base;
  } catch {
    return fallback;
  }
}

export function readEmbedTranscriptSelection(root: HTMLElement): SelectionPopoverState | null {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (!root.contains(range.commonAncestorContainer)) return null;
  const parts: string[] = [];
  const rects: DOMRect[] = [];
  const bounds = root.getBoundingClientRect();
  const topEdge = Math.max(0, bounds.top);
  const bottomEdge = Math.min(window.innerHeight, bounds.bottom);
  for (const body of root.querySelectorAll<HTMLElement>("[data-embed-message-body]")) {
    if (!range.intersectsNode(body)) continue;
    const part = document.createRange();
    part.selectNodeContents(body);
    if (body.contains(range.startContainer)) part.setStart(range.startContainer, range.startOffset);
    if (body.contains(range.endContainer)) part.setEnd(range.endContainer, range.endOffset);
    const text = part.toString().trim();
    if (!text) continue;
    parts.push(extractSelectionMarkdown(part, text));
    for (const rect of part.getClientRects()) {
      if (rect.width > 0 && rect.height > 0 && rect.bottom > topEdge && rect.top < bottomEdge) rects.push(rect);
    }
  }
  if (!parts.length || !rects.length) return null;
  const firstRect = rects[0];
  const lineRects = rects.filter((r) => r.top < firstRect.bottom && r.bottom > firstRect.top);
  const activeRects = lineRects.length > 0 ? lineRects : [firstRect];
  const left = Math.min(...activeRects.map((r) => r.left));
  const right = Math.max(...activeRects.map((r) => r.right));
  const selTop = Math.min(...activeRects.map((r) => r.top));
  const selBottom = Math.max(...activeRects.map((r) => r.bottom));
  const halfWidth = 128;
  const top = selTop >= 36 + SELECTION_ACTION_GAP_PX ? selTop - 36 - SELECTION_ACTION_GAP_PX : selBottom + SELECTION_ACTION_GAP_PX;
  const centerX = left + (right - left) / 2;
  const x = window.innerWidth <= halfWidth * 2 ? Math.max(16, window.innerWidth / 2) : Math.min(window.innerWidth - halfWidth, Math.max(halfWidth, centerX));
  return { text: parts.join("\n\n"), range: range.cloneRange(), x, top, bottom: selBottom };
}
