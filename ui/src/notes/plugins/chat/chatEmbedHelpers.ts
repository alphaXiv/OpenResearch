export interface ChatPartLike {
  id?: string;
  type?: string;
  text?: string;
  tool?: string;
  name?: string;
  state?: { status?: string | null; title?: string | null; error?: string | null; output?: string | null } | null;
  prompt?: { kind?: string | null; resolved?: boolean | null; question?: string | null } | null;
}

export interface ChatMessageLike {
  id: string;
  role: string;
  parts: readonly ChatPartLike[];
  createdAt?: number;
  completedAt?: number | null;
}

export interface ParsedOpenResearchChatRef {
  sessionId: string;
  projectId: string | null;
}

export function extractOpenResearchChatRef(raw: string): ParsedOpenResearchChatRef | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const urlMatch = /\/projects\/([^/?#\s]+)\/tasks\/(chat_[a-zA-Z0-9_-]+)/.exec(trimmed);
  if (urlMatch) return { projectId: decodeURIComponent(urlMatch[1]), sessionId: urlMatch[2] };
  const bareMatch = /^(chat_[a-zA-Z0-9_-]{6,})$/.exec(trimmed);
  return bareMatch ? { projectId: null, sessionId: bareMatch[1] } : null;
}

export function extractMessageText(parts: readonly ChatPartLike[]): string {
  const chunks: string[] = [];
  for (const part of parts) {
    if (part.type === "text" && typeof part.text === "string" && part.text.trim()) chunks.push(part.text.trim());
  }
  return chunks.join("\n\n");
}

export function extractMessageAnnotations(parts: readonly ChatPartLike[]): { id: string; text: string }[] {
  const out: { id: string; text: string }[] = [];
  for (let i = 0; i < parts.length; i += 1) {
    const part = parts[i];
    if (part.type === "annotation" && typeof part.text === "string" && part.text.trim()) {
      out.push({ id: part.id || `ann_${i}`, text: part.text.trim() });
    }
  }
  return out;
}

export function extractLatestAssistantMarkdown(messages: readonly ChatMessageLike[]): string | null {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const msg = messages[i];
    if (msg.role !== "assistant") continue;
    const text = extractMessageText(msg.parts);
    if (text) return text;
  }
  return null;
}

export function formatCompactChatTime(ts?: number): string {
  if (!ts) return "";
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return "刚刚";
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m 前`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr}h 前`;
  const d = new Date(ts);
  return `${d.getMonth() + 1}/${d.getDate()}`;
}

export interface SideChatSessionLike {
  id: string;
  projectId: string;
  title?: string | null;
  sideParentSessionId?: string | null;
  archived?: boolean;
  busy?: boolean;
  harness?: string | null;
  model?: string | null;
  createdAt?: number;
  updatedAt?: number;
  messageCount?: number;
}

export interface SideChatTreeNode<T extends SideChatSessionLike = SideChatSessionLike> {
  session: T;
  depth: number;
  children: SideChatTreeNode<T>[];
}

const cmpCreated = (a: SideChatSessionLike, b: SideChatSessionLike) =>
  (a.createdAt ?? 0) - (b.createdAt ?? 0) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

const cmpUpdated = (a: SideChatSessionLike, b: SideChatSessionLike) =>
  (b.updatedAt ?? 0) - (a.updatedAt ?? 0) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

export function buildSideChatTree<T extends SideChatSessionLike>(
  sessions: readonly T[],
  rootSessionId: string,
): { roots: SideChatTreeNode<T>[]; totalCount: number } {
  if (!rootSessionId) return { roots: [], totalCount: 0 };
  const byParent = new Map<string, T[]>();
  for (const s of sessions) {
    if (s.archived || !s.sideParentSessionId) continue;
    const list = byParent.get(s.sideParentSessionId) ?? [];
    list.push(s);
    byParent.set(s.sideParentSessionId, list);
  }
  for (const list of byParent.values()) {
    list.sort(list.some((s) => s.createdAt != null) ? cmpCreated : cmpUpdated);
  }
  const visited = new Set<string>([rootSessionId]);
  let totalCount = 0;
  const buildLevel = (parentId: string, depth: number): SideChatTreeNode<T>[] => {
    const out: SideChatTreeNode<T>[] = [];
    for (const child of byParent.get(parentId) ?? []) {
      if (visited.has(child.id)) continue;
      visited.add(child.id);
      totalCount += 1;
      out.push({ session: child, depth, children: buildLevel(child.id, depth + 1) });
    }
    return out;
  };
  return { roots: buildLevel(rootSessionId, 0), totalCount };
}

