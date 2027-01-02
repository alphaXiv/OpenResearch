import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { createReactInlineContentSpec } from "@blocknote/react";
import { useQuery } from "@tanstack/react-query";
import {
  BookOpen, ExternalLink, Highlighter, ListChecks, Loader2, MessagesSquare,
  PanelRightOpen, RefreshCw, Sparkles, X,
} from "lucide-react";
import { createChatSession, Md, showAlert, useWorkspace, type HarnessId } from "../../host";
import {
  alphaXivAbsUrl, buildFourElementsNoteBlocks, buildSummaryNoteBlocks, extractAlphaXivPaperId,
  extractPaperAcademicDigest, type CitedPaperInfo, type NoteBlockLike,
} from "../../notesStore";
import { NotesSegmentedTabs } from "../../NotesUiPrimitives";
import { EmbeddedChatPane, NotesHostContext, type EnsuredChatSession } from "../chat/NotesChatEmbed";
import { PaperAnnotationsPanel } from "./PaperAnnotationsPanel";
import {
  alphaXivPdfReaderUrl, arxivAbsUrl, extractCleanPaperId, formatPdfPageTag, formatPdfSelectionQuote,
  paperParagraphBlocks,
} from "./paperListModel";
import { PaperOverview } from "./PaperOverview";
import { prefetchPaperPdf } from "./paperPdfPrefetch";
import { usePaperAnnotations, type PaperAnnotation } from "./paperReaderState";

export { buildFourElementsNoteBlocks, buildSummaryNoteBlocks, extractPaperAcademicDigest, type CitedPaperInfo };

export interface PaperHoverTarget extends CitedPaperInfo {
  rect: { left: number; top: number; bottom: number; width: number };
}

export interface NotesCitationContextValue {
  openPaperInSidebar: (paper: CitedPaperInfo) => void;
  showPaperHover: (target: PaperHoverTarget) => void;
  scheduleHidePaperHover: () => void;
}

export const NotesCitationContext = createContext<NotesCitationContextValue>({
  openPaperInSidebar: () => {},
  showPaperHover: () => {},
  scheduleHidePaperHover: () => {},
});

export interface PaperOverviewPayload {
  ok: boolean;
  paperId: string;
  source: "overview_zh" | "pending_zh";
  zhTitle?: string;
  markdown: string;
  pdfUrl?: string;
  overviewUrl: string;
  absUrl: string;
  error?: string;
}

const OVERVIEW_CACHE_MAX = 30;
const overviewCache = new Map<string, PaperOverviewPayload>();

function putOverviewCache(cleanId: string, data: PaperOverviewPayload): void {
  if (!cleanId) return;
  if (overviewCache.has(cleanId)) overviewCache.delete(cleanId);
  else if (overviewCache.size >= OVERVIEW_CACHE_MAX) {
    const oldest = overviewCache.keys().next().value;
    if (oldest !== undefined) overviewCache.delete(oldest);
  }
  overviewCache.set(cleanId, data);
}

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

function parseOverviewPayload(raw: unknown): PaperOverviewPayload {
  const rec = isRecord(raw) ? raw : {};
  return {
    ok: Boolean(rec.ok),
    paperId: typeof rec.paperId === "string" ? rec.paperId : "",
    source: rec.source === "overview_zh" ? "overview_zh" : "pending_zh",
    zhTitle: typeof rec.zhTitle === "string" ? rec.zhTitle : undefined,
    markdown: typeof rec.markdown === "string" ? rec.markdown : "",
    pdfUrl: typeof rec.pdfUrl === "string" ? rec.pdfUrl : undefined,
    overviewUrl: typeof rec.overviewUrl === "string" ? rec.overviewUrl : "",
    absUrl: typeof rec.absUrl === "string" ? rec.absUrl : "",
    error: typeof rec.error === "string" ? rec.error : undefined,
  };
}

