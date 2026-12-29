import { useLayoutEffect, useMemo, useRef } from "react";
import { useHotkey } from "@tanstack/react-hotkeys";
import {
  CODE_GUTTER_CLASS_NAME,
  CODE_TEXT_CLASS_NAME,
  CODE_WRAP_CLASS_NAME,
  codeGutter,
} from "@/utils/files/codeLayout";
import { detectSyntaxLanguageFromFilePath } from "@/utils/files/syntaxLanguage";
import { highlightLines, isBlankLine, useSyntaxLanguage } from "./syntaxHighlight";

export function CodeEditor({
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
}: {
  value: string;
  onChange: (next: string) => void;
  onSave: () => void;
  onBlur?: () => void;
  readOnly?: boolean;
  path: string;
  highlightLine?: number;
  scrollRequest?: number;
  onScrollRequestHandled?: () => void;
  scrollPosition?: { top: number; left: number };
  onScrollPositionChange?: (position: { top: number; left: number }) => void;
}) {
  const language = detectSyntaxLanguageFromFilePath(path);
  const languageReady = useSyntaxLanguage(language);
  const lines = useMemo(
    () => highlightLines(value, languageReady ? language : null),
    [value, language, languageReady],
  );
  const { ruleCh, codeCh } = codeGutter(lines.length);

  const taRef = useRef<HTMLTextAreaElement>(null);
  const overlayRef = useRef<HTMLDivElement>(null);

  const syncScroll = () => {
    const ta = taRef.current;
    if (ta && overlayRef.current) overlayRef.current.scrollTop = ta.scrollTop;
  };

  // The overlay stops where the textarea's scrollbar starts, so both wrap at the
  // same column. WebKit ignores `scrollbar-gutter` on the overflow-hidden overlay.
  useLayoutEffect(() => {
    const ta = taRef.current;
    const overlay = overlayRef.current;
    if (!ta || !overlay) return undefined;
    const measure = () => {
      overlay.style.insetInlineEnd = `${ta.offsetWidth - ta.clientWidth}px`;
      overlay.scrollTop = ta.scrollTop;
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(ta);
    return () => observer.disconnect();
  }, []);

  const initialScroll = useRef(scrollPosition);
  useLayoutEffect(() => {
    const ta = taRef.current;
    if (!ta || !initialScroll.current) return;
    ta.scrollTop = initialScroll.current.top;
    ta.scrollLeft = initialScroll.current.left;
    syncScroll();
  }, [path]);
  useLayoutEffect(syncScroll, [value]);

  const parkCaret = useRef(() => {});
  parkCaret.current = () => {
    const ta = taRef.current;
    if (!ta || !highlightLine || scrollRequest === undefined) return;
    const text = value.split("\n");
    const target = Math.min(Math.max(Math.trunc(highlightLine), 1), text.length);
    let caret = 0;
    for (let i = 0; i < target - 1; i++) caret += text[i].length + 1;
    ta.setSelectionRange(caret, caret);
    const row = overlayRef.current?.querySelector<HTMLElement>(`[data-line="${target}"]`);
    if (row) ta.scrollTop = Math.max(0, row.offsetTop - ta.clientHeight / 2);
    syncScroll();
    onScrollRequestHandled?.();
  };
  useLayoutEffect(() => { parkCaret.current(); }, [path, scrollRequest]);

  useHotkey("Mod+S", onSave, { target: taRef, enabled: !readOnly });

  const onKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (readOnly) return;
    if (e.key === "Tab") {
      e.preventDefault();
      const ta = e.currentTarget;
      const { selectionStart, selectionEnd } = ta;
      const next = `${value.slice(0, selectionStart)}\t${value.slice(selectionEnd)}`;
      onChange(next);
      requestAnimationFrame(() => {
        ta.selectionStart = ta.selectionEnd = selectionStart + 1;
      });
    }
  };

  const layerClassName = `absolute inset-0 m-0 py-3.5 pe-4 ${CODE_TEXT_CLASS_NAME} ${CODE_WRAP_CLASS_NAME}`;

  return (
    <div className={`file-view-editwrap relative h-full min-h-0 ${CODE_TEXT_CLASS_NAME}`}>
      <div
        className="absolute start-0 top-0 bottom-0 border-e border-e-border-variant pointer-events-none"
        style={{ width: `${ruleCh}ch` }}
        aria-hidden="true"
     />
      <div
        ref={overlayRef}
        className={`file-view-code ${layerClassName} overflow-hidden pointer-events-none`}
        aria-hidden="true"
      >
        {lines.map((line, i) => (
          <div
            key={i}
            data-line={i + 1}
            className="relative"
            style={{ paddingInlineStart: `${codeCh}ch` }}
          >
            <span
              className={`${CODE_GUTTER_CLASS_NAME} absolute start-0 pe-[1ch]`}
              style={{ width: `${ruleCh}ch` }}
            >
              {i + 1}
            </span>
            {/* Out-of-flow numbers leave a blank line with no line box at all. */}
            <span data-file-find-line>{isBlankLine(line) ? <br /> : line}</span>
          </div>
        ))}
      </div>
      <textarea
        ref={taRef}
        aria-label={path}
        className={`file-view-editarea ${layerClassName} [scrollbar-gutter:stable] overflow-y-auto overflow-x-hidden resize-none border-0 bg-transparent text-transparent caret-text outline-none`}
        style={{ paddingInlineStart: `${codeCh}ch` }}
        value={value}
        onChange={(e) => {
          if (!readOnly) onChange(e.target.value);
        }}
        onScroll={(event) => {
          syncScroll();
          onScrollPositionChange?.({ top: Math.max(0, event.currentTarget.scrollTop), left: Math.max(0, event.currentTarget.scrollLeft) });
        }}
        onKeyDown={onKeyDown}
        onBlur={readOnly ? undefined : onBlur}
        readOnly={readOnly}
        spellCheck={false}
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
     />
    </div>
  );
}
