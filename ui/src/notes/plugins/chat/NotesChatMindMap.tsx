import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  applyNodeChanges, Background, BackgroundVariant, Handle, Position, ReactFlow,
  type Edge, type Node as FlowNode, type NodeChange, type NodeProps, type ReactFlowInstance,
} from "@xyflow/react";
import { useQuery } from "@tanstack/react-query";
import {
  ChevronDown, ChevronRight, CornerDownLeft, ExternalLink, GitBranch, ListTree,
  Loader2, LocateFixed, MessagesSquare, Orbit, Plus, X, ZoomIn, ZoomOut,
} from "lucide-react";
import { activePath, showAlert, useWorkspace, type ChatSession } from "../../host";
import {
  extractMessageText, isEmptyBranchSession, type SideChatSessionLike, type SideChatTreeNode,
} from "./chatEmbedHelpers";

export type BranchGraphStyle = "outline" | "mindmap" | "radial";
const BRANCH_STYLE_KEY = "openresearch-notes-branch-style";
const BRANCH_DRAG_MIME = "application/x-openresearch-chat-branch";
const NARROW_MINDMAP_COMPACT_PX = 420;
const HANDLE_CLS = "!h-1.5 !w-1.5 !border-0 !bg-transparent !opacity-0 pointer-events-none";
const ICON_BTN = "flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded text-subtext hover:bg-surface hover:text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus";
const SMALL_BTN = "flex h-5 w-5 cursor-pointer items-center justify-center rounded text-subtext hover:bg-panel hover:text-text";
const prefersReducedMotion = (): boolean =>
  typeof window !== "undefined" && "matchMedia" in window && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

export interface MindNodeData extends Record<string, unknown> {
  sessionId: string; title: string; isRoot: boolean; busy: boolean; childCount: number; descendantCount: number;
  collapsed: boolean; expanded: boolean; selected: boolean; inActiveLineage: boolean; editable: boolean; compact?: boolean;
  onToggleExpand: (id: string) => void; onToggleCollapse: (id: string) => void;
  onOpenTranscript: (id: string) => void; onForkChild: (parentId: string, question?: string) => void; onOpenExternal: (id: string) => void;
}
export type MindFlowNode = FlowNode<MindNodeData, "mindNode">;

