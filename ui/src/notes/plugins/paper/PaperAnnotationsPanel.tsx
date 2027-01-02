import { useState } from "react";
import { ArrowDownToLine, Bookmark, Check, Copy, Highlighter, MapPin, Pencil, Sparkles, Trash2, X } from "lucide-react";
import { copyToClipboard } from "../../notesClipboard";
import { showAlert } from "../../host";
import { formatPdfPageTag, formatPdfSelectionQuote, type PaperPdfSelection } from "./paperListModel";
import {
  PAPER_HIGHLIGHT_TONES,
  deletePaperAnnotation,
  formatPaperAnnotationsMarkdown,
  getHighlightTone,
  readingProgressPercent,
  requestPaperPageJump,
  updatePaperAnnotation,
  usePaperAnnotations,
  usePaperReadingProgress,
  type PaperAnnotation,
  type PaperHighlightColor,
} from "./paperReaderState";

export interface PaperAnnotationsPanelProps {
  paperKey: string;
  paperTitle: string;
  editable?: boolean;
  onJumpToAnnotation?: (annotation: PaperAnnotation) => void;
  onJumpToPage?: (page: number) => void;
  onAskAnnotation?: (selection: PaperPdfSelection) => void;
  onInsertSummaryMarkdown?: (markdown: string) => void;
}

