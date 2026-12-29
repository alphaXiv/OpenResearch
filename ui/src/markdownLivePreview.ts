import { indentLess, indentMore, insertNewlineAndIndent, insertTab } from "@codemirror/commands";
import { insertNewlineContinueMarkup, markdownLanguage } from "@codemirror/lang-markdown";
import { HighlightStyle, syntaxHighlighting, syntaxTree } from "@codemirror/language";
import {
  EditorSelection,
  Facet,
  Prec,
  StateEffect,
  StateField,
  type EditorState,
  type Extension,
  type Line,
  type Range,
  type Transaction,
} from "@codemirror/state";
import { Decoration, EditorView, keymap, WidgetType, type DecorationSet } from "@codemirror/view";
import { tags as t } from "@lezer/highlight";
import type { SyntaxNode, Tree } from "@lezer/common";
import katex from "katex";
import { healKatexSource } from "./katexHealing";
import { isFileHref, isNetworkImage, splitLineSuffix, type ImageCandidate } from "./markdownTarget";

export type LivePreviewSlot =
  | { kind: "image"; src: string; image: ImageCandidate; alt: string }
  | { kind: "code"; code: string; lang: string | null }
  | { kind: "file"; href: string; text: string };

export interface LivePreviewSlots {
  mount: (host: HTMLElement, slot: LivePreviewSlot) => void;
  unmount: (host: HTMLElement) => void;
}

export interface DocumentLivePreviewOptions {
  resolveImage: (src: string) => ImageCandidate | null;
  onOpenLink: (href: string) => void;
  slots: LivePreviewSlots;
}

interface LivePreviewConfig extends Partial<DocumentLivePreviewOptions> {
  documentMode: boolean;
}

const livePreviewConfig = Facet.define<LivePreviewConfig, LivePreviewConfig>({
  combine: (values) => values.at(-1) ?? { documentMode: false },
});

const setEditorFocused = StateEffect.define<boolean>();

const editorFocused = StateField.define<boolean>({
  create: () => false,
  update: (value, transaction) => {
    for (const effect of transaction.effects) if (effect.is(setEditorFocused)) value = effect.value;
    return value;
  },
});

const setPointerSelecting = StateEffect.define<boolean>();

const pointerSelecting = StateField.define<boolean>({
  create: () => false,
  update: (value, transaction) => {
    for (const effect of transaction.effects) if (effect.is(setPointerSelecting)) value = effect.value;
    return value;
  },
});

export const pointerSelection: Extension = [
  pointerSelecting,
  EditorView.domEventObservers({
    mousedown(event, view) {
      if (event.button !== 0) return;
      view.dispatch({ effects: setPointerSelecting.of(true) });
      // Deferred past CodeMirror's own mouseup, which sets the final selection.
      const release = () =>
        setTimeout(() => {
          if (!view.dom.isConnected) return;
          const selection = view.state.readOnly ? view.state.selection : selectionOverMarks(view.state);
          view.dispatch({
            effects: setPointerSelecting.of(false),
            selection: selection.eq(view.state.selection) ? undefined : selection,
          });
        });
      window.addEventListener("mouseup", release, { once: true, capture: true });
    },
  }),
];

function markedText(node: SyntaxNode): { from: number; to: number } | null {
  const markName = node.name === "Link" ? "LinkMark" : DELIMITED[node.name]?.mark;
  if (!markName) return null;
  const marks = node.getChildren(markName);
  const [open, close] = node.name === "Link" ? marks : [marks.at(0), marks.at(-1)];
  if (!open || !close || close === open || close.from <= open.to) return null;
  return { from: open.to, to: close.from };
}

export function selectionOverMarks(state: EditorState): EditorSelection {
  const tree = syntaxTree(state);
  return EditorSelection.create(
    state.selection.ranges.map((range) => {
      if (range.empty) return range;
      let { from, to } = range;
      tree.iterate({
        from,
        to,
        enter: () => undefined,
        leave: (node) => {
          const text = markedText(node.node);
          if (!text || from > text.from || to < text.to) return;
          from = Math.min(from, node.from);
          to = Math.max(to, node.to);
        },
      });
      return range.anchor <= range.head ? EditorSelection.range(from, to) : EditorSelection.range(to, from);
    }),
    state.selection.mainIndex,
  );
}

function isDocumentHidden(state: EditorState): boolean {
  const config = state.facet(livePreviewConfig);
  if (!config.documentMode) return false;
  if (state.readOnly) return true;
  return !(state.field(editorFocused, false) ?? false);
}

export function revealChanged(transaction: Transaction): boolean {
  if (transaction.docChanged || transaction.reconfigured) return true;
  for (const effect of transaction.effects) {
    if (effect.is(setEditorFocused)) return true;
    if (effect.is(setPointerSelecting) && !effect.value) return true;
  }
  return transaction.selection !== undefined && !transaction.state.field(pointerSelecting);
}

export function revealedSpan(state: EditorState, from: number, to: number): boolean {
  if (isDocumentHidden(state)) return false;
  return state.selection.ranges.some((range) => range.from <= to && range.to >= from);
}

function revealedLines(state: EditorState, from: number, to: number): boolean {
  if (isDocumentHidden(state)) return false;
  const { doc } = state;
  const first = doc.lineAt(from).number;
  const last = doc.lineAt(to).number;
  return state.selection.ranges.some(
    (range) => doc.lineAt(range.from).number <= last && doc.lineAt(range.to).number >= first,
  );
}

export interface MathToken {
  from: number;
  to: number;
  latex: string;
  block: boolean;
}

function isEscaped(text: string, index: number): boolean {
  let slashes = 0;
  for (let cursor = index - 1; cursor >= 0 && text[cursor] === "\\"; cursor--) slashes++;
  return slashes % 2 === 1;
}

const CURRENCY_START = /^\d+(?:,\d{3})*(?:\.\d+)?/;

export function findMathTokens(text: string): MathToken[] {
  const tokens: MathToken[] = [];
  const n = text.length;
  let i = 0;
  while (i < n) {
    if (text[i] === "\\" && (text[i + 1] === "[" || text[i + 1] === "(") && !isEscaped(text, i)) {
      const closer = text[i + 1] === "[" ? "\\]" : "\\)";
      let close = text.indexOf(closer, i + 2);
      while (close !== -1 && isEscaped(text, close)) close = text.indexOf(closer, close + 1);
      if (close === -1) {
        i += 2;
        continue;
      }
      const latex = text.slice(i + 2, close).trim();
      let block = false;
      if (text[i + 1] === "[") {
        const lineStart = text.lastIndexOf("\n", i - 1) + 1;
        const lineEnd = text.indexOf("\n", close + 2);
        block = !text.slice(lineStart, i).trim() && !text.slice(close + 2, lineEnd === -1 ? n : lineEnd).trim();
      }
      if (latex) tokens.push({ from: i, to: close + 2, latex, block });
      i = close + 2;
      continue;
    }
    if (text[i] !== "$" || isEscaped(text, i)) {
      i++;
      continue;
    }
    if (text[i + 1] === "$") {
      let close = -1;
      for (let j = i + 2; j + 1 < n; j++) {
        if (text[j] === "$" && text[j + 1] === "$" && !isEscaped(text, j)) {
          close = j;
          break;
        }
      }
      if (close === -1) break;
      const latex = text.slice(i + 2, close).trim();
      const lineStart = text.lastIndexOf("\n", i - 1) + 1;
      const lineEnd = text.indexOf("\n", close + 2);
      const block = !text.slice(lineStart, i).trim() && !text.slice(close + 2, lineEnd === -1 ? n : lineEnd).trim();
      if (latex) tokens.push({ from: i, to: close + 2, latex, block });
      i = close + 2;
      continue;
    }
    if (i > 0 && /[A-Za-z0-9]/.test(text[i - 1])) {
      i++;
      continue;
    }
    const newline = text.indexOf("\n", i + 1);
    const lineEnd = newline === -1 ? n : newline;
    let close = -1;
    for (let j = i + 1; j < lineEnd; j++) {
      if (text[j] === "$" && !isEscaped(text, j)) {
        close = j;
        break;
      }
    }
    if (close === -1) {
      i++;
      continue;
    }
    const raw = text.slice(i + 1, close);
    const afterClose = text[close + 1] ?? "";
    if (/^\s|\s$/.test(raw) || /\d/.test(afterClose) || (CURRENCY_START.test(raw) && /[A-Za-z]/.test(afterClose))) {
      i++;
      continue;
    }
    const latex = raw.trim();
    if (latex) tokens.push({ from: i, to: close + 1, latex, block: false });
    i = close + 1;
  }
  return tokens;
}

