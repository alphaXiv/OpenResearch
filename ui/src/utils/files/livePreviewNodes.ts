import type { EditorState, Range } from "@codemirror/state";
import { Decoration } from "@codemirror/view";
import type { SyntaxNode, Tree } from "@lezer/common";
import { linkAttributes } from "./livePreviewLink";
import { DELIMITED, revealedLines, revealedSpan, type LivePreviewConfig } from "./livePreviewState";
import { parseTableData, TableWidget } from "./livePreviewTable";
import {
  bulletWidget,
  CodeBlockWidget,
  FileLinkWidget,
  horizontalRuleWidget,
  ImageWidget,
  NetworkImageLinkWidget,
  TaskCheckboxWidget,
} from "./livePreviewWidgets";
import { isFileHref, isNetworkImage, splitLineSuffix } from "./markdownTarget";
import type { MathToken } from "./mathTokens";

export interface TextRange {
  from: number;
  to: number;
}

export interface PreviewBuild {
  state: EditorState;
  tree: Tree;
  config: LivePreviewConfig;
  mathTokens: MathToken[];
  ranges: Range<Decoration>[];
  replaced: TextRange[];
  blocks: TextRange[];
  softBreaks: TextRange[];
  quoteDepthByLine: Map<number, number>;
}

type NodeDecorator = ((build: PreviewBuild, node: SyntaxNode) => void) | ((build: PreviewBuild, node: SyntaxNode) => boolean);

const hidden = Decoration.replace({});
const mutedMark = Decoration.mark({ class: "text-muted" });
const urlMark = Decoration.mark({ class: "font-mono text-code-source text-muted" });
const headingMark = Decoration.mark({ class: "leading-0 font-normal text-muted" });
// Collapsed rather than replaced: a replace widget measures on a different
// baseline, so toggling it would shift the heading vertically.
const hiddenHeadingMark = Decoration.mark({
  class: "cm-lp-headermark-hidden text-collapsed leading-0 font-normal text-muted",
});

const draftHeadingLines = [
  "text-heading-1 font-semibold",
  "text-heading-2 font-semibold",
  "text-heading-3 font-semibold",
  "font-semibold",
  "font-semibold",
  "font-semibold",
].map((className) => Decoration.line({ class: className }));

const documentHeadingLines = [
  "pt-[0.5em]! pb-[0.2em]! text-heading-1/[1.25] font-semibold",
  "pt-[0.45em]! pb-[0.15em]! text-heading-2/[1.3] font-semibold",
  "pt-[0.35em]! pb-[0.1em]! text-heading-3/[1.35] font-semibold",
  "pt-[0.25em]! text-heading-4/[1.4] font-semibold",
  "font-semibold",
  "text-heading-6 font-semibold text-subtext",
].map((className) => Decoration.line({ class: className }));

export function overlapsAny(from: number, to: number, spans: TextRange[]): boolean {
  return spans.some((span) => from < span.to && to > span.from);
}

export function throughLineBreak(state: EditorState, lineEnd: number): number {
  return Math.min(lineEnd + 1, state.doc.length);
}

function throughSpace(state: EditorState, pos: number): number {
  return state.sliceDoc(pos, pos + 1) === " " ? pos + 1 : pos;
}

function textOf(state: EditorState, node: SyntaxNode): string {
  return state.sliceDoc(node.from, node.to);
}

function linkParts(state: EditorState, node: SyntaxNode) {
  const url = node.getChild("URL");
  const marks = node.getChildren("LinkMark");
  const textFrom = marks.at(0)?.to;
  const textTo = marks.at(1)?.from;
  return url && {
    url,
    href: textOf(state, url).replace(/^<|>$/g, ""),
    marks,
    text: textFrom === undefined || textTo === undefined ? null : { from: textFrom, to: textTo },
  };
}

function linkMark({ state, config }: PreviewBuild, href: string, title: string): Decoration {
  const anchor = state.readOnly && config.documentMode && /^(?:https?|mailto):/i.test(href.trim());
  return Decoration.mark({
    ...(anchor ? { tagName: "a" } : {}),
    attributes: { ...linkAttributes(href, title), ...(anchor ? { href } : {}) },
  });
}

const decorateDelimited: NodeDecorator = ({ state, ranges }, node) => {
  const style = DELIMITED[node.name];
  if (!style) return;
  const marks = node.getChildren(style.mark);
  const open = marks.at(0);
  const close = marks.at(-1);
  const innerFrom = open ? open.to : node.from;
  const innerTo = close ? close.from : node.to;
  if (innerTo > innerFrom) ranges.push(Decoration.mark({ class: style.className }).range(innerFrom, innerTo));
  const decoration = revealedSpan(state, node.from, node.to) ? mutedMark : hidden;
  if (open) ranges.push(decoration.range(open.from, open.to));
  if (close && close !== open) ranges.push(decoration.range(close.from, close.to));
};