const SIDE_TREE_FIELDS = ["id", "projectId", "title", "busy", "archived", "harness", "model", "sideParentSessionId", "createdAt"] as const;

const sameSideTreeSession = (a: SideChatSessionLike, b: SideChatSessionLike) =>
  a === b || SIDE_TREE_FIELDS.every((k) => (a[k] ?? null) === (b[k] ?? null));

export function shareSideChatTree<T extends SideChatSessionLike>(
  prev: SideChatTreeNode<T>[] | null | undefined,
  next: SideChatTreeNode<T>[],
): SideChatTreeNode<T>[] {
  if (!prev) return next;
  if (prev.length === 0) return next.length === 0 ? prev : next;
  const prevById = new Map(prev.map((n) => [n.session.id, n] as const));
  let allReused = prev.length === next.length;
  const out = next.map((node, index) => {
    const old = prevById.get(node.session.id);
    if (!old) {
      allReused = false;
      return node;
    }
    const children = shareSideChatTree(old.children, node.children);
    if (children === old.children && old.depth === node.depth && sameSideTreeSession(old.session, node.session)) {
      if (prev[index] !== old) allReused = false;
      return old;
    }
    allReused = false;
    return children === node.children ? node : { ...node, children };
  });
  return allReused ? prev : out;
}

export type BranchForkErrorCode = "interrupt_failed" | "stop_timeout" | "fork_failed";

export class BranchForkError extends Error {
  readonly code: BranchForkErrorCode;
  constructor(code: BranchForkErrorCode, message: string) {
    super(message);
    this.name = "BranchForkError";
    this.code = code;
  }
}

export type SideChatIdleEvent =
  | { type: "busy"; sessionId: string; busy: boolean }
  | { type: "session"; session: { id: string; busy?: boolean } }
  | { type: string };

export interface StopAndForkSideChatOptions<TSession extends { id: string }> {
  parentSessionId: string;
  rootSessionId?: string;
  isInitiallyBusy: boolean;
  interruptChat: (sessionId: string) => Promise<unknown>;
  getChatSession?: (sessionId: string) => Promise<{ id: string; busy?: boolean }>;
  subscribeChatEvents?: (listener: (event: SideChatIdleEvent) => void) => () => void;
  openSideChat: (sessionId: string) => Promise<TSession>;
  onStatusChange?: (status: string | null) => void;
  onSlowStop?: () => void;
  signal?: AbortSignal;
  slowNoticeMs?: number;
  timeoutMs?: number;
  pollIntervalMs?: number;
}

export interface StopAndForkSideChatResult<TSession extends { id: string }> {
  session: TSession;
  stoppedParent: boolean;
  slowStopNotified: boolean;
  reparentedUnder: string | null;
}

function createAbortError(): Error {
  const err = new Error("Branch creation aborted");
  err.name = "AbortError";
  return err;
}

function errorMessageOf(err: unknown): string {
  if (err instanceof Error && err.message.trim()) return err.message.trim();
  if (typeof err === "string" && err.trim()) return err.trim();
  if (typeof err === "number" || typeof err === "boolean") return String(err);
  return "未知错误";
}