class KatexWidget extends WidgetType {
  readonly latex: string;
  readonly block: boolean;

  constructor(latex: string, block: boolean) {
    super();
    this.latex = latex;
    this.block = block;
  }

  override eq(other: KatexWidget) {
    return other.latex === this.latex && other.block === this.block;
  }

  override toDOM() {
    const element = document.createElement(this.block ? "div" : "span");
    element.className = this.block ? "cm-math-block" : "cm-math-inline";
    const healed = healKatexSource(this.latex, this.block, "escape") ?? this.latex;
    katex.render(healed, element, { throwOnError: false, displayMode: this.block });
    return element;
  }

  override ignoreEvent() {
    return false;
  }
}

function inCode(tree: Tree, pos: number): boolean {
  for (let node: SyntaxNode | null = tree.resolveInner(pos, 1); node; node = node.parent) {
    if (node.name === "InlineCode" || node.name === "FencedCode" || node.name === "CodeBlock") return true;
  }
  return false;
}

function decorateDelimited(
  state: EditorState,
  node: SyntaxNode,
  markName: string,
  className: string,
  ranges: Range<Decoration>[],
): void {
  const marks = node.getChildren(markName);
  const open = marks.at(0);
  const close = marks.at(-1);
  const innerFrom = open ? open.to : node.from;
  const innerTo = close ? close.from : node.to;
  if (innerTo > innerFrom) ranges.push(Decoration.mark({ class: className }).range(innerFrom, innerTo));
  const decoration = revealedSpan(state, node.from, node.to)
    ? Decoration.mark({ class: "cm-lp-mark" })
    : Decoration.replace({});
  if (open) ranges.push(decoration.range(open.from, open.to));
  if (close && close !== open) ranges.push(decoration.range(close.from, close.to));
}

const DELIMITED: Record<string, { mark: string; className: string } | undefined> = {
  StrongEmphasis: { mark: "EmphasisMark", className: "cm-lp-strong" },
  Emphasis: { mark: "EmphasisMark", className: "cm-lp-em" },
  Strikethrough: { mark: "StrikethroughMark", className: "cm-lp-strike" },
  InlineCode: { mark: "CodeMark", className: "cm-lp-code" },
};

class BulletWidget extends WidgetType {
  override eq() {
    return true;
  }

  override toDOM() {
    const span = document.createElement("span");
    span.className = "cm-lp-bullet";
    span.textContent = "•";
    return span;
  }
}

const bulletWidget = new BulletWidget();

interface TableCellData {
  text: string;
  from: number;
  to: number;
}

type TableAlign = "left" | "center" | "right" | null;

interface TableData {
  from: number;
  key: string;
  alignments: TableAlign[];
  header: TableCellData[];
  rows: TableCellData[][];
}

function linkMark(state: EditorState, href: string, title: string): Decoration {
  const anchor = state.readOnly && state.facet(livePreviewConfig).documentMode && /^(?:https?|mailto):/i.test(href.trim());
  return Decoration.mark({
    class: "cm-lp-link",
    ...(anchor ? { tagName: "a" } : {}),
    attributes: { "data-lp-href": href, title, ...(anchor ? { href } : {}) },
  });
}

function isSafeLinkHref(href: string): boolean {
  const trimmed = href.trim();
  if (!trimmed) return false;
  if (/^[a-z][a-z0-9+.-]*:/i.test(trimmed)) {
    return /^(?:https?|mailto):/i.test(trimmed);
  }
  return !trimmed.startsWith("//");
}

function appendTextWithMath(text: string, container: HTMLElement): void {
  const tokens = findMathTokens(text);
  if (tokens.length === 0) {
    container.append(document.createTextNode(text));
    return;
  }
  let cursor = 0;
  for (const token of tokens) {
    if (token.from > cursor) container.append(document.createTextNode(text.slice(cursor, token.from)));
    const span = document.createElement("span");
    span.className = "cm-math-inline";
    const healed = healKatexSource(token.latex, false, "escape") ?? token.latex;
    katex.render(healed, span, { throwOnError: false, displayMode: false });
    container.append(span);
    cursor = token.to;
  }
  if (cursor < text.length) container.append(document.createTextNode(text.slice(cursor)));
}

function renderInlineMarkdown(
  text: string,
  container: HTMLElement,
  onOpenLink?: (href: string) => void,
  isReadOnly?: () => boolean,
): void {
  const tree = markdownLanguage.parser.parse(text);
  const attachLinkClick = (anchor: HTMLAnchorElement, href: string) => {
    anchor.addEventListener("click", (event) => {
      event.preventDefault();
      if (isReadOnly?.() || event.metaKey || event.ctrlKey) {
        event.stopPropagation();
        onOpenLink?.(href);
      }
    });
  };
  const renderChildren = (node: SyntaxNode, from: number, to: number, parent: HTMLElement): void => {
    let cursor = from;
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.to <= from) continue;
      if (child.from >= to) break;
      const { name } = child;
      if (
        name === "EmphasisMark" ||
        name === "StrikethroughMark" ||
        name === "CodeMark" ||
        name === "LinkMark" ||
        name === "LinkTitle"
      ) {
        continue;
      }
      if (child.from > cursor) appendTextWithMath(text.slice(cursor, child.from), parent);
      if (name === "StrongEmphasis" || name === "Emphasis" || name === "Strikethrough") {
        const tag = name === "StrongEmphasis" ? "strong" : name === "Emphasis" ? "em" : "del";
        const el = document.createElement(tag);
        el.className = DELIMITED[name]?.className ?? "";
        const markName = DELIMITED[name]?.mark ?? "";
        const marks = child.getChildren(markName);
        const open = marks.at(0);
        const close = marks.at(-1);
        const innerFrom = open ? open.to : child.from;
        const innerTo = close && close !== open ? close.from : child.to;
        renderChildren(child, innerFrom, innerTo, el);
        parent.append(el);
      } else if (name === "InlineCode") {
        const marks = child.getChildren("CodeMark");
        const open = marks.at(0);
        const close = marks.at(-1);
        const innerFrom = open ? open.to : child.from;
        const innerTo = close && close !== open ? close.from : child.to;
        const code = document.createElement("code");
        code.className = "cm-lp-code";
        code.textContent = text.slice(innerFrom, innerTo);
        parent.append(code);
      } else if (name === "Escape") {
        parent.append(document.createTextNode(text.slice(child.from + 1, child.to)));
      } else if (name === "Link") {
        const urlNode = child.getChild("URL");
        const linkMarks = child.getChildren("LinkMark");
        const openBracket = linkMarks.at(0);
        const closeBracket = linkMarks.at(1);
        if (urlNode && openBracket && closeBracket) {
          const href = text.slice(urlNode.from, urlNode.to).replace(/^<|>$/g, "");
          const anchor = document.createElement("a");
          anchor.className = "cm-lp-link";
          if (isSafeLinkHref(href)) anchor.href = href;
          anchor.dataset.lpHref = href;
          const titleNode = child.getChild("LinkTitle");
          anchor.title = titleNode ? text.slice(titleNode.from + 1, titleNode.to - 1) : href;
          attachLinkClick(anchor, href);
          renderChildren(child, openBracket.to, closeBracket.from, anchor);
          parent.append(anchor);
        } else {
          appendTextWithMath(text.slice(child.from, child.to), parent);
        }
      } else if (name === "Autolink" || name === "URL") {
        const urlNode = name === "Autolink" ? child.getChild("URL") : child;
        const href = urlNode ? text.slice(urlNode.from, urlNode.to) : text.slice(child.from, child.to);
        const anchor = document.createElement("a");
        anchor.className = "cm-lp-link";
        if (isSafeLinkHref(href)) anchor.href = href;
        anchor.dataset.lpHref = href;
        anchor.title = href;
        anchor.textContent = href;
        attachLinkClick(anchor, href);
        parent.append(anchor);
      } else {
        renderChildren(child, child.from, child.to, parent);
      }
      cursor = child.to;
    }
    if (cursor < to) appendTextWithMath(text.slice(cursor, to), parent);
  };
  renderChildren(tree.topNode, 0, text.length, container);
}

