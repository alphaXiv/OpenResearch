import { ChevronDown, ChevronUp, Search, X } from "lucide-react";
import { useHotkeys } from "@tanstack/react-hotkeys";
import { useContext, useLayoutEffect, useState, type RefObject } from "react";
import { fmtNumber } from "../i18n";
import { m } from "../paraglide/messages.js";
import { CurrentTabContext } from "../currentTab";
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
    const shown = editorLine ?? parent.closest(".katex-html");
    if (!shown && parent.closest('[aria-hidden=true], button:not(.file-chip, .run-chip, .file-link), script, style, .sr-only, .katex-mathml')) continue;
    const nextBlock = editorLine ?? parent.closest("p, li, th, td, pre, h1, h2, h3, h4, h5, h6, .file-view-line, .cm-line");
    if (block !== nextBlock) flush();
    block = nextBlock;
    nodes.push({ node, start: text.length });
    text += node.data;
  }
  flush();
  return ranges;
}

function reveal(body: HTMLElement, range: Range) {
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
}

const PAINTED_MATCHES = 1000;

export function FileFind({ bodyRef, onClose, inputRef, active }: {
  bodyRef: RefObject<HTMLDivElement | null>;
  onClose: () => void;
  inputRef: RefObject<HTMLInputElement | null>;
  active: boolean;
}) {
  const currentTab = useContext(CurrentTabContext);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const [matches, setMatches] = useState<Range[]>([]);
  const current = Math.min(index, matches.length - 1);

  const move = (step: number) => {
    const body = bodyRef.current;
    if (!matches.length || !body) return;
    const next = (current + step + matches.length) % matches.length;
    setIndex(next);
    reveal(body, matches[next]);
  };

  const close = () => {
    const range = matches.at(current);
    const editor = bodyRef.current?.querySelector<HTMLTextAreaElement>("textarea.file-view-editarea");
    const line = range?.startContainer.parentElement?.closest<HTMLElement>("[data-file-find-line]");
    if (range && editor && line) {
      const before = document.createRange();
      before.setStart(line, 0);
      before.setEnd(range.startContainer, range.startOffset);
      const row = Number(line.closest<HTMLElement>("[data-line]")?.dataset.line) - 1;
      const start = editor.value.split("\n").slice(0, row).reduce((offset, text) => offset + text.length + 1, before.toString().length);
      editor.setSelectionRange(start, start + range.toString().length);
    }
    onClose();
  };

  useHotkeys([
    { hotkey: "Mod+G", callback: () => move(1) },
    { hotkey: "F3", callback: () => move(1) },
    { hotkey: "Mod+Shift+G", callback: () => move(-1) },
    { hotkey: "Shift+F3", callback: () => move(-1) },
  ], { enabled: active, ignoreInputs: false, conflictBehavior: "allow" });

  useLayoutEffect(() => { inputRef.current?.focus(); }, [inputRef]);

  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body) return;
    const search = () => {
      const container = body.querySelector<HTMLElement>("[data-file-find-content], .file-view-editwrap .file-view-code");
      const found = container ? findRanges(container, query) : [];
      setMatches(found);
      return found;
    };
    const first = search().at(0);
    if (first) reveal(body, first);
    const observer = new MutationObserver(() => search());
    observer.observe(body, { childList: true, subtree: true, characterData: true });
    return () => observer.disconnect();
  }, [bodyRef, query]);

  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!currentTab || !body || !matches.length || !("highlights" in CSS)) return;
    const viewport = body.querySelector("textarea.file-view-editarea") ?? body;
    let frame = 0;
    const paint = () => {
      frame = 0;
      const { top, bottom } = viewport.getBoundingClientRect();
      const reach = bottom - top;
      let first = 0;
      for (let last = matches.length; first < last;) {
        const middle = (first + last) >> 1;
        if (matches[middle].getBoundingClientRect().bottom < top) first = middle + 1;
        else last = middle;
      }
      const nearby = new Highlight();
      for (let i = first; i < matches.length && nearby.size < PAINTED_MATCHES && matches[i].getBoundingClientRect().top <= bottom + reach; i++) {
        nearby.add(matches[i]);
      }
      CSS.highlights.set("file-find", nearby);
    };
    paint();
    const schedule = () => { frame ||= requestAnimationFrame(paint); };
    body.addEventListener("scroll", schedule, true);
    return () => {
      cancelAnimationFrame(frame);
      body.removeEventListener("scroll", schedule, true);
      CSS.highlights.delete("file-find");
    };
  }, [bodyRef, matches, currentTab]);

  useLayoutEffect(() => {
    const range = matches.at(current);
    if (!currentTab || !range || !("highlights" in CSS)) return;
    const highlight = new Highlight(range);
    highlight.priority = 1;
    CSS.highlights.set("file-find-current", highlight);
    return () => { CSS.highlights.delete("file-find-current"); };
  }, [current, matches, currentTab]);

  return <EscapeScope enabled={active} onEscape={close} exclusive={false}>
    <div role="search" aria-label={m.pdf_preview_find()} className="flex items-center gap-1 border-b border-border-variant px-3 py-1"
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === "Enter" && event.target === inputRef.current) { event.preventDefault(); move(event.shiftKey ? -1 : 1); }
      }}>
      <Search size={14} className="shrink-0 text-muted" aria-hidden="true" />
      <Input type="search" ref={inputRef} className="min-w-0 flex-1 [&::-webkit-search-cancel-button]:hidden" aria-label={m.pdf_preview_find()}
        placeholder={m.pdf_preview_find()} value={query} onChange={(event) => { setIndex(0); setQuery(event.target.value); }} />
      <span role="status" className="whitespace-nowrap text-xs text-subtext tabular-nums">
        {query && (matches.length ? `${fmtNumber(current + 1)} / ${fmtNumber(matches.length)}` : fmtNumber(0))}
      </span>
      <IconButton size="small" aria-label={m.pdf_preview_previous_match()} aria-keyshortcuts="Shift+Enter Shift+F3 Control+Shift+G Meta+Shift+G" data-tip={m.pdf_preview_previous_match()} data-tip-align="end" disabled={!matches.length} onClick={() => move(-1)}><ChevronUp size={14} /></IconButton>
      <IconButton size="small" aria-label={m.pdf_preview_next_match()} aria-keyshortcuts="Enter F3 Control+G Meta+G" data-tip={m.pdf_preview_next_match()} data-tip-align="end" disabled={!matches.length} onClick={() => move(1)}><ChevronDown size={14} /></IconButton>
      <IconButton size="small" aria-label={m.chat_search_close()} aria-keyshortcuts="Escape" data-tip={m.chat_search_close()} data-tip-align="end" onClick={close}><X size={14} /></IconButton>
    </div>
  </EscapeScope>;
}