async function requestPaperOverview(cleanId: string, refresh: boolean): Promise<PaperOverviewPayload> {
  const res = await fetch(
    `/__notes/paper-overview?id=${encodeURIComponent(cleanId)}${refresh ? "&refresh=1" : ""}`,
    { cache: "no-store" },
  );
  let data: PaperOverviewPayload;
  try {
    data = parseOverviewPayload(await res.json());
  } catch {
    throw new Error(`解析 alphaXiv 导读响应失败 (HTTP ${res.status})`);
  }
  if (!res.ok || !data.ok) throw new Error(data.error || `alphaXiv 导读拉取失败 (HTTP ${res.status})`);
  if (data.source === "overview_zh" && data.markdown) putOverviewCache(cleanId, data);
  return data;
}

export async function fetchPaperOverviewCached(paperId: string): Promise<PaperOverviewPayload> {
  const cleanId = extractCleanPaperId(paperId) || paperId.replace(/v\d+$/i, "");
  const cached = overviewCache.get(cleanId);
  if (cached?.source === "overview_zh" && cached.markdown) return cached;
  return requestPaperOverview(cleanId, false);
}

export async function fetchPaperOverviewRefresh(paperId: string): Promise<PaperOverviewPayload> {
  const cleanId = extractCleanPaperId(paperId) || paperId.replace(/v\d+$/i, "");
  overviewCache.delete(cleanId);
  return requestPaperOverview(cleanId, true);
}

function PaperCitationChip({
  inlineContent,
}: {
  inlineContent: { props: { paperId: string; title: string; authors: string; url: string } };
}) {
  const citation = useContext(NotesCitationContext);
  const chipRef = useRef<HTMLSpanElement>(null);
  const { authors, paperId, title, url } = inlineContent.props;
  const cleanId = extractCleanPaperId(paperId) || extractCleanPaperId(url) || paperId.replace(/v\d+$/i, "");
  const info: CitedPaperInfo = {
    paperId: cleanId || paperId,
    title: title || paperId || "文献",
    authors,
    url: url || (cleanId ? alphaXivAbsUrl(cleanId) : ""),
  };
  const openHover = () => {
    const el = chipRef.current;
    if (!el) return;
    if (cleanId) prefetchPaperPdf(cleanId);
    const r = el.getBoundingClientRect();
    citation.showPaperHover({ ...info, rect: { left: r.left, top: r.top, bottom: r.bottom, width: r.width } });
  };
  return (
    <span
      ref={chipRef}
      role="button"
      tabIndex={0}
      onMouseEnter={openHover}
      onMouseLeave={() => citation.scheduleHidePaperHover()}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        citation.openPaperInSidebar(info);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          citation.openPaperInSidebar(info);
        }
      }}
      className="orx-paper-citation-chip mx-0.5 inline-flex max-w-64 cursor-pointer items-center gap-1 rounded border border-accent-blue-border bg-accent-blue-subtle px-1.5 py-0.5 align-baseline text-xs font-medium text-text hover:border-border-strong"
    >
      <BookOpen size={11} className="shrink-0 text-accent-blue-strong" />
      <span className="truncate">{title || cleanId || "文献"}</span>
    </span>
  );
}

export const paperCitationSpec = createReactInlineContentSpec(
  {
    type: "paperCitation",
    propSchema: { paperId: { default: "" }, title: { default: "" }, authors: { default: "" }, url: { default: "" } },
    content: "none",
  },
  {
    render: (props) => <PaperCitationChip inlineContent={props.inlineContent} />,
    toExternalHTML: (props) => {
      const id = props.inlineContent.props.paperId;
      const title = props.inlineContent.props.title || id;
      const href = props.inlineContent.props.url || (id ? alphaXivAbsUrl(id) : "");
      return href ? <a href={href}>{`[${id || "Paper"}] ${title}`}</a> : <span>{`[${id || "Paper"}] ${title}`}</span>;
    },
  },
);