function splitTableRow(lineText: string, lineFrom: number): TableCellData[] {
  const pipes: number[] = [];
  let inCodeTicks = 0;
  for (let i = 0; i < lineText.length; i++) {
    const ch = lineText[i];
    if (ch === "`" && !isEscaped(lineText, i)) {
      let run = 1;
      while (lineText[i + run] === "`") run++;
      if (inCodeTicks === 0) inCodeTicks = run;
      else if (inCodeTicks === run) inCodeTicks = 0;
      i += run - 1;
      continue;
    }
    if (ch === "|" && inCodeTicks === 0 && !isEscaped(lineText, i)) {
      pipes.push(i);
    }
  }
  const trimmedStart = lineText.length - lineText.trimStart().length;
  const trimmedEnd = lineText.trimEnd().length;
  const hasLeadingPipe = pipes.length > 0 && pipes[0] === trimmedStart;
  const hasTrailingPipe = pipes.length > (hasLeadingPipe ? 1 : 0) && pipes[pipes.length - 1] === trimmedEnd - 1;
  const boundaries: number[] = [];
  if (hasLeadingPipe) {
    boundaries.push(...pipes);
  } else {
    boundaries.push(trimmedStart - 1, ...pipes);
  }
  if (!hasTrailingPipe) {
    boundaries.push(trimmedEnd);
  }
  const cells: TableCellData[] = [];
  for (let i = 0; i + 1 < boundaries.length; i++) {
    const rawStart = boundaries[i] + 1;
    const rawEnd = boundaries[i + 1];
    const segment = lineText.slice(rawStart, rawEnd);
    const leadingWs = segment.length - segment.trimStart().length;
    const trimmed = segment.trim();
    const cellFrom = trimmed.length > 0
      ? lineFrom + rawStart + leadingWs
      : lineFrom + Math.min(rawStart + (segment.length > 0 ? 1 : 0), rawEnd);
    const cellTo = trimmed.length > 0 ? cellFrom + trimmed.length : cellFrom;
    cells.push({ text: trimmed.replace(/\\\|/g, "|"), from: cellFrom, to: cellTo });
  }
  return cells;
}

function parseTableAlignments(lineText: string): TableAlign[] {
  return splitTableRow(lineText, 0).map(({ text }) => {
    const left = text.startsWith(":");
    const right = text.endsWith(":");
    if (left && right) return "center";
    if (right) return "right";
    if (left) return "left";
    return null;
  });
}

function parseTableData(state: EditorState, from: number, to: number): TableData | null {
  const { doc } = state;
  const firstLine = doc.lineAt(from).number;
  const lastLine = doc.lineAt(to).number;
  if (lastLine - firstLine < 1) return null;

  const unquoted = (line: Line) => {
    const text = line.text.replace(/^(?:[ \t]*>)+/, "");
    return { text, from: line.to - text.length };
  };
  const headerLine = doc.line(firstLine);
  const header = unquoted(headerLine);
  const delimiter = unquoted(doc.line(firstLine + 1));
  const rows: TableCellData[][] = [];
  for (let n = firstLine + 2; n <= lastLine; n++) {
    const row = unquoted(doc.line(n));
    rows.push(splitTableRow(row.text, row.from));
  }

  return {
    from: headerLine.from,
    key: doc.sliceString(headerLine.from, doc.line(lastLine).to),
    alignments: parseTableAlignments(delimiter.text),
    header: splitTableRow(header.text, header.from),
    rows,
  };
}

class TableWidget extends WidgetType {
  readonly data: TableData;
  readonly readOnly: boolean;

  constructor(data: TableData, readOnly: boolean) {
    super();
    this.data = data;
    this.readOnly = readOnly;
  }

  override eq(other: TableWidget) {
    return other.data.from === this.data.from && other.data.key === this.data.key && other.readOnly === this.readOnly;
  }

  override toDOM(view: EditorView) {
    const wrap = document.createElement("div");
    wrap.className = "cm-lp-table-wrap";
    const table = document.createElement("table");
    table.className = "cm-lp-table";
    const onOpenLink = (href: string) => view.state.facet(livePreviewConfig).onOpenLink?.(href);
    const isReadOnly = () => view.state.readOnly;
    const attachCellClick = (cellEl: HTMLTableCellElement, cell: TableCellData) => {
      cellEl.addEventListener("mousedown", (event) => {
        if (event.button !== 0 || view.state.readOnly) return;
        const link = event.target instanceof Element ? event.target.closest("[data-lp-href]") : null;
        if (link && (event.metaKey || event.ctrlKey)) return;
        event.preventDefault();
        view.focus();
        view.dispatch({ selection: { anchor: cell.from }, scrollIntoView: true });
      });
    };
    const columnCount = Math.max(
      this.data.header.length,
      this.data.alignments.length,
      ...this.data.rows.map((row) => row.length),
    );
    const thead = document.createElement("thead");
    const headRow = document.createElement("tr");
    for (let i = 0; i < columnCount; i++) {
      const th = document.createElement("th");
      th.dir = "auto";
      const align = this.data.alignments[i];
      if (align) th.style.textAlign = align;
      const cell = this.data.header.at(i);
      if (cell) {
        renderInlineMarkdown(cell.text, th, onOpenLink, isReadOnly);
        attachCellClick(th, cell);
      }
      headRow.append(th);
    }
    thead.append(headRow);
    table.append(thead);

    const tbody = document.createElement("tbody");
    for (const row of this.data.rows) {
      const tr = document.createElement("tr");
      for (let i = 0; i < columnCount; i++) {
        const td = document.createElement("td");
        td.dir = "auto";
        const align = this.data.alignments[i];
        if (align) td.style.textAlign = align;
        const cell = row.at(i);
        if (cell) {
          renderInlineMarkdown(cell.text, td, onOpenLink, isReadOnly);
          attachCellClick(td, cell);
        }
        tr.append(td);
      }
      tbody.append(tr);
    }
    table.append(tbody);
    wrap.append(table);
    return wrap;
  }

  override ignoreEvent() {
    return true;
  }
}

class TaskCheckboxWidget extends WidgetType {
  readonly checked: boolean;
  readonly readOnly: boolean;

  constructor(checked: boolean, readOnly: boolean) {
    super();
    this.checked = checked;
    this.readOnly = readOnly;
  }

  override eq(other: TaskCheckboxWidget) {
    return other.checked === this.checked && other.readOnly === this.readOnly;
  }

  override toDOM(view: EditorView) {
    const input = document.createElement("input");
    input.type = "checkbox";
    input.className = "cm-lp-checkbox";
    input.checked = this.checked;
    input.disabled = this.readOnly;
    input.addEventListener("mousedown", (event) => {
      event.preventDefault();
      event.stopPropagation();
    });
    input.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation();
      if (view.state.readOnly) return;
      const pos = view.posAtDOM(input);
      const current = view.state.sliceDoc(pos, pos + 3);
      if (current !== "[ ]" && current !== "[x]" && current !== "[X]") return;
      const next = current === "[ ]" ? "[x]" : "[ ]";
      const lineEnd = view.state.doc.lineAt(pos).to;
      view.focus();
      view.dispatch({
        changes: { from: pos, to: pos + 3, insert: next },
        selection: { anchor: lineEnd },
        userEvent: "input",
      });
    });
    return input;
  }

  override ignoreEvent() {
    return true;
  }
}

class ImageWidget extends WidgetType {
  readonly src: string;
  readonly image: ImageCandidate;
  readonly alt: string;
  readonly block: boolean;
  readonly slots: LivePreviewSlots;

  constructor(src: string, image: ImageCandidate, alt: string, block: boolean, slots: LivePreviewSlots) {
    super();
    this.src = src;
    this.image = image;
    this.alt = alt;
    this.block = block;
    this.slots = slots;
  }

  override eq(other: ImageWidget) {
    return (
      other.src === this.src &&
      other.image.url === this.image.url &&
      other.alt === this.alt &&
      other.block === this.block
    );
  }

  override toDOM(view: EditorView) {
    const figure = document.createElement("figure");
    figure.className = this.block ? "cm-lp-figure cm-lp-figure-block" : "cm-lp-figure cm-lp-figure-inline";
    this.slots.mount(figure, { kind: "image", src: this.src, image: this.image, alt: this.alt });
    figure.addEventListener("mousedown", (event) => {
      if (event.button !== 0 || view.state.readOnly) return;
      event.preventDefault();
      const pos = view.posAtDOM(figure);
      view.focus();
      view.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
    });
    return figure;
  }

