import { lazy, Suspense, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { createReactBlockSpec, type ReactCustomBlockRenderProps } from "@blocknote/react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookOpen, Check, ChevronRight, ExternalLink, FileText, GitBranch, Highlighter, Link2, ListChecks,
  Loader2, Maximize2, MessagesSquare, Minimize2, NotebookPen, Pencil, Pin, RefreshCw, Search, Sparkles, Trash2, X,
} from "lucide-react";
import {
  createChatSession, m, Md, openSideChat, resolvePaper, searchPapers, showAlert,
  useMachines, useWorkspace, type ChatSession, type HarnessId,
} from "../../host";
import { copyToClipboard } from "../../notesClipboard";
import { useCapsulePinActions } from "../../NoteCardFrame";
import { alphaXivAbsUrl, extractAlphaXivPaperId } from "../../notesStore";
import {
  BlockFullscreenOverlay, CapsuleIconButton, handleMarkdownTextareaShortcut, InlineRenameInput, NotesSegmentedTabs,
} from "../../NotesUiPrimitives";
import { buildSideChatTree } from "../chat/chatEmbedHelpers";
import { EmbeddedChatPane, NotesHostContext, type EnsuredChatSession } from "../chat/NotesChatEmbed";
import { extractPaperAcademicDigest, fetchPaperOverviewCached, fetchPaperOverviewRefresh } from "./PaperCitationSystem";
import {
  alphaXivPdfReaderUrl, arxivAbsUrl, extractCleanPaperId, formatPdfPageTag, formatPdfSelectionQuote,
  type PaperPdfSelection,
} from "./paperListModel";
import { PaperOverview } from "./PaperOverview";
import { notePdfAssetUrl, prefetchPaperPdf } from "./paperPdfPrefetch";
import { PaperQuickAskWidget } from "./PaperQuickAskWidget";

const LazyFastPaperPdfViewer = lazy(() =>
  import("./FastPaperPdfViewer").then((mod) => ({ default: mod.FastPaperPdfViewer })),
);
const LazyNotesChatMindMap = lazy(() =>
  import("../chat/NotesChatMindMap").then((mod) => ({ default: mod.NotesChatMindMap })),
);

type PaperCardTab = "ai" | "paper" | "notes" | "ask";

const CARD_TABS: readonly { id: PaperCardTab; label: string; icon: React.ReactNode }[] = [
  { id: "ai", label: "中文 AI 导读", icon: <Sparkles size={11.5} /> },
  { id: "paper", label: "原文 PDF", icon: <FileText size={11.5} /> },
  { id: "notes", label: "阅读笔记", icon: <NotebookPen size={11.5} /> },
  { id: "ask", label: "问 OpenResearch", icon: <MessagesSquare size={11.5} /> },
];

const QUICK_PAPER_PROMPTS = [
  "用中文按「研究问题 · 核心方法 · 关键公式 · 实验结论」精炼这篇论文",
  "拆解这篇论文的核心算法流程与符号定义",
  "结合当前项目，指出这篇论文可直接借鉴的设计与潜在局限",
] as const;

function appendSectionToUserNote(existing: string, heading: string, body: string): string {
  const clean = body.trim();
  if (!clean) return existing;
  const block = `### ${heading}\n\n${clean}`;
  return existing.trim() ? `${existing.trim()}\n\n---\n\n${block}` : block;
}

const PAPER_CARD_BLOCK_CONFIG = {
  type: "paperCard",
  propSchema: {
    paperId: { default: "" }, title: { default: "" }, zhTitle: { default: "" }, authors: { default: "" },
    url: { default: "" }, pdfUrlCache: { default: "" }, collapsed: { default: true },
    activeTab: { default: "ai" as const, values: ["ai", "paper", "notes", "ask"] as const },
    paperViewMode: { default: "pdf" as const, values: ["pdf", "markdown"] as const },
    aiOverviewCache: { default: "" }, aiOverviewSource: { default: "" }, fullTextCache: { default: "" }, userNote: { default: "" },
    chatSessionId: { default: "" }, chatProjectId: { default: "" }, widthPx: { default: 0 }, heightPx: { default: 420 },
  },
  content: "none",
} as const;

type PaperCardBlockRenderProps = ReactCustomBlockRenderProps<typeof PAPER_CARD_BLOCK_CONFIG>;

interface PaperCardBlockViewProps {
  block: {
    id: string;
    type: "paperCard";
    props: PaperCardBlockRenderProps["block"]["props"];
  };
  editor: {
    readonly isEditable: boolean;
    updateBlock: (block: { id: string }, patch: { props?: Record<string, unknown> }) => void;
    removeBlocks: (blocks: readonly { id: string }[]) => void;
  };
}