export function PaperAnnotationsPanel({
  paperKey,
  paperTitle,
  editable = true,
  onJumpToAnnotation,
  onJumpToPage,
  onAskAnnotation,
  onInsertSummaryMarkdown,
}: PaperAnnotationsPanelProps) {
  const annotations = usePaperAnnotations(paperKey);
  const progress = usePaperReadingProgress(paperKey);
  const [colorFilter, setColorFilter] = useState<PaperHighlightColor | "all">("all");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [noteDraft, setNoteDraft] = useState("");

  const visible = colorFilter === "all" ? annotations : annotations.filter((ann) => ann.color === colorFilter);
  const pct = readingProgressPercent(progress);

  const handleJump = (ann: PaperAnnotation) => {
    requestPaperPageJump({
      paperKey,
      page: ann.page,
      annotationId: ann.id,
      quote: ann.quote,
    });
    onJumpToAnnotation?.(ann);
  };

  const handleJumpProgress = () => {
    if (!progress) return;
    requestPaperPageJump({ paperKey, page: progress.page });
    onJumpToPage?.(progress.page);
  };

  const handleInsertAll = () => {
    if (!onInsertSummaryMarkdown || annotations.length === 0) return;
    const md = formatPaperAnnotationsMarkdown(annotations, paperTitle);
    if (!md) return;
    onInsertSummaryMarkdown(md);
    showAlert(`已汇总 ${annotations.length} 条批注到笔记`, "success");
  };

  return (
    <div data-paper-annotations-panel className="flex min-h-0 flex-1 flex-col overflow-hidden text-xs">
      {progress && (
        <div
          data-paper-reading-progress
          className="flex shrink-0 items-center justify-between gap-2 border-b border-border-variant/70 bg-surface/35 px-3 py-2"
        >
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-2 text-2xs">
              <span className="inline-flex items-center gap-1 font-medium text-text">
                <Bookmark size={11} className="text-accent-blue-strong" />
                <span>
                  阅读进度：{progress.totalPages > 0 ? `第 ${progress.page} / ${progress.totalPages} 页` : `第 ${progress.page} 页`}
                </span>
              </span>
              {progress.totalPages > 0 && (
                <span className="font-mono text-muted tabular-nums">{pct}%</span>
              )}
            </div>
            {progress.totalPages > 0 && (
              <div className="mt-1.5 h-1 w-full overflow-hidden rounded-full bg-surface">
                <div className="h-full rounded-full bg-accent-blue" style={{ width: `${pct}%` }} />
              </div>
            )}
          </div>
          <button
            type="button"
            data-paper-jump-progress
            onClick={handleJumpProgress}
            className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded border border-border-variant bg-background px-2 text-2xs text-subtext hover:border-border hover:text-text"
          >
            <MapPin size={10.5} />
            <span>定位</span>
          </button>
        </div>
      )}

      <div className="flex shrink-0 flex-wrap items-center justify-between gap-1.5 border-b border-border-variant/60 px-3 py-1.5">
        <div className="flex items-center gap-1" role="group" aria-label="按高亮颜色筛选">
          <button
            type="button"
            onClick={() => setColorFilter("all")}
            className={`cursor-pointer rounded px-1.5 py-0.5 text-2xs ${
              colorFilter === "all" ? "bg-surface font-medium text-text" : "text-muted hover:text-text"
            }`}
          >
            全部 ({annotations.length})
          </button>
          {PAPER_HIGHLIGHT_TONES.map((tone) => (
            <button
              key={tone.id}
              type="button"
              aria-label={`筛选${tone.label}`}
              aria-pressed={colorFilter === tone.id}
              title={tone.label}
              onClick={() => setColorFilter((cur) => (cur === tone.id ? "all" : tone.id))}
              className={`grid size-5 cursor-pointer place-items-center rounded-full border ${
                colorFilter === tone.id ? "border-border-strong bg-surface" : "border-transparent hover:bg-surface/60"
              }`}
            >
              <span className={`size-2.5 rounded-full ${tone.swatchClass}`} />
            </button>
          ))}
        </div>
        {editable && onInsertSummaryMarkdown && annotations.length > 0 && (
          <button
            type="button"
            data-paper-insert-annotations
            onClick={handleInsertAll}
            className="inline-flex h-6 cursor-pointer items-center gap-1 rounded border border-border-variant bg-surface/70 px-2 text-2xs text-subtext hover:border-border hover:text-text"
          >
            <ArrowDownToLine size={10.5} />
            <span>汇总插入笔记</span>
          </button>
        )}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-2.5 [scrollbar-width:thin]">
        {visible.length === 0 ? (
          <div className="flex flex-col items-center justify-center gap-1.5 py-8 text-center text-2xs text-muted">
            <Highlighter size={16} className="opacity-60" />
            <span>{annotations.length === 0 ? "暂无高亮批注" : "当前颜色下无批注"}</span>
            {annotations.length === 0 && (
              <span className="max-w-56 leading-relaxed">
                在原文 PDF 中划选句子即可一键高亮或添加批注，点击此处可随时跳回原文页码。
              </span>
            )}
          </div>
        ) : (
          <ul className="m-0 flex list-none flex-col gap-2 p-0">
            {visible.map((ann) => {
              const tone = getHighlightTone(ann.color);
              const isEditing = editingId === ann.id;
              const pageTag = formatPdfPageTag(ann.page, ann.endPage);
              return (
                <li
                  key={ann.id}
                  data-paper-annotation-item={ann.id}
                  className={`rounded-lg border p-2.5 transition-colors ${tone.cardClass}`}
                >
                  <div className="flex items-center justify-between gap-1.5">
                    <button
                      type="button"
                      data-paper-annotation-jump={ann.id}
                      onClick={() => handleJump(ann)}
                      title={`跳回第 ${ann.page} 页定位原文`}
                      className={`inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 font-mono text-2xs font-medium hover:opacity-85 ${tone.badgeClass}`}
                    >
                      <MapPin size={10} />
                      <span>{pageTag}</span>
                      <span>定位原文</span>
                    </button>
                    <div className="flex shrink-0 items-center gap-0.5">
                      {onAskAnnotation && ann.quote && (
                        <button
                          type="button"
                          aria-label="基于该批注提问"
                          title="基于该批注向 OpenResearch 提问"
                          onClick={() =>
                            onAskAnnotation({
                              text: ann.quote,
                              page: ann.page,
                              ...(ann.endPage ? { endPage: ann.endPage } : {}),
                            })
                          }
                          className="grid size-5.5 cursor-pointer place-items-center rounded text-subtext hover:bg-background/80 hover:text-text"
                        >
                          <Sparkles size={10.5} />
                        </button>
                      )}
                      <button
                        type="button"
                        aria-label="复制批注"
                        title="复制引用"
                        onClick={() => {
                          const quote = formatPdfSelectionQuote({
                            text: ann.quote,
                            page: ann.page,
                            ...(ann.endPage ? { endPage: ann.endPage } : {}),
                          });
                          const text = ann.note ? `${quote}\n批注：${ann.note}` : quote;
                          void copyToClipboard(text, `已复制 ${pageTag} 批注`);
                        }}
                        className="grid size-5.5 cursor-pointer place-items-center rounded text-subtext hover:bg-background/80 hover:text-text"
                      >
                        <Copy size={10.5} />
                      </button>
                      {editable && (
                        <>
                          <button
                            type="button"
                            aria-label="编辑批注"
                            title="编辑批注"
                            onClick={() => {
                              setEditingId(ann.id);
                              setNoteDraft(ann.note);
                            }}
                            className="grid size-5.5 cursor-pointer place-items-center rounded text-subtext hover:bg-background/80 hover:text-text"
                          >
                            <Pencil size={10.5} />
                          </button>
                          <button
                            type="button"
                            aria-label="删除批注"
                            title="删除批注"
                            onClick={() => deletePaperAnnotation(paperKey, ann.id)}
                            className="grid size-5.5 cursor-pointer place-items-center rounded text-subtext hover:bg-background/80 hover:text-accent-red"
                          >
                            <Trash2 size={10.5} />
                          </button>
                        </>
                      )}
                    </div>
                  </div>

                  {ann.quote && (
                    <button
                      type="button"
                      onClick={() => handleJump(ann)}
                      className="mt-1.5 block w-full cursor-pointer text-start text-xs leading-relaxed text-text hover:underline"
                    >
                      {ann.quote}
                    </button>
                  )}

                  {isEditing ? (
                    <form
                      className="mt-1.5 flex items-center gap-1"
                      onSubmit={(e) => {
                        e.preventDefault();
                        updatePaperAnnotation(paperKey, ann.id, { note: noteDraft });
                        setEditingId(null);
                      }}
                    >
                      <input
                        autoFocus
                        value={noteDraft}
                        aria-label="编辑批注内容"
                        onChange={(e) => setNoteDraft(e.currentTarget.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Escape") {
                            e.preventDefault();
                            setEditingId(null);
                          }
                        }}
                        placeholder="输入批注笔记…"
                        className="orx-ghost-input h-6 min-w-0 flex-1 rounded border border-border bg-background px-1.5 text-2xs text-text"
                      />
                      <button
                        type="submit"
                        aria-label="保存批注"
                        className="grid size-6 shrink-0 cursor-pointer place-items-center rounded bg-text text-background"
                      >
                        <Check size={11} />
                      </button>
                      <button
                        type="button"
                        aria-label="取消编辑批注"
                        onClick={() => setEditingId(null)}
                        className="grid size-6 shrink-0 cursor-pointer place-items-center rounded text-muted hover:bg-background"
                      >
                        <X size={11} />
                      </button>
                    </form>
                  ) : (
                    ann.note && (
                      <p className="mt-1.5 rounded bg-background/75 px-2 py-1 text-2xs leading-relaxed text-subtext">
                        {ann.note}
                      </p>
                    )
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
