import { syntaxTree } from "@codemirror/language";
import { StateField, type EditorState, type Range } from "@codemirror/state";
import { Decoration, EditorView, type DecorationSet } from "@codemirror/view";
import type { SyntaxNode, Tree } from "@lezer/common";
import { decorateNodes, overlapsAny, throughLineBreak, type PreviewBuild, type TextRange } from "./livePreviewNodes";
import { livePreviewConfig, revealChanged, revealedLines, revealedSpan } from "./livePreviewState";
import { KatexWidget, softBreakWidget } from "./livePreviewWidgets";
import { findMathTokens, type MathToken } from "./mathTokens";

function inCode(tree: Tree, pos: number): boolean {
  for (let node: SyntaxNode | null = tree.resolveInner(pos, 1); node; node = node.parent) {
    if (node.name === "InlineCode" || node.name === "FencedCode" || node.name === "CodeBlock") return true;
  }
  return false;
}

function findFrontmatterEnd(docText: string): number | null {
  const match = /^---\n(?:[\s\S]*?\n)?---(?=\n|$)/.exec(docText);
  return match ? match[0].length : null;
}

function decorateFrontmatter({ state, ranges, replaced }: PreviewBuild, end: number): void {
  const { doc } = state;
  const last = doc.lineAt(end).number;
  const revealed = revealedLines(state, 0, end);
  for (let n = 1; n <= last; n++) {
    let className = "font-mono text-code text-subtext";
    if (!revealed) {
      className = "border-l-2 border-l-border bg-surface px-3! font-mono text-menu/[inherit] text-muted";
      if (n === 1) className += " rounded-t-xs pt-[0.35rem]!";
      if (n === last) className += " rounded-b-xs pb-[0.35rem]!";
      if (n === 1 || n === last) className += " opacity-60";
    }
    ranges.push(Decoration.line({ class: className }).range(doc.line(n).from));
  }
  replaced.push({ from: 0, to: end });
}

const quoteLines = ["", "ml-3", "ml-6", "ml-9"].map((indent) =>
  Decoration.line({ class: `border-l-[3px] border-l-border pl-3! text-subtext ${indent}` }),
);

function decorateQuoteLines({ state, ranges, quoteDepthByLine }: PreviewBuild): void {
  for (const [line, depth] of quoteDepthByLine) {
    ranges.push(quoteLines[Math.min(depth, quoteLines.length) - 1].range(state.doc.line(line).from));
  }
}

function joinSoftBreaks({ ranges, softBreaks, replaced, mathTokens }: PreviewBuild): void {
  for (const { from, to } of softBreaks) {
    if (overlapsAny(from, to, replaced) || overlapsAny(from, to, mathTokens)) continue;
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

function decorateMath({ state, tree, mathTokens, ranges, replaced, blocks }: PreviewBuild): void {
  const { doc } = state;
  for (const token of mathTokens) {
    if (inCode(tree, token.from) || overlapsAny(token.from, token.to, replaced)) continue;
    if (token.block) {
      const first = doc.lineAt(token.from);
      const last = doc.lineAt(token.to);
      blocks.push({ from: first.from, to: last.to });
      if (revealedLines(state, first.from, last.to)) {
        for (let n = first.number; n <= last.number; n++) {
          ranges.push(Decoration.line({ class: "font-mono text-code-source" }).range(doc.line(n).from));
        }
        highlightTex(doc.sliceString(token.from, token.to), token.from, ranges);
        continue;
      }
      // A block replacement must cover the trailing line break, or vertical
      // cursor motion skips the following line.
      const to = throughLineBreak(state, last.to);
      ranges.push(Decoration.replace({ widget: new KatexWidget(token.latex, true), block: true }).range(first.from, to));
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
  blocks: TextRange[];
}

function buildPreviewState(state: EditorState, reuseTokens: MathToken[] | null): PreviewState {
  const docText = state.doc.toString();
  const config = state.facet(livePreviewConfig);
  const build: PreviewBuild = {
    state,
    tree: syntaxTree(state),
    config,
    mathTokens: reuseTokens ?? findMathTokens(docText),
    ranges: [],
    replaced: [],
    blocks: [],
    softBreaks: [],
    quoteDepthByLine: new Map(),
  };
  const frontmatterEnd = config.documentMode ? findFrontmatterEnd(docText) : null;
  if (frontmatterEnd !== null) decorateFrontmatter(build, frontmatterEnd);
  decorateNodes(build, frontmatterEnd ?? -1);
  decorateQuoteLines(build);
  joinSoftBreaks(build);
  decorateMath(build);
  return { decorations: Decoration.set(build.ranges, true), tokens: build.mathTokens, blocks: build.blocks };
}

export const decorationField = StateField.define<PreviewState>({
  create: (state) => buildPreviewState(state, null),
  update: (previous, transaction) =>
    revealChanged(transaction) || syntaxTree(transaction.state) !== syntaxTree(transaction.startState)
      ? buildPreviewState(transaction.state, transaction.docChanged ? null : previous.tokens)
      : previous,
  provide: (field) => EditorView.decorations.from(field, (value) => value.decorations),
});