  override destroy(dom: HTMLElement) {
    this.slots.unmount(dom);
  }

  override ignoreEvent() {
    return true;
  }
}

class CodeBlockWidget extends WidgetType {
  readonly code: string;
  readonly lang: string | null;
  readonly slots: LivePreviewSlots;

  constructor(code: string, lang: string | null, slots: LivePreviewSlots) {
    super();
    this.code = code;
    this.lang = lang;
    this.slots = slots;
  }

  override eq(other: CodeBlockWidget) {
    return other.code === this.code && other.lang === this.lang;
  }

  override toDOM() {
    const host = document.createElement("div");
    host.className = "cm-lp-code-reader";
    this.slots.mount(host, { kind: "code", code: this.code, lang: this.lang });
    return host;
  }

  override destroy(dom: HTMLElement) {
    this.slots.unmount(dom);
  }

  override ignoreEvent() {
    return true;
  }
}

class FileLinkWidget extends WidgetType {
  readonly href: string;
  readonly text: string;
  readonly slots: LivePreviewSlots;

  constructor(href: string, text: string, slots: LivePreviewSlots) {
    super();
    this.href = href;
    this.text = text;
    this.slots = slots;
  }

  override eq(other: FileLinkWidget) {
    return other.href === this.href && other.text === this.text;
  }

  override toDOM() {
    const host = document.createElement("span");
    host.className = "cm-lp-file";
    this.slots.mount(host, { kind: "file", href: this.href, text: this.text });
    return host;
  }

  override destroy(dom: HTMLElement) {
    this.slots.unmount(dom);
  }

  override ignoreEvent() {
    return true;
  }
}

class SoftBreakWidget extends WidgetType {
  override eq() {
    return true;
  }

  override toDOM() {
    const space = document.createElement("span");
    space.textContent = " ";
    return space;
  }
}

const softBreakWidget = new SoftBreakWidget();

class NetworkImageLinkWidget extends WidgetType {
  readonly href: string;
  readonly label: string;

  constructor(href: string, label: string) {
    super();
    this.href = href;
    this.label = label;
  }

  override eq(other: NetworkImageLinkWidget) {
    return other.href === this.href && other.label === this.label;
  }

  override toDOM(view: EditorView) {
    const a = document.createElement("a");
    a.className = "cm-lp-link";
    if (isSafeLinkHref(this.href)) a.href = this.href;
    a.dataset.lpHref = this.href;
    a.title = this.href;
    a.textContent = this.label || this.href;
    a.addEventListener("click", (event) => {
      event.preventDefault();
      if (view.state.readOnly || event.metaKey || event.ctrlKey) {
        event.stopPropagation();
        view.state.facet(livePreviewConfig).onOpenLink?.(this.href);
        return;
      }
      const pos = view.posAtDOM(a);
      view.focus();
      view.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
    });
    return a;
  }

  override ignoreEvent() {
    return true;
  }
}

class HorizontalRuleWidget extends WidgetType {
  override eq() {
    return true;
  }

  override toDOM() {
    const hr = document.createElement("hr");
    hr.className = "cm-lp-hr";
    return hr;
  }

  override ignoreEvent() {
    return false;
  }
}

const horizontalRuleWidget = new HorizontalRuleWidget();

interface BlockRange {
  from: number;
  to: number;
}

function findFrontmatterEnd(docText: string): number | null {
  const match = /^---\n(?:[\s\S]*?\n)?---(?=\n|$)/.exec(docText);
  return match ? match[0].length : null;
}

