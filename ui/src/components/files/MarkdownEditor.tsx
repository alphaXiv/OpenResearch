import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { languages } from "@codemirror/language-data";
import { Compartment, EditorState, Prec } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { cn } from "@/components/ui/cn";
import { fileNameOf } from "@/utils/download";
import { confirmingFileDiscard } from "@/utils/files/fileSync";
import type { LivePreviewSlot } from "@/utils/files/livePreview/state";
import { documentLivePreview } from "@/utils/files/livePreview/extensions";
import { citedFilePath, splitLineSuffix, type ImageCandidate } from "@/utils/files/markdownTarget";
import { highlight } from "./syntaxHighlight";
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
    readOnly: new Compartment(),
    aria: new Compartment(),
  }));

  useLayoutEffect(() => {
    const parent = hostRef.current;
    if (!parent) return undefined;
    const resizes = new ResizeObserver(() => viewRef.current?.requestMeasure());
    const state = EditorState.create({
      doc: initialValue.current,
      extensions: [
        markdown({ base: markdownLanguage, codeLanguages: languages }),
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
          return createPortal(
            <div className="[&_code]:[font:inherit] [&_pre]:overflow-x-auto [&_pre]:rounded-md [&_pre]:border [&_pre]:border-border-variant [&_pre]:bg-surface [&_pre]:px-3 [&_pre]:py-1 [&_pre]:font-mono [&_pre]:text-menu/[inherit]">
              <MermaidDiagram code={slot.code} />
            </div>,
            host,
            key,
          );
        }

        if (slot.kind === "code") {
          const code = (
            <div className="relative rounded-md border border-border-variant bg-surface font-mono text-menu/[inherit]">
              {slot.lang ? (
                <div className="flex items-center justify-between border-b border-border-variant py-0.5 pr-1 pl-3 text-subtext">
                  <span className="text-code-mark">{slot.lang}</span>
                  <CopyCodeButton code={slot.code} className="shrink-0" />
                </div>
              ) : (
                <CopyCodeButton code={slot.code} className="absolute end-1 top-1" />
              )}
              <pre className={cn("m-0 overflow-x-auto px-3 py-1 [font:inherit]", !slot.lang && "min-h-9 pe-10")}><code className="[font:inherit]">{highlight(slot.code, slot.lang && resolveSyntaxLanguage(slot.lang))}</code></pre>
            </div>
          );
          return createPortal(code, host, key);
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
            <MarkdownImage sources={[slot.image.url]} downloadName={name} alt={slot.alt} loading="lazy" className={cn("block h-auto max-w-full rounded-sm border border-border", readOnly && "cursor-zoom-in")} />
            {slot.alt && <figcaption className="mt-[0.35rem] text-center text-sm/[inherit] text-subtext">{slot.alt}</figcaption>}
          </>
        );
        return createPortal(content, host, key);
      })}
    </>
  );
}
