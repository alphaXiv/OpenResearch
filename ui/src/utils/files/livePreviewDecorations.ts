import { syntaxTree } from "@codemirror/language";
import { StateField, type EditorState, type Range } from "@codemirror/state";
import { Decoration, EditorView, type DecorationSet } from "@codemirror/view";
import type { SyntaxNode, Tree } from "@lezer/common";
import { DELIMITED, LINK_CLASS_NAME, livePreviewConfig, revealChanged, revealedLines, revealedSpan } from "./livePreviewState";
import { parseTableData, TableWidget } from "./livePreviewTable";
import {
  bulletWidget,
  CodeBlockWidget,
  FileLinkWidget,
  horizontalRuleWidget,
  ImageWidget,
  KatexWidget,
  NetworkImageLinkWidget,
  softBreakWidget,
  TaskCheckboxWidget,
} from "./livePreviewWidgets";
import { isFileHref, isNetworkImage, splitLineSuffix } from "./markdownTarget";
import { findMathTokens, type MathToken } from "./mathTokens";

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
    ? Decoration.mark({ class: "text-muted" })
    : Decoration.replace({});
  if (open) ranges.push(decoration.range(open.from, open.to));
  if (close && close !== open) ranges.push(decoration.range(close.from, close.to));
}

function linkMark(state: EditorState, href: string, title: string): Decoration {
  const anchor = state.readOnly && state.facet(livePreviewConfig).documentMode && /^(?:https?|mailto):/i.test(href.trim());
  return Decoration.mark({
    class: LINK_CLASS_NAME,
    ...(anchor ? { tagName: "a" } : {}),
    attributes: { "data-lp-href": href, title, ...(anchor ? { href } : {}) },
  });
}

interface BlockRange {
  from: number;
  to: number;
}

function findFrontmatterEnd(docText: string): number | null {
  const match = /^---\n(?:[\s\S]*?\n)?---(?=\n|$)/.exec(docText);
  return match ? match[0].length : null;
}