function collectFormatting(
  state: EditorState,
  tree: Tree,
  ranges: Range<Decoration>[],
  frontmatterEnd: number | null,
  replacedRanges: BlockRange[],
  blockRanges: BlockRange[],
  mathTokens: MathToken[],
): void {
  const { doc } = state;
  const config = state.facet(livePreviewConfig);
  const quoteDepthByLine = new Map<number, number>();
  const softBreaks: BlockRange[] = [];

  if (frontmatterEnd !== null) {
    const lastFmLine = doc.lineAt(frontmatterEnd).number;
    const revealed = revealedLines(state, 0, frontmatterEnd);
    for (let n = 1; n <= lastFmLine; n++) {
      const line = doc.line(n);
      if (revealed) {
        ranges.push(Decoration.line({ class: "cm-lp-frontmatter-source" }).range(line.from));
      } else {
        let cls = "cm-lp-frontmatter";
        if (n === 1) cls += " cm-lp-frontmatter-top";
        if (n === lastFmLine) cls += " cm-lp-frontmatter-bottom";
        if (n === 1 || n === lastFmLine) cls += " cm-lp-frontmatter-delim";
        ranges.push(Decoration.line({ class: cls }).range(line.from));
      }
    }
    replacedRanges.push({ from: 0, to: frontmatterEnd });
  }

  tree.iterate({
    enter: (nodeRef) => {
      if (frontmatterEnd !== null && nodeRef.to <= frontmatterEnd) return false;
      const { name } = nodeRef;
      const delimited = DELIMITED[name];
      if (delimited) {
        decorateDelimited(state, nodeRef.node, delimited.mark, delimited.className, ranges);
        return undefined;
      }
      if (name === "Escape") {
        // Backslashes inside math, including \( \) \[ \] delimiters, belong to the TeX source.
        if (nodeRef.to - nodeRef.from === 2 && !overlapsAny(nodeRef.from, nodeRef.to, mathTokens)) {
          if (revealedSpan(state, nodeRef.from, nodeRef.to)) {
            ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(nodeRef.from, nodeRef.from + 1));
          } else {
            ranges.push(Decoration.replace({}).range(nodeRef.from, nodeRef.from + 1));
          }
        }
        return undefined;
      }
      if (name === "Paragraph" && config.documentMode && state.readOnly) {
        const last = doc.lineAt(nodeRef.to).number;
        for (let n = doc.lineAt(nodeRef.from).number; n < last; n++) {
          const line = doc.line(n);
          if (tree.resolveInner(line.to, 1).name === "HardBreak") {
            if (line.text.endsWith("\\")) ranges.push(Decoration.replace({}).range(line.to - 1, line.to));
            continue;
          }

          const next = doc.line(n + 1);
          const from = line.from + line.text.trimEnd().length;
          const to = next.from + next.text.length - next.text.trimStart().length;
          softBreaks.push({ from, to });
        }
        return undefined;
      }
      if (name === "Image" && config.documentMode) {
        const urlNode = nodeRef.node.getChild("URL");
        if (!urlNode) return undefined;
        const linkMarks = nodeRef.node.getChildren("LinkMark");
        const openBracket = linkMarks.at(0);
        const closeBracket = linkMarks.at(1);
        const alt = openBracket && closeBracket ? doc.sliceString(openBracket.to, closeBracket.from) : "";
        const rawSrc = doc.sliceString(urlNode.from, urlNode.to).replace(/^<|>$/g, "");
        const line = doc.lineAt(nodeRef.from);
        const standalone = line.text.trim() === doc.sliceString(nodeRef.from, nodeRef.to).trim();
        const isRevealed = standalone
          ? revealedLines(state, line.from, line.to)
          : revealedSpan(state, nodeRef.from, nodeRef.to);
        if (isRevealed) {
          for (const mark of linkMarks) {
            ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(mark.from, mark.to));
          }
          ranges.push(Decoration.mark({ class: "cm-lp-url" }).range(urlNode.from, urlNode.to));
          return undefined;
        }
        if (isNetworkImage(rawSrc)) {
          ranges.push(
            Decoration.replace({ widget: new NetworkImageLinkWidget(rawSrc, alt) }).range(nodeRef.from, nodeRef.to),
          );
          replacedRanges.push({ from: nodeRef.from, to: nodeRef.to });
          return false;
        }
        const image = config.resolveImage?.(rawSrc) ?? null;
        if (!image || !config.slots) return undefined;
        if (standalone) {
          const to = line.to < doc.length ? line.to + 1 : doc.length;
          ranges.push(
            Decoration.replace({
              widget: new ImageWidget(rawSrc, image, alt, true, config.slots),
              block: true,
            }).range(line.from, to),
          );
          replacedRanges.push({ from: line.from, to });
          blockRanges.push({ from: line.from, to: line.to });
          return false;
        }
        ranges.push(
          Decoration.replace({
            widget: new ImageWidget(rawSrc, image, alt, false, config.slots),
          }).range(nodeRef.from, nodeRef.to),
        );
        replacedRanges.push({ from: nodeRef.from, to: nodeRef.to });
        return false;
      }
      if (name === "Link") {
        const urlNode = nodeRef.node.getChild("URL");
        if (!urlNode) return undefined;
        const linkMarks = nodeRef.node.getChildren("LinkMark");
        const openBracket = linkMarks.at(0);
        const closeBracket = linkMarks.at(1);
        if (!openBracket || !closeBracket) return undefined;
        const textFrom = openBracket.to;
        const textTo = closeBracket.from;
        const href = doc.sliceString(urlNode.from, urlNode.to).replace(/^<|>$/g, "");
        if (config.slots && state.readOnly && href && isFileHref(splitLineSuffix(href).path) && !nodeRef.node.getChild("Image")) {
          const widget = new FileLinkWidget(href, doc.sliceString(textFrom, textTo), config.slots);
          ranges.push(Decoration.replace({ widget }).range(nodeRef.from, nodeRef.to));
          replacedRanges.push({ from: nodeRef.from, to: nodeRef.to });
          return false;
        }
        const titleNode = nodeRef.node.getChild("LinkTitle");
        const title = titleNode ? doc.sliceString(titleNode.from + 1, titleNode.to - 1) : href;
        if (textTo > textFrom) ranges.push(linkMark(state, href, title).range(textFrom, textTo));
        if (revealedSpan(state, nodeRef.from, nodeRef.to)) {
          for (const mark of linkMarks) {
            ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(mark.from, mark.to));
          }
          ranges.push(Decoration.mark({ class: "cm-lp-url" }).range(urlNode.from, urlNode.to));
          if (titleNode) ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(titleNode.from, titleNode.to));
          return undefined;
        }
        if (textFrom > nodeRef.from) ranges.push(Decoration.replace({}).range(nodeRef.from, textFrom));
        if (nodeRef.to > textTo) ranges.push(Decoration.replace({}).range(textTo, nodeRef.to));
        return undefined;
      }
      if (name === "Autolink") {
        const urlNode = nodeRef.node.getChild("URL");
        if (!urlNode) return undefined;
        const href = doc.sliceString(urlNode.from, urlNode.to);
        ranges.push(linkMark(state, href, href).range(urlNode.from, urlNode.to));
        const marks = nodeRef.node.getChildren("LinkMark");
        const revealed = revealedSpan(state, nodeRef.from, nodeRef.to);
        for (const mark of marks) {
          ranges.push(
            (revealed ? Decoration.mark({ class: "cm-lp-mark" }) : Decoration.replace({})).range(mark.from, mark.to),
          );
        }
        return false;
      }
      if (name === "URL") {
        const parentName = nodeRef.node.parent?.name;
        if (parentName === "Link" || parentName === "Image" || parentName === "Autolink") return undefined;
        const href = doc.sliceString(nodeRef.from, nodeRef.to);
        ranges.push(linkMark(state, href, href).range(nodeRef.from, nodeRef.to));
        return undefined;
      }
      if (name.startsWith("ATXHeading")) {
        const level = name.slice("ATXHeading".length);
        ranges.push(Decoration.line({ class: `cm-lp-h${level}` }).range(doc.lineAt(nodeRef.from).from));
        const marks = nodeRef.node.getChildren("HeaderMark");
        const mark = marks.at(0);
        if (!mark) return undefined;
        const end = doc.sliceString(mark.to, mark.to + 1) === " " ? mark.to + 1 : mark.to;
        // Collapsed rather than replaced: a replace widget measures on a different
        // baseline, so toggling it would shift the heading vertically.
        const revealed = revealedLines(state, nodeRef.from, nodeRef.to);
        ranges.push(
          Decoration.mark({ class: revealed ? "cm-lp-headermark" : "cm-lp-headermark-hidden" }).range(mark.from, end),
        );
        if (marks.length > 1) {
          const trailing = marks[marks.length - 1];
          const trailingStart = doc.sliceString(trailing.from - 1, trailing.from) === " " ? trailing.from - 1 : trailing.from;
          ranges.push(
            Decoration.mark({ class: revealed ? "cm-lp-headermark" : "cm-lp-headermark-hidden" }).range(trailingStart, trailing.to),
          );
        }
        return undefined;
      }
      if (name === "SetextHeading1" || name === "SetextHeading2") {
        const level = name.slice("SetextHeading".length);
        const mark = nodeRef.node.getChild("HeaderMark");
        const firstLine = doc.lineAt(nodeRef.from).number;
        const markLine = mark ? doc.lineAt(mark.from).number : doc.lineAt(nodeRef.to).number + 1;
        for (let n = firstLine; n < markLine; n++) {
          ranges.push(Decoration.line({ class: `cm-lp-h${level}` }).range(doc.line(n).from));
        }
        if (mark) {
          const revealed = revealedLines(state, nodeRef.from, nodeRef.to);
          if (revealed) {
            ranges.push(Decoration.mark({ class: "cm-lp-headermark" }).range(mark.from, mark.to));
          } else {
            ranges.push(Decoration.line({ class: "cm-lp-setext-hidden" }).range(doc.line(markLine).from));
            ranges.push(Decoration.mark({ class: "cm-lp-headermark-hidden" }).range(mark.from, mark.to));
          }
        }
        return undefined;
      }
      if (name === "HorizontalRule") {
        if (revealedLines(state, nodeRef.from, nodeRef.to)) {
          ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(nodeRef.from, nodeRef.to));
        } else {
          ranges.push(Decoration.line({ class: "cm-lp-hr-line" }).range(doc.lineAt(nodeRef.from).from));
          ranges.push(Decoration.replace({ widget: horizontalRuleWidget }).range(nodeRef.from, nodeRef.to));
        }
        return false;
      }
      if (name === "Table" && config.documentMode) {
        const startLine = doc.lineAt(nodeRef.from);
        const lastLine = doc.lineAt(nodeRef.to);
        blockRanges.push({ from: startLine.from, to: lastLine.to });
        if (revealedLines(state, startLine.from, lastLine.to)) {
          for (let n = startLine.number; n <= lastLine.number; n++) {
            ranges.push(Decoration.line({ class: "cm-lp-table-source" }).range(doc.line(n).from));
          }
          return undefined;
        }
        const tableData = parseTableData(state, nodeRef.from, nodeRef.to);
        if (!tableData) return undefined;
        const to = lastLine.to < doc.length ? lastLine.to + 1 : doc.length;
        ranges.push(
          Decoration.replace({ widget: new TableWidget(tableData, state.readOnly), block: true }).range(startLine.from, to),
        );
        replacedRanges.push({ from: startLine.from, to });
        return false;
      }
      if (name === "TableDelimiter") {
        ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(nodeRef.from, nodeRef.to));
        return undefined;
      }
      if (name === "Blockquote") {
        const first = doc.lineAt(nodeRef.from).number;
        const last = doc.lineAt(nodeRef.to).number;
        for (let n = first; n <= last; n++) {
          quoteDepthByLine.set(n, (quoteDepthByLine.get(n) ?? 0) + 1);
        }
        return undefined;
      }
      if (name === "QuoteMark") {
        if (revealedLines(state, nodeRef.from, nodeRef.to)) {
          ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(nodeRef.from, nodeRef.to));
        } else {
          const after = doc.sliceString(nodeRef.to, nodeRef.to + 1) === " " ? nodeRef.to + 1 : nodeRef.to;
          ranges.push(Decoration.replace({}).range(nodeRef.from, after));
        }
        return undefined;
      }
      if (name === "ListMark") {
        const mark = doc.sliceString(nodeRef.from, nodeRef.to);
        const unordered = /^[-*+]$/.test(mark);
        if (unordered && !/^[ \t]$/.test(doc.sliceString(nodeRef.to, nodeRef.to + 1))) return undefined;
        const taskNode = nodeRef.node.parent?.name === "ListItem" ? nodeRef.node.parent.getChild("Task") : null;
        if (unordered && taskNode) {
          const taskMarker = taskNode.getChild("TaskMarker");
          if (taskMarker && !revealedSpan(state, nodeRef.from, taskMarker.to)) {
            const after = doc.sliceString(nodeRef.to, nodeRef.to + 1) === " " ? nodeRef.to + 1 : nodeRef.to;
            ranges.push(Decoration.replace({}).range(nodeRef.from, after));
          } else {
            ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(nodeRef.from, nodeRef.to));
          }
          return undefined;
        }
        ranges.push(
          unordered
            ? Decoration.replace({ widget: bulletWidget }).range(nodeRef.from, nodeRef.to)
            : Decoration.mark({ class: "cm-lp-listmark" }).range(nodeRef.from, nodeRef.to),
        );
        return undefined;
      }
      if (name === "TaskMarker") {
        const raw = doc.sliceString(nodeRef.from, nodeRef.to);
        const checked = raw.length >= 2 && (raw[1] === "x" || raw[1] === "X");
        if (revealedSpan(state, nodeRef.from, nodeRef.to)) {
          ranges.push(Decoration.mark({ class: "cm-lp-mark" }).range(nodeRef.from, nodeRef.to));
        } else {
          ranges.push(
            Decoration.replace({ widget: new TaskCheckboxWidget(checked, state.readOnly) }).range(nodeRef.from, nodeRef.to),
          );
        }
        return undefined;
      }
      if (name === "FencedCode" || name === "CodeBlock") {
        const first = doc.lineAt(nodeRef.from).number;
        const last = doc.lineAt(nodeRef.to).number;
        const fenced = name === "FencedCode";
        if (config.slots && state.readOnly) {
          const code = nodeRef.node.getChildren("CodeText").map((text) => doc.sliceString(text.from, text.to)).join("");
          const info = nodeRef.node.getChild("CodeInfo");
          const lang = info ? doc.sliceString(info.from, info.to).split(/\s/)[0] || null : null;
          const { from } = doc.line(first);
          const lastLine = doc.line(last);
          const to = last < doc.lines ? lastLine.to + 1 : lastLine.to;
          ranges.push(
            Decoration.replace({ widget: new CodeBlockWidget(code, lang, config.slots), block: true }).range(from, to),
          );
          replacedRanges.push({ from, to });
          blockRanges.push({ from, to: lastLine.to });
          return false;
        }
        const marks = fenced ? nodeRef.node.getChildren("CodeMark") : [];
        const closed = marks.length > 1;
        const codeLast = closed ? last - 1 : last;
        for (let n = first; n <= last; n++) {
          const lineFrom = doc.line(n).from;
          if (fenced && n === first) {
            ranges.push(Decoration.line({ class: "cm-lp-codeblock cm-lp-codeblock-top cm-lp-codehdr" }).range(lineFrom));
          } else if (closed && n === last) {
            ranges.push(Decoration.line({ class: "cm-lp-codefoot" }).range(lineFrom));
          } else {
            let className = "cm-lp-codeblock";
            if (!fenced && n === first) className += " cm-lp-codeblock-top";
            if (n === codeLast) className += " cm-lp-codeblock-bottom";
            ranges.push(Decoration.line({ class: className }).range(lineFrom));
          }
        }
        const revealed = revealedLines(state, nodeRef.from, nodeRef.to);
        const info = fenced ? nodeRef.node.getChild("CodeInfo") : null;
        if (info) ranges.push(Decoration.mark({ class: "cm-lp-code-lang" }).range(info.from, info.to));
        if (marks[0]) {
          ranges.push(
            Decoration.mark({ class: revealed ? "cm-lp-fencemark" : "cm-lp-fencemark-hidden" }).range(marks[0].from, marks[0].to),
          );
        }
        const close = marks.at(-1);
        if (closed && close) {
          const className = revealed ? "cm-lp-fencemark-foot cm-lp-fencemark-foot-shown" : "cm-lp-fencemark-foot";
          ranges.push(Decoration.mark({ class: className }).range(close.from, close.to));
        }
        return false;
      }
      return undefined;
    },
  });

  for (const [lineNum, depth] of quoteDepthByLine) {
    const clamped = Math.min(depth, 4);
    const cls = clamped > 1 ? `cm-lp-quote cm-lp-quote-d${clamped}` : "cm-lp-quote";
    ranges.push(Decoration.line({ class: cls }).range(doc.line(lineNum).from));
  }

  for (const { from, to } of softBreaks) {
    if (overlapsAny(from, to, replacedRanges) || overlapsAny(from, to, mathTokens)) continue;
    ranges.push(Decoration.replace({ widget: softBreakWidget }).range(from, to));
  }
}

