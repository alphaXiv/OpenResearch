import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { languages } from "@codemirror/language-data";
import { Compartment, EditorState, Prec } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { confirmingFileDiscard } from "../fileSync";
import { documentLivePreview } from "../markdownLivePreview";

const markdownEditorTheme = EditorView.theme({
  "&": {
    height: "100%",
    color: "var(--text)",
    backgroundColor: "var(--base)",
    fontFamily: "var(--sans)",
    fontSize: "1rem",
    lineHeight: "1.65",
  },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": {
    fontFamily: "inherit",
    lineHeight: "inherit",
    overflow: "auto",
  },
  ".cm-content": {
    maxWidth: "var(--readable-col)",
    margin: "0 auto",
    padding: "1.25rem 1.5rem 3rem",
    caretColor: "var(--text)",
    minWidth: "0",
  },
  ".cm-line": { padding: "0" },
  "&.cm-readonly .cm-cursor": { display: "none" },
  "&.cm-readonly .cm-content": { caretColor: "transparent" },
});

function readOnlyExtensions(readOnly: boolean) {
  return [
    EditorState.readOnly.of(readOnly),
    EditorView.editable.of(!readOnly),
    ...(readOnly ? [EditorView.editorAttributes.of({ class: "cm-readonly" })] : []),
  ];
}

export function MarkdownEditor({
  value,
  onChange,
  onSave,
  onBlur,
  readOnly = false,
  path,
  highlightLine,
  scrollRequest,
  onScrollRequestHandled,
  scrollPosition,
  onScrollPositionChange,
  resolveImageSrc,
  onOpenLink,
}: {
  value: string;
  onChange?: (next: string) => void;
  onSave?: () => void;
  onBlur?: () => void;
  readOnly?: boolean;
  path: string;
  highlightLine?: number;
  scrollRequest?: number;
  onScrollRequestHandled?: () => void;
  scrollPosition?: { top: number; left: number };
  onScrollPositionChange?: (position: { top: number; left: number }) => void;
  resolveImageSrc?: (src: string) => string | null;
  onOpenLink?: (href: string) => void;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const applyingExternal = useRef(false);
  const initialValue = useRef(value);
  const initialScroll = useRef(scrollPosition);
  const latest = useRef({
    onChange,
    onSave,
    onBlur,
    readOnly,
    path,
    onScrollPositionChange,
    resolveImageSrc,
    onOpenLink,
  });
  latest.current = {
    onChange,
    onSave,
    onBlur,
    readOnly,
    path,
    onScrollPositionChange,
    resolveImageSrc,
    onOpenLink,
  };

  const [compartments] = useState(() => ({
    readOnly: new Compartment(),
    aria: new Compartment(),
  }));

  useLayoutEffect(() => {
    const parent = hostRef.current;
    if (!parent) return;
    const state = EditorState.create({
      doc: initialValue.current,
      extensions: [
        markdown({ base: markdownLanguage, codeLanguages: languages }),
        history(),
        Prec.highest(keymap.of([
          {
            key: "Mod-s",
            run: () => {
              if (latest.current.readOnly) return false;
              latest.current.onSave?.();
              return true;
            },
          },
        ])),
        keymap.of([...defaultKeymap, ...historyKeymap]),
        EditorView.lineWrapping,
        EditorView.perLineTextDirection.of(true),
        documentLivePreview({
          resolveImageSrc: (src) => latest.current.resolveImageSrc?.(src) ?? null,
          onOpenLink: (href) => latest.current.onOpenLink?.(href),
        }),
        compartments.readOnly.of(readOnlyExtensions(latest.current.readOnly)),
        compartments.aria.of(
          EditorView.contentAttributes.of({
            "aria-label": latest.current.path,
            ...(latest.current.readOnly ? { "aria-readonly": "true" } : {}),
          }),
        ),
        EditorView.domEventHandlers({
          blur(event, view) {
            if (!viewRef.current || !view.dom.isConnected) return false;
            if (event.relatedTarget instanceof Node && view.dom.contains(event.relatedTarget)) {
              return false;
            }
            if (!latest.current.readOnly && !confirmingFileDiscard) {
              latest.current.onBlur?.();
            }
            return false;
          },
        }),
        EditorView.updateListener.of((update) => {
          if (!update.docChanged || applyingExternal.current) return;
          latest.current.onChange?.(update.state.doc.toString());
        }),
        markdownEditorTheme,
      ],
    });
    const view = new EditorView({ state, parent });
    viewRef.current = view;

    const scroller = view.scrollDOM;
    if (initialScroll.current) {
      scroller.scrollTop = initialScroll.current.top;
      scroller.scrollLeft = initialScroll.current.left;
    }
    const onScroll = () => {
      latest.current.onScrollPositionChange?.({
        top: Math.max(0, scroller.scrollTop),
        left: Math.max(0, scroller.scrollLeft),
      });
    };
    scroller.addEventListener("scroll", onScroll, { passive: true });

    return () => {
      scroller.removeEventListener("scroll", onScroll);
      viewRef.current = null;
      view.destroy();
    };
  }, [compartments]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const current = view.state.doc.toString();
    if (current === value) return;
    applyingExternal.current = true;
    try {
      const clampedSelection = Math.min(view.state.selection.main.head, value.length);
      view.dispatch({
        changes: { from: 0, to: current.length, insert: value },
        selection: { anchor: clampedSelection },
      });
    } finally {
      applyingExternal.current = false;
    }
  }, [value]);

  useEffect(() => {
    viewRef.current?.dispatch({
      effects: [
        compartments.readOnly.reconfigure(readOnlyExtensions(readOnly)),
        compartments.aria.reconfigure(
          EditorView.contentAttributes.of({
            "aria-label": path,
            ...(readOnly ? { "aria-readonly": "true" } : {}),
          }),
        ),
      ],
    });
  }, [readOnly, path, compartments]);

  const parkCaret = useRef(() => {});
  parkCaret.current = () => {
    const view = viewRef.current;
    if (!view || !highlightLine || scrollRequest === undefined) return;
    const target = Math.min(Math.max(Math.trunc(highlightLine), 1), view.state.doc.lines);
    const lineInfo = view.state.doc.line(target);
    view.dispatch({
      selection: { anchor: lineInfo.from },
      effects: EditorView.scrollIntoView(lineInfo.from, { y: "center" }),
    });
    onScrollRequestHandled?.();
  };
  useLayoutEffect(() => {
    parkCaret.current();
  }, [path, scrollRequest]);

  return <div ref={hostRef} data-file-find-content className="file-view-md-editor h-full min-h-0" />;
}