const MindMapBranchCard = memo(({ data }: NodeProps<MindFlowNode>) => {
  const workspace = useWorkspace();
  const [quickAsk, setQuickAsk] = useState("");
  const [sending, setSending] = useState(false);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const msgQuery = useQuery({ ...workspace.queries.getChatMessagesQuery(data.sessionId), enabled: Boolean(data.expanded && data.sessionId), staleTime: 15_000 });
  const summary = useMemo(() => {
    if (!data.expanded) return null;
    const msgs = activePath(msgQuery.data?.messages ?? [], msgQuery.data?.activeLeafId ?? null);
    let lastUser = "";
    let lastAssistant = "";
    for (let i = msgs.length - 1; i >= 0; i -= 1) {
      const txt = extractMessageText(msgs[i].parts).replace(/\s+/g, " ").trim();
      if (!txt) continue;
      if (!lastAssistant && msgs[i].role === "assistant") lastAssistant = txt;
      else if (!lastUser && msgs[i].role === "user") lastUser = txt;
      if (lastUser && lastAssistant) break;
    }
    return { count: msgs.length, lastUser, lastAssistant };
  }, [data.expanded, msgQuery.data]);

  const handleQuickReply = async () => {
    const q = quickAsk.trim();
    if (!q || sending) return;
    setSending(true);
    try {
      const sent = await workspace.api.sendChatMessage(data.sessionId, q, `ct_${crypto.randomUUID()}`, {});
      if (!sent.ok) throw new Error("未能发送分支追问");
      if (mountedRef.current) setQuickAsk("");
      void workspace.queries.refreshChatMessages(data.sessionId).catch(() => {});
    } catch (err) {
      showAlert(err instanceof Error ? err.message : String(err), "error");
    } finally {
      if (mountedRef.current) setSending(false);
    }
  };

  const cardTone = data.selected
    ? "border-accent-blue-border bg-accent-blue-subtle shadow-md ring-1 ring-accent-blue-border"
    : data.inActiveLineage && !data.isRoot ? "border-accent-blue-border bg-background shadow-xs"
    : data.isRoot ? "border-border-strong bg-surface/95 shadow-xs" : "border-border bg-background/95 shadow-2xs hover:border-border-strong";

  return (
    <div data-mind-node={data.sessionId} data-mind-selected={data.selected ? "true" : undefined} className={`group/mcard relative rounded-lg border select-none ${data.compact ? "w-44" : "w-56"} ${cardTone}`}>
      <Handle id="tgt-left" type="target" position={Position.Left} className={HANDLE_CLS} />
      <Handle id="src-left" type="source" position={Position.Left} className={HANDLE_CLS} />
      <div className="flex items-center gap-1.5 px-2.5 py-1.5">
        <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${data.busy ? "motion-safe:animate-pulse bg-accent-green" : data.selected ? "bg-accent-blue" : data.isRoot ? "bg-text" : "bg-subtext"}`} />
        <button
          type="button" aria-expanded={data.expanded} title={`${data.title}（点击展开摘要与快捷追问）`}
          onClick={(e) => { e.stopPropagation(); data.onToggleExpand(data.sessionId); }}
          className="nodrag min-w-0 flex-1 cursor-pointer truncate text-start text-xs font-medium text-text"
        >
          {data.title}
        </button>
        {data.childCount > 0 && (
          <button
            type="button" data-branch-fold={data.sessionId} aria-expanded={!data.collapsed}
            aria-label={data.collapsed ? `展开 ${data.descendantCount} 个下级分支` : "折叠下级分支"}
            onClick={(e) => { e.stopPropagation(); data.onToggleCollapse(data.sessionId); }}
            className="nodrag flex h-5 shrink-0 cursor-pointer items-center gap-0.5 rounded px-1 font-mono text-2xs text-subtext hover:bg-panel hover:text-text"
          >
            {data.collapsed ? <ChevronRight size={10} /> : <ChevronDown size={10} />}
            <span>{data.collapsed ? `+${data.descendantCount}` : data.childCount}</span>
          </button>
        )}
        <div className="nodrag flex shrink-0 items-center gap-0.5">
          {!data.isRoot && (
            <button
              type="button" aria-pressed={data.selected} aria-label="展开分支对话"
              onClick={(e) => { e.stopPropagation(); data.onOpenTranscript(data.sessionId); }}
              className={`flex h-5 w-5 cursor-pointer items-center justify-center rounded ${data.selected ? "bg-text text-background" : "text-subtext hover:bg-panel hover:text-text"}`}
            >
              <MessagesSquare size={10} />
            </button>
          )}
          {data.editable && (
            <button type="button" aria-label="创建子分支" onClick={(e) => { e.stopPropagation(); data.onForkChild(data.sessionId); }} className={SMALL_BTN}>
              <Plus size={10.5} />
            </button>
          )}
          <button type="button" aria-label="在主栏打开" onClick={(e) => { e.stopPropagation(); data.onOpenExternal(data.sessionId); }} className={SMALL_BTN}>
            <ExternalLink size={10} />
          </button>
        </div>
      </div>
      {data.expanded && (
        <div className="nodrag nowheel border-t border-border-variant/70 px-2.5 py-2 text-2xs" onClick={(e) => e.stopPropagation()}>
          {msgQuery.isLoading ? (
            <div className="flex items-center gap-1 py-1 text-subtext"><Loader2 size={11} className="motion-safe:animate-spin" /><span>读取对话摘要…</span></div>
          ) : summary && summary.count > 0 ? (
            <div className="space-y-1 text-subtext">
              {summary.lastUser && <p className="line-clamp-2 text-text/90">问：{summary.lastUser}</p>}
              {summary.lastAssistant && <p className="line-clamp-3 leading-relaxed">答：{summary.lastAssistant}</p>}
            </div>
          ) : <p className="text-subtext">尚无消息，可在下方直接追问。</p>}
          {data.editable && (
            <div className="mt-2 flex items-center gap-1 rounded border border-border-variant bg-surface/50 px-1.5 py-1">
              <input
                value={quickAsk} onChange={(e) => setQuickAsk(e.target.value)} placeholder="在此节点快捷追问…"
                onKeyDown={(e) => { e.stopPropagation(); if (e.key === "Enter" && !e.nativeEvent.isComposing) { e.preventDefault(); void handleQuickReply(); } }}
                className="orx-ghost-input min-w-0 flex-1 text-2xs text-text placeholder:text-muted"
              />
              <button type="button" disabled={sending || !quickAsk.trim()} onClick={() => void handleQuickReply()} aria-label="发送分支追问" className="flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded bg-text text-background disabled:opacity-40">
                {sending ? <Loader2 size={10} className="motion-safe:animate-spin" /> : <CornerDownLeft size={10} />}
              </button>
            </div>
          )}
        </div>
      )}
      <Handle id="src-right" type="source" position={Position.Right} className={HANDLE_CLS} />
      <Handle id="tgt-right" type="target" position={Position.Right} className={HANDLE_CLS} />
    </div>
  );
});

const NODE_TYPES = { mindNode: MindMapBranchCard };

export function computeDescendantCounts<T extends SideChatSessionLike>(roots: readonly SideChatTreeNode<T>[]) {
  const byId = new Map<string, number>();
  const walk = (node: SideChatTreeNode<T>): number => {
    const total = node.children.reduce((acc, c) => acc + 1 + walk(c), 0);
    byId.set(node.session.id, total);
    return total;
  };
  return { byId, rootTotal: roots.reduce((acc, r) => acc + 1 + walk(r), 0) };
}

export function collectEmptyBranchIds<T extends SideChatSessionLike>(
  roots: readonly SideChatTreeNode<T>[],
  selectedSideId: string | null,
): Set<string> {
  const emptyIds = new Set<string>();
  const walk = (nodes: readonly SideChatTreeNode<T>[]) => {
    for (const node of nodes) {
      if (node.session.id !== selectedSideId && isEmptyBranchSession(node.session, node.children.length)) {
        emptyIds.add(node.session.id);
      }
      if (node.children.length > 0) walk(node.children);
    }
  };
  walk(roots);
  return emptyIds;
}

export function findActiveLineageIds<T extends SideChatSessionLike>(
  roots: readonly SideChatTreeNode<T>[], rootSessionId: string, selectedSideId: string | null,
): { ids: Set<string>; selectedTitle: string | null } {
  const ids = new Set<string>();
  if (!selectedSideId) return { ids, selectedTitle: null };
  let selectedTitle: string | null = null;
  const dfs = (node: SideChatTreeNode<T>, trail: string[]): boolean => {
    const sid = node.session.id;
    const next = [...trail, sid];
    if (sid === selectedSideId) {
      ids.add(rootSessionId);
      for (const id of next) ids.add(id);
      selectedTitle = node.session.title?.trim() || `分支 ${sid.slice(0, 6)}`;
      return true;
    }
    return node.children.some((c) => dfs(c, next));
  };
  for (const r of roots) { if (dfs(r, [])) break; }
  return { ids, selectedTitle };
}

export interface BuildMindMapGraphOptions<T extends SideChatSessionLike = ChatSession> {
  style: Exclude<BranchGraphStyle, "outline">; rootSessionId: string; rootTitle: string; rootBusy: boolean;
  treeRoots: readonly SideChatTreeNode<T>[]; selectedSideId: string | null;
  collapsedIds: ReadonlySet<string>; expandedIds: ReadonlySet<string>;
  descendantCounts: ReadonlyMap<string, number>; rootDescendantTotal: number; activeLineageIds: ReadonlySet<string>;
  manualPositions?: Readonly<Record<string, { x: number; y: number }>>; editable: boolean;
  compact?: boolean; hiddenNodeIds?: ReadonlySet<string>;
  onToggleExpand: (id: string) => void; onToggleCollapse: (id: string) => void;
  onOpenTranscript: (id: string) => void; onForkChild: (parentId: string, question?: string) => void; onOpenExternal: (id: string) => void;
}

export function buildMindMapGraphLayout<T extends SideChatSessionLike>(opts: BuildMindMapGraphOptions<T>): { nodes: MindFlowNode[]; edges: Edge[] } {
  const {
    style, rootSessionId, rootTitle, rootBusy, treeRoots, selectedSideId, collapsedIds, expandedIds,
    descendantCounts, rootDescendantTotal, activeLineageIds, manualPositions = {}, editable,
    compact = false, hiddenNodeIds,
    onToggleExpand, onToggleCollapse, onOpenTranscript, onForkChild, onOpenExternal,
  } = opts;
  const nodes: MindFlowNode[] = [];
  const edges: Edge[] = [];
  const rootCollapsed = collapsedIds.has(rootSessionId);
  const filterVisible = (list: readonly SideChatTreeNode<T>[]): SideChatTreeNode<T>[] =>
    hiddenNodeIds && hiddenNodeIds.size > 0
      ? list.filter((item) => !hiddenNodeIds.has(item.session.id))
      : [...list];

  const makeData = (sid: string, title: string, isRoot: boolean, busy: boolean, childCount: number, descendantCount: number): MindNodeData => ({
    sessionId: sid, title, isRoot, busy, childCount, descendantCount,
    collapsed: collapsedIds.has(sid), expanded: expandedIds.has(sid), selected: !isRoot && selectedSideId === sid,
    inActiveLineage: activeLineageIds.has(sid), editable, compact, onToggleExpand, onToggleCollapse, onOpenTranscript, onForkChild, onOpenExternal,
  });

  const makeEdge = (source: string, target: string, dir: "right" | "left", isRootEdge = false): Edge => {
    const active = activeLineageIds.has(target);
    return {
      id: `e-${source}-${target}`, source, target,
      sourceHandle: dir === "right" ? "src-right" : "src-left", targetHandle: dir === "right" ? "tgt-left" : "tgt-right",
      type: "default", style: { stroke: active ? "var(--accent-blue)" : "var(--border-strong, var(--border))", strokeWidth: active ? 2 : isRootEdge ? 1.45 : 1.3 },
    };
  };

  const visibleRoots = rootCollapsed ? [] : filterVisible(treeRoots);

  if (style === "mindmap") {
    let leafY = 0;
    const depthStep = compact ? 208 : 272;
    const place = (node: SideChatTreeNode<T>, depth: number): number => {
      const sid = node.session.id;
      const slotH = expandedIds.has(sid) ? 184 : compact ? 54 : 62;
      const kids = collapsedIds.has(sid) ? [] : filterVisible(node.children);
      let cy: number;
      if (kids.length === 0) { cy = leafY + slotH / 2; leafY += slotH; }
      else {
        const cs = kids.map((c) => place(c, depth + 1));
        cy = (cs[0] + cs[cs.length - 1]) / 2;
        leafY = Math.max(leafY, cy + slotH / 2);
      }
      nodes.push({
        id: sid, type: "mindNode", position: manualPositions[sid] ?? { x: depth * depthStep, y: Math.round(cy - 22) },
        data: makeData(sid, node.session.title?.trim() || `分支 ${sid.slice(0, 6)}`, false, Boolean(node.session.busy), node.children.length, descendantCounts.get(sid) ?? 0),
      });
      for (const child of kids) edges.push(makeEdge(sid, child.session.id, "right"));
      return cy;
    };
    const rcs = visibleRoots.map((r) => place(r, 1));
    const rootY = rcs.length > 0 ? (rcs[0] + rcs[rcs.length - 1]) / 2 : 60;
    nodes.unshift({
      id: rootSessionId, type: "mindNode", position: manualPositions[rootSessionId] ?? { x: 0, y: Math.round(rootY - 22) },
      data: makeData(rootSessionId, rootTitle || "主对话", true, rootBusy, treeRoots.length, rootDescendantTotal),
    });
    for (const r of visibleRoots) edges.push(makeEdge(rootSessionId, r.session.id, "right", true));
    return { nodes, edges };
  }

  const depthCounts = new Map<number, number>();
  const weights = new Map<string, number>();
  const measure = (node: SideChatTreeNode<T>, depth: number): number => {
    depthCounts.set(depth, (depthCounts.get(depth) ?? 0) + 1);
    const sid = node.session.id;
    const kids = collapsedIds.has(sid) ? [] : filterVisible(node.children);
    const selfW = expandedIds.has(sid) ? 1.8 : 1;
    const w = kids.length === 0 ? selfW : Math.max(selfW, kids.reduce((acc, c) => acc + measure(c, depth + 1), 0));
    weights.set(sid, w);
    return w;
  };
  const totalW = visibleRoots.reduce((acc, r) => acc + measure(r, 1), 0);
  const centerXOffset = compact ? 88 : 112;
  nodes.push({
    id: rootSessionId, type: "mindNode", position: manualPositions[rootSessionId] ?? { x: -centerXOffset, y: -22 },
    data: makeData(rootSessionId, rootTitle || "主对话", true, rootBusy, treeRoots.length, rootDescendantTotal),
  });

  const placeRadial = (node: SideChatTreeNode<T>, parentId: string, depth: number, sA: number, eA: number, isRootChild: boolean) => {
    const sid = node.session.id;
    const angle = (sA + eA) / 2;
    const radiusStep = compact ? 216 : 276;
    const arcStep = compact ? 142 : 164;
    const baseR = Math.max(depth * radiusStep, ((depthCounts.get(depth) ?? 1) * arcStep) / (Math.PI * 2));
    nodes.push({
      id: sid, type: "mindNode",
      position: manualPositions[sid] ?? { x: Math.round(Math.cos(angle) * baseR * 1.18 - centerXOffset), y: Math.round(Math.sin(angle) * baseR * 0.92 - 22) },
      data: makeData(sid, node.session.title?.trim() || `分支 ${sid.slice(0, 6)}`, false, Boolean(node.session.busy), node.children.length, descendantCounts.get(sid) ?? 0),
    });
    edges.push(makeEdge(parentId, sid, Math.cos(angle) >= -0.05 ? "right" : "left", isRootChild));
    const kids = collapsedIds.has(sid) ? [] : filterVisible(node.children);
    if (kids.length === 0) return;
    const kidsW = kids.reduce((acc, c) => acc + (weights.get(c.session.id) ?? 1), 0);
    const maxSpan = Math.min(eA - sA, Math.PI * 0.85);
    let cursor = angle - maxSpan / 2;
    for (const c of kids) {
      const span = kidsW > 0 ? ((weights.get(c.session.id) ?? 1) / kidsW) * maxSpan : maxSpan / kids.length;
      placeRadial(c, sid, depth + 1, cursor, cursor + span, false);
      cursor += span;
    }
  };

  if (visibleRoots.length === 1) placeRadial(visibleRoots[0], rootSessionId, 1, -Math.PI / 3, Math.PI / 3, true);
  else if (visibleRoots.length > 1) {
    let cursor = -Math.PI / 2;
    for (const r of visibleRoots) {
      const span = totalW > 0 ? ((weights.get(r.session.id) ?? 1) / totalW) * Math.PI * 2 : (Math.PI * 2) / visibleRoots.length;
      placeRadial(r, rootSessionId, 1, cursor, cursor + span, true);
      cursor += span;
    }
  }
  return { nodes, edges };
}

export const NotesChatMindMap = memo(({
  rootSessionId, rootTitle, rootBusy, treeRoots, totalCount, selectedSideId, heightPx: _heightPx,
  editable, creatingBranch, branchStatusText, compact, onSelectSide, onCreateBranch, onReparentBranch, onClose, onOpenSession,
}: {
  rootSessionId: string; rootTitle: string; rootBusy: boolean; treeRoots: readonly SideChatTreeNode<ChatSession>[];
  totalCount: number; selectedSideId: string | null; heightPx: number; editable: boolean; creatingBranch: boolean;
  branchStatusText?: string | null; compact?: boolean; onSelectSide: (sessionId: string | null) => void;
  onCreateBranch: (parentSessionId: string, excerpt?: string, question?: string) => Promise<void>;
  onReparentBranch?: (sourceId: string, targetParentId: string) => void; onClose: () => void; onOpenSession: (sessionId: string) => void;
}) => {
  const [dragOverId, setDragOverId] = useState<string | null>(null);
  const [expandedIds, setExpandedIds] = useState<Set<string>>(() => new Set());
  const [collapsedIds, setCollapsedIds] = useState<Set<string>>(() => new Set());
  const [showEmptyBranches, setShowEmptyBranches] = useState(false);
  const [measuredWidth, setMeasuredWidth] = useState(0);
  const [graphStyle, setGraphStyle] = useState<BranchGraphStyle>(() => {
    try {
      const saved = localStorage.getItem(BRANCH_STYLE_KEY);
      if (saved === "outline" || saved === "mindmap" || saved === "radial") return saved;
    } catch { /* ignore */ }
    return "outline";
  });
  const manualPositionsRef = useRef<Record<string, { x: number; y: number }>>({});
  const [layoutEpoch, setLayoutEpoch] = useState(0);
  const [rfNodes, setRfNodes] = useState<MindFlowNode[]>([]);
  const [rfInstance, setRfInstance] = useState<ReactFlowInstance<MindFlowNode, Edge> | null>(null);
  const fitTimerRef = useRef<number | null>(null);
  const observerRef = useRef<ResizeObserver | null>(null);

  const observeRoot = useCallback((el: HTMLDivElement | null) => {
    observerRef.current?.disconnect();
    observerRef.current = null;
    if (!el || typeof ResizeObserver === "undefined") return;
    const measure = () => setMeasuredWidth(el.getBoundingClientRect().width);
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    observerRef.current = ro;
  }, []);

  useEffect(() => () => {
    observerRef.current?.disconnect();
    if (fitTimerRef.current !== null) window.clearTimeout(fitTimerRef.current);
  }, []);

  const isCompact = compact ?? (measuredWidth > 0 && measuredWidth < NARROW_MINDMAP_COMPACT_PX);
  const emptyBranchIds = useMemo(() => collectEmptyBranchIds(treeRoots, selectedSideId), [selectedSideId, treeRoots]);
  const emptyBranchesCollapsed = isCompact && !showEmptyBranches && emptyBranchIds.size > 0;
  const hiddenEmptyIds = emptyBranchesCollapsed ? emptyBranchIds : undefined;

  const subtreeContains = useCallback((roots: readonly SideChatTreeNode<ChatSession>[], ancestorId: string, targetId: string): boolean => {
    const find = (nodes: readonly SideChatTreeNode<ChatSession>[]): SideChatTreeNode<ChatSession> | null => {
      for (const n of nodes) {
        if (n.session.id === ancestorId) return n;
        const found = find(n.children);
        if (found) return found;
      }
      return null;
    };
    const hasDesc = (n: SideChatTreeNode<ChatSession>): boolean => n.session.id === targetId || n.children.some(hasDesc);
    const start = find(roots);
    return start ? hasDesc(start) : false;
  }, []);

  const scheduleFitView = useCallback((instance: ReactFlowInstance<MindFlowNode, Edge> | null, delayMs = 45) => {
    if (!instance) return;
    if (fitTimerRef.current !== null) window.clearTimeout(fitTimerRef.current);
    fitTimerRef.current = window.setTimeout(() => {
      fitTimerRef.current = null;
      void instance.fitView({ padding: 0.18, maxZoom: 1.05, duration: prefersReducedMotion() ? 0 : 180 });
    }, delayMs);
  }, []);

  const handleToggleExpand = useCallback((id: string) => {
    manualPositionsRef.current = {};
    setExpandedIds((prev) => { const next = new Set(prev); if (next.has(id)) next.delete(id); else next.add(id); return next; });
  }, []);
  const handleToggleCollapse = useCallback((id: string) => {
    manualPositionsRef.current = {};
    setCollapsedIds((prev) => { const next = new Set(prev); if (next.has(id)) next.delete(id); else next.add(id); return next; });
  }, []);
  const handleSelectStyle = useCallback((next: BranchGraphStyle) => {
    manualPositionsRef.current = {};
    setGraphStyle(next);
    try { localStorage.setItem(BRANCH_STYLE_KEY, next); } catch { /* ignore */ }
  }, []);
  const handleOpenTranscript = useCallback((id: string) => onSelectSide(selectedSideId === id ? null : id), [onSelectSide, selectedSideId]);
  const handleFork = useCallback((parentId: string, question?: string) => {
    setCollapsedIds((prev) => {
      if (!prev.has(parentId) && !prev.has(rootSessionId)) return prev;
      const next = new Set(prev);
      next.delete(rootSessionId);
      next.delete(parentId);
      manualPositionsRef.current = {};
      return next;
    });
    void onCreateBranch(parentId, undefined, question);
  }, [onCreateBranch, rootSessionId]);

  const { byId: descendantCounts, rootTotal } = useMemo(() => computeDescendantCounts(treeRoots), [treeRoots]);
  const { ids: activeLineageIds, selectedTitle: selectedBranchTitle } = useMemo(
    () => findActiveLineageIds(treeRoots, rootSessionId, selectedSideId), [rootSessionId, selectedSideId, treeRoots],
  );

  const { nodes: layoutNodes, edges } = useMemo(() => {
    if (graphStyle === "outline" || layoutEpoch < 0) return { nodes: [] as MindFlowNode[], edges: [] as Edge[] };
    return buildMindMapGraphLayout({
      style: graphStyle, rootSessionId, rootTitle: rootTitle || "主对话", rootBusy, treeRoots, selectedSideId,
      collapsedIds, expandedIds, descendantCounts, rootDescendantTotal: rootTotal, activeLineageIds,
      manualPositions: manualPositionsRef.current, editable, compact: isCompact, hiddenNodeIds: hiddenEmptyIds,
      onToggleExpand: handleToggleExpand, onToggleCollapse: handleToggleCollapse,
      onOpenTranscript: handleOpenTranscript, onForkChild: handleFork, onOpenExternal: onOpenSession,
    });
  }, [
    activeLineageIds, collapsedIds, descendantCounts, editable, expandedIds, graphStyle,
    handleFork, handleOpenTranscript, handleToggleCollapse, handleToggleExpand, hiddenEmptyIds, isCompact, layoutEpoch,
    onOpenSession, rootBusy, rootSessionId, rootTitle, rootTotal, selectedSideId, treeRoots,
  ]);

  useEffect(() => { setRfNodes(layoutNodes); }, [layoutNodes]);

  const fitKey = `${graphStyle}:${totalCount}:${collapsedIds.size}:${expandedIds.size}:${emptyBranchesCollapsed ? 1 : 0}`;
  const prevFitKeyRef = useRef("");
  useEffect(() => {
    if (graphStyle === "outline" || !rfInstance || prevFitKeyRef.current === fitKey) return;
    prevFitKeyRef.current = fitKey;
    scheduleFitView(rfInstance, 55);
  }, [fitKey, graphStyle, rfInstance, scheduleFitView]);

  const handleNodesChange = useCallback((changes: NodeChange<MindFlowNode>[]) => {
    for (const ch of changes) if (ch.type === "position" && ch.position) manualPositionsRef.current[ch.id] = ch.position;
    setRfNodes((cur) => applyNodeChanges(changes, cur));
  }, []);

  const handleResetView = useCallback(() => {
    manualPositionsRef.current = {};
    setLayoutEpoch((n) => n + 1);
    scheduleFitView(rfInstance, 25);
  }, [rfInstance, scheduleFitView]);
  const handleZoomIn = useCallback(() => { void rfInstance?.zoomIn({ duration: prefersReducedMotion() ? 0 : 140 }); }, [rfInstance]);
  const handleZoomOut = useCallback(() => { void rfInstance?.zoomOut({ duration: prefersReducedMotion() ? 0 : 140 }); }, [rfInstance]);

  const handleKeyDown = useCallback((e: React.KeyboardEvent<HTMLDivElement>) => {
    const t = e.target instanceof HTMLElement ? e.target : null;
    const inField = Boolean(t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable));
    if (e.key === "Escape") {
      e.preventDefault(); e.stopPropagation();
      if (expandedIds.size > 0) { manualPositionsRef.current = {}; setExpandedIds(new Set()); }
      else if (selectedSideId) onSelectSide(null);
      else onClose();
      return;
    }
    if (inField || graphStyle === "outline" || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === "+" || e.key === "=") { e.preventDefault(); e.stopPropagation(); handleZoomIn(); }
    else if (e.key === "-" || e.key === "_") { e.preventDefault(); e.stopPropagation(); handleZoomOut(); }
    else if (e.key === "0") { e.preventDefault(); e.stopPropagation(); handleResetView(); }
  }, [expandedIds.size, graphStyle, handleResetView, handleZoomIn, handleZoomOut, onClose, onSelectSide, selectedSideId]);

  const rootCollapsed = collapsedIds.has(rootSessionId);
  const effectiveRootTitle = rootTitle || "主对话";

  const renderOutlineRows = (nodes: readonly SideChatTreeNode<ChatSession>[], depth: number): React.ReactNode =>
    nodes
      .filter((item) => !hiddenEmptyIds?.has(item.session.id))
      .map((item) => {
        const sid = item.session.id;
        const rowTitle = item.session.title?.trim() || `分支 ${sid.slice(0, 6)}`;
        const isSelected = selectedSideId === sid;
        const isCollapsed = collapsedIds.has(sid);
        const visibleChildren = hiddenEmptyIds ? item.children.filter((c) => !hiddenEmptyIds.has(c.session.id)) : item.children;
        return (
          <div key={sid} style={{ paddingInlineStart: depth > 0 ? 14 : 0 }}>
            <div
              draggable={Boolean(editable && onReparentBranch)}
              onDragStart={(e) => { e.dataTransfer.setData(BRANCH_DRAG_MIME, sid); e.dataTransfer.effectAllowed = "move"; }}
              onDragOver={(e) => { if (!onReparentBranch) return; e.preventDefault(); setDragOverId(sid); }}
              onDragLeave={() => setDragOverId((c) => (c === sid ? null : c))}
              onDrop={(e) => {
                e.preventDefault(); setDragOverId(null);
                const src = e.dataTransfer.getData(BRANCH_DRAG_MIME);
                if (src && src !== sid && onReparentBranch && !subtreeContains(treeRoots, src, sid)) onReparentBranch(src, sid);
              }}
              className={`group/orow flex items-center gap-1 rounded-md px-1.5 py-1 ${
                dragOverId === sid ? "ring-1 ring-accent-blue bg-accent-blue-subtle" : isSelected ? "bg-accent-blue-subtle font-medium text-text" : "text-subtext hover:bg-surface/80 hover:text-text"
              }`}
            >
              {visibleChildren.length > 0 ? (
                <button type="button" data-branch-fold={sid} aria-expanded={!isCollapsed} aria-label={isCollapsed ? `展开 ${rowTitle}` : `折叠 ${rowTitle}`} onClick={() => handleToggleCollapse(sid)} className="flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded text-subtext hover:bg-background hover:text-text">
                  {isCollapsed ? <ChevronRight size={11} /> : <ChevronDown size={11} />}
                </button>
              ) : <span className="h-4 w-4 shrink-0" />}
              <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${item.session.busy ? "motion-safe:animate-pulse bg-accent-green" : isSelected ? "bg-accent-blue" : "bg-subtext"}`} />
              <button type="button" aria-current={isSelected ? "true" : undefined} title={rowTitle} onClick={() => handleOpenTranscript(sid)} className="min-w-0 flex-1 cursor-pointer truncate text-start text-xs">
                {rowTitle}
              </button>
              {isCollapsed && <span className="shrink-0 rounded bg-surface px-1 py-0.5 font-mono text-2xs text-subtext">+{descendantCounts.get(sid) ?? 0}</span>}
              <div className="flex shrink-0 items-center gap-0.5 opacity-0 group-hover/orow:opacity-100 group-focus-within/orow:opacity-100">
                {editable && (
                  <button type="button" disabled={creatingBranch} onClick={() => handleFork(sid)} title="继续分叉子对话" aria-label={`从 ${rowTitle} 创建子分支`} className="flex h-5 w-5 cursor-pointer items-center justify-center rounded text-subtext hover:bg-background hover:text-text disabled:opacity-45">
                    <Plus size={10.5} />
                  </button>
                )}
                <button type="button" onClick={() => onOpenSession(sid)} title="在主栏打开" aria-label={`在主栏打开 ${rowTitle}`} className="flex h-5 w-5 cursor-pointer items-center justify-center rounded text-subtext hover:bg-background hover:text-text">
                  <ExternalLink size={10} />
                </button>
              </div>
            </div>
            {!isCollapsed && visibleChildren.length > 0 && renderOutlineRows(visibleChildren, depth + 1)}
          </div>
        );
      });

  const visibleOutlineRootCount = hiddenEmptyIds
    ? treeRoots.filter((item) => !hiddenEmptyIds.has(item.session.id)).length
    : treeRoots.length;

  return (
    <div
      ref={observeRoot}
      tabIndex={-1}
      data-chat-mindmap-root
      data-mindmap-style={graphStyle}
      data-mindmap-compact={isCompact ? "true" : undefined}
      onKeyDown={handleKeyDown}
      style={{ height: "100%" }}
      className="orx-mindmap-flow relative flex h-full min-h-0 w-full min-w-0 shrink-0 flex-col overflow-hidden bg-canvas/60 outline-none"
    >
      <div className="pointer-events-none absolute inset-x-2 top-2 z-20 flex flex-wrap items-center justify-between gap-1.5">
        <div className="flex min-w-0 items-center gap-1">
          <span title={`共 ${totalCount} 个分支`} className="pointer-events-auto inline-flex h-6 shrink-0 items-center gap-1 rounded-md border border-border-variant bg-background/95 px-2 font-mono text-2xs text-subtext shadow-2xs">
            <GitBranch size={11} /><span>{totalCount}</span>
          </span>
          {selectedBranchTitle && (
            <span data-active-branch-pill title={`当前查看分支：${selectedBranchTitle}`} className="pointer-events-auto inline-flex h-6 min-w-0 max-w-36 items-center gap-1 rounded-md border border-accent-blue-border bg-accent-blue-subtle px-1.5 text-2xs font-medium text-text shadow-2xs">
              <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-accent-blue" />
              <span className="min-w-0 truncate">{selectedBranchTitle}</span>
              <button type="button" aria-label="取消选中当前分支" onClick={() => onSelectSide(null)} className="flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded text-subtext hover:bg-background/70 hover:text-text">
                <X size={10} />
              </button>
            </span>
          )}
        </div>
        <div className="pointer-events-auto flex shrink-0 items-center gap-0.5 rounded-md border border-border-variant bg-background/95 p-0.5 shadow-2xs">
          <div role="group" aria-label="分支视图切换" className="flex items-center gap-0.5">
            {([
              { id: "outline", icon: ListTree, label: "列表", title: "分支列表（默认）" },
              { id: "mindmap", icon: GitBranch, label: "导图", title: "2D 贝塞尔思维导图" },
              { id: "radial", icon: Orbit, label: "星图", title: "360° 放射星图" },
            ] as const).map(({ id, icon: Icon, label, title }) => (
              <button
                key={id}
                type="button"
                data-mindmap-mode={id}
                onClick={() => handleSelectStyle(id)}
                title={title}
                aria-label={title}
                aria-pressed={graphStyle === id}
                className={`inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded px-1.5 text-2xs whitespace-nowrap transition-colors ${
                  graphStyle === id ? "bg-text font-medium text-background" : "text-subtext hover:bg-surface hover:text-text"
                }`}
              >
                <Icon size={11.5} className="shrink-0" />
                <span>{label}</span>
              </button>
            ))}
          </div>
          <span className="mx-0.5 h-3.5 w-px bg-border-variant" />
          {editable && (
            <button type="button" disabled={creatingBranch} onClick={() => handleFork(selectedSideId ?? rootSessionId)} title="新建思维导图分支" aria-label="新建侧边分支" className={`${ICON_BTN} disabled:opacity-45`}>
              {creatingBranch ? <Loader2 size={12} className="motion-safe:animate-spin" /> : <Plus size={13} />}
            </button>
          )}
          {graphStyle !== "outline" && (
            <>
              <button type="button" onClick={handleZoomOut} title="缩小导图视野 (-)" aria-label="缩小导图视野" className={ICON_BTN}><ZoomOut size={12} /></button>
              <button type="button" onClick={handleZoomIn} title="放大导图视野 (+)" aria-label="放大导图视野" className={ICON_BTN}><ZoomIn size={12} /></button>
              <button type="button" onClick={handleResetView} title="居中自适应全部导图节点 (0)" aria-label="自适应导图视野" className={ICON_BTN}><LocateFixed size={12} /></button>
            </>
          )}
          <button type="button" onClick={onClose} title="收起侧边导图 (Esc)" aria-label="关闭侧边导图" className={ICON_BTN}><X size={12} /></button>
        </div>
      </div>

      {branchStatusText && (
        <div role="status" data-branch-status className="mx-2 mt-11 flex items-center gap-1.5 rounded-md border border-border bg-background/95 px-2.5 py-1 text-2xs text-subtext shadow-2xs">
          <Loader2 size={11} className="shrink-0 motion-safe:animate-spin text-accent-blue" />
          <span className="min-w-0 truncate">{branchStatusText}</span>
        </div>
      )}

      {graphStyle === "outline" ? (
        <div className={`min-h-0 flex-1 overflow-y-auto px-2 pb-2 [scrollbar-width:thin] ${branchStatusText ? "pt-1.5" : "pt-11"}`}>
          <div className="mb-1 flex items-center gap-1 rounded-md border border-border-variant/70 bg-surface/60 px-1.5 py-1">
            {treeRoots.length > 0 ? (
              <button type="button" data-branch-fold={rootSessionId} aria-expanded={!rootCollapsed} aria-label={rootCollapsed ? "展开主对话分支" : "折叠主对话分支"} onClick={() => handleToggleCollapse(rootSessionId)} className="flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded text-subtext hover:bg-background hover:text-text">
                {rootCollapsed ? <ChevronRight size={11} /> : <ChevronDown size={11} />}
              </button>
            ) : <span className="h-4 w-4 shrink-0" />}
            <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${rootBusy ? "motion-safe:animate-pulse bg-accent-green" : "bg-text"}`} />
            <span title={effectiveRootTitle} className="min-w-0 flex-1 truncate text-xs font-medium text-text">{effectiveRootTitle}</span>
            {rootCollapsed && <span className="shrink-0 rounded bg-background px-1 py-0.5 font-mono text-2xs text-subtext">+{rootTotal}</span>}
          </div>
          {treeRoots.length > 0 ? (
            rootCollapsed ? (
              <div className="rounded-md border border-dashed border-border-variant/80 px-2.5 py-3 text-center text-2xs text-subtext">已折叠 {totalCount} 个下级分支 · 点主对话左侧箭头展开</div>
            ) : (
              <>
                {visibleOutlineRootCount > 0 && renderOutlineRows(treeRoots, 0)}
                {isCompact && emptyBranchIds.size > 0 && (
                  <button
                    type="button"
                    data-empty-branches-toggle
                    aria-expanded={showEmptyBranches}
                    onClick={() => setShowEmptyBranches((v) => !v)}
                    className="mt-1.5 flex w-full cursor-pointer items-center justify-center gap-1 rounded-md border border-dashed border-border-variant/85 bg-surface/40 px-2 py-1 text-2xs text-subtext hover:border-border hover:text-text"
                  >
                    {showEmptyBranches ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
                    <span>{showEmptyBranches ? `折叠 ${emptyBranchIds.size} 个空分支` : `已折叠 ${emptyBranchIds.size} 个空分支 · 点击展开`}</span>
                  </button>
                )}
              </>
            )
          ) : (
            <div data-mindmap-empty-state className="rounded-lg border border-dashed border-border-variant/85 bg-surface/35 px-3 py-5 text-center text-2xs text-subtext">
              <p className="font-medium text-text">暂无子分支</p>
              <p className="mt-1 leading-relaxed text-muted">点右上角「+」新建空白分支，或在对话中划选任意文字点「分支追问」从该处分叉</p>
              {editable && (
                <button
                  type="button"
                  disabled={creatingBranch}
                  onClick={() => handleFork(rootSessionId)}
                  className="mt-2.5 inline-flex h-6.5 cursor-pointer items-center gap-1 rounded-md border border-border bg-background px-2.5 text-2xs font-medium text-text hover:bg-surface disabled:opacity-45"
                >
                  <Plus size={11} />
                  <span>新建首个分支</span>
                </button>
              )}
            </div>
          )}
        </div>
      ) : (
        <div className="relative min-h-0 flex-1">
          <ReactFlow
            nodes={rfNodes} edges={edges} nodeTypes={NODE_TYPES} onInit={setRfInstance} onNodesChange={handleNodesChange}
            nodesDraggable nodesConnectable={false} elementsSelectable={false} fitView fitViewOptions={{ padding: 0.18, maxZoom: 1.05 }}
            minZoom={0.28} maxZoom={1.6} proOptions={{ hideAttribution: true }}
          >
            <Background variant={BackgroundVariant.Dots} gap={16} size={1} color="var(--border)" />
          </ReactFlow>
          {treeRoots.length === 0 && (
            <div data-mindmap-empty-state className="pointer-events-auto absolute inset-x-3 bottom-3 z-20 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-dashed border-border bg-background/95 px-3 py-2 text-2xs text-subtext shadow-xs">
              <span>暂无子分支 · 点右上角「+」或在对话中划选文字点「分支追问」开启思维导图</span>
              {editable && (
                <button
                  type="button"
                  disabled={creatingBranch}
                  onClick={() => handleFork(rootSessionId)}
                  className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border bg-surface px-2 text-2xs font-medium text-text hover:bg-panel disabled:opacity-45"
                >
                  <Plus size={11} />
                  <span>新建分支</span>
                </button>
              )}
            </div>
          )}
          {isCompact && emptyBranchIds.size > 0 && (
            <button
              type="button"
              data-empty-branches-toggle
              aria-expanded={showEmptyBranches}
              onClick={() => setShowEmptyBranches((v) => !v)}
              className="pointer-events-auto absolute start-2 bottom-2 z-20 inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border border-border bg-background/95 px-2 text-2xs text-subtext shadow-xs hover:bg-surface hover:text-text"
            >
              {showEmptyBranches ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
              <span>{showEmptyBranches ? `折叠空分支 (${emptyBranchIds.size})` : `已折叠 ${emptyBranchIds.size} 个空分支 · 展开`}</span>
            </button>
          )}
        </div>
      )}
    </div>
  );
});