export async function stopAndForkSideChat<TSession extends { id: string }>(
  opts: StopAndForkSideChatOptions<TSession>,
): Promise<StopAndForkSideChatResult<TSession>> {
  const {
    parentSessionId, rootSessionId, isInitiallyBusy, interruptChat, getChatSession,
    subscribeChatEvents, openSideChat, onStatusChange, onSlowStop, signal,
    slowNoticeMs = 5_000, timeoutMs = 15_000, pollIntervalMs = 350,
  } = opts;
  if (signal?.aborted) throw createAbortError();
  let slowStopNotified = false;
  const emitStatus = (status: string | null) => {
    if (!signal?.aborted) onStatusChange?.(status);
  };

  try {
    if (isInitiallyBusy) {
      emitStatus("正在停止当前生成以保存上下文快照…");
      const waitState = { waiting: true, idleObserved: false };
      let resolveIdle: (() => void) | null = null;
      const idleEventPromise = new Promise<void>((resolve) => {
        resolveIdle = resolve;
      });
      const markIdle = () => {
        if (waitState.idleObserved) return;
        waitState.idleObserved = true;
        resolveIdle?.();
      };
      const unsubscribe = subscribeChatEvents?.((event) => {
        if (event.type === "busy" && "sessionId" in event && event.sessionId === parentSessionId && !event.busy) markIdle();
        else if (event.type === "session" && "session" in event && event.session.id === parentSessionId && event.session.busy === false) markIdle();
      });

      let slowTimer: ReturnType<typeof setTimeout> | null = null;
      let deadlineTimer: ReturnType<typeof setTimeout> | null = null;
      let pollTimer: ReturnType<typeof setTimeout> | null = null;
      let removeAbortListener: (() => void) | null = null;
      const clearTimers = () => {
        if (slowTimer !== null) clearTimeout(slowTimer);
        if (deadlineTimer !== null) clearTimeout(deadlineTimer);
        if (pollTimer !== null) clearTimeout(pollTimer);
        slowTimer = deadlineTimer = pollTimer = null;
        removeAbortListener?.();
        removeAbortListener = null;
        unsubscribe?.();
      };

      try {
        const abortPromise = new Promise<never>((_, reject) => {
          if (!signal) return;
          if (signal.aborted) {
            reject(createAbortError());
            return;
          }
          const onAbort = () => reject(createAbortError());
          signal.addEventListener("abort", onAbort, { once: true });
          removeAbortListener = () => signal.removeEventListener("abort", onAbort);
        });
        const timeoutSecs = Math.max(1, Math.round(timeoutMs / 1000));
        const deadlinePromise = new Promise<never>((_, reject) => {
          deadlineTimer = setTimeout(() => {
            reject(new BranchForkError("stop_timeout", `等待当前生成停止超时（${timeoutSecs}s），未创建分支；请确认对话已停止后重试。`));
          }, timeoutMs);
        });
        if (slowNoticeMs > 0 && slowNoticeMs < timeoutMs) {
          slowTimer = setTimeout(() => {
            slowTimer = null;
            if (waitState.idleObserved || signal?.aborted) return;
            slowStopNotified = true;
            emitStatus("当前 Agent 停止较慢（>5s），正在等待本轮收尾后再创建分支…");
            onSlowStop?.();
          }, slowNoticeMs);
        }

        try {
          await Promise.race([interruptChat(parentSessionId), abortPromise, deadlinePromise]);
        } catch (err) {
          if ((err instanceof Error && err.name === "AbortError") || err instanceof BranchForkError) throw err;
          throw new BranchForkError("interrupt_failed", `无法停止当前生成，未能创建分支：${errorMessageOf(err)}`);
        }
        if (signal?.aborted) throw createAbortError();

        const isStopped = () => !waitState.waiting || waitState.idleObserved || Boolean(signal?.aborted);
        if (!waitState.idleObserved && getChatSession) {
          const pollLoop = (async () => {
            while (!isStopped()) {
              try {
                const live = await getChatSession(parentSessionId);
                if (live.id === parentSessionId && live.busy === false) {
                  markIdle();
                  return;
                }
              } catch {
                // Keep polling until idle or deadline.
              }
              if (isStopped()) return;
              await new Promise<void>((resolve) => {
                pollTimer = setTimeout(() => {
                  pollTimer = null;
                  resolve();
                }, pollIntervalMs);
              });
            }
          })();
          await Promise.race([idleEventPromise, pollLoop, abortPromise, deadlinePromise]);
        } else if (!waitState.idleObserved) {
          await Promise.race([idleEventPromise, abortPromise, deadlinePromise]);
        }
      } finally {
        waitState.waiting = false;
        clearTimers();
      }
    }

    if (signal?.aborted) throw createAbortError();
    emitStatus("正在创建侧边分支…");
    let created: TSession;
    let reparentedUnder: string | null = null;
    try {
      created = await openSideChat(parentSessionId);
    } catch (err) {
      if (signal?.aborted || (err instanceof Error && err.name === "AbortError")) throw createAbortError();
      const msg = errorMessageOf(err);
      if (rootSessionId && parentSessionId !== rootSessionId && /side chat cannot open its own side chat/i.test(msg)) {
        try {
          created = await openSideChat(rootSessionId);
          reparentedUnder = parentSessionId;
        } catch (fallbackErr) {
          throw new BranchForkError("fork_failed", `创建子分支失败：${errorMessageOf(fallbackErr)}`);
        }
      } else {
        throw new BranchForkError("fork_failed", `创建侧边分支失败：${msg}`);
      }
    }
    if (signal?.aborted) throw createAbortError();
    return { session: created, stoppedParent: isInitiallyBusy, slowStopNotified, reparentedUnder };
  } finally {
    emitStatus(null);
  }
}

export const NARROW_BRANCH_DRAWER_BREAKPOINT = 760;
export type ChatBranchLayoutMode = "single" | "drawer" | "split";