const decorateEscape: NodeDecorator = ({ state, ranges, mathTokens }, node) => {
  // Backslashes inside math, including \( \) \[ \] delimiters, belong to the TeX source.
  if (node.to - node.from !== 2 || overlapsAny(node.from, node.to, mathTokens)) return;
  ranges.push((revealedSpan(state, node.from, node.to) ? mutedMark : hidden).range(node.from, node.from + 1));
};

const collectSoftBreaks: NodeDecorator = ({ state, tree, config, ranges, softBreaks }, node) => {
  if (!config.documentMode || !state.readOnly) return;
  const { doc } = state;
  const last = doc.lineAt(node.to).number;
  for (let n = doc.lineAt(node.from).number; n < last; n++) {
    const line = doc.line(n);
    if (tree.resolveInner(line.to, 1).name === "HardBreak") {
      if (line.text.endsWith("\\")) ranges.push(hidden.range(line.to - 1, line.to));
      continue;
    }
    const next = doc.line(n + 1);
    softBreaks.push({
      from: line.from + line.text.trimEnd().length,
      to: next.from + next.text.length - next.text.trimStart().length,
    });
  }
};

const decorateImage: NodeDecorator = ({ state, config, ranges, replaced, blocks }, node) => {
  const link = config.documentMode && linkParts(state, node);
  if (!link) return true;
  const { url, href: src, marks } = link;
  const alt = link.text ? state.sliceDoc(link.text.from, link.text.to) : "";
  const line = state.doc.lineAt(node.from);
  const standalone = line.text.trim() === textOf(state, node).trim();
  if (standalone ? revealedLines(state, line.from, line.to) : revealedSpan(state, node.from, node.to)) {
    for (const mark of marks) ranges.push(mutedMark.range(mark.from, mark.to));
    ranges.push(urlMark.range(url.from, url.to));
    return true;
  }
  if (isNetworkImage(src)) {
    ranges.push(Decoration.replace({ widget: new NetworkImageLinkWidget(src, alt) }).range(node.from, node.to));
    replaced.push({ from: node.from, to: node.to });
    return false;
  }
  const image = config.resolveImage?.(src) ?? null;
  if (!image || !config.slots) return true;
  const from = standalone ? line.from : node.from;
  const to = standalone ? throughLineBreak(state, line.to) : node.to;
  const widget = new ImageWidget(src, image, alt, standalone, config.slots);
  ranges.push(Decoration.replace({ widget, block: standalone }).range(from, to));
  replaced.push({ from, to });
  if (standalone) blocks.push({ from: line.from, to: line.to });
  return false;
};

const decorateLink: NodeDecorator = (build, node) => {
  const { state, config, ranges, replaced } = build;
  const link = linkParts(state, node);
  if (!link?.text) return true;
  const { url, href, marks, text } = link;
  if (config.slots && state.readOnly && href && isFileHref(splitLineSuffix(href).path) && !node.getChild("Image")) {
    const widget = new FileLinkWidget(href, state.sliceDoc(text.from, text.to), config.slots);
    ranges.push(Decoration.replace({ widget }).range(node.from, node.to));
    replaced.push({ from: node.from, to: node.to });
    return false;
  }
  const titleNode = node.getChild("LinkTitle");
  const title = titleNode ? state.sliceDoc(titleNode.from + 1, titleNode.to - 1) : href;
  if (text.to > text.from) ranges.push(linkMark(build, href, title).range(text.from, text.to));
  if (revealedSpan(state, node.from, node.to)) {
    for (const mark of marks) ranges.push(mutedMark.range(mark.from, mark.to));
    ranges.push(urlMark.range(url.from, url.to));
    if (titleNode) ranges.push(mutedMark.range(titleNode.from, titleNode.to));
    return true;
  }
  ranges.push(hidden.range(node.from, text.from), hidden.range(text.to, node.to));
  return true;
};

const decorateAutolink: NodeDecorator = (build, node) => {
  const { state, ranges } = build;
  const url = node.getChild("URL");
  if (!url) return true;
  const href = textOf(state, url);
  ranges.push(linkMark(build, href, href).range(url.from, url.to));
  const decoration = revealedSpan(state, node.from, node.to) ? mutedMark : hidden;
  for (const mark of node.getChildren("LinkMark")) ranges.push(decoration.range(mark.from, mark.to));
  return false;
};

