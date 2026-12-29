import { markdownLanguage } from "@codemirror/lang-markdown";
import type { EditorState, Line } from "@codemirror/state";
import { WidgetType, type EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import katex from "katex";
import { healKatexSource } from "./katexHealing";
import { DELIMITED, livePreviewConfig, type LivePreviewSlots } from "./livePreviewState";
import type { ImageCandidate } from "./markdownTarget";
import { findMathTokens, isEscaped } from "./mathTokens";

export class KatexWidget extends WidgetType {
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

export const bulletWidget = new BulletWidget();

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

export function parseTableData(state: EditorState, from: number, to: number): TableData | null {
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

export class TableWidget extends WidgetType {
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

export class TaskCheckboxWidget extends WidgetType {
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

export class ImageWidget extends WidgetType {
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

export class CodeBlockWidget extends WidgetType {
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

export class FileLinkWidget extends WidgetType {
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

export const softBreakWidget = new SoftBreakWidget();

export class NetworkImageLinkWidget extends WidgetType {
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

export const horizontalRuleWidget = new HorizontalRuleWidget();