const TEX_TOKEN = /\\[a-zA-Z]+|\\.|[{}]|\$\$?/g;

function highlightTex(source: string, offset: number, ranges: Range<Decoration>[]): void {
  for (const match of source.matchAll(TEX_TOKEN)) {
    const start = offset + match.index;
    const className = match[0].startsWith("$") ? "cm-tex-dollar" : match[0].startsWith("\\") ? "cm-tex-cmd" : "cm-tex-brace";
    ranges.push(Decoration.mark({ class: className }).range(start, start + match[0].length));
  }
}

function overlapsAny(from: number, to: number, spans: BlockRange[]): boolean {
  return spans.some((span) => from < span.to && to > span.from);
}

function collectMath(
  state: EditorState,
  tree: Tree,
  tokens: MathToken[],
  ranges: Range<Decoration>[],
  replacedRanges: BlockRange[],
  blockRanges: BlockRange[],
): void {
  const { doc } = state;
  for (const token of tokens) {
    if (inCode(tree, token.from) || overlapsAny(token.from, token.to, replacedRanges)) continue;
    if (token.block) {
      const startLine = doc.lineAt(token.from);
      const lastLine = doc.lineAt(token.to);
      blockRanges.push({ from: startLine.from, to: lastLine.to });
      if (revealedLines(state, startLine.from, lastLine.to)) {
        for (let n = startLine.number; n <= lastLine.number; n++) {
          ranges.push(Decoration.line({ class: "cm-lp-math-source" }).range(doc.line(n).from));
        }
        highlightTex(doc.sliceString(token.from, token.to), token.from, ranges);
        continue;
      }
      // A block replacement must cover the trailing line break, or vertical
      // cursor motion skips the following line.
      const to = lastLine.to < doc.length ? lastLine.to + 1 : doc.length;
      ranges.push(
        Decoration.replace({ widget: new KatexWidget(token.latex, true), block: true }).range(startLine.from, to),
      );
    } else if (revealedSpan(state, token.from, token.to)) {
      ranges.push(Decoration.mark({ class: "cm-lp-math-source" }).range(token.from, token.to));
      highlightTex(doc.sliceString(token.from, token.to), token.from, ranges);
    } else {
      ranges.push(Decoration.replace({ widget: new KatexWidget(token.latex, false) }).range(token.from, token.to));
    }
  }
}

interface PreviewState {
  decorations: DecorationSet;
  tokens: MathToken[];
  blocks: BlockRange[];
}

function buildPreviewState(state: EditorState, reuseTokens: MathToken[] | null): PreviewState {
  const tree = syntaxTree(state);
  const docText = state.doc.toString();
  const tokens = reuseTokens ?? findMathTokens(docText);
  const config = state.facet(livePreviewConfig);
  const frontmatterEnd = config.documentMode ? findFrontmatterEnd(docText) : null;
  const ranges: Range<Decoration>[] = [];
  const replacedRanges: BlockRange[] = [];
  const blocks: BlockRange[] = [];
  collectFormatting(state, tree, ranges, frontmatterEnd, replacedRanges, blocks, tokens);
  collectMath(state, tree, tokens, ranges, replacedRanges, blocks);
  return { decorations: Decoration.set(ranges, true), tokens, blocks };
}

const decorationField = StateField.define<PreviewState>({
  create: (state) => buildPreviewState(state, null),
  update: (previous, transaction) =>
    revealChanged(transaction) || syntaxTree(transaction.state) !== syntaxTree(transaction.startState)
      ? buildPreviewState(transaction.state, transaction.docChanged ? null : previous.tokens)
      : previous,
  provide: (field) => EditorView.decorations.from(field, (value) => value.decorations),
});

const BOX_BORDER = "1px solid var(--border-variant)";