const decorateBareUrl: NodeDecorator = (build, node) => {
  const parent = node.parent?.name;
  if (parent === "Link" || parent === "Image" || parent === "Autolink") return;
  const href = textOf(build.state, node);
  build.ranges.push(linkMark(build, href, href).range(node.from, node.to));
};

function headingLine({ config }: PreviewBuild, node: SyntaxNode): Decoration {
  return (config.documentMode ? documentHeadingLines : draftHeadingLines)[Number(node.name.at(-1)) - 1];
}

const decorateHeading: NodeDecorator = (build, node) => {
  const { state, ranges } = build;
  ranges.push(headingLine(build, node).range(state.doc.lineAt(node.from).from));
  const marks = node.getChildren("HeaderMark");
  const open = marks.at(0);
  if (!open) return;
  const decoration = revealedLines(state, node.from, node.to) ? headingMark : hiddenHeadingMark;
  ranges.push(decoration.range(open.from, throughSpace(state, open.to)));
  const close = marks.at(-1);
  if (!close || close === open) return;
  const from = state.sliceDoc(close.from - 1, close.from) === " " ? close.from - 1 : close.from;
  ranges.push(decoration.range(from, close.to));
};

const decorateUnderlinedHeading: NodeDecorator = (build, node) => {
  const { state, ranges } = build;
  const { doc } = state;
  const underline = node.getChild("HeaderMark");
  const underlineNumber = underline ? doc.lineAt(underline.from).number : doc.lineAt(node.to).number + 1;
  for (let n = doc.lineAt(node.from).number; n < underlineNumber; n++) {
    ranges.push(headingLine(build, node).range(doc.line(n).from));
  }
  if (!underline) return;
  if (revealedLines(state, node.from, node.to)) {
    ranges.push(headingMark.range(underline.from, underline.to));
    return;
  }
  ranges.push(Decoration.line({ class: "h-0 overflow-hidden leading-0" }).range(doc.line(underlineNumber).from));
  ranges.push(hiddenHeadingMark.range(underline.from, underline.to));
};

const decorateHorizontalRule: NodeDecorator = ({ state, ranges }, node) => {
  if (revealedLines(state, node.from, node.to)) {
    ranges.push(mutedMark.range(node.from, node.to));
  } else {
    ranges.push(Decoration.line({ class: "py-2!" }).range(state.doc.lineAt(node.from).from));
    ranges.push(Decoration.replace({ widget: horizontalRuleWidget }).range(node.from, node.to));
  }
  return false;
};

const decorateTable: NodeDecorator = ({ state, config, ranges, replaced, blocks }, node) => {
  if (!config.documentMode) return true;
  const { doc } = state;
  const first = doc.lineAt(node.from);
  const last = doc.lineAt(node.to);
  blocks.push({ from: first.from, to: last.to });
  if (revealedLines(state, first.from, last.to)) {
    for (let n = first.number; n <= last.number; n++) {
      ranges.push(Decoration.line({ class: "font-mono text-code" }).range(doc.line(n).from));
    }
    return true;
  }
  const table = parseTableData(state, node.from, node.to);
  if (!table) return true;
  const to = throughLineBreak(state, last.to);
  ranges.push(Decoration.replace({ widget: new TableWidget(table, state.readOnly), block: true }).range(first.from, to));
  replaced.push({ from: first.from, to });
  return false;
};

const muteTableDelimiter: NodeDecorator = ({ ranges }, node) => {
  ranges.push(mutedMark.range(node.from, node.to));
};

const countQuoteDepth: NodeDecorator = ({ state, quoteDepthByLine }, node) => {
  const last = state.doc.lineAt(node.to).number;
  for (let n = state.doc.lineAt(node.from).number; n <= last; n++) {
    quoteDepthByLine.set(n, (quoteDepthByLine.get(n) ?? 0) + 1);
  }
};

const decorateQuoteMark: NodeDecorator = ({ state, ranges }, node) => {
  ranges.push(
    revealedLines(state, node.from, node.to)
      ? mutedMark.range(node.from, node.to)
      : hidden.range(node.from, throughSpace(state, node.to)),
  );
};

const decorateListMark: NodeDecorator = ({ state, ranges }, node) => {
  if (!/^[-*+]$/.test(textOf(state, node))) {
    ranges.push(Decoration.mark({ class: "text-subtext" }).range(node.from, node.to));
    return;
  }
  if (!/^[ \t]$/.test(state.sliceDoc(node.to, node.to + 1))) return;
  const task = node.parent?.name === "ListItem" ? node.parent.getChild("Task") : null;
  if (!task) {
    ranges.push(Decoration.replace({ widget: bulletWidget }).range(node.from, node.to));
    return;
  }
  const checkbox = task.getChild("TaskMarker");
  ranges.push(
    checkbox && !revealedSpan(state, node.from, checkbox.to)
      ? hidden.range(node.from, throughSpace(state, node.to))
      : mutedMark.range(node.from, node.to),
  );
};

