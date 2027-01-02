import { lazy, Suspense, useCallback, useContext, useMemo, useRef, useState, type ReactNode } from "react";
import { Menu } from "@base-ui/react/menu";
import { BookOpen, Check, ChevronRight, Library, ListFilter, Maximize2, Minimize2, Pin, Plus, RotateCcw, Trash2 } from "lucide-react";
import { MenuItem, WorkspaceDomContext } from "../host";
import { useCapsulePinActions } from "../NoteCardFrame";
import { NotesHostContext } from "../NotesContext";
import { BlockFullscreenOverlay, CapsuleIconButton, OpenBlockTabButton } from "../NotesUiPrimitives";
import {
  PAPER_PRIORITIES,
  PAPER_STATUSES,
  hasPaperFilters,
  preservePendingPaperBodies,
  readPaperItems,
  updatePaperListProps,
  type PaperFilters,
  type PaperItem,
  type PaperPriority,
  type PaperStatus,
} from "./paper/paperListModel";
import {
  buildFourElementsNoteBlocks,
  buildSummaryNoteBlocks,
  extractPaperAcademicDigest,
  fetchPaperOverviewCached,
  NotesCitationContext,
  PaperCitationPluginView,
  PaperHoverPopover,
  PaperReaderSidebar,
  type CitedPaperInfo,
  type PaperHoverTarget,
} from "./paper/PaperCitationSystem";
import type { NoteBlockLike } from "../notesStore";
import type { NotePlugin, NoteWidgetPluginRenderProps } from "../pluginTypes";

const DEFAULT_PAPER_FILTERS: PaperFilters = {};

const LazyPaperCardPluginView = lazy(() =>
  import("./paper/NotesPaperCard").then((mod) => ({ default: mod.PaperCardPluginView })),
);
const LazyPaperListPane = lazy(() => import("./paper/PaperListPane"));