const CODE_LINE_CLASS_NAME = "border-x border-border-variant bg-surface px-3! font-mono text-menu/[inherit]";
const HEADING_MARK_CLASS_NAME = "leading-0 font-normal text-muted";
const HIDDEN_HEADING_MARK_CLASS_NAME = `cm-lp-headermark-hidden text-collapsed ${HEADING_MARK_CLASS_NAME}`;
const QUOTE_INDENT_CLASS_NAMES = ["", "ml-3", "ml-6", "ml-9"];
const DRAFT_HEADING_CLASS_NAMES = [
  "text-heading-1 font-semibold",
  "text-heading-2 font-semibold",
  "text-heading-3 font-semibold",
  "font-semibold",
  "font-semibold",
  "font-semibold",
];
const DOCUMENT_HEADING_CLASS_NAMES = [
  "pt-[0.5em]! pb-[0.2em]! text-heading-1/[1.25] font-semibold",
  "pt-[0.45em]! pb-[0.15em]! text-heading-2/[1.3] font-semibold",
  "pt-[0.35em]! pb-[0.1em]! text-heading-3/[1.35] font-semibold",
  "pt-[0.25em]! text-heading-4/[1.4] font-semibold",
  "font-semibold",
  "text-heading-6 font-semibold text-subtext",
];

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
  const headingClassNames = config.documentMode ? DOCUMENT_HEADING_CLASS_NAMES : DRAFT_HEADING_CLASS_NAMES;
  const quoteDepthByLine = new Map<number, number>();
  const softBreaks: BlockRange[] = [];

  if (frontmatterEnd !== null) {
    const lastFmLine = doc.lineAt(frontmatterEnd).number;
    const revealed = revealedLines(state, 0, frontmatterEnd);
    for (let n = 1; n <= lastFmLine; n++) {
      const line = doc.line(n);
      if (revealed) {
        ranges.push(Decoration.line({ class: "font-mono text-code text-subtext" }).range(line.from));
      } else {
        let cls = "border-l-2 border-l-border bg-surface px-3! font-mono text-menu/[inherit] text-muted";
        if (n === 1) cls += " rounded-t-xs pt-[0.35rem]!";
        if (n === lastFmLine) cls += " rounded-b-xs pb-[0.35rem]!";
        if (n === 1 || n === lastFmLine) cls += " opacity-60";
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
            ranges.push(Decoration.mark({ class: "text-muted" }).range(nodeRef.from, nodeRef.from + 1));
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
            ranges.push(Decoration.mark({ class: "text-muted" }).range(mark.from, mark.to));
          }
          ranges.push(Decoration.mark({ class: "font-mono text-code-source text-muted" }).range(urlNode.from, urlNode.to));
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
            ranges.push(Decoration.mark({ class: "text-muted" }).range(mark.from, mark.to));
          }
          ranges.push(Decoration.mark({ class: "font-mono text-code-source text-muted" }).range(urlNode.from, urlNode.to));
          if (titleNode) ranges.push(Decoration.mark({ class: "text-muted" }).range(titleNode.from, titleNode.to));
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
            (revealed ? Decoration.mark({ class: "text-muted" }) : Decoration.replace({})).range(mark.from, mark.to),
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
        ranges.push(Decoration.line({ class: headingClassNames[Number(level) - 1] }).range(doc.lineAt(nodeRef.from).from));
        const marks = nodeRef.node.getChildren("HeaderMark");
        const mark = marks.at(0);
        if (!mark) return undefined;
        const end = doc.sliceString(mark.to, mark.to + 1) === " " ? mark.to + 1 : mark.to;
        // Collapsed rather than replaced: a replace widget measures on a different
        // baseline, so toggling it would shift the heading vertically.
        const revealed = revealedLines(state, nodeRef.from, nodeRef.to);
        ranges.push(
          Decoration.mark({ class: revealed ? HEADING_MARK_CLASS_NAME : HIDDEN_HEADING_MARK_CLASS_NAME }).range(mark.from, end),
        );
        if (marks.length > 1) {
          const trailing = marks[marks.length - 1];
          const trailingStart = doc.sliceString(trailing.from - 1, trailing.from) === " " ? trailing.from - 1 : trailing.from;
          ranges.push(
            Decoration.mark({ class: revealed ? HEADING_MARK_CLASS_NAME : HIDDEN_HEADING_MARK_CLASS_NAME }).range(trailingStart, trailing.to),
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
          ranges.push(Decoration.line({ class: headingClassNames[Number(level) - 1] }).range(doc.line(n).from));
        }
        if (mark) {
          const revealed = revealedLines(state, nodeRef.from, nodeRef.to);
          if (revealed) {
            ranges.push(Decoration.mark({ class: HEADING_MARK_CLASS_NAME }).range(mark.from, mark.to));
          } else {
            ranges.push(Decoration.line({ class: "h-0 overflow-hidden leading-0" }).range(doc.line(markLine).from));
            ranges.push(Decoration.mark({ class: HIDDEN_HEADING_MARK_CLASS_NAME }).range(mark.from, mark.to));
          }
        }
        return undefined;
      }
      if (name === "HorizontalRule") {
        if (revealedLines(state, nodeRef.from, nodeRef.to)) {
          ranges.push(Decoration.mark({ class: "text-muted" }).range(nodeRef.from, nodeRef.to));
        } else {
          ranges.push(Decoration.line({ class: "py-2!" }).range(doc.lineAt(nodeRef.from).from));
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
            ranges.push(Decoration.line({ class: "font-mono text-code" }).range(doc.line(n).from));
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
        ranges.push(Decoration.mark({ class: "text-muted" }).range(nodeRef.from, nodeRef.to));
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
          ranges.push(Decoration.mark({ class: "text-muted" }).range(nodeRef.from, nodeRef.to));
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
            ranges.push(Decoration.mark({ class: "text-muted" }).range(nodeRef.from, nodeRef.to));
          }
          return undefined;
        }
        ranges.push(
          unordered
            ? Decoration.replace({ widget: bulletWidget }).range(nodeRef.from, nodeRef.to)
            : Decoration.mark({ class: "text-subtext" }).range(nodeRef.from, nodeRef.to),
        );
        return undefined;
      }
      if (name === "TaskMarker") {
        const raw = doc.sliceString(nodeRef.from, nodeRef.to);
        const checked = raw.length >= 2 && (raw[1] === "x" || raw[1] === "X");
        if (revealedSpan(state, nodeRef.from, nodeRef.to)) {
          ranges.push(Decoration.mark({ class: "text-muted" }).range(nodeRef.from, nodeRef.to));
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
            ranges.push(Decoration.line({ class: `${CODE_LINE_CLASS_NAME} rounded-t-md border-y py-0.5!` }).range(lineFrom));
          } else if (closed && n === last) {
            ranges.push(Decoration.line({ class: "pl-3! font-mono text-menu leading-[0.85rem]" }).range(lineFrom));
          } else {
            let className = CODE_LINE_CLASS_NAME;
            if (!fenced && n === first) className += " rounded-t-md border-t";
            if (n === codeLast) className += " rounded-b-md border-b pb-1!";
            ranges.push(Decoration.line({ class: className }).range(lineFrom));
          }
        }
        const revealed = revealedLines(state, nodeRef.from, nodeRef.to);
        const info = fenced ? nodeRef.node.getChild("CodeInfo") : null;
        if (info) ranges.push(Decoration.mark({ class: "text-code-mark text-subtext" }).range(info.from, info.to));
        if (marks[0]) {
          ranges.push(
            Decoration.mark({ class: revealed ? "align-middle text-code-mark text-muted" : "text-collapsed" }).range(marks[0].from, marks[0].to),
          );
        }
        const close = marks.at(-1);
        if (closed && close) {
          const className = `text-code-mark text-muted ${revealed ? "" : "opacity-0"}`;
          ranges.push(Decoration.mark({ class: className }).range(close.from, close.to));
        }
        return false;
      }
      return undefined;
    },
  });

  for (const [lineNum, depth] of quoteDepthByLine) {
    const clamped = Math.min(depth, 4);
    const cls = `border-l-[3px] border-l-border pl-3! text-subtext ${QUOTE_INDENT_CLASS_NAMES[clamped - 1]}`;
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
    const className = match[0].startsWith("$") ? "text-syntax-red" : match[0].startsWith("\\") ? "text-syntax-purple" : "text-syntax-text";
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
          ranges.push(Decoration.line({ class: "font-mono text-code-source" }).range(doc.line(n).from));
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
      ranges.push(Decoration.mark({ class: "font-mono text-code-source" }).range(token.from, token.to));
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

export const decorationField = StateField.define<PreviewState>({
  create: (state) => buildPreviewState(state, null),
  update: (previous, transaction) =>
    revealChanged(transaction) || syntaxTree(transaction.state) !== syntaxTree(transaction.startState)
      ? buildPreviewState(transaction.state, transaction.docChanged ? null : previous.tokens)
      : previous,
  provide: (field) => EditorView.decorations.from(field, (value) => value.decorations),
});