const decorateTaskMarker: NodeDecorator = ({ state, ranges }, node) => {
  if (revealedSpan(state, node.from, node.to)) {
    ranges.push(mutedMark.range(node.from, node.to));
    return;
  }
  const checked = /^\[x/i.test(textOf(state, node));
  ranges.push(Decoration.replace({ widget: new TaskCheckboxWidget(checked, state.readOnly) }).range(node.from, node.to));
};

function codeLine(edges: string): Decoration {
  return Decoration.line({ class: `border-x border-border-variant bg-surface px-3! font-mono text-menu/[inherit] ${edges}` });
}

const decorateCodeBlock: NodeDecorator = ({ state, config, ranges, replaced, blocks }, node) => {
  const { doc } = state;
  const first = doc.lineAt(node.from);
  const last = doc.lineAt(node.to);
  const info = node.getChild("CodeInfo");
  if (config.slots && state.readOnly) {
    const code = node.getChildren("CodeText").map((text) => textOf(state, text)).join("");
    const lang = info ? textOf(state, info).split(/\s/)[0] || null : null;
    const to = throughLineBreak(state, last.to);
    ranges.push(Decoration.replace({ widget: new CodeBlockWidget(code, lang, config.slots), block: true }).range(first.from, to));
    replaced.push({ from: first.from, to });
    blocks.push({ from: first.from, to: last.to });
    return false;
  }
  const marks = node.name === "FencedCode" ? node.getChildren("CodeMark") : [];
  const open = marks.at(0);
  const close = marks.length > 1 ? marks.at(-1) : undefined;
  const lastCodeLine = close ? last.number - 1 : last.number;
  for (let n = first.number; n <= last.number; n++) {
    const { from } = doc.line(n);
    if (open && n === first.number) {
      ranges.push(codeLine("rounded-t-md border-y py-0.5!").range(from));
    } else if (close && n === last.number) {
      ranges.push(Decoration.line({ class: "pl-3! font-mono text-menu leading-[0.85rem]" }).range(from));
    } else {
      const top = n === first.number ? "rounded-t-md border-t" : "";
      const bottom = n === lastCodeLine ? "rounded-b-md border-b pb-1!" : "";
      ranges.push(codeLine(`${top} ${bottom}`).range(from));
    }
  }
  const revealed = revealedLines(state, node.from, node.to);
  if (info) ranges.push(Decoration.mark({ class: "text-code-mark text-subtext" }).range(info.from, info.to));
  if (open) {
    const className = revealed ? "align-middle text-code-mark text-muted" : "text-collapsed";
    ranges.push(Decoration.mark({ class: className }).range(open.from, open.to));
  }
  if (close) {
    const className = `text-code-mark text-muted ${revealed ? "" : "opacity-0"}`;
    ranges.push(Decoration.mark({ class: className }).range(close.from, close.to));
  }
  return false;
};

const NODE_DECORATORS: Partial<Record<string, NodeDecorator>> = {
  StrongEmphasis: decorateDelimited,
  Emphasis: decorateDelimited,
  Strikethrough: decorateDelimited,
  InlineCode: decorateDelimited,
  Escape: decorateEscape,
  Paragraph: collectSoftBreaks,
  Image: decorateImage,
  Link: decorateLink,
  Autolink: decorateAutolink,
  URL: decorateBareUrl,
  ATXHeading1: decorateHeading,
  ATXHeading2: decorateHeading,
  ATXHeading3: decorateHeading,
  ATXHeading4: decorateHeading,
  ATXHeading5: decorateHeading,
  ATXHeading6: decorateHeading,
  SetextHeading1: decorateUnderlinedHeading,
  SetextHeading2: decorateUnderlinedHeading,
  HorizontalRule: decorateHorizontalRule,
  Table: decorateTable,
  TableDelimiter: muteTableDelimiter,
  Blockquote: countQuoteDepth,
  QuoteMark: decorateQuoteMark,
  ListMark: decorateListMark,
  TaskMarker: decorateTaskMarker,
  FencedCode: decorateCodeBlock,
  CodeBlock: decorateCodeBlock,
};

export function decorateNodes(build: PreviewBuild, from: number): void {
  build.tree.iterate({
    enter: (node) => (node.to <= from ? false : NODE_DECORATORS[node.name]?.(build, node.node)),
  });
}