export function resolveChatBranchLayoutMode(containerWidth: number, hasMap: boolean): ChatBranchLayoutMode {
  if (!hasMap) return "single";
  if (containerWidth > 0 && containerWidth < NARROW_BRANCH_DRAWER_BREAKPOINT) return "drawer";
  return "split";
}

export const CHAT_PANE_LIMITS = { minMainPx: 280, minMapPx: 220, minSidePx: 240, dividerPx: 5 } as const;
export const DEFAULT_CHAT_PANE_LAYOUT = { main: 0.45, map: 0.3 } as const;

export function normalizeChatPaneLayout(mainPct: unknown, mapPct: unknown): { main: number; map: number } {
  const main = Number(mainPct);
  const map = Number(mapPct);
  if (!Number.isFinite(main) || !Number.isFinite(map) || main <= 0 || map <= 0) return { ...DEFAULT_CHAT_PANE_LAYOUT };
  return { main: Math.min(0.7, Math.max(0.1, main)), map: Math.min(0.7, Math.max(0.1, map)) };
}

export function resolveChatPaneWidths(
  layout: { main: number; map: number },
  gridWidth: number,
  hasMap: boolean,
  hasSide: boolean,
): { mainPx: number; mapPx: number; sidePx: number; handlesPx: number } {
  const total = Math.max(0, gridWidth);
  const { dividerPx, minMainPx, minMapPx, minSidePx } = CHAT_PANE_LIMITS;
  const handlesPx = dividerPx * ((hasMap ? 1 : 0) + (hasSide ? 1 : 0));
  const available = Math.max(0, total - handlesPx);
  if (!hasMap) return { mainPx: available, mapPx: 0, sidePx: 0, handlesPx };
  const minimum = minMainPx + minMapPx + (hasSide ? minSidePx : 0);
  if (available < minimum) {
    const scale = minimum > 0 ? available / minimum : 0;
    const mainPx = Math.floor(minMainPx * scale);
    const mapPx = Math.floor(minMapPx * scale);
    return { mainPx, mapPx, sidePx: hasSide ? available - mainPx - mapPx : 0, handlesPx };
  }
  const mainPx = Math.min(Math.max(Math.round(layout.main * total), minMainPx), available - minMapPx - (hasSide ? minSidePx : 0));
  const mapPx = hasSide
    ? Math.min(Math.max(Math.round(layout.map * total), minMapPx), available - mainPx - minSidePx)
    : Math.max(0, available - mainPx);
  return { mainPx, mapPx, sidePx: hasSide ? available - mainPx - mapPx : 0, handlesPx };
}

export interface ChatAssistantOutput {
  id: string;
  text: string;
  createdAt: number;
}

export const CHAT_ASSISTANT_OUTPUT_LIMIT = 20;

export function parseChatAssistantOutputs(raw: unknown): ChatAssistantOutput[] {
  let parsed: unknown = raw;
  if (typeof raw === "string") {
    if (!raw.trim()) return [];
    try {
      parsed = JSON.parse(raw);
    } catch {
      return [];
    }
  }
  if (!Array.isArray(parsed)) return [];
  const items: ChatAssistantOutput[] = [];
  const isRec = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
  const entries: readonly unknown[] = parsed;
  for (const entry of entries) {
    if (!isRec(entry)) continue;
    const rec = entry;
    const text = typeof rec.text === "string" ? rec.text.trim() : "";
    if (!text) continue;
    const createdAt = Number(rec.createdAt);
    items.push({
      id: typeof rec.id === "string" && rec.id ? rec.id : `out-${items.length}`,
      text,
      createdAt: Number.isFinite(createdAt) ? createdAt : 0,
    });
    if (items.length >= CHAT_ASSISTANT_OUTPUT_LIMIT) break;
  }
  return items;
}

export function serializeChatAssistantOutputs(items: readonly ChatAssistantOutput[]): string {
  return JSON.stringify(items.slice(0, CHAT_ASSISTANT_OUTPUT_LIMIT));
}

