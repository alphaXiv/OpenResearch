import { ChevronDown, ChevronUp, Search, X } from "lucide-react";
import { useLayoutEffect, useState, type RefObject } from "react";
import { fmtNumber } from "../i18n";
import { m } from "../paraglide/messages.js";
import { EscapeScope } from "./EscapeScope";
import { IconButton, Input } from "./ui";

function findRanges(container: HTMLElement, query: string): Range[] {
  if (!query) return [];
  const pattern = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "giu");
  const ranges: Range[] = [];
  const prosePattern = new RegExp(pattern.source.replace(/[ \t\r\n\f]+/g, "[ \\t\\r\\n\\f]+"), "giu");
  const rendered = container.classList.contains("file-view-md");
  const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT);
  let block: Element | null = null;
  let nodes: { node: Text; start: number }[] = [];
  let text = "";
  const flush = () => {
    let first = 0;
    const matcher = rendered && !block?.closest("pre") ? prosePattern : pattern;
    for (const match of text.matchAll(matcher)) {
      const start = match.index;
      const end = start + match[0].length;
      while (first + 1 < nodes.length && nodes[first + 1].start <= start) first++;
      let last = first;
      while (last + 1 < nodes.length && nodes[last + 1].start < end) last++;
      const range = document.createRange();
      range.setStart(nodes[first].node, start - nodes[first].start);
      range.setEnd(nodes[last].node, end - nodes[last].start);
      ranges.push(range);
    }
    nodes = [];
    text = "";
  };
  while (walker.nextNode()) {
    const node = walker.currentNode as Text;
    const parent = node.parentElement;
    if (!node.length || !parent) continue;
    const editorLine = parent.closest("[data-file-find-line]");
    if (!editorLine && parent.closest('[aria-hidden=true], button:not(.file-chip, .run-chip), script, style, .sr-only')) continue;
    const nextBlock = editorLine ?? parent.closest("p, li, th, td, pre, h1, h2, h3, h4, h5, h6, .file-view-line");
    if (block !== nextBlock) flush();
    block = nextBlock;
    nodes.push({ node, start: text.length });
    text += node.data;
  }
  flush();
  return ranges;
}

export function FileFind({ bodyRef, content, onClose, inputRef, active }: {
  bodyRef: RefObject<HTMLDivElement | null>;
  content: string;
  onClose: () => void;
  inputRef: RefObject<HTMLInputElement | null>;
  active: boolean;
}) {
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const [matches, setMatches] = useState<Range[]>([]);
  const current = Math.min(index, matches.length - 1);
  const move = (step: number) => {
    if (matches.length) setIndex((current + step + matches.length) % matches.length);
  };
  useLayoutEffect(() => { inputRef.current?.focus(); }, [inputRef]);
  useLayoutEffect(() => {
    const container = bodyRef.current?.querySelector<HTMLElement>("[data-file-find-content], .file-view-editwrap .file-view-code");
    const found = container ? findRanges(container, query) : [];
    setMatches(found);
    if (!found.length || !("highlights" in CSS)) return;
    const highlight = new Highlight();
    for (const range of found) highlight.add(range);
    CSS.highlights.set("file-find", highlight);
    return () => { if (CSS.highlights.get("file-find") === highlight) CSS.highlights.delete("file-find"); };
  }, [bodyRef, query, content]);
  useLayoutEffect(() => {
    const range = matches.at(current);
    const body = bodyRef.current;
    if (!range || !body) return;
    const editor = body.querySelector<HTMLTextAreaElement>("textarea.file-view-editarea");
    for (let scroll = editor ?? range.startContainer.parentElement; scroll && body.contains(scroll); scroll = scroll.parentElement) {
      if (scroll.scrollWidth <= scroll.clientWidth && scroll.scrollHeight <= scroll.clientHeight) continue;
      const rect = range.getBoundingClientRect();
      const viewport = scroll.getBoundingClientRect();
      if (scroll.scrollHeight > scroll.clientHeight && (rect.top < viewport.top || rect.bottom > viewport.top + scroll.clientHeight)) {
        scroll.scrollTop += rect.top - viewport.top - Math.max(0, (scroll.clientHeight - rect.height) / 2);
      }
      if (scroll.scrollWidth > scroll.clientWidth && (rect.left < viewport.left || rect.right > viewport.left + scroll.clientWidth)) {
        scroll.scrollLeft += rect.left - viewport.left - Math.max(0, (scroll.clientWidth - rect.width) / 2);
      }
    }
    if (!("highlights" in CSS)) return;
    const highlight = new Highlight(range);
    highlight.priority = 1;
    CSS.highlights.set("file-find-current", highlight);
    return () => { if (CSS.highlights.get("file-find-current") === highlight) CSS.highlights.delete("file-find-current"); };
  }, [bodyRef, current, matches]);
  return <EscapeScope enabled={active} onEscape={onClose} exclusive={false}>
    <div role="search" aria-label={m.pdf_preview_find()} className="flex items-center gap-1 border-b border-border-variant px-3 py-1"
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === "Enter" && event.target === inputRef.current) { event.preventDefault(); move(event.shiftKey ? -1 : 1); }
      }}>
      <Search size={14} className="shrink-0 text-muted" />
      <Input type="search" ref={inputRef} className="min-w-0 flex-1" aria-label={m.pdf_preview_find()}
        placeholder={m.pdf_preview_find()} value={query} onChange={(event) => { setIndex(0); setQuery(event.target.value); }} />
      <span role="status" className="whitespace-nowrap text-xs text-muted tabular-nums">
        {query && (matches.length ? `${fmtNumber(current + 1)} / ${fmtNumber(matches.length)}` : fmtNumber(0))}
      </span>
      <IconButton size="small" aria-label={m.pdf_preview_previous_match()} disabled={!matches.length} onClick={() => move(-1)}><ChevronUp size={14} /></IconButton>
      <IconButton size="small" aria-label={m.pdf_preview_next_match()} disabled={!matches.length} onClick={() => move(1)}><ChevronDown size={14} /></IconButton>
      <IconButton size="small" aria-label={m.chat_search_close()} onClick={onClose}><X size={14} /></IconButton>
    </div>
  </EscapeScope>;
}
