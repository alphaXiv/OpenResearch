import { syntaxTree } from "@codemirror/language";
import {
  EditorSelection,
  Facet,
  StateEffect,
  StateField,
  type EditorState,
  type Extension,
  type Transaction,
} from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import type { SyntaxNode } from "@lezer/common";
import type { ImageCandidate } from "./markdownTarget";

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

export const livePreviewConfig = Facet.define<LivePreviewConfig, LivePreviewConfig>({
  combine: (values) => values.at(-1) ?? { documentMode: false },
});

export const setEditorFocused = StateEffect.define<boolean>();

export const editorFocused = StateField.define<boolean>({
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

export function revealedLines(state: EditorState, from: number, to: number): boolean {
  if (isDocumentHidden(state)) return false;
  const { doc } = state;
  const first = doc.lineAt(from).number;
  const last = doc.lineAt(to).number;
  return state.selection.ranges.some(
    (range) => doc.lineAt(range.from).number <= last && doc.lineAt(range.to).number >= first,
  );
}

export const INLINE_CODE_CLASS_NAME = "rounded-xs border border-border-variant bg-surface px-[0.3em] py-[0.1em] font-mono text-code";
export const LINK_CLASS_NAME = "cursor-pointer text-accent-blue-strong underline decoration-(color:--link-underline) underline-offset-2";

export const DELIMITED: Record<string, { mark: string; className: string } | undefined> = {
  StrongEmphasis: { mark: "EmphasisMark", className: "font-semibold" },
  Emphasis: { mark: "EmphasisMark", className: "italic" },
  Strikethrough: { mark: "StrikethroughMark", className: "line-through" },
  InlineCode: { mark: "CodeMark", className: INLINE_CODE_CLASS_NAME },
};

export function isSafeLinkHref(href: string): boolean {
  const trimmed = href.trim();
  if (!trimmed) return false;
  if (/^[a-z][a-z0-9+.-]*:/i.test(trimmed)) {
    return /^(?:https?|mailto):/i.test(trimmed);
  }
  return !trimmed.startsWith("//");
}
