import { markdownLanguage } from "@codemirror/lang-markdown";
import type { EditorState, Line } from "@codemirror/state";
import { WidgetType, type EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import { renderHealedKatex } from "./katexHealing";
import { DELIMITED, INLINE_CODE_CLASS_NAME, isSafeLinkHref, LINK_CLASS_NAME, livePreviewConfig } from "./livePreviewState";
import { findMathTokens, isEscaped } from "./mathTokens";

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
    span.className = "cm-math-inline cursor-pointer";
    renderHealedKatex(token.latex, span, false);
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
        code.className = INLINE_CODE_CLASS_NAME;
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
          anchor.className = LINK_CLASS_NAME;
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
        anchor.className = LINK_CLASS_NAME;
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
    wrap.className = "block max-w-full overflow-x-auto py-2";
    const table = document.createElement("table");
    table.className = "cm-lp-table w-max min-w-full border-collapse rounded-sm border border-border text-sm/[inherit]";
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
    const appendCell = (row: HTMLTableRowElement, tag: "th" | "td", className: string, index: number, cell?: TableCellData) => {
      const element = document.createElement(tag);
      element.className = `border-b px-3.5 py-2 text-start align-top text-text ${className}`;
      element.dir = "auto";
      const align = this.data.alignments[index];
      if (align) element.style.textAlign = align;
      if (cell) {
        renderInlineMarkdown(cell.text, element, onOpenLink, isReadOnly);
        attachCellClick(element, cell);
      }
      row.append(element);
    };
    const thead = document.createElement("thead");
    const headRow = document.createElement("tr");
    for (let i = 0; i < columnCount; i++) appendCell(headRow, "th", "border-b-border bg-surface font-semibold", i, this.data.header.at(i));
    thead.append(headRow);
    table.append(thead);

    const tbody = document.createElement("tbody");
    for (const cells of this.data.rows) {
      const row = document.createElement("tr");
      row.className = "hover:*:bg-surface last:*:border-b-0";
      for (let i = 0; i < columnCount; i++) appendCell(row, "td", "border-b-border-variant", i, cells.at(i));
      tbody.append(row);
    }
    table.append(tbody);
    wrap.append(table);
    return wrap;
  }

  override ignoreEvent() {
    return true;
  }
}