export function PaperHoverPopover({
  target, editable, onMouseEnter, onMouseLeave, onOpenSidebar, onInsertSummary, onInsertFourElements,
}: {
  target: PaperHoverTarget; editable: boolean; onMouseEnter: () => void; onMouseLeave: () => void;
  onOpenSidebar: (paper: CitedPaperInfo) => void;
  onInsertSummary: (paper: CitedPaperInfo) => Promise<void>;
  onInsertFourElements: (paper: CitedPaperInfo) => Promise<void>;
}) {
  const [busyMode, setBusyMode] = useState<"summary" | "four" | null>(null);
  const cleanId =
    extractCleanPaperId(target.paperId) ||
    extractCleanPaperId(target.url) ||
    (target.paperId || "").replace(/v\d+$/i, "");
  const pdfReaderHref = cleanId ? alphaXivPdfReaderUrl(cleanId) : "";
  const absHref = cleanId ? alphaXivAbsUrl(cleanId) : target.url;
  const width = 344;
  const left =
    typeof window !== "undefined"
      ? Math.min(window.innerWidth - width - 12, Math.max(12, target.rect.left))
      : target.rect.left;
  const placeAbove = typeof window !== "undefined" && target.rect.bottom + 156 > window.innerHeight;
  const top = placeAbove ? Math.max(12, target.rect.top - 142) : target.rect.bottom + 6;

  const runInsert = async (mode: "summary" | "four") => {
    setBusyMode(mode);
    try {
      if (mode === "summary") await onInsertSummary(target);
      else await onInsertFourElements(target);
    } finally {
      setBusyMode(null);
    }
  };

  return (
    <div
      role="dialog"
      aria-label="文献快捷操作"
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
      onMouseDown={(e) => e.stopPropagation()}
      style={{ left: `${left}px`, top: `${top}px`, width: `${width}px` }}
      className="orx-paper-hover-card fixed z-50 rounded-lg border border-border bg-background p-2.5 text-xs text-text shadow-popover"
    >
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="line-clamp-2 font-semibold leading-snug text-text" title={target.title}>
            {target.title}
          </div>
          <div className="mt-0.5 flex items-center gap-1.5 text-2xs text-muted">
            {cleanId && <span className="font-mono">arXiv:{cleanId}</span>}
            {target.authors && <span className="truncate">· {target.authors}</span>}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          {pdfReaderHref && (
            <a
              href={pdfReaderHref}
              target="_blank"
              rel="noopener noreferrer"
              data-paper-open-alphaxiv-pdf
              aria-label="在 alphaXiv 阅读器打开 (/pdf)"
              title="在 alphaXiv 阅读器打开 (/pdf)"
              className="flex size-6 items-center justify-center rounded text-accent-blue-strong hover:bg-accent-blue-subtle"
            >
              <Highlighter size={11.5} />
            </a>
          )}
          {absHref && (
            <a
              href={absHref}
              target="_blank"
              rel="noopener noreferrer"
              data-paper-open-alphaxiv-abs
              aria-label="打开 alphaXiv 摘要页 (/abs)"
              title="打开 alphaXiv 摘要页 (/abs)"
              className="flex size-6 items-center justify-center rounded text-muted hover:bg-surface hover:text-text"
            >
              <ExternalLink size={11} />
            </a>
          )}
        </div>
      </div>
      <div className="mt-2 flex flex-wrap items-center gap-1 border-t border-border-variant/70 pt-2">
        <button
          type="button"
          onClick={() => onOpenSidebar(target)}
          className="inline-flex h-6.5 cursor-pointer items-center gap-1 rounded-md bg-text px-2 text-2xs font-medium text-background hover:opacity-90"
        >
          <PanelRightOpen size={11} />
          <span>右侧精读</span>
        </button>
        {editable && (
          <>
            <button
              type="button"
              disabled={busyMode !== null}
              onClick={() => void runInsert("summary")}
              className="inline-flex h-6.5 cursor-pointer items-center gap-1 rounded-md border border-border-variant bg-surface px-2 text-2xs text-subtext hover:border-border hover:text-text disabled:opacity-50"
            >
              {busyMode === "summary" ? <Loader2 size={10} className="motion-safe:animate-spin" /> : <Sparkles size={10} />}
              <span>插入摘要</span>
            </button>
            <button
              type="button"
              disabled={busyMode !== null}
              onClick={() => void runInsert("four")}
              className="inline-flex h-6.5 cursor-pointer items-center gap-1 rounded-md border border-border-variant bg-surface px-2 text-2xs text-subtext hover:border-border hover:text-text disabled:opacity-50"
            >
              {busyMode === "four" ? <Loader2 size={10} className="motion-safe:animate-spin" /> : <ListChecks size={10} />}
              <span>四要素结构</span>
            </button>
          </>
        )}
      </div>
    </div>
  );
}

