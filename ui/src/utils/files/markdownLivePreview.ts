import { indentLess, indentMore, insertNewlineAndIndent, insertTab } from "@codemirror/commands";
import { insertNewlineContinueMarkup } from "@codemirror/lang-markdown";
import { syntaxHighlighting, syntaxTree } from "@codemirror/language";
import { EditorSelection, Prec, type EditorState, type Extension } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import { decorationField } from "./livePreviewDecorations";
import {
  editorFocused,
  livePreviewConfig,
  pointerSelection,
  revealedLines,
  setEditorFocused,
  type DocumentLivePreviewOptions,
} from "./livePreviewState";
import { codeHighlightStyle, documentPreviewTheme, livePreviewTheme } from "./livePreviewThemes";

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