const livePreviewTheme = EditorView.theme({
  ".cm-math-inline": { cursor: "pointer" },
  // Padding, not margin: CodeMirror measures block widgets by their border box.
  ".cm-math-block": { cursor: "pointer", display: "block", textAlign: "center", padding: "0.4em 0" },
  ".cm-lp-mark": { color: "var(--muted)" },
  ".cm-lp-strong": { fontWeight: "600" },
  ".cm-lp-em": { fontStyle: "italic" },
  ".cm-lp-strike": { textDecoration: "line-through" },
  ".cm-lp-code": {
    fontFamily: "var(--mono)",
    fontSize: "0.875em",
    backgroundColor: "var(--surface)",
    border: BOX_BORDER,
    borderRadius: "4px",
    padding: "0.1em 0.3em",
  },
  ".cm-lp-codeblock": {
    fontFamily: "var(--mono)",
    fontSize: "13px",
    backgroundColor: "var(--surface)",
    borderLeft: BOX_BORDER,
    borderRight: BOX_BORDER,
    padding: "0 0.75rem",
  },
  ".cm-lp-codeblock-top": {
    borderTop: BOX_BORDER,
    borderTopLeftRadius: "8px",
    borderTopRightRadius: "8px",
  },
  ".cm-lp-codeblock-bottom": {
    borderBottom: BOX_BORDER,
    borderBottomLeftRadius: "8px",
    borderBottomRightRadius: "8px",
    paddingBottom: "0.25rem",
  },
  ".cm-lp-codehdr": { paddingTop: "0.125rem", paddingBottom: "0.125rem", borderBottom: BOX_BORDER },
  ".cm-lp-code-lang": { color: "var(--subtext)", fontSize: "0.85em" },
  ".cm-lp-codefoot": { fontFamily: "var(--mono)", fontSize: "13px", lineHeight: "0.85rem", padding: "0 0 0 0.75rem" },
  ".cm-lp-fencemark": { color: "var(--muted)", fontSize: "0.85em", verticalAlign: "middle" },
  ".cm-lp-fencemark-hidden": { fontSize: "0" },
  ".cm-lp-fencemark-foot": { color: "var(--muted)", fontSize: "0.85em", opacity: "0" },
  ".cm-lp-fencemark-foot-shown": { opacity: "1" },
  ".cm-lp-math-source": { fontFamily: "var(--mono)", fontSize: "0.9em" },
  ".cm-tex-dollar": { color: "var(--syntax-red)" },
  ".cm-tex-cmd": { color: "var(--syntax-purple)" },
  ".cm-tex-brace": { color: "var(--syntax-text)" },
  ".cm-lp-quote": { borderLeft: "3px solid var(--border)", paddingLeft: "0.75rem", color: "var(--subtext)" },
  ".cm-lp-quote-d2": { marginLeft: "0.75rem" },
  ".cm-lp-quote-d3": { marginLeft: "1.5rem" },
  ".cm-lp-quote-d4": { marginLeft: "2.25rem" },
  ".cm-lp-bullet, .cm-lp-listmark": { color: "var(--subtext)" },
  ".cm-lp-checkbox": {
    marginRight: "0.45rem",
    verticalAlign: "middle",
    accentColor: "var(--accent-blue)",
    cursor: "pointer",
  },
  ".cm-lp-checkbox:disabled": { cursor: "default" },
  ".cm-lp-link": {
    color: "var(--accent-blue-strong)",
    textDecoration: "underline",
    textDecorationColor: "var(--link-underline)",
    textUnderlineOffset: "2px",
    cursor: "pointer",
  },
  ".cm-lp-url": { color: "var(--muted)", fontFamily: "var(--mono)", fontSize: "0.9em" },
  ".cm-lp-headermark, .cm-lp-headermark-hidden": { color: "var(--muted)", fontWeight: "400", lineHeight: "0" },
  ".cm-lp-headermark-hidden": { fontSize: "0" },
  ".cm-lp-setext-hidden": { lineHeight: "0", height: "0", overflow: "hidden" },
  ".cm-lp-hr-line": { padding: "0.5rem 0" },
  ".cm-lp-hr": {
    border: "0",
    borderTop: "1px solid var(--border)",
    margin: "0",
    display: "block",
    width: "100%",
  },
  ".cm-lp-table-wrap": {
    display: "block",
    maxWidth: "100%",
    overflowX: "auto",
    padding: "0.5rem 0",
  },
  ".cm-lp-table": {
    borderCollapse: "collapse",
    fontSize: "0.875rem",
    border: "1px solid var(--border)",
    borderRadius: "6px",
    width: "max-content",
    minWidth: "100%",
  },
  ".cm-lp-table th, .cm-lp-table td": {
    borderBottom: "1px solid var(--border-variant)",
    padding: "0.5rem 0.875rem",
    textAlign: "start",
    color: "var(--text)",
    verticalAlign: "top",
  },
  ".cm-lp-table thead th": {
    backgroundColor: "var(--surface)",
    fontWeight: "600",
    borderBottom: "1px solid var(--border)",
  },
  ".cm-lp-table tbody tr:last-child td": { borderBottom: "0" },
  ".cm-lp-table tbody tr:hover td": { backgroundColor: "var(--surface)" },
  ".cm-lp-table-source": { fontFamily: "var(--mono)", fontSize: "0.875em" },
  ".cm-lp-figure": {
    margin: "0",
    padding: "0.5rem 0",
    display: "inline-block",
    maxWidth: "100%",
  },
  ".cm-lp-figure-block": { display: "block" },
  ".cm-lp-img": {
    maxWidth: "100%",
    height: "auto",
    display: "block",
    border: "1px solid var(--border)",
    borderRadius: "6px",
  },
  ".cm-lp-figcaption": {
    marginTop: "0.35rem",
    textAlign: "center",
    fontSize: "0.875rem",
    color: "var(--subtext)",
  },
  ".cm-lp-frontmatter": {
    fontFamily: "var(--mono)",
    fontSize: "0.8125rem",
    color: "var(--muted)",
    backgroundColor: "var(--surface)",
    borderLeft: "2px solid var(--border)",
    padding: "0 0.75rem",
  },
  ".cm-lp-frontmatter-top": {
    paddingTop: "0.35rem",
    borderTopLeftRadius: "4px",
    borderTopRightRadius: "4px",
  },
  ".cm-lp-frontmatter-bottom": {
    paddingBottom: "0.35rem",
    borderBottomLeftRadius: "4px",
    borderBottomRightRadius: "4px",
  },
  ".cm-lp-frontmatter-delim": { color: "var(--muted)", opacity: "0.6" },
  ".cm-lp-frontmatter-source": {
    fontFamily: "var(--mono)",
    fontSize: "0.875em",
    color: "var(--subtext)",
  },
  ".cm-lp-h1": { fontSize: "1.375em", fontWeight: "600" },
  ".cm-lp-h2": { fontSize: "1.25em", fontWeight: "600" },
  ".cm-lp-h3": { fontSize: "1.125em", fontWeight: "600" },
  ".cm-lp-h4, .cm-lp-h5, .cm-lp-h6": { fontWeight: "600" },
});

const CODE_BOX = {
  border: BOX_BORDER,
  borderRadius: "8px",
  backgroundColor: "var(--surface)",
  fontFamily: "var(--mono)",
  fontSize: "13px",
};

const documentPreviewTheme = EditorView.theme({
  ".cm-lp-code-reader": { padding: "0.375rem 0" },
  ".cm-lp-code-box": { position: "relative", ...CODE_BOX },
  ".cm-lp-code-reader .md-code pre": CODE_BOX,
  ".cm-lp-code-copy": { position: "absolute", top: "0.25rem", insetInlineEnd: "0.25rem" },
  ".cm-lp-code-head": {
    display: "flex",
    alignItems: "center",
    justifyContent: "space-between",
    padding: "0.125rem 0.25rem 0.125rem 0.75rem",
    borderBottom: BOX_BORDER,
    color: "var(--subtext)",
  },
  ".cm-lp-code-reader pre": {
    margin: "0",
    padding: "0.25rem 0.75rem",
    overflowX: "auto",
    font: "inherit",
    lineHeight: "inherit",
  },
  ".cm-lp-code-reader code": { font: "inherit" },
  ".cm-lp-code-copy + pre": { minHeight: "2.25rem", paddingInlineEnd: "2.5rem" },
  ".cm-lp-file .file-chip": {
    display: "inline-flex",
    alignItems: "center",
    gap: "0.25rem",
    font: "inherit",
    color: "var(--accent-blue-strong)",
    background: "transparent",
    border: "0",
    padding: "0",
    cursor: "pointer",
  },
  ".cm-lp-file .file-chip svg": { flex: "none" },
  ".cm-lp-file .file-chip-label": {
    textDecoration: "underline",
    textDecorationColor: "var(--link-underline)",
    textUnderlineOffset: "2px",
  },
  ".cm-lp-file .file-chip:hover .file-chip-label, .cm-lp-file .file-chip:focus-visible .file-chip-label": {
    textDecorationColor: "currentColor",
  },
  ".cm-lp-h1": { fontSize: "1.875em", lineHeight: "1.25", paddingTop: "0.5em", paddingBottom: "0.2em", fontWeight: "600" },
  ".cm-lp-h2": { fontSize: "1.5em", lineHeight: "1.3", paddingTop: "0.45em", paddingBottom: "0.15em", fontWeight: "600" },
  ".cm-lp-h3": { fontSize: "1.25em", lineHeight: "1.35", paddingTop: "0.35em", paddingBottom: "0.1em", fontWeight: "600" },
  ".cm-lp-h4": { fontSize: "1.1em", lineHeight: "1.4", paddingTop: "0.25em", fontWeight: "600" },
  ".cm-lp-h5": { fontSize: "1em", fontWeight: "600" },
  ".cm-lp-h6": { fontSize: "0.95em", fontWeight: "600", color: "var(--subtext)" },
});