function PaperListWidgetHost({ ctx }: { ctx: NoteWidgetPluginRenderProps }) {
  const host = useContext(NotesHostContext);
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [pinActions, togglePinActions] = useCapsulePinActions();
  const [collapsed, setCollapsed] = useState(ctx.block.props.collapsed);
  const [fullscreen, setFullscreen] = useState(false);
  const [filters, setFilters] = useState<PaperFilters>(DEFAULT_PAPER_FILTERS);
  const [createReq, setCreateReq] = useState<number | null>(null);
  const createCounterRef = useRef(0);
  const dark = typeof document !== "undefined" && document.documentElement.classList.contains("dark");

  const items = useMemo(() => readPaperItems(ctx.parsedProps), [ctx.parsedProps]);
  const paperCount = useMemo(() => items.filter((entry) => entry.kind !== "folder").length, [items]);
  const readCount = useMemo(
    () => items.filter((entry) => entry.kind !== "folder" && entry.status === "已读").length,
    [items],
  );
  const filtering = hasPaperFilters(filters);

  const toggleStatusFilter = useCallback((status: PaperStatus) => {
    setFilters((prev) => {
      const cur = prev.statuses ?? [];
      const next = cur.includes(status) ? cur.filter((s) => s !== status) : [...cur, status];
      return { ...prev, statuses: next.length ? next : undefined };
    });
  }, []);

  const togglePriorityFilter = useCallback((priority: PaperPriority) => {
    setFilters((prev) => {
      const cur = prev.priorities ?? [];
      const next = cur.includes(priority) ? cur.filter((p) => p !== priority) : [...cur, priority];
      return { ...prev, priorities: next.length ? next : undefined };
    });
  }, []);

  const updateItems = useCallback(
    (updater: (items: PaperItem[]) => PaperItem[]) => {
      if (host.onTransformWidgetProps) {
        host.onTransformWidgetProps(ctx.block.id, (raw) => updatePaperListProps(raw, updater));
      } else {
        ctx.updateBlockProps({ propsJson: updatePaperListProps(ctx.block.props.propsJson, updater) });
      }
    },
    [ctx, host],
  );

  const toggleCollapsed = () => {
    const next = !collapsed;
    setCollapsed(next);
    ctx.updateBlockProps({ collapsed: next });
  };

  const requestNewTopic = () => {
    if (collapsed) {
      setCollapsed(false);
      ctx.updateBlockProps({ collapsed: false });
    }
    createCounterRef.current += 1;
    setCreateReq(createCounterRef.current);
  };

  const content = (
    <div
      data-paper-list-frameless="true"
      className={
        fullscreen
          ? "flex h-full w-full flex-col overflow-hidden bg-background p-3 text-text"
          : "group/capsule relative min-w-0 bg-transparent text-text outline-none"
      }
    >
      {/* Frameless native toggle header row matching BlockNote prose & bookmark directory chrome (zero double box) */}
      <div className="group/caphead flex min-h-7 min-w-0 shrink-0 items-center justify-between gap-2 py-0.5 select-none">
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">
          {!fullscreen && (
            <button
              type="button"
              onClick={toggleCollapsed}
              aria-expanded={!collapsed}
              aria-label={collapsed ? "展开文献精读列表" : "折叠文献精读列表"}
              className="orx-folio-toggle-btn shrink-0 cursor-pointer items-center justify-center rounded outline-none"
            >
              <ChevronRight
                size={14}
                className={`text-muted motion-safe:transition-transform ${collapsed ? "" : "rotate-90"}`}
              />
            </button>
          )}
          <button
            type="button"
            onClick={() => { if (!fullscreen) toggleCollapsed(); }}
            className="orx-capsule-title-btn flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 overflow-hidden text-start text-text hover:opacity-85"
          >
            <Library size={14} className="shrink-0 text-accent-blue-strong" />
            <span className="min-w-0 truncate">文献精读列表</span>
            <span className="shrink-0 font-mono text-2xs font-normal text-muted tabular-nums">
              {paperCount > 0 ? `${readCount}/${paperCount}` : "0"}
            </span>
          </button>
        </div>

        <div
          onMouseDown={(e) => e.stopPropagation()}
          className={`flex shrink-0 items-center gap-0.5 transition-opacity ${
            pinActions || fullscreen || filtering
              ? "opacity-100"
              : "opacity-0 group-hover/caphead:opacity-100 focus-within:opacity-100"
          }`}
        >
          {filtering && (
            <CapsuleIconButton
              title="清除筛选条件"
              ariaLabel="清除筛选条件"
              onClick={() => setFilters(DEFAULT_PAPER_FILTERS)}
            >
              <RotateCcw size={12} />
            </CapsuleIconButton>
          )}
          <Menu.Root>
            <Menu.Trigger
              aria-label="筛选文献"
              title="按状态或优先级筛选"
              className={`flex h-6 w-6 cursor-pointer items-center justify-center rounded hover:bg-surface hover:text-text ${
                filtering ? "bg-accent-blue-subtle text-accent-blue-strong" : "text-muted"
              }`}
            >
              <ListFilter size={12.5} />
            </Menu.Trigger>
            <Menu.Portal container={portalContainer}>
              <Menu.Positioner align="end" sideOffset={4} className="z-100">
                <Menu.Popup
                  aria-label="文献筛选"
                  className="option-menu min-w-36 rounded-md border border-border bg-background p-1 text-xs shadow-menu outline-none"
                >
                  <div className="px-2 py-1 text-2xs font-medium text-muted">阅读状态</div>
                  {PAPER_STATUSES.map((st) => {
                    const checked = Boolean(filters.statuses?.includes(st));
                    return (
                      <MenuItem key={st} onClick={() => toggleStatusFilter(st)}>
                        <span className="flex-1">{st}</span>
                        {checked && <Check size={12} />}
                      </MenuItem>
                    );
                  })}
                  <div className="my-1 border-t border-border-variant" />
                  <div className="px-2 py-1 text-2xs font-medium text-muted">优先级</div>
                  {PAPER_PRIORITIES.map(([key, label]) => {
                    const checked = Boolean(filters.priorities?.includes(key));
                    return (
                      <MenuItem key={key} onClick={() => togglePriorityFilter(key)}>
                        <span className="flex-1">{label}</span>
                        {checked && <Check size={12} />}
                      </MenuItem>
                    );
                  })}
                  {filtering && (
                    <>
                      <div className="my-1 border-t border-border-variant" />
                      <MenuItem onClick={() => setFilters(DEFAULT_PAPER_FILTERS)}>重置筛选</MenuItem>
                    </>
                  )}
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.Root>
          {ctx.editable && (
            <CapsuleIconButton title="新建文献专题" ariaLabel="新建文献专题" onClick={requestNewTopic}>
              <Plus size={13} />
            </CapsuleIconButton>
          )}
          {!fullscreen && <OpenBlockTabButton blockId={ctx.block.id} />}
          <CapsuleIconButton
            title={fullscreen ? "退出全屏 (Esc)" : "全屏展开"}
            ariaLabel={fullscreen ? "退出全屏" : "全屏展开"}
            active={fullscreen}
            ariaPressed={fullscreen}
            onClick={() => {
              if (collapsed && !fullscreen) setCollapsed(false);
              setFullscreen((v) => !v);
            }}
          >
            {fullscreen ? <Minimize2 size={12.5} /> : <Maximize2 size={12.5} />}
          </CapsuleIconButton>
          {!fullscreen && (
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
          {ctx.editable && !fullscreen && (
            <CapsuleIconButton
              title="删除文献精读列表"
              ariaLabel="删除文献精读列表"
              onClick={() => ctx.editor.removeBlocks([ctx.block.id])}
            >
              <Trash2 size={12} />
            </CapsuleIconButton>
          )}
        </div>
      </div>

      {(!collapsed || fullscreen) && (
        <div className={fullscreen ? "mt-1 flex min-h-0 flex-1 flex-col overflow-hidden" : "mt-1 min-w-0"}>
          <Suspense fallback={<div className="p-3 text-xs text-muted">加载文献列表…</div>}>
            <LazyPaperListPane
              data={ctx.parsedProps}
              editable={ctx.editable}
              dark={dark}
              filters={filters}
              onResetFilters={() => setFilters(DEFAULT_PAPER_FILTERS)}
              createRequest={createReq}
              onConsumeCreate={() => setCreateReq(null)}
              updateItems={updateItems}
              layoutKey={`orx:notes-paper-layout:${ctx.block.id}`}
              heightPx={fullscreen ? 0 : ctx.block.props.heightPx}
            />
          </Suspense>
        </div>
      )}
    </div>
  );

  if (!fullscreen) return content;
  return (
    <BlockFullscreenOverlay ariaLabel="文献精读列表全屏" onClose={() => setFullscreen(false)}>
      {content}
    </BlockFullscreenOverlay>
  );
}

function PaperCitationOverlayHost({
  editable,
  onAppendBlocks,
  children,
}: {
  editable: boolean;
  onAppendBlocks: (blocks: readonly NoteBlockLike[]) => void;
  children: ReactNode;
}) {
  const [sidebarPaper, setSidebarPaper] = useState<CitedPaperInfo | null>(null);
  const [hoverPaper, setHoverPaper] = useState<PaperHoverTarget | null>(null);
  const hideTimerRef = useRef<number | null>(null);

  const showPaperHover = useCallback((target: PaperHoverTarget) => {
    if (hideTimerRef.current !== null) window.clearTimeout(hideTimerRef.current);
    setHoverPaper(target);
  }, []);

  const scheduleHidePaperHover = useCallback(() => {
    if (hideTimerRef.current !== null) window.clearTimeout(hideTimerRef.current);
    hideTimerRef.current = window.setTimeout(() => setHoverPaper(null), 180);
  }, []);

  const openPaperInSidebar = useCallback((paper: CitedPaperInfo) => {
    setHoverPaper(null);
    setSidebarPaper(paper);
  }, []);

  const ctxVal = useMemo(
    () => ({ openPaperInSidebar, showPaperHover, scheduleHidePaperHover }),
    [openPaperInSidebar, scheduleHidePaperHover, showPaperHover],
  );

  return (
    <NotesCitationContext.Provider value={ctxVal}>
      {children}
      {sidebarPaper && (
        <PaperReaderSidebar
          paper={sidebarPaper}
          editable={editable}
          onClose={() => setSidebarPaper(null)}
          onInsertBlocks={(blocks) => onAppendBlocks(blocks)}
        />
      )}
      {hoverPaper && (
        <PaperHoverPopover
          target={hoverPaper}
          editable={editable}
          onMouseEnter={() => { if (hideTimerRef.current !== null) window.clearTimeout(hideTimerRef.current); }}
          onMouseLeave={scheduleHidePaperHover}
          onOpenSidebar={openPaperInSidebar}
          onInsertSummary={async (paper) => {
            const payload = await fetchPaperOverviewCached(paper.paperId);
            const digest = extractPaperAcademicDigest(payload.markdown || "", paper.title);
            onAppendBlocks(buildSummaryNoteBlocks(paper, digest.summary));
          }}
          onInsertFourElements={async (paper) => {
            const payload = await fetchPaperOverviewCached(paper.paperId);
            const digest = extractPaperAcademicDigest(payload.markdown || "", paper.title);
            onAppendBlocks(buildFourElementsNoteBlocks(paper, digest));
          }}
        />
      )}
    </NotesCitationContext.Provider>
  );
}

const DEFAULT_PAPER_CARD_PROPS: Record<string, string | number | boolean> = {
  paperId: "", title: "", zhTitle: "", authors: "", url: "", pdfUrlCache: "",
  collapsed: false, activeTab: "ai", paperViewMode: "pdf", userNote: "",
  aiOverviewCache: "", aiOverviewSource: "", fullTextCache: "",
  chatSessionId: "", chatProjectId: "", widthPx: 0, heightPx: 420,
};

export const paperPlugin: NotePlugin = {
  id: "paper",
  name: "文献精读与引用系统",
  layer: 1,
  description: "arXiv / alphaXiv 文献卡、三栏文献精读列表与行内论文引用",
  starterComponents: [
    {
      manifest: {
        id: "paper-list",
        name: "三栏文献精读列表",
        icon: "📚",
        description: "批量追踪 arXiv / alphaXiv 论文，支持精读笔记、PDF 阅读与优先级过滤",
        slashCommand: "paper-list",
        version: "1.0.0",
        defaultHeight: 480,
        defaultProps: { items: [] },
        updatedAt: 1,
      },
      code: "<div style='padding:12px;font-size:12px;'>Paper List</div>",
    },
  ],
  nativeComponents: [
    {
      id: "paper-reader",
      blockType: "paperCard",
      name: "文献阅读与精读卡",
      icon: "📚",
      slashCommand: "paper",
      badge: "Layer 1",
      description: "绑定 arXiv / alphaXiv 论文，集成 AI 导读、PDF 精读与笔记批注",
      keywords: ["paper", "papercard", "arxiv", "alphaxiv", "文献", "论文"],
      defaultBlockProps: DEFAULT_PAPER_CARD_PROPS,
    },
  ],
  buildCoreBlock: (componentId, overrideProps) => {
    if (componentId !== "paper-reader" && componentId !== "paperCard") return null;
    const merged = { ...DEFAULT_PAPER_CARD_PROPS };
    if (overrideProps) {
      for (const [k, v] of Object.entries(overrideProps)) {
        if (k in merged && (typeof v === "string" || typeof v === "number" || typeof v === "boolean")) {
          merged[k] = v;
        }
      }
    }
    return { type: "paperCard", props: merged };
  },
  blocks: {
    paperCard: (props) => (
      <Suspense fallback={<div className="my-1.5 py-2 text-xs text-muted">加载文献卡…</div>}>
        <LazyPaperCardPluginView {...props} />
      </Suspense>
    ),
  },
  inlineContent: {
    paperCitation: (props) => <PaperCitationPluginView {...props} />,
  },
  widgets: {
    "paper-list": (ctx) => <PaperListWidgetHost ctx={ctx} />,
  },
  canvasOverlays: [
    {
      id: "paper-citation-overlay",
      wrapCanvas: (ctx) => (
        <PaperCitationOverlayHost editable={ctx.editable} onAppendBlocks={ctx.onAppendBlocks}>
          {ctx.children}
        </PaperCitationOverlayHost>
      ),
    },
  ],
  slashItems: (ctx) => [
    {
      title: "/paper",
      subtext: "折叠文献卡（中文 AI 注释 · 原文 · 笔记 · 追问）",
      badge: "alphaXiv",
      aliases: ["paper", "wenxian", "lunwen", "arxiv", "alphaxiv", "文献", "论文", "文献卡"],
      group: "常用",
      icon: <BookOpen size={13} />,
      onItemClick: () => ctx.insertOrUpdateBlock({ type: "paperCard", props: { ...DEFAULT_PAPER_CARD_PROPS } }),
    },
    {
      title: "/paper-list",
      subtext: "三栏文献阅读列表",
      badge: "文献",
      aliases: ["paper-list", "paperlist", "papers", "文献列表", "论文列表"],
      group: "组件仓库",
      icon: <Library size={13} />,
      onItemClick: () =>
        ctx.insertOrUpdateBlock({
          type: "widget",
          props: { componentId: "paper-list", propsJson: JSON.stringify({ items: [] }), heightPx: 0 },
        }),
    },
  ],
  preservePendingBlocks: (baseBlocks, draftBlocks, remoteBlocks) =>
    preservePendingPaperBodies([...baseBlocks], [...draftBlocks], [...remoteBlocks]),
};