type CompanionSidebarTab = "guide" | "annotations" | "ask";
type GuideViewMode = "overview" | "fulltext";

const GUIDE_SUBMODES = [
  { id: "overview", label: "中文导读" },
  { id: "fulltext", label: "全文文本" },
] as const;

const SIDEBAR_QUICK_PROMPTS = [
  "用中文按「任务 · 问题 · 核心方法 · 关键结果」总结这篇论文",
  "提炼本文最值得借鉴的公式、算法或实验设计细节",
  "指出这篇论文的局限性与可改进方向",
] as const;

const makeSidebarBlockId = () => `psb-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;

/**
 * Non-duplicating companion sidebar for cited/open papers:
 * NEVER renders a duplicate second PDF canvas side-by-side!
 * Focuses exclusively on:
 *   1. `导读/全文` (Chinese AI Overview + Fulltext Markdown, plus direct external `/pdf` link)
 *   2. `批注汇总` (Persisted highlights/notes + reading progress, click to jump back to page & excerpt)
 *   3. `问 OpenResearch` (Embedded co-reading Agent chat)
 */
export function PaperReaderSidebar({
  paper, editable, onClose, onInsertBlocks, onJumpToAnnotation,
}: {
  paper: CitedPaperInfo; editable: boolean; onClose: () => void;
  onInsertBlocks: (blocks: NoteBlockLike[], afterBlockId?: string) => void;
  onJumpToAnnotation?: (annotation: PaperAnnotation) => void;
}) {
  const workspace = useWorkspace();
  const host = useContext(NotesHostContext);
  const cleanId =
    extractCleanPaperId(paper.paperId) ||
    extractCleanPaperId(paper.url) ||
    extractAlphaXivPaperId(paper.url || "") ||
    (paper.paperId || "").replace(/v\d+$/i, "");
  const absUrl = cleanId ? alphaXivAbsUrl(cleanId) : paper.url || "";
  const arxivUrl = cleanId ? arxivAbsUrl(cleanId) : "";
  const pdfReaderHref = cleanId ? alphaXivPdfReaderUrl(cleanId) : "";

  const [tab, setTab] = useState<CompanionSidebarTab>("guide");
  const [guideMode, setGuideMode] = useState<GuideViewMode>("overview");
  const [width, setWidth] = useState(420);
  const [overviewMd, setOverviewMd] = useState("");
  const [zhTitle, setZhTitle] = useState("");
  const [loadingOverview, setLoadingOverview] = useState(false);
  const [overviewError, setOverviewError] = useState<string | null>(null);
  const [fullTextMd, setFullTextMd] = useState("");
  const [loadingFullText, setLoadingFullText] = useState(false);
  const [fullTextError, setFullTextError] = useState<string | null>(null);
  const [fullTextReloadNonce, setFullTextReloadNonce] = useState(0);
  const [chatSid, setChatSid] = useState("");
  const [chatPid, setChatPid] = useState("");
  const [quotedExcerpt, setQuotedExcerpt] = useState<string | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);

  const annotations = usePaperAnnotations(cleanId);

  const projectsQuery = useQuery({
    ...workspace.queries.listProjectsQuery(),
    enabled: tab === "ask",
    staleTime: 60_000,
  });
  const harnessesQuery = useQuery({
    ...workspace.queries.getHarnessesQuery(),
    enabled: tab === "ask",
    staleTime: 30_000,
  });

  useEffect(() => () => { dragCleanupRef.current?.(); }, []);

  const loadOverview = useCallback(async (refresh: boolean) => {
    if (!cleanId) return;
    setLoadingOverview(true);
    setOverviewError(null);
    try {
      const data = refresh ? await fetchPaperOverviewRefresh(cleanId) : await fetchPaperOverviewCached(cleanId);
      setOverviewMd(data.markdown || "");
      setZhTitle(data.zhTitle || "");
    } catch (err) {
      setOverviewError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoadingOverview(false);
    }
  }, [cleanId]);

  useEffect(() => {
    setOverviewMd("");
    setZhTitle("");
    setOverviewError(null);
    setFullTextMd("");
    setFullTextError(null);
    setChatSid("");
    setChatPid("");
    setQuotedExcerpt(null);
    if (cleanId) {
      prefetchPaperPdf(cleanId);
      void loadOverview(false);
    }
  }, [cleanId, loadOverview]);

  useEffect(() => {
    if (!cleanId || tab !== "guide" || guideMode !== "fulltext") return undefined;
    const state = { cancelled: false };
    setLoadingFullText(true);
    setFullTextError(null);
    void (async () => {
      try {
        const res = await fetch(`/__notes/paper-overview?id=${encodeURIComponent(cleanId)}&fulltext=1`, { cache: "no-store" });
        const raw: unknown = await res.json();
        const rec = isRecord(raw) ? raw : {};
        if (!res.ok || !rec.ok) {
          throw new Error(typeof rec.error === "string" && rec.error ? rec.error : `HTTP ${res.status}`);
        }
        if (!state.cancelled) {
          setFullTextMd(typeof rec.fullTextMarkdown === "string" ? rec.fullTextMarkdown : "");
        }
      } catch (err) {
        if (!state.cancelled) setFullTextError(err instanceof Error ? err.message : String(err));
      } finally {
        if (!state.cancelled) setLoadingFullText(false);
      }
    })();
    return () => { state.cancelled = true; };
  }, [cleanId, fullTextReloadNonce, guideMode, tab]);

  const digest = useMemo(
    () => extractPaperAcademicDigest(overviewMd, zhTitle || paper.title),
    [overviewMd, paper.title, zhTitle],
  );

  const sidebarTabs = useMemo(
    () => [
      { id: "guide" as const, icon: <Sparkles size={11} />, label: "导读/全文" },
      {
        id: "annotations" as const,
        icon: <Highlighter size={11} />,
        label: "批注汇总",
        badge: annotations.length > 0 ? <span className="font-mono text-2xs text-muted">{annotations.length}</span> : undefined,
      },
      { id: "ask" as const, icon: <MessagesSquare size={11} />, label: "问 OpenResearch" },
    ],
    [annotations.length],
  );

  const startWidthDrag = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const startX = e.clientX;
    const startW = width;
    const onMove = (mv: PointerEvent) => setWidth(Math.min(680, Math.max(300, startW + (startX - mv.clientX))));
    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", cleanup);
      window.removeEventListener("pointercancel", cleanup);
      dragCleanupRef.current = null;
    };
    dragCleanupRef.current = cleanup;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", cleanup);
    window.addEventListener("pointercancel", cleanup);
  };

  const ensureSidebarSession = useCallback(async (): Promise<EnsuredChatSession> => {
    if (chatSid) return { sessionId: chatSid, projectId: chatPid || host.currentProjectId || "" };
    const pid = host.currentProjectId || projectsQuery.data?.[0]?.id;
    if (!pid) throw new Error("请先在左侧选择一个项目以启动 OpenResearch 共读");
    const harnesses = harnessesQuery.data ?? [];
    const chosen =
      (host.preferredHarness ? harnesses.find((h) => h.id === host.preferredHarness && h.agentReady) : undefined) ??
      harnesses.find((h) => h.agentReady) ??
      harnesses.at(0);
    const hid: HarnessId = chosen?.id ?? host.preferredHarness ?? "codex";
    const created = await createChatSession(workspace, pid, hid, { model: host.preferredModel ?? undefined });
    setChatSid(created.id);
    setChatPid(created.projectId);
    return {
      sessionId: created.id,
      projectId: created.projectId,
      contextPreamble: `共读论文：《${zhTitle || paper.title}》(${cleanId ? `arXiv:${cleanId}` : absUrl})\n${
        overviewMd ? `官方中文导读节选：\n${overviewMd.slice(0, 2600)}` : ""
      }`,
    };
  }, [
    absUrl, chatPid, chatSid, cleanId, harnessesQuery.data, host.currentProjectId,
    host.preferredHarness, host.preferredModel, overviewMd, paper.title, projectsQuery.data, workspace, zhTitle,
  ]);

  return (
    <aside
      style={{ width: `${width}px` }}
      aria-label="右侧文献精读栏"
      data-paper-reader-sidebar
      data-paper-sidebar-no-pdf-duplicate="true"
      className="orx-paper-reader-sidebar relative flex shrink-0 flex-col border-s border-border-variant bg-background text-text"
    >
      <div
        role="separator"
        tabIndex={0}
        aria-orientation="vertical"
        aria-label="拖拽调节文献侧栏宽度"
        onPointerDown={startWidthDrag}
        onDoubleClick={() => setWidth(420)}
        onKeyDown={(ev) => {
          if (ev.key === "ArrowLeft" || ev.key === "ArrowRight") {
            ev.preventDefault();
            setWidth((w) => Math.min(680, Math.max(300, w + (ev.key === "ArrowLeft" ? 1 : -1) * (ev.shiftKey ? 48 : 16))));
          }
        }}
        className="absolute inset-y-0 -start-1 z-20 w-2 cursor-col-resize hover:bg-resizer-hover active:bg-border-strong"
      />

      <div className="flex shrink-0 items-start justify-between gap-2 border-b border-border-variant px-3 py-2.5">
        <div className="min-w-0 flex-1">
          <div className="line-clamp-2 text-xs font-semibold leading-snug text-text" title={zhTitle || paper.title}>
            {zhTitle || paper.title}
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-1.5 text-2xs text-muted">
            {cleanId && <span className="font-mono">arXiv:{cleanId}</span>}
            {pdfReaderHref && (
              <a
                href={pdfReaderHref}
                target="_blank"
                rel="noopener noreferrer"
                data-paper-open-alphaxiv-pdf
                aria-label="在 alphaXiv 阅读器打开 (/pdf)"
                className="inline-flex items-center gap-0.5 rounded border border-accent-blue-border bg-accent-blue-subtle/60 px-1.5 py-0.5 font-medium text-accent-blue-strong no-underline hover:bg-accent-blue-subtle"
              >
                <Highlighter size={9.5} />
                <span>在 alphaXiv 阅读器打开 (/pdf)</span>
              </a>
            )}
            {editable && (
              <>
                <button
                  type="button"
                  onClick={() => {
                    onInsertBlocks(buildSummaryNoteBlocks(paper, digest.summary), paper.anchorBlockId ?? undefined);
                    showAlert("已插入中文摘要到正文", "success");
                  }}
                  className="inline-flex cursor-pointer items-center gap-0.5 rounded border border-border-variant bg-surface px-1.5 py-0.5 text-2xs text-subtext hover:border-border hover:text-text"
                >
                  <Sparkles size={9.5} />
                  <span>插入摘要</span>
                </button>
                <button
                  type="button"
                  onClick={() => {
                    onInsertBlocks(buildFourElementsNoteBlocks(paper, digest), paper.anchorBlockId ?? undefined);
                    showAlert("已插入四要素结构到正文", "success");
                  }}
                  className="inline-flex cursor-pointer items-center gap-0.5 rounded border border-border-variant bg-surface px-1.5 py-0.5 text-2xs text-subtext hover:border-border hover:text-text"
                >
                  <ListChecks size={9.5} />
                  <span>四要素</span>
                </button>
              </>
            )}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          {absUrl && (
            <a
              href={absUrl}
              target="_blank"
              rel="noopener noreferrer"
              data-paper-open-alphaxiv-abs
              aria-label="外部打开 alphaXiv (/abs)"
              title="外部打开 alphaXiv 摘要页 (/abs)"
              className="flex size-6 items-center justify-center rounded text-muted hover:bg-surface hover:text-text"
            >
              <ExternalLink size={12} />
            </a>
          )}
          {arxivUrl && (
            <a
              href={arxivUrl}
              target="_blank"
              rel="noopener noreferrer"
              data-paper-open-arxiv-abs
              aria-label="外部打开 arXiv"
              title="在 arXiv 原站打开"
              className="inline-flex h-6 items-center rounded px-1 text-2xs text-muted no-underline hover:bg-surface hover:text-text"
            >
              arXiv
            </a>
          )}
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭右侧文献栏"
            className="flex size-6 cursor-pointer items-center justify-center rounded text-muted hover:bg-surface hover:text-text"
          >
            <X size={13} />
          </button>
        </div>
      </div>

      <div className="flex shrink-0 flex-wrap items-center justify-between gap-1.5 border-b border-border-variant/70 bg-surface/25 px-2.5 py-1.5">
        <NotesSegmentedTabs<CompanionSidebarTab> size="xs" value={tab} onChange={setTab} items={sidebarTabs} />
        {tab === "guide" && cleanId && (
          <div className="flex items-center gap-1">
            <NotesSegmentedTabs<GuideViewMode> size="xs" value={guideMode} onChange={setGuideMode} items={GUIDE_SUBMODES} />
            <button
              type="button"
              aria-label="刷新导读或全文"
              disabled={guideMode === "overview" ? loadingOverview : loadingFullText}
              onClick={() => {
                if (guideMode === "overview") void loadOverview(true);
                else setFullTextReloadNonce((n) => n + 1);
              }}
              className="grid size-6 cursor-pointer place-items-center rounded text-subtext hover:bg-surface hover:text-text disabled:opacity-50"
            >
              <RefreshCw
                size={10.5}
                className={(guideMode === "overview" ? loadingOverview : loadingFullText) ? "motion-safe:animate-spin" : undefined}
              />
            </button>
          </div>
        )}
      </div>

      {tab === "guide" && (
        guideMode === "overview" ? (
          <div data-paper-sidebar-panel="overview" className="min-h-0 flex-1 overflow-y-auto p-3.5 [scrollbar-width:thin]">
            {loadingOverview ? (
              <div className="flex items-center gap-2 py-8 text-xs text-muted">
                <Loader2 size={14} className="motion-safe:animate-spin" />
                <span>正在拉取 alphaXiv 中文导读…</span>
              </div>
            ) : overviewError ? (
              <div className="flex flex-col items-center gap-2 py-8 text-center text-xs text-subtext">
                <span>{overviewError}</span>
                <button
                  type="button"
                  onClick={() => void loadOverview(true)}
                  className="cursor-pointer rounded-md border border-border bg-surface px-2.5 py-1 text-text hover:bg-panel"
                >
                  重试拉取
                </button>
              </div>
            ) : overviewMd ? (
              <PaperOverview markdown={overviewMd} />
            ) : (
              <div className="py-8 text-center text-xs text-muted">暂无中文导读</div>
            )}
          </div>
        ) : (
          <div data-paper-sidebar-panel="fulltext" className="flex min-h-0 flex-1 flex-col overflow-hidden">
            {loadingFullText ? (
              <div className="flex items-center gap-2 p-3.5 text-xs text-muted">
                <Loader2 size={14} className="motion-safe:animate-spin" />
                <span>正在从 alphaXiv 拉取论文完整原文…</span>
              </div>
            ) : fullTextError ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-2.5 p-6 text-center text-xs text-subtext">
                <span>拉取论文纯文本失败（{fullTextError}）</span>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setFullTextReloadNonce((n) => n + 1)}
                    className="cursor-pointer rounded-md border border-border bg-surface px-2.5 py-1 text-text hover:bg-panel"
                  >
                    重试拉取
                  </button>
                  {pdfReaderHref && (
                    <a
                      href={pdfReaderHref}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="rounded-md border border-accent-blue-border bg-accent-blue-subtle px-2.5 py-1 text-accent-blue-strong no-underline"
                    >
                      在 alphaXiv 阅读器打开 (/pdf)
                    </a>
                  )}
                </div>
              </div>
            ) : fullTextMd ? (
              <div className="orx-chat-embed-md min-h-0 flex-1 select-text overflow-y-auto p-3.5 text-xs leading-relaxed [scrollbar-width:thin]">
                <Md text={fullTextMd} />
              </div>
            ) : (
              <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs text-muted">
                <span>alphaXiv 暂未提供该篇论文的纯文本原文，可直接在 alphaXiv 阅读器中打开 PDF</span>
                {pdfReaderHref && (
                  <a
                    href={pdfReaderHref}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="rounded-md border border-accent-blue-border bg-accent-blue-subtle px-2.5 py-1 text-accent-blue-strong no-underline"
                  >
                    在 alphaXiv 阅读器打开 (/pdf)
                  </a>
                )}
              </div>
            )}
          </div>
        )
      )}

      {tab === "annotations" && (
        <div data-paper-sidebar-panel="annotations" className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <PaperAnnotationsPanel
            paperKey={cleanId}
            paperTitle={zhTitle || paper.title}
            editable={editable}
            onJumpToAnnotation={onJumpToAnnotation}
            onAskAnnotation={(sel) => {
              setQuotedExcerpt(`${formatPdfPageTag(sel.page, sel.endPage)}\n${formatPdfSelectionQuote(sel)}`);
              setTab("ask");
            }}
            onInsertSummaryMarkdown={(md) => {
              const blocks = paperParagraphBlocks(md, makeSidebarBlockId);
              if (blocks) onInsertBlocks(blocks, paper.anchorBlockId ?? undefined);
            }}
          />
        </div>
      )}

      {tab === "ask" && (
        <div data-paper-sidebar-panel="ask" className="flex min-h-0 flex-1 flex-col p-2.5">
          <EmbeddedChatPane
            sessionId={chatSid}
            projectId={chatPid || host.currentProjectId || ""}
            heightPx={typeof window !== "undefined" ? Math.max(240, window.innerHeight - 280) : 400}
            editable={editable}
            onEnsureSession={ensureSidebarSession}
            quickPrompts={SIDEBAR_QUICK_PROMPTS}
            quotedExcerpt={quotedExcerpt}
            onClearQuotedExcerpt={() => setQuotedExcerpt(null)}
            emptyHint="基于本文献的 alphaXiv 中文导读与原文，与本地 OpenResearch 共读讨论"
            composerPlaceholder="与 OpenResearch 共读讨论此论文…"
            contextBadge="已挂载文献中文导读"
            distillLabel="写入正文"
            onExtractMarkdown={(md) => {
              onInsertBlocks(
                [{ type: "paragraph", content: [{ type: "text", text: md, styles: {} }] }],
                paper.anchorBlockId ?? undefined,
              );
              showAlert("已沉淀到笔记正文", "success");
            }}
          />
        </div>
      )}
    </aside>
  );
}

export function PaperCitationPluginView(props: import("../../pluginTypes").NoteInlinePluginRenderProps) {
  const raw = props.inlineContent.props;
  const s = (k: string) => (typeof raw[k] === "string" ? raw[k] : "");
  return (
    <PaperCitationChip
      inlineContent={{
        props: {
          paperId: s("paperId"),
          title: s("title"),
          authors: s("authors"),
          url: s("url"),
        },
      }}
    />
  );
}