export function appendChatAssistantOutput(raw: unknown, text: string, now = Date.now()): string {
  const existing = parseChatAssistantOutputs(raw);
  const clean = text.trim();
  if (!clean || existing[0]?.text === clean) return serializeChatAssistantOutputs(existing);
  const id = `out-${now.toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
  return serializeChatAssistantOutputs([{ id, text: clean, createdAt: now }, ...existing]);
}

export function removeChatAssistantOutput(raw: unknown, id: string): string {
  return serializeChatAssistantOutputs(parseChatAssistantOutputs(raw).filter((item) => item.id !== id));
}

export function buildChatSessionLink(sessionId: string, projectId?: string | null): string {
  const sid = sessionId.trim();
  if (!sid) return "";
  const pid = projectId?.trim() ?? "";
  return pid ? `/projects/${encodeURIComponent(pid)}/tasks/${encodeURIComponent(sid)}` : sid;
}

const EMPTY_BRANCH_TITLE_RE = /^(?:新分支|未命名分支|分支\s*[a-z0-9_-]*|侧边分支|side\s*chat|new\s*side\s*chat|untitled)$/i;

export function isEmptyBranchSession(
  session: SideChatSessionLike,
  childCount: number,
): boolean {
  if (childCount > 0 || session.busy) return false;
  if (session.messageCount === 0) return true;
  if (typeof session.messageCount === "number" && session.messageCount > 0) return false;
  const title = session.title?.trim() ?? "";
  return !title || EMPTY_BRANCH_TITLE_RE.test(title);
}

export interface ChatScrollAnchor {
  wasAtBottom: boolean;
  anchorMessageId: string | null;
  anchorOffsetRatio: number;
  fallbackScrollRatio: number;
}

const clampUnit = (value: number): number => (Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : 0);

function readScrollChildMetrics(scrollEl: HTMLElement, child: HTMLElement): { top: number; height: number } {
  const scrollRect = scrollEl.getBoundingClientRect();
  const childRect = child.getBoundingClientRect();
  if (childRect.height > 0 || scrollRect.height > 0) {
    return {
      top: childRect.top - scrollRect.top + scrollEl.scrollTop,
      height: Math.max(1, childRect.height),
    };
  }
  return {
    top: child.offsetTop,
    height: Math.max(1, child.offsetHeight),
  };
}

export function captureChatScrollAnchor(
  scrollEl: HTMLElement | null,
  stickBottomHint?: boolean,
): ChatScrollAnchor {
  if (!scrollEl) {
    return {
      wasAtBottom: stickBottomHint ?? true,
      anchorMessageId: null,
      anchorOffsetRatio: 0,
      fallbackScrollRatio: 1,
    };
  }
  const maxScroll = Math.max(0, scrollEl.scrollHeight - scrollEl.clientHeight);
  const distFromBottom = maxScroll - scrollEl.scrollTop;
  const wasAtBottom = maxScroll > 4 ? distFromBottom <= 24 : (stickBottomHint ?? true);
  const fallbackScrollRatio = maxScroll > 0 ? clampUnit(scrollEl.scrollTop / maxScroll) : 1;

  const rows = scrollEl.querySelectorAll<HTMLElement>("[data-chat-message-id]");
  let chosen: HTMLElement | null = null;
  let chosenMetrics: { top: number; height: number } | null = null;
  for (const row of rows) {
    const metrics = readScrollChildMetrics(scrollEl, row);
    chosen = row;
    chosenMetrics = metrics;
    if (metrics.top + metrics.height > scrollEl.scrollTop + 4) break;
  }

  const anchorMessageId = chosen?.getAttribute("data-chat-message-id") ?? null;
  const anchorOffsetRatio =
    chosenMetrics ? clampUnit((scrollEl.scrollTop - chosenMetrics.top) / chosenMetrics.height) : 0;

  return {
    wasAtBottom,
    anchorMessageId,
    anchorOffsetRatio,
    fallbackScrollRatio,
  };
}

export function restoreChatScrollAnchor(
  scrollEl: HTMLElement | null,
  anchor: ChatScrollAnchor | null,
): number | null {
  if (!scrollEl || !anchor) return null;
  const maxScroll = Math.max(0, scrollEl.scrollHeight - scrollEl.clientHeight);
  if (anchor.wasAtBottom) {
    scrollEl.scrollTop = maxScroll;
    return maxScroll;
  }
  if (anchor.anchorMessageId) {
    const rows = scrollEl.querySelectorAll<HTMLElement>("[data-chat-message-id]");
    for (const row of rows) {
      if (row.getAttribute("data-chat-message-id") !== anchor.anchorMessageId) continue;
      const metrics = readScrollChildMetrics(scrollEl, row);
      const rawTop = Math.round(metrics.top + clampUnit(anchor.anchorOffsetRatio) * metrics.height);
      const clamped = maxScroll > 0 ? Math.min(maxScroll, Math.max(0, rawTop)) : Math.max(0, rawTop);
      scrollEl.scrollTop = clamped;
      return clamped;
    }
  }
  const fallback = Math.round(clampUnit(anchor.fallbackScrollRatio) * maxScroll);
  scrollEl.scrollTop = fallback;
  return fallback;
}
