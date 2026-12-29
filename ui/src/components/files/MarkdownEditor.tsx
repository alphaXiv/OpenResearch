import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { Compartment, EditorState, Prec } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { fileNameOf } from "@/utils/download";
import { confirmingFileDiscard } from "@/utils/files/fileSync";
import { documentLivePreview, type LivePreviewSlot } from "@/utils/files/markdownLivePreview";
import { citedFilePath, splitLineSuffix, type ImageCandidate } from "@/utils/files/markdownTarget";
import { getLoadedCodeLanguages, hasFencedCodeBlock, loadCodeLanguages } from "@/utils/files/codeMirrorLanguages";
import { highlight, useSyntaxLanguage } from "./syntaxHighlight";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { resolveSyntaxLanguage } from "@/utils/files/syntaxLanguage";
import { FileChip } from "./FileReference";
import { InlineHtmlFigure } from "./InlineHtmlFigure";
import { CopyCodeButton, MarkdownImage, MermaidDiagram } from "./Md";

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
    ...(readOnly
      ? [EditorView.editorAttributes.of({ class: "cm-readonly" }), EditorView.contentAttributes.of({ tabindex: "0" })]
      : []),
  ];
}

function MarkdownCodeBlock({ code, lang }: { code: string; lang: string | null }) {
  const resolved = lang ? resolveSyntaxLanguage(lang) : null;
  useSyntaxLanguage(resolved);
  return (
    <div className="cm-lp-code-box">
      {lang ? (
        <div className="cm-lp-code-head">
          <span className="cm-lp-code-lang">{lang}</span>
          <CopyCodeButton code={code} className="shrink-0" />
        </div>
      ) : (
        <CopyCodeButton code={code} className="cm-lp-code-copy" />
      )}
      <pre><code>{highlight(code, resolved)}</code></pre>
    </div>
  );
}

function markdownExtension() {
  const codeLanguages = getLoadedCodeLanguages();
  return markdown({ base: markdownLanguage, ...(codeLanguages ? { codeLanguages } : {}) });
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
  resolveImage,
  onOpenLink,
  onOpenFile,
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
  resolveImage: (src: string) => ImageCandidate | null;
  onOpenLink: (href: string, intent: TabOpenIntent) => void;
  onOpenFile: (path: string) => void;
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
    resolveImage,
    onOpenLink,
  });
  latest.current = {
    onChange,
    onSave,
    onBlur,
    readOnly,
    path,
    onScrollPositionChange,
    resolveImage,
    onOpenLink,
  };
  const [slots, setSlots] = useState(() => new Map<HTMLElement, { key: number; slot: LivePreviewSlot }>());
  const slotKey = useRef(0);

  const [compartments] = useState(() => ({
    markdown: new Compartment(),
    readOnly: new Compartment(),
    aria: new Compartment(),
  }));

  useLayoutEffect(() => {
    const parent = hostRef.current;
    if (!parent) return undefined;
    let disposed = false;
    const ensureCodeLanguages = (doc: string) => {
      if (getLoadedCodeLanguages() || !hasFencedCodeBlock(doc)) return;
      void loadCodeLanguages()
        .then(() => {
          if (disposed || !viewRef.current) return;
          viewRef.current.dispatch({
            effects: compartments.markdown.reconfigure(markdownExtension()),
          });
        })
        .catch(() => {});
    };
    const resizes = new ResizeObserver(() => viewRef.current?.requestMeasure());
    const state = EditorState.create({
      doc: initialValue.current,
      extensions: [
        compartments.markdown.of(markdownExtension()),
        history(),
        Prec.highest(keymap.of([
          {
            key: "Mod-s",
            run: () => {
              latest.current.onSave?.();
              return true;
            },
          },
        ])),
        keymap.of([...defaultKeymap, ...historyKeymap]),
        EditorView.lineWrapping,
        EditorView.perLineTextDirection.of(true),
        documentLivePreview({
          resolveImage: (src) => latest.current.resolveImage(src),
          onOpenLink: (href) => latest.current.onOpenLink(href, "preview"),
          slots: {
            mount: (host, slot) => {
              const key = ++slotKey.current;
              resizes.observe(host);
              setSlots((current) => new Map(current).set(host, { key, slot }));
            },
            unmount: (host) => {
              resizes.unobserve(host);
              setSlots((current) => {
                const next = new Map(current);
                next.delete(host);
                return next;
              });
            },
          },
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
          if (update.docChanged) ensureCodeLanguages(update.state.doc.toString());
          if (!update.docChanged || applyingExternal.current) return;
          latest.current.onChange?.(update.state.doc.toString());
        }),
        markdownEditorTheme,
      ],
    });
    const view = new EditorView({ state, parent });
    viewRef.current = view;
    ensureCodeLanguages(initialValue.current);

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
      disposed = true;
      resizes.disconnect();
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

  return (
    <>
      <div ref={hostRef} data-file-find-content className="file-view-md file-view-md-editor h-full min-h-0" />
      {[...slots].map(([host, { key, slot }]) => {
        if (slot.kind === "code" && slot.lang?.toLowerCase() === "mermaid") {
          return createPortal(<MermaidDiagram code={slot.code} />, host, key);
        }

        if (slot.kind === "code") {
          return createPortal(<MarkdownCodeBlock code={slot.code} lang={slot.lang ?? null} />, host, key);
        }

        if (slot.kind === "file") {
          const cited = splitLineSuffix(slot.href);
          const path = citedFilePath(cited.path);
          const chip = path
            ? <FileChip path={path} line={cited.line} onOpenFile={(_path, _line, _exp, _ref, intent) => onOpenLink(slot.href, intent)} />
            : slot.text;
          return createPortal(chip, host, key);
        }

        const name = fileNameOf(slot.src);
        const content = /\.html?$/i.test(name) ? (
          <InlineHtmlFigure candidates={[slot.image]} name={slot.alt || name} onOpenFile={(target) => onOpenFile(target)} />
        ) : (
          <>
            <MarkdownImage sources={[slot.image.url]} downloadName={name} alt={slot.alt} loading="lazy" className={readOnly ? "cm-lp-img cursor-zoom-in" : "cm-lp-img"} />
            {slot.alt && <figcaption className="cm-lp-figcaption">{slot.alt}</figcaption>}
          </>
        );
        return createPortal(content, host, key);
      })}
    </>
  );
}