function PaperCardBlockView(props: PaperCardBlockViewProps) {
  const workspace = useWorkspace();
  const queryClient = useQueryClient();
  const host = useContext(NotesHostContext);
  const { owner } = useMachines();
  const [pinActions, togglePinActions] = useCapsulePinActions();
  const editable = props.editor.isEditable;

  const {
    paperId: rawPaperId,
    title: rawTitle,
    zhTitle: rawZhTitle,
    url: rawUrl,
    pdfUrlCache: rawPdfUrl,
    aiOverviewSource: storedSource,
    chatSessionId: rawChatSid,
    chatProjectId: rawChatPid,
  } = props.block.props;
  const pdfAssetUrl = notePdfAssetUrl(rawUrl.trim()) || notePdfAssetUrl(rawPdfUrl.trim());
  const cleanId = pdfAssetUrl
    ? ""
    : extractCleanPaperId(rawPaperId) ||
      extractCleanPaperId(rawUrl) ||
      extractAlphaXivPaperId(rawUrl) ||
      rawPaperId.trim().replace(/v\d+$/i, "");
  const readerKey = cleanId || pdfAssetUrl;
  const storedOverview =
    (cleanId && storedSource === "overview_zh") || (pdfAssetUrl && storedSource === "local_zh")
      ? props.block.props.aiOverviewCache
      : "";
  const chatSessionId = rawChatSid.trim();
  const chatProjectId = rawChatPid.trim();
  const contentHeightPx = Math.min(1000, Math.max(240, props.block.props.heightPx || 420));

  const [collapsed, setCollapsed] = useState(props.block.props.collapsed);
  const [activeTab, setActiveTab] = useState<PaperCardTab>(props.block.props.activeTab);
  const [fullscreen, setFullscreen] = useState(false);
  const [renamingTitle, setRenamingTitle] = useState(false);
  const [searchInput, setSearchInput] = useState("");
  const [resolving, setResolving] = useState(false);
  const [searchHits, setSearchHits] = useState<Array<{ paperId: string; title: string }>>([]);
  const [zhTitle, setZhTitle] = useState(rawZhTitle.trim());
  const [overviewMd, setOverviewMd] = useState(storedOverview);
  const [loadingOverview, setLoadingOverview] = useState(false);
  const [overviewError, setOverviewError] = useState<string | null>(null);
  const [noteDraft, setNoteDraft] = useState(props.block.props.userNote);
  const [previewNote, setPreviewNote] = useState(false);
  const [quotedExcerpt, setQuotedExcerpt] = useState<string | null>(null);
  const [sideMapOpen, setSideMapOpen] = useState(false);
  const [selectedSideId, setSelectedSideId] = useState<string | null>(null);
  const [creatingBranch, setCreatingBranch] = useState(false);
  const [pdfPage, setPdfPage] = useState<{ page: number; totalPages: number }>({ page: 1, totalPages: 0 });
  const [livePdfSelection, setLivePdfSelection] = useState<PaperPdfSelection | null>(null);
  const [latchedPdfSelection, setLatchedPdfSelection] = useState<PaperPdfSelection | null>(null);
  const [quickAskOpen, setQuickAskOpen] = useState(false);
  const [copiedLink, setCopiedLink] = useState(false);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const reqSeqRef = useRef(0);
  const activePdfSelection = latchedPdfSelection ?? livePdfSelection;

  useEffect(() => { setCollapsed(props.block.props.collapsed); }, [props.block.props.collapsed]);
  useEffect(() => { setActiveTab(props.block.props.activeTab); }, [props.block.props.activeTab]);
  useEffect(() => { setNoteDraft(props.block.props.userNote); }, [props.block.props.userNote]);
  useEffect(() => { if (!collapsed && cleanId) prefetchPaperPdf(cleanId); }, [cleanId, collapsed]);

  const loadOverview = useCallback(async (refresh: boolean) => {
    if (!cleanId) return;
    const seq = (reqSeqRef.current += 1);
    setLoadingOverview(true);
    setOverviewError(null);
    try {
      const data = refresh ? await fetchPaperOverviewRefresh(cleanId) : await fetchPaperOverviewCached(cleanId);
      if (seq !== reqSeqRef.current) return;
      setOverviewMd(data.markdown || "");
      if (data.zhTitle) setZhTitle(data.zhTitle);
      if (editable && data.source === "overview_zh" && data.markdown) {
        props.editor.updateBlock(props.block, {
          props: {
            aiOverviewCache: data.markdown.slice(0, 14000),
            aiOverviewSource: "overview_zh",
            ...(data.zhTitle ? { zhTitle: data.zhTitle } : {}),
            ...(data.pdfUrl ? { pdfUrlCache: data.pdfUrl } : {}),
          },
        });
      }
    } catch (err) {
      if (seq === reqSeqRef.current) setOverviewError(err instanceof Error ? err.message : String(err));
    } finally {
      if (seq === reqSeqRef.current) setLoadingOverview(false);
    }
  }, [cleanId, editable, props.block, props.editor]);

  useEffect(() => {
    if ((collapsed && !fullscreen) || !cleanId || activeTab !== "ai" || overviewMd) return;
    void loadOverview(false);
  }, [activeTab, cleanId, collapsed, fullscreen, loadOverview, overviewMd]);

  const effectiveProjectId = chatProjectId || host.currentProjectId || "";
  const projectsQuery = useQuery({
    ...workspace.queries.listProjectsQuery(),
    enabled: (!collapsed || fullscreen) && activeTab === "ask",
    staleTime: 60_000,
  });
  const harnessesQuery = useQuery({
    ...workspace.queries.getHarnessesQuery(),
    enabled: (!collapsed || fullscreen) && activeTab === "ask",
    staleTime: 30_000,
  });
  const projectSessionsQuery = useQuery({
    ...workspace.queries.listChatSessionsQuery(effectiveProjectId),
    enabled: Boolean(chatSessionId && effectiveProjectId && sideMapOpen),
    staleTime: 20_000,
  });
  const sideTree = useMemo(
    () => buildSideChatTree(projectSessionsQuery.data ?? [], chatSessionId),
    [chatSessionId, projectSessionsQuery.data],
  );
  const selectedSideSession = useMemo<ChatSession | undefined>(
    () => (selectedSideId ? (projectSessionsQuery.data ?? []).find((s) => s.id === selectedSideId) : undefined),
    [projectSessionsQuery.data, selectedSideId],
  );

  const displayTitle = zhTitle || rawTitle.trim() || (cleanId ? `arXiv:${cleanId}` : pdfAssetUrl ? "本地 PDF 论文" : "嵌入论文卡片");

  const distillIntoCard = useCallback(
    (heading: string, body: string) => {
      if (!editable || !body.trim()) return;
      const next = appendSectionToUserNote(noteDraft, heading, body);
      setNoteDraft(next);
      props.editor.updateBlock(props.block, { props: { userNote: next } });
      showAlert("已沉淀到卡片阅读笔记", "success");
    },
    [editable, noteDraft, props.block, props.editor],
  );

  const ensurePaperSession = useCallback(async (): Promise<EnsuredChatSession> => {
    if (chatSessionId) return { sessionId: chatSessionId, projectId: effectiveProjectId };
    const pid = effectiveProjectId || projectsQuery.data?.[0]?.id;
    if (!pid) throw new Error("请先选择一个项目以启动 OpenResearch 问答");
    const harnesses = harnessesQuery.data ?? [];
    const chosen =
      (host.preferredHarness ? harnesses.find((h) => h.id === host.preferredHarness && h.agentReady) : undefined) ??
      harnesses.find((h) => h.agentReady) ??
      harnesses.at(0);
    const hid: HarnessId = chosen?.id ?? host.preferredHarness ?? "codex";
    const created = await createChatSession(workspace, pid, hid, { model: host.preferredModel ?? undefined });
    if (editable) {
      props.editor.updateBlock(props.block, { props: { chatSessionId: created.id, chatProjectId: created.projectId } });
    }
    return {
      sessionId: created.id,
      projectId: created.projectId,
      contextPreamble: `共读论文：《${displayTitle}》(${cleanId ? `arXiv:${cleanId}` : rawUrl})\n${
        overviewMd ? `中文导读：\n${overviewMd.slice(0, 2400)}` : ""
      }`,
    };
  }, [
    chatSessionId, cleanId, displayTitle, editable, effectiveProjectId, harnessesQuery.data,
    host.preferredHarness, host.preferredModel, overviewMd, projectsQuery.data, props.block,
    props.editor, rawUrl, workspace,
  ]);

  const handleStartSideBranch = useCallback(
    async (parentSid: string, excerpt?: string, question?: string) => {
      if (!parentSid || creatingBranch) return false;
      setCreatingBranch(true);
      try {
        const created = await openSideChat(workspace, parentSid);
        if (effectiveProjectId) {
          void queryClient.invalidateQueries({ queryKey: workspace.queries.listChatSessionsQuery(effectiveProjectId).queryKey });
        }
        setSideMapOpen(true);
        setSelectedSideId(created.id);
        if (excerpt || question?.trim()) {
          await workspace.api.sendChatMessage(
            created.id,
            question?.trim() || m.chat_asked_about_selection(),
            `ct_${crypto.randomUUID()}`,
            {},
            undefined,
            excerpt ? [{ text: excerpt }] : undefined,
          );
        }
        return true;
      } catch (err) {
        showAlert(err instanceof Error ? err.message : String(err), "error");
        return false;
      } finally {
        setCreatingBranch(false);
      }
    },
    [creatingBranch, effectiveProjectId, queryClient, workspace],
  );

  const bindPaper = (id: string, paperTitle: string, paperUrl?: string) => {
    const norm = extractCleanPaperId(id) || id.trim();
    props.editor.updateBlock(props.block, {
      props: {
        paperId: norm,
        title: paperTitle || `arXiv:${norm}`,
        url: paperUrl || alphaXivAbsUrl(norm),
        collapsed: false,
        activeTab: "ai",
      },
    });
    setCollapsed(false);
    setActiveTab("ai");
    setSearchHits([]);
    setSearchInput("");
  };

  const handleSearch = async () => {
    const q = searchInput.trim();
    if (!q || resolving) return;
    const directId = extractCleanPaperId(q) || extractAlphaXivPaperId(q);
    setResolving(true);
    try {
      if (directId) {
        const res = await resolvePaper(owner, directId).catch(() => null);
        const pid = (res?.paperId || directId).replace(/v\d+$/i, "");
        bindPaper(pid, res?.title?.trim() || `arXiv:${pid}`, alphaXivAbsUrl(pid));
        return;
      }
      const hits = await searchPapers(owner, q);
      setSearchHits(hits.slice(0, 8).map((h) => ({ paperId: h.paperId, title: h.title })));
    } catch (err) {
      showAlert(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setResolving(false);
    }
  };

  const switchTab = (next: PaperCardTab) => {
    setActiveTab(next);
    if (collapsed) setCollapsed(false);
    if (editable) props.editor.updateBlock(props.block, { props: { activeTab: next, collapsed: false } });
  };

  const alphaXivPdfHref = cleanId ? alphaXivPdfReaderUrl(cleanId) : "";
  const absHref = cleanId ? alphaXivAbsUrl(cleanId) : rawUrl.trim();
  const arxivHref = cleanId ? arxivAbsUrl(cleanId) : "";
  const hasNotes = Boolean(noteDraft.trim());

  const handleCopyPaperLink = () => {
    const targetUrl = alphaXivPdfHref || absHref || rawUrl.trim();
    const payload = targetUrl ? `${displayTitle} ${targetUrl}` : displayTitle;
    void copyToClipboard(payload, "已复制链接").then((ok) => {
      if (ok) {
        setCopiedLink(true);
        window.setTimeout(() => setCopiedLink(false), 1400);
      }
    });
  };

  const card = (
    <div
      data-paper-card-id={readerKey || undefined}
      data-paper-frameless="true"
      contentEditable={false}
      className={
        fullscreen
          ? "flex h-full w-full flex-col overflow-hidden bg-background p-4 text-text"
          : "orx-paper-card group/capsule relative my-1 flex min-w-0 flex-col bg-transparent text-text outline-none"
      }
    >
      {/* Frameless native toggle header row (no outer box border / no 框套框!) */}
      <div className="group/caphead flex min-h-7 items-center justify-between gap-2 py-0.5 select-none">
        {renamingTitle ? (
          <InlineRenameInput
            initialValue={displayTitle}
            ariaLabel="编辑文献卡片标题"
            onCommit={(v) => {
              setRenamingTitle(false);
              if (editable && v.trim()) props.editor.updateBlock(props.block, { props: { title: v.trim() } });
            }}
            onCancel={() => setRenamingTitle(false)}
            className="orx-ghost-input orx-capsule-title-btn min-w-0 flex-1 border-b border-border text-text select-text"
          />
        ) : (
          <div className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">
            {!fullscreen && (
              <button
                type="button"
                aria-expanded={!collapsed}
                aria-label={collapsed ? "展开文献卡片" : "折叠文献卡片"}
                onClick={() => {
                  const next = !collapsed;
                  setCollapsed(next);
                  if (editable) props.editor.updateBlock(props.block, { props: { collapsed: next } });
                }}
                className="orx-folio-toggle-btn shrink-0 cursor-pointer items-center justify-center rounded outline-none"
              >
                <ChevronRight
                  size={14}
                  className={`text-muted motion-safe:transition-transform ${!collapsed ? "rotate-90" : ""}`}
                />
              </button>
            )}
            <button
              type="button"
              onClick={() => {
                if (fullscreen) return;
                const next = !collapsed;
                setCollapsed(next);
                if (editable) props.editor.updateBlock(props.block, { props: { collapsed: next } });
              }}
              onDoubleClick={(e) => {
                e.stopPropagation();
                if (editable && readerKey) setRenamingTitle(true);
              }}
              title="单击展开/收起 · 双击重命名"
              className="orx-capsule-title-btn flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 overflow-hidden text-start text-text"
            >
              <BookOpen size={13.5} className="shrink-0 text-accent-blue-strong" />
              <span className="min-w-0 truncate">{displayTitle}</span>
              {cleanId && (
                <span className="hidden shrink-0 rounded bg-surface/80 px-1.5 py-0.5 font-mono text-2xs font-normal text-muted sm:inline">
                  {cleanId}
                </span>
              )}
              {hasNotes && (
                <span title="已记录个人笔记" className="inline-flex shrink-0 items-center text-muted">
                  <NotebookPen size={11} />
                </span>
              )}
            </button>
          </div>
        )}

        <div
          onMouseDown={(e) => e.stopPropagation()}
          className={`flex shrink-0 items-center gap-0.5 transition-opacity ${
            pinActions || fullscreen || !readerKey
              ? "opacity-100"
              : "opacity-0 group-hover/caphead:opacity-100 focus-within:opacity-100"
          }`}
        >
          {editable && readerKey && (
            <CapsuleIconButton ariaLabel="重命名" title="重命名" onClick={() => setRenamingTitle(true)}>
              <Pencil size={12} />
            </CapsuleIconButton>
          )}
          {readerKey && (
            <CapsuleIconButton
              ariaLabel="复制链接"
              title="复制链接"
              onClick={handleCopyPaperLink}
            >
              {copiedLink ? <Check size={12} className="text-ink-green" /> : <Link2 size={12} />}
            </CapsuleIconButton>
          )}
          {alphaXivPdfHref && (
            <a
              href={alphaXivPdfHref}
              target="_blank"
              rel="noopener noreferrer"
              data-paper-open-alphaxiv-pdf
              aria-label="在 alphaXiv 阅读器打开 (/pdf)"
              title="在 alphaXiv 阅读器打开 (/pdf)，支持在线批注与助手同步"
              className="inline-flex h-6 items-center gap-1 rounded border border-accent-blue-border bg-accent-blue-subtle/60 px-1.5 text-2xs font-medium text-accent-blue-strong no-underline hover:bg-accent-blue-subtle"
            >
              <Highlighter size={11} />
              <span className="hidden sm:inline">/pdf</span>
            </a>
          )}
          {absHref && (
            <a
              href={absHref}
              target="_blank"
              rel="noopener noreferrer"
              data-paper-open-alphaxiv-abs
              aria-label={pdfAssetUrl ? m.chat_sources() : "外部打开 alphaXiv (/abs)"}
              title={pdfAssetUrl ? m.chat_sources() : "在 alphaXiv 打开摘要页 (/abs)"}
              className="flex size-6 items-center justify-center rounded text-subtext no-underline hover:bg-surface hover:text-text"
            >
              <ExternalLink size={12} />
            </a>
          )}
          {readerKey && (
            <CapsuleIconButton
              active={fullscreen}
              ariaPressed={fullscreen}
              ariaLabel={fullscreen ? "退出全屏" : "全屏展开"}
              title={fullscreen ? "退出全屏 (Esc)" : "全屏展开"}
              onClick={() => {
                if (collapsed && !fullscreen) setCollapsed(false);
                setFullscreen((v) => !v);
              }}
            >
              {fullscreen ? <Minimize2 size={12.5} /> : <Maximize2 size={12.5} />}
            </CapsuleIconButton>
          )}
          {!fullscreen && readerKey && (
            <CapsuleIconButton
              active={pinActions}
              ariaPressed={pinActions}
              ariaLabel={pinActions ? "切换为悬停显示工具栏" : "常驻显示工具栏"}
              title={pinActions ? "当前：常驻显示" : "当前：悬停显示"}
              onClick={togglePinActions}
            >
              <Pin size={11.5} className={pinActions ? "" : "rotate-45 opacity-75"} />
            </CapsuleIconButton>
          )}
          {editable && !fullscreen && (
            <CapsuleIconButton
              ariaLabel="移除文献卡片"
              title="移除文献卡片"
              onClick={() => props.editor.removeBlocks([props.block])}
            >
              <Trash2 size={12} />
            </CapsuleIconButton>
          )}
        </div>
      </div>

      {!readerKey ? (
        <div
          className="ms-2.5 mt-1.5 rounded-lg border border-dashed border-border-variant bg-surface/25 p-2.5"
          onKeyDown={(e) => e.stopPropagation()}
        >
          <div className="flex items-center gap-1.5">
            <Search size={13} className="shrink-0 text-muted" />
            <input
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
              onKeyDown={(e) => {
                e.stopPropagation();
                if (e.key === "Enter") {
                  e.preventDefault();
                  void handleSearch();
                }
              }}
              placeholder="输入 arXiv ID（如 2410.24221）、alphaXiv 链接或论文关键词检索…"
              className="orx-ghost-input min-w-0 flex-1 text-xs text-text placeholder:text-muted"
            />
            <button
              type="button"
              disabled={resolving || !searchInput.trim()}
              onClick={() => void handleSearch()}
              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded bg-text px-2 text-2xs font-medium text-background disabled:opacity-45"
            >
              {resolving ? <Loader2 size={11} className="motion-safe:animate-spin" /> : "绑定 / 搜索"}
            </button>
          </div>
          {searchHits.length > 0 && (
            <div className="mt-2 flex flex-col gap-1 border-t border-border-variant pt-2">
              {searchHits.map((hit) => (
                <button
                  key={hit.paperId}
                  type="button"
                  onClick={() => bindPaper(hit.paperId, hit.title)}
                  className="flex cursor-pointer items-center justify-between gap-2 rounded px-2 py-1 text-start text-xs hover:bg-background"
                >
                  <span className="min-w-0 flex-1 truncate text-text">{hit.title}</span>
                  <span className="shrink-0 font-mono text-2xs text-muted">{hit.paperId}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      ) : (!collapsed || fullscreen) && (
        <div
          className={
            fullscreen
              ? "mt-2 flex min-h-0 flex-1 flex-col overflow-hidden border-t border-border-variant/70 pt-2"
              : "ms-2.5 mt-1 flex min-h-0 flex-1 flex-col overflow-hidden border-s border-border-variant/85 ps-3.5"
          }
        >
          <div className="orx-paper-tabs mb-1.5 flex shrink-0 flex-wrap items-center justify-between gap-1.5 border-b border-border-variant/60 pb-1.5">
            <NotesSegmentedTabs<PaperCardTab> size="xs" value={activeTab} onChange={switchTab} items={CARD_TABS} />
            <div className="flex items-center gap-1">
              {activeTab === "ai" && cleanId && (
                <>
                  {editable && overviewMd && (
                    <button
                      type="button"
                      onClick={() => {
                        const digest = extractPaperAcademicDigest(overviewMd, displayTitle);
                        distillIntoCard(
                          "四要素精读摘要",
                          [
                            `- **任务**：${digest.task}`,
                            `- **问题**：${digest.problem}`,
                            `- **方法**：${digest.method}`,
                            `- **结果**：${digest.results}`,
                          ].join("\n"),
                        );
                      }}
                      className="inline-flex h-6 cursor-pointer items-center gap-1 rounded px-1.5 text-2xs text-subtext hover:bg-surface hover:text-text"
                    >
                      <ListChecks size={10.5} />
                      <span>四要素</span>
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={loadingOverview}
                    onClick={() => void loadOverview(true)}
                    className="inline-flex h-6 cursor-pointer items-center gap-1 rounded px-1.5 text-2xs text-subtext hover:bg-surface hover:text-text"
                  >
                    <RefreshCw size={10.5} className={loadingOverview ? "motion-safe:animate-spin" : undefined} />
                    <span>刷新导读</span>
                  </button>
                </>
              )}
              {activeTab === "notes" && (
                <button
                  type="button"
                  onClick={() => setPreviewNote((v) => !v)}
                  className="inline-flex h-6 cursor-pointer items-center rounded border border-border-variant px-2 text-2xs text-subtext hover:text-text"
                >
                  {previewNote ? "编辑" : "预览"}
                </button>
              )}
              {activeTab === "ask" && chatSessionId && (
                <button
                  type="button"
                  onClick={() => setSideMapOpen((v) => !v)}
                  className="inline-flex h-6 cursor-pointer items-center gap-1 rounded border border-border-variant px-2 text-2xs text-subtext hover:text-text"
                >
                  <GitBranch size={11} />
                  <span>分支导图</span>
                </button>
              )}
              {arxivHref && (
                <a
                  href={arxivHref}
                  target="_blank"
                  rel="noopener noreferrer"
                  data-paper-open-arxiv-abs
                  aria-label="外部打开 arXiv"
                  className="hidden h-6 items-center gap-0.5 rounded px-1.5 text-2xs text-muted no-underline hover:bg-surface hover:text-text sm:inline-flex"
                >
                  <span>arXiv</span>
                  <ExternalLink size={10} />
                </a>
              )}
            </div>
          </div>

          <div
            data-paper-card-reader-body
            className="relative flex min-h-0 flex-1 flex-col overflow-hidden"
            style={fullscreen ? undefined : { height: `${contentHeightPx}px` }}
          >
            {activeTab === "ai" && (
              <div className="min-h-0 flex-1 overflow-y-auto p-2 pb-14 [scrollbar-width:thin]">
                {loadingOverview ? (
                  <div className="flex items-center gap-2 py-8 text-xs text-muted">
                    <Loader2 size={14} className="motion-safe:animate-spin" />
                    <span>正在拉取中文 AI 导读…</span>
                  </div>
                ) : overviewError ? (
                  <div className="py-6 text-center text-xs text-subtext">{overviewError}</div>
                ) : overviewMd ? (
                  <PaperOverview markdown={overviewMd} />
                ) : (
                  <div className="py-6 text-center text-xs text-muted">暂无中文导读</div>
                )}
              </div>
            )}

            {activeTab === "paper" && (
              <Suspense fallback={null}>
                <LazyFastPaperPdfViewer
                  paperId={cleanId}
                  pdfAssetUrl={pdfAssetUrl || undefined}
                  title={displayTitle}
                  className="min-h-0 flex-1"
                  onPageChange={(page, totalPages) => setPdfPage({ page, totalPages })}
                  onSelectionChange={setLivePdfSelection}
                  onAskSelection={(sel) => {
                    setLatchedPdfSelection(sel);
                    setQuickAskOpen(true);
                  }}
                  onExcerptSelection={
                    editable
                      ? (sel) =>
                          distillIntoCard(
                            `原文摘录 ${formatPdfPageTag(sel.page, sel.endPage)}`,
                            formatPdfSelectionQuote(sel),
                          )
                      : undefined
                  }
                  onInsertAnnotationsMarkdown={
                    editable ? (md) => distillIntoCard("批注汇总", md) : undefined
                  }
                />
              </Suspense>
            )}

            {activeTab === "notes" && (
              previewNote || !editable ? (
                <div className="orx-chat-embed-md min-h-0 flex-1 overflow-y-auto p-2 pb-14 text-xs">
                  <Md text={noteDraft || "_暂无阅读笔记_"} />
                </div>
              ) : (
                <textarea
                  value={noteDraft}
                  onChange={(e) => setNoteDraft(e.target.value)}
                  onBlur={() => {
                    if (noteDraft !== props.block.props.userNote) {
                      props.editor.updateBlock(props.block, { props: { userNote: noteDraft } });
                    }
                  }}
                  onKeyDown={(e) => {
                    e.stopPropagation();
                    handleMarkdownTextareaShortcut(e, noteDraft, setNoteDraft);
                  }}
                  placeholder="记录这篇论文的核心思想、公式与实验启发（支持 Markdown / LaTeX）…"
                  className="min-h-0 flex-1 resize-none rounded-lg border border-border-variant/70 bg-surface/25 p-2.5 pb-12 font-mono text-xs leading-relaxed text-text placeholder:text-muted outline-none focus:border-border"
                />
              )
            )}

            {activeTab === "ask" && (
              <div className="flex min-h-0 flex-1 gap-2 overflow-hidden">
                <div className="flex min-h-0 min-w-0 flex-1 flex-col">
                  <EmbeddedChatPane
                    sessionId={chatSessionId}
                    projectId={effectiveProjectId}
                    heightPx={Math.max(200, contentHeightPx - 96)}
                    fillHeight
                    editable={editable}
                    composerRef={composerRef}
                    onEnsureSession={ensurePaperSession}
                    quickPrompts={QUICK_PAPER_PROMPTS}
                    emptyHint={m.notes_paper_ask_hint()}
                    quotedExcerpt={quotedExcerpt}
                    onClearQuotedExcerpt={() => setQuotedExcerpt(null)}
                    composerPlaceholder="针对这篇论文的方法、推导或实验细节提问… (Enter 发送)"
                    distillLabel="沉淀到卡片笔记"
                    onExtractMarkdown={(md) => distillIntoCard("OpenResearch 问答沉淀", md)}
                    onOpenInMainPane={
                      chatSessionId ? () => host.onOpenSession?.(chatSessionId, effectiveProjectId) : undefined
                    }
                    onStartSideBranch={editable ? handleStartSideBranch : undefined}
                  />
                </div>
                {sideMapOpen && chatSessionId && (
                  <div className="flex w-64 shrink-0 flex-col overflow-hidden">
                    <Suspense fallback={null}>
                      <LazyNotesChatMindMap
                        rootSessionId={chatSessionId}
                        rootTitle={displayTitle}
                        rootBusy={false}
                        treeRoots={sideTree.roots}
                        totalCount={sideTree.totalCount}
                        selectedSideId={selectedSideId}
                        heightPx={contentHeightPx}
                        editable={editable}
                        creatingBranch={creatingBranch}
                        onSelectSide={setSelectedSideId}
                        onCreateBranch={async (pid, ex, q) => { await handleStartSideBranch(pid, ex, q); }}
                        onClose={() => setSideMapOpen(false)}
                        onOpenSession={(sid) => host.onOpenSession?.(sid, effectiveProjectId)}
                      />
                    </Suspense>
                    {selectedSideSession && (
                      <div className="mt-1 flex h-44 shrink-0 flex-col border-t border-border-variant pt-1">
                        <div className="flex items-center justify-between text-2xs">
                          <span className="truncate font-medium">{selectedSideSession.title || "侧边分支"}</span>
                          <button
                            type="button"
                            onClick={() => setSelectedSideId(null)}
                            className="cursor-pointer text-muted hover:text-text"
                          >
                            <X size={11} />
                          </button>
                        </div>
                        <EmbeddedChatPane
                          sessionId={selectedSideSession.id}
                          projectId={effectiveProjectId}
                          heightPx={140}
                          fillHeight
                          editable={editable}
                          onExtractMarkdown={(md) => distillIntoCard("侧边分支沉淀", md)}
                          onStartSideBranch={editable ? handleStartSideBranch : undefined}
                        />
                      </div>
                    )}
                  </div>
                )}
              </div>
            )}

            {/* Floating "问 OpenResearch" quick-ask widget — accessible in normal AND fullscreen reading modes */}
            {activeTab !== "ask" && (
              <PaperQuickAskWidget
                paperTitle={displayTitle}
                arxivId={cleanId}
                currentPage={activeTab === "paper" ? pdfPage.page : undefined}
                selectedExcerpt={activePdfSelection}
                overviewMarkdown={overviewMd}
                sessionId={chatSessionId || null}
                projectId={effectiveProjectId || null}
                open={quickAskOpen}
                onOpenChange={setQuickAskOpen}
                onClearSelection={() => {
                  setLatchedPdfSelection(null);
                  setLivePdfSelection(null);
                }}
                onSessionCreated={(created) => {
                  if (editable) {
                    props.editor.updateBlock(props.block, {
                      props: { chatSessionId: created.id, chatProjectId: created.projectId },
                    });
                  }
                }}
              />
            )}
          </div>
        </div>
      )}
    </div>
  );

  if (!fullscreen) return card;
  return (
    <BlockFullscreenOverlay ariaLabel="文献阅读全屏" onClose={() => setFullscreen(false)}>
      {card}
    </BlockFullscreenOverlay>
  );
}

export const createPaperCardBlock = createReactBlockSpec(PAPER_CARD_BLOCK_CONFIG, {
  render: (props) => (
    <PaperCardBlockView
      block={props.block}
      editor={{
        isEditable: props.editor.isEditable,
        updateBlock: (target, patch) => props.editor.updateBlock(target, patch),
        removeBlocks: (blocks) => props.editor.removeBlocks([...blocks]),
      }}
    />
  ),
  toExternalHTML: (props) => {
    const title = props.block.props.zhTitle || props.block.props.title || props.block.props.paperId || "Paper";
    const href = props.block.props.url || (props.block.props.paperId ? alphaXivAbsUrl(props.block.props.paperId) : "");
    return <section data-paper-card={props.block.props.paperId}>{href ? <a href={href}>{title}</a> : title}</section>;
  },
});

export function PaperCardPluginView(props: import("../../pluginTypes").NoteBlockPluginRenderProps) {
  const raw = props.block.props;
  const s = (k: string, fb = "") => (typeof raw[k] === "string" ? raw[k] : fb);
  const b = (k: string, fb = false) => (typeof raw[k] === "boolean" ? raw[k] : fb);
  const n = (k: string, fb = 0) => (typeof raw[k] === "number" ? raw[k] : fb);
  const tabRaw = s("activeTab", "ai");
  const activeTab: "ai" | "paper" | "notes" | "ask" =
    tabRaw === "paper" || tabRaw === "notes" || tabRaw === "ask" ? tabRaw : "ai";
  const viewRaw = s("paperViewMode", "pdf");
  const paperViewMode: "pdf" | "markdown" = viewRaw === "markdown" ? "markdown" : "pdf";
  const block: PaperCardBlockViewProps["block"] = {
    id: props.block.id,
    type: "paperCard",
    props: {
      paperId: s("paperId"), title: s("title"), zhTitle: s("zhTitle"), authors: s("authors"),
      url: s("url"), pdfUrlCache: s("pdfUrlCache"), collapsed: b("collapsed", true),
      activeTab, paperViewMode, userNote: s("userNote"), aiOverviewCache: s("aiOverviewCache"),
      aiOverviewSource: s("aiOverviewSource"), fullTextCache: s("fullTextCache"),
      chatSessionId: s("chatSessionId"), chatProjectId: s("chatProjectId"),
      widthPx: n("widthPx", 0), heightPx: n("heightPx", 420),
    },
  };
  const editor: PaperCardBlockViewProps["editor"] = {
    isEditable: props.editor.isEditable,
    updateBlock: (target, patch) => props.editor.updateBlock(target, patch),
    removeBlocks: (blocks) => props.editor.removeBlocks(blocks),
  };
  return <PaperCardBlockView block={block} editor={editor} />;
}