function stepIntoBlock(view: EditorView, forward: boolean): boolean {
  const { state } = view;
  if (state.readOnly) return false;
  const cursor = state.selection.main;
  if (!cursor.empty) return false;
  const landing = view.moveVertically(cursor, forward).head;
  if (landing === cursor.head) return false;
  const low = Math.min(cursor.head, landing);
  const high = Math.max(cursor.head, landing);
  for (const { from, to } of state.field(decorationField).blocks) {
    const crosses = low <= to && high >= from && (cursor.head < from || cursor.head > to);
    if (!crosses || revealedLines(state, from, to)) continue;
    view.dispatch({ selection: { anchor: forward ? from : to }, scrollIntoView: true });
    return true;
  }
  return false;
}

function enclosingCodeBlock(state: EditorState, pos: number): SyntaxNode | null {
  for (let node: SyntaxNode | null = syntaxTree(state).resolveInner(pos, -1); node; node = node.parent) {
    if (node.name === "FencedCode" || node.name === "CodeBlock") return node;
  }
  return null;
}

function inListItem(state: EditorState, pos: number): boolean {
  for (let node: SyntaxNode | null = syntaxTree(state).resolveInner(pos, -1); node; node = node.parent) {
    if (node.name === "ListItem") return true;
  }
  const lineText = state.doc.lineAt(pos).text;
  return /^\s*(?:[-*+]|\d+[.)])\s/.test(lineText);
}

function documentTab(view: EditorView): boolean {
  if (view.state.readOnly) return false;
  const pos = view.state.selection.main.from;
  if (enclosingCodeBlock(view.state, pos)) return insertTab(view);
  if (inListItem(view.state, pos)) return indentMore(view);
  return false;
}

function documentShiftTab(view: EditorView): boolean {
  if (view.state.readOnly) return false;
  if (inListItem(view.state, view.state.selection.main.from)) return indentLess(view);
  return false;
}

function autoCloseFence(view: EditorView): boolean {
  const { state } = view;
  const cursor = state.selection.main;
  if (!cursor.empty) return false;
  const node = enclosingCodeBlock(state, cursor.head);
  if (node?.name !== "FencedCode") return false;
  const pos = cursor.head;
  const onOpenLine = state.doc.lineAt(pos).number === state.doc.lineAt(node.from).number;
  const closed = node.getChildren("CodeMark").length > 1;
  if (!onOpenLine || closed || state.sliceDoc(pos, node.to).trim() !== "") return false;
  view.dispatch({
    changes: { from: pos, insert: "\n\n```" },
    selection: { anchor: pos + 1 },
    scrollIntoView: true,
    userEvent: "input",
  });
  return true;
}

function codeBlockEnter(view: EditorView): boolean {
  if (autoCloseFence(view)) return true;
  const { state } = view;
  if (!enclosingCodeBlock(state, state.selection.main.from)) return false;
  view.dispatch({ ...state.replaceSelection("\n"), scrollIntoView: true, userEvent: "input" });
  return true;
}

function toggleInlineMark(view: EditorView, mark: string): boolean {
  const { state } = view;
  if (state.readOnly) return false;
  const len = mark.length;
  const transaction = state.changeByRange((range) => {
    const before = state.sliceDoc(Math.max(0, range.from - len), range.from);
    const after = state.sliceDoc(range.to, Math.min(state.doc.length, range.to + len));
    if (before === mark && after === mark) {
      return {
        changes: [{ from: range.from - len, to: range.from }, { from: range.to, to: range.to + len }],
        range: EditorSelection.range(range.from - len, range.to - len),
      };
    }
    return {
      changes: [{ from: range.from, insert: mark }, { from: range.to, insert: mark }],
      range: EditorSelection.range(range.from + len, range.to + len),
    };
  });
  view.dispatch(state.update(transaction, { scrollIntoView: true, userEvent: "input" }));
  return true;
}

const codeHighlightStyle = HighlightStyle.define([
  { tag: [t.comment, t.lineComment, t.blockComment, t.docString], color: "var(--syntax-comment)", fontStyle: "italic" },
  {
    tag: [t.keyword, t.controlKeyword, t.operatorKeyword, t.definitionKeyword, t.moduleKeyword, t.self],
    color: "var(--syntax-purple)",
  },
  { tag: [t.function(t.variableName), t.function(t.propertyName)], color: "var(--syntax-blue)" },
  { tag: [t.string, t.special(t.string), t.regexp, t.character, t.escape], color: "var(--syntax-green)" },
  { tag: [t.number, t.integer, t.float, t.bool, t.atom, t.null], color: "var(--syntax-orange)" },
  { tag: [t.className, t.typeName, t.namespace], color: "var(--syntax-yellow)" },
  {
    tag: [t.operator, t.derefOperator, t.compareOperator, t.arithmeticOperator, t.logicOperator],
    color: "var(--syntax-cyan)",
  },
  {
    tag: [t.punctuation, t.separator, t.bracket, t.squareBracket, t.paren, t.brace, t.angleBracket],
    color: "var(--syntax-text)",
  },
]);

export const livePreview: Extension = [
  pointerSelection,
  decorationField,
  Prec.highest(keymap.of([
    { key: "Enter", run: codeBlockEnter },
    { key: "Shift-Enter", run: (view) => autoCloseFence(view) || insertNewlineContinueMarkup(view) },
  ])),
  Prec.high(keymap.of([
    { key: "ArrowDown", run: (view) => stepIntoBlock(view, true) },
    { key: "ArrowUp", run: (view) => stepIntoBlock(view, false) },
    { key: "Mod-b", run: (view) => toggleInlineMark(view, "**") },
    { key: "Mod-i", run: (view) => toggleInlineMark(view, "*") },
  ])),
  syntaxHighlighting(codeHighlightStyle),
  livePreviewTheme,
];

const documentLinkHandler = EditorView.domEventHandlers({
  click(event, view) {
    const target = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-lp-href]") : null;
    if (!target) return false;
    const href = target.getAttribute("data-lp-href");
    if (!href) return false;
    if (!view.state.readOnly && !event.metaKey && !event.ctrlKey) return false;
    event.preventDefault();
    event.stopPropagation();
    view.state.facet(livePreviewConfig).onOpenLink?.(href);
    return true;
  },
});

export function documentLivePreview(options: DocumentLivePreviewOptions): Extension {
  return [
    livePreviewConfig.of({ documentMode: true, ...options }),
    editorFocused,
    EditorView.focusChangeEffect.of((_state, focusing) => setEditorFocused.of(focusing)),
    pointerSelection,
    decorationField,
    documentLinkHandler,
    Prec.highest(keymap.of([
      {
        key: "Enter",
        run: (view) => {
          if (view.state.readOnly) return false;
          return autoCloseFence(view) || insertNewlineContinueMarkup(view) || insertNewlineAndIndent(view);
        },
      },
      { key: "Tab", run: documentTab },
      { key: "Shift-Tab", run: documentShiftTab },
    ])),
    Prec.high(keymap.of([
      { key: "ArrowDown", run: (view) => stepIntoBlock(view, true) },
      { key: "ArrowUp", run: (view) => stepIntoBlock(view, false) },
      { key: "Mod-b", run: (view) => toggleInlineMark(view, "**") },
      { key: "Mod-i", run: (view) => toggleInlineMark(view, "*") },
      { key: "Mod-e", run: (view) => toggleInlineMark(view, "`") },
      { key: "Mod-Shift-x", run: (view) => toggleInlineMark(view, "~~") },
    ])),
    syntaxHighlighting(codeHighlightStyle),
    livePreviewTheme,
    documentPreviewTheme,
  ];
}
