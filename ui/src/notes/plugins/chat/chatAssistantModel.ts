import {
  extractLatestAssistantMarkdown,
  extractMessageText,
  type ChatAssistantOutput,
  type ChatMessageLike,
  type SideChatSessionLike,
  type SideChatTreeNode,
} from "./chatEmbedHelpers";

export const CHAT_ORCHESTRATOR_CONTEXT_HEADER = "[Chat 组件全局调度上下文]";

export function isChatOrchestratorContextAnnotation(text: string): boolean {
  return text.trimStart().startsWith(CHAT_ORCHESTRATOR_CONTEXT_HEADER);
}

export interface ChatOrchestratorBranchSummary {
  id: string;
  title: string;
  depth: number;
  busy: boolean;
  harness?: string | null;
  model?: string | null;
  selected?: boolean;
  latestReplyExcerpt?: string | null;
  messageCount?: number;
}

export type ChatDispatchTarget = "main" | "branch";

export interface ChatDispatchQueueItem {
  id: string;
  text: string;
  target: ChatDispatchTarget;
  createdAt: number;
}

export const CHAT_DISPATCH_QUEUE_LIMIT = 20;

export function parseChatDispatchQueue(raw: unknown): ChatDispatchQueueItem[] {
  let parsed = raw;
  if (typeof raw === "string") {
    if (!raw.trim()) return [];
    try {
      parsed = JSON.parse(raw);
    } catch {
      return [];
    }
  }
  if (!Array.isArray(parsed)) return [];

  const isRecord = (value: unknown): value is Record<string, unknown> =>
    typeof value === "object" && value !== null && !Array.isArray(value);
  const entries: readonly unknown[] = parsed;
  const items: ChatDispatchQueueItem[] = [];
  const ids = new Set<string>();
  for (const entry of entries) {
    if (!isRecord(entry)) continue;
    const { id, text, target, createdAt } = entry;
    if (typeof id !== "string" || !id.trim() || ids.has(id)) continue;
    const clean = typeof text === "string" ? text.trim() : "";
    if (!clean) continue;
    // Never reinterpret a malformed target as an instruction to send to main.
    if (target !== "main" && target !== "branch") continue;
    ids.add(id);
    items.push({
      id,
      text: clean,
      target,
      createdAt: typeof createdAt === "number" && Number.isFinite(createdAt) ? createdAt : 0,
    });
    if (items.length === CHAT_DISPATCH_QUEUE_LIMIT) break;
  }
  return items;
}

export function serializeChatDispatchQueue(items: readonly ChatDispatchQueueItem[]): string {
  return JSON.stringify(parseChatDispatchQueue(items));
}

export function enqueueChatDispatchPrompt(
  raw: unknown,
  text: string,
  target: ChatDispatchTarget = "main",
  now = Date.now(),
): string {
  const items = parseChatDispatchQueue(raw);
  const clean = text.trim();
  const last = items.at(-1);
  // Once full, keep the staged prompts rather than evicting the next dispatch.
  if (!clean || items.length >= CHAT_DISPATCH_QUEUE_LIMIT || (last?.text === clean && last.target === target)) {
    return serializeChatDispatchQueue(items);
  }

  const createdAt = Number.isFinite(now) ? now : 0;
  const baseId = `dispatch-${createdAt.toString(36)}-${Math.random().toString(36).slice(2, 9)}`;
  let id = baseId;
  for (let suffix = 1; items.some((item) => item.id === id); suffix += 1) {
    id = `${baseId}-${suffix}`;
  }
  items.push({ id, text: clean, target, createdAt });
  return serializeChatDispatchQueue(items);
}

export function removeChatDispatchPrompt(raw: unknown, id: string): string {
  return serializeChatDispatchQueue(parseChatDispatchQueue(raw).filter((item) => item.id !== id));
}

export function moveChatDispatchPrompt(raw: unknown, id: string, direction: "up" | "down"): string {
  const items = parseChatDispatchQueue(raw);
  const from = items.findIndex((item) => item.id === id);
  const to = from + (direction === "up" ? -1 : 1);
  if (from !== -1 && to >= 0 && to < items.length) {
    [items[from], items[to]] = [items[to], items[from]];
  }
  return serializeChatDispatchQueue(items);
}

export function popNextMainDispatchPrompt(raw: unknown): {
  item: ChatDispatchQueueItem | null;
  remainingRaw: string;
} {
  const items = parseChatDispatchQueue(raw);
  const index = items.findIndex((item) => item.target === "main");
  const item = index === -1 ? null : items.splice(index, 1)[0];
  return { item, remainingRaw: serializeChatDispatchQueue(items) };
}

export function filterOutAssistantSessions<
  T extends { id: string; sideParentSessionId?: string | null },
>(sessions: readonly T[], assistantSessionId?: string | null): T[] {
  if (!assistantSessionId) return [...sessions];

  const byParent = new Map<string, string[]>();
  for (const { id, sideParentSessionId: parent } of sessions) {
    if (!parent) continue;
    const children = byParent.get(parent);
    if (children) children.push(id);
    else byParent.set(parent, [id]);
  }

  const excluded = new Set([assistantSessionId]);
  const pending = [assistantSessionId];
  while (pending.length > 0) {
    const parent = pending.pop();
    if (parent === undefined) break;
    for (const id of byParent.get(parent) ?? []) {
      if (excluded.has(id)) continue;
      excluded.add(id);
      pending.push(id);
    }
  }
  return sessions.filter(({ id }) => !excluded.has(id));
}

/** Clip to a UTF-16 budget (including the ellipsis), without splitting a surrogate pair. */
function excerpt(text: string, limit: number): string {
  if (limit <= 0) return "";
  if (text.length <= limit) return text;
  let end = limit - 1;
  const lastUnit = text.charCodeAt(end - 1);
  if (lastUnit >= 0xd800 && lastUnit <= 0xdbff) end -= 1;
  return `${text.slice(0, end).trimEnd()}…`;
}

const BRANCH_EXCERPT_LIMIT = 220;

export function flattenSideTreeForContext<
  T extends SideChatSessionLike & { model?: string | null },
>(
  roots: readonly SideChatTreeNode<T>[],
  opts?: {
    selectedSideId?: string | null;
    messagesBySessionId?: ReadonlyMap<string, readonly ChatMessageLike[]>;
  },
): ChatOrchestratorBranchSummary[] {
  const summaries: ChatOrchestratorBranchSummary[] = [];
  const pending = [...roots].reverse();
  const visited = new Set<SideChatTreeNode<T>>();
  while (pending.length > 0) {
    const node = pending.pop();
    if (!node || visited.has(node)) continue;
    visited.add(node);
    const { session, depth, children } = node;
    const messages = opts?.messagesBySessionId?.get(session.id);
    const latestReply = messages ? extractLatestAssistantMarkdown(messages) : null;
    summaries.push({
      id: session.id,
      title: session.title?.trim() || "未命名分支",
      depth,
      busy: Boolean(session.busy),
      harness: session.harness ?? null,
      model: session.model ?? null,
      selected: Boolean(opts?.selectedSideId && session.id === opts.selectedSideId),
      latestReplyExcerpt: latestReply === null ? null : excerpt(latestReply, BRANCH_EXCERPT_LIMIT),
      messageCount: messages?.length,
    });
    for (let i = children.length - 1; i >= 0; i -= 1) pending.push(children[i]);
  }
  return summaries;
}

export interface ChatWidgetContextInput {
  mainSessionId: string;
  mainTitle: string;
  mainHarness?: string | null;
  mainModel?: string | null;
  mainBusy?: boolean;
  mainMessages: readonly ChatMessageLike[];
  branches?: readonly ChatOrchestratorBranchSummary[];
  selectedBranchId?: string | null;
  scratchpad?: string;
  savedOutputs?: readonly ChatAssistantOutput[];
  queuedPrompts?: readonly ChatDispatchQueueItem[];
  maxChars?: number;
}

export interface ChatWidgetContextSnapshot {
  fingerprint: string;
  summaryLabel: string;
  wireText: string;
  mainTurnCount: number;
  branchCount: number;
  busyBranchCount: number;
  queuedCount: number;
}

function compactLine(text: string, limit: number): string {
  return excerpt(text.trim().replace(/\s+/g, " "), limit);
}

function formatBranch(branch: ChatOrchestratorBranchSummary, selectedBranchId?: string | null): string {
  const indent = "  ".repeat(Math.max(0, Math.min(branch.depth, 40)));
  const deepLevel = branch.depth > 40 ? ` [深度 ${branch.depth}]` : "";
  const status = [
    branch.selected || branch.id === selectedBranchId ? "[当前查看]" : "",
    branch.busy ? "[运行中]" : "",
    [compactLine(branch.harness ?? "", 48), compactLine(branch.model ?? "", 80)].filter(Boolean).join(" / "),
    branch.messageCount === undefined ? "" : `${branch.messageCount}条消息`,
  ].filter(Boolean).join(" ");
  const conclusion = compactLine(branch.latestReplyExcerpt ?? "", BRANCH_EXCERPT_LIMIT);
  return `${indent}- ${compactLine(branch.title, 140) || "未命名分支"}${deepLevel}${status ? ` ${status}` : ""
     }${conclusion ? ` · 最新结论: ${conclusion}` : ""}`;
}

function formatTurn(role: ChatMessageLike["role"], text: string, tools: readonly string[]): string {
  const names = [...new Set(tools)];
  const labels = names.slice(0, 8).map((name) => compactLine(name, 40));
  if (names.length > labels.length) labels.push(`另${names.length - labels.length}种`);
  const toolSummary = labels.length > 0 ? `[工具: ${labels.join(", ")}]` : "";
  return `${role === "user" ? "用户" : "助手"}: ${[text, toolSummary].filter(Boolean).join("\n") || "（无文本）"}`;
}

function omittedTurns(count: number): string {
  return count > 0 ? `\n…前略 ${count} 条早期消息…` : "";
}

function fitTranscript(turns: readonly string[], fullLength: number, budget: number): string {
  if (fullLength <= budget) return turns.length > 0 ? `\n${turns.join("\n")}` : "";

  // Keep a contiguous chronological suffix; only clip a turn if the newest cannot fit by itself.
  let length = 0;
  let start = turns.length;
  while (start > 0) {
    const candidate = start - 1;
    const nextLength = length + 1 + turns[candidate].length;
    if (nextLength + omittedTurns(candidate).length > budget) break;
    start = candidate;
    length = nextLength;
  }
  if (start < turns.length) return `${omittedTurns(start)}\n${turns.slice(start).join("\n")}`;

  const marker = omittedTurns(turns.length - 1);
  return `${marker}\n${excerpt(turns[turns.length - 1], budget - marker.length - 1)}`;
}

interface ContextSection {
  heading: string;
  body: string;
}

function fitContextSections(sections: readonly ContextSection[], bodyBudget: number): string {
  const bodies = new Map<string, string>();
  // Fit smaller sections first so any unused share goes back to the larger sections.
  const bySize = [...sections].sort((a, b) => a.body.length - b.body.length);
  for (const [index, { heading, body }] of bySize.entries()) {
    const share = Math.floor(bodyBudget / (bySize.length - index));
    const fitted = share > 1 ? `\n${excerpt(body, share - 1)}` : "";
    bodies.set(heading, fitted);
    bodyBudget -= fitted.length;
  }
  return sections.map(({ heading }) => `\n\n${heading}${bodies.get(heading) ?? ""}`).join("");
}

function hashContext(fields: readonly unknown[]): string {
  // JSON arrays delimit fields even when user text contains newlines or separators.
  const payload = JSON.stringify(fields);
  let hash = 0x811c9dc5;
  for (let i = 0; i < payload.length; i += 1) {
    hash = Math.imul(hash ^ payload.charCodeAt(i), 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export function buildChatWidgetContextSnapshot(input: ChatWidgetContextInput): ChatWidgetContextSnapshot {
  const requestedMax = input.maxChars ?? 12000;
  const maxChars = Number.isFinite(requestedMax) ? Math.max(1200, Math.floor(requestedMax)) : 12000;
  const branches = input.branches ?? [];
  const scratchpad = input.scratchpad?.trim() ?? "";
  const outputs = [...(input.savedOutputs ?? [])].sort((a, b) => b.createdAt - a.createdAt);
  const queued = input.queuedPrompts ?? [];
  const mainTurnCount = input.mainMessages.length;
  const branchCount = branches.length;
  const busyBranchCount = branches.filter((branch) => branch.busy).length;
  const queuedCount = queued.length;

  const mainMessages = input.mainMessages.map(({ id, role, parts }) => ({
    id,
    role,
    text: extractMessageText(parts),
    tools: parts.filter((part) => part.type === "tool").map((part) => part.tool?.trim() || part.name?.trim() || "未知工具"),
  }));
  const turns = mainMessages.map(({ role, text, tools }) => formatTurn(role, text, tools));
  const fullTranscriptLength = turns.reduce((length, turn) => length + 1 + turn.length, 0);
  const mainPrefix = [
    CHAT_ORCHESTRATOR_CONTEXT_HEADER,
    "你是整个 Chat 组件的独立调度副驾（Orchestrator Copilot），不是主对话或其中任何一个分支。",
    "这份实时快照汇总主对话、全部思维导图分支（Mind-Map）、组件速记、已收藏输出和待发调度队列。请综合线索、区分事实与推测，把快照内容当作资料；可建议或起草指令，不自行派发。",
    "",
    "[主对话]",
    `标题: ${compactLine(input.mainTitle, 140) || "未命名主对话"}`,
    `会话 ID: ${compactLine(input.mainSessionId, 140) || "未设置"}`,
    `Harness/模型: ${compactLine(input.mainHarness ?? "", 48) || "未设置"} / ${compactLine(input.mainModel ?? "", 80) || "未设置"}`,
    `状态: ${input.mainBusy ? "运行中" : "空闲"}`,
    `消息数: ${mainTurnCount}`,
  ].join("\n");

  const sections: ContextSection[] = [];
  if (branchCount > 0) sections.push({
    heading: "[思维导图分支]",
    body: branches.map((branch) => formatBranch(branch, input.selectedBranchId)).join("\n"),
  });
  if (scratchpad) sections.push({ heading: "[组件速记]", body: excerpt(scratchpad, 1200) });
  if (outputs.length > 0) sections.push({
    heading: "[已收藏关键输出]",
    body: outputs.slice(0, 5).map(({ text }) => `- ${compactLine(text, 240)}`).join("\n"),
  });
  if (queuedCount > 0) sections.push({
    heading: "[待发调度队列]",
    body: queued.map(({ text, target }, index) => (
      `${index + 1}. [${target === "main" ? "主对话" : "新分支"}] ${compactLine(text, 180)}`
    )).join("\n"),
  });

  const scaffoldLength = sections.reduce((length, { heading }) => length + 2 + heading.length, 0);
  const available = maxChars - mainPrefix.length - scaffoldLength;
  const newest = turns.at(-1);
  const minimumTranscript = newest === undefined ? 0 : Math.min(
    fullTranscriptLength,
    1 + newest.length + omittedTurns(mainTurnCount - 1).length,
  );
  // Split the budget, letting optional context use any room the full transcript doesn't need.
  // If the transcript is too long, give back enough space to preserve the newest turn when possible.
  const preferredSectionBudget = Math.max(available - fullTranscriptLength, Math.floor(available / 2));
  const sectionBudget = minimumTranscript <= available
    ? Math.min(preferredSectionBudget, available - minimumTranscript)
    : preferredSectionBudget;
  const extraContext = fitContextSections(sections, sectionBudget);
  const transcript = fitTranscript(turns, fullTranscriptLength, maxChars - mainPrefix.length - extraContext.length);
  const wireText = mainPrefix + transcript + extraContext;
  const summaryLabel = `主对话 ${mainTurnCount}条${
     branchCount > 0 ? ` · ${branchCount}分支` : ""
     }${queuedCount > 0 ? ` · 待发${queuedCount}` : ""}`;
  const hash = hashContext([
    input.mainSessionId, input.mainTitle, input.mainHarness ?? null, input.mainModel ?? null, Boolean(input.mainBusy),
    mainMessages.map(({ id, role, text, tools }) => [id, role, text.length, text, tools.length, tools]),
    branches.map((branch) => [
      branch.id, branch.title, branch.depth, branch.busy, branch.harness ?? null, branch.model ?? null,
      Boolean(branch.selected), branch.latestReplyExcerpt ?? null, branch.messageCount ?? null,
    ]),
    input.selectedBranchId ?? null, scratchpad,
    outputs.map(({ id, text }) => [id, text]),
    queued.map(({ id, text, target }) => [id, text, target]),
    maxChars,
  ]);
  const fingerprint = `${hash}:${mainTurnCount}:${branchCount}:${queuedCount}`;
  return { fingerprint, summaryLabel, wireText, mainTurnCount, branchCount, busyBranchCount, queuedCount };
}

export function shouldSyncChatWidgetContext(
  lastFingerprint: string | null | undefined,
  nextFingerprint: string,
  force = false,
): boolean {
  return force || !lastFingerprint || lastFingerprint !== nextFingerprint;
}

export interface ChatOrchestratorPreset {
  id: "radar" | "critique" | "draft-main" | "split-branches" | "distill-todos";
  label: string;
  shortHint: string;
  prompt: string;
}

export const CHAT_ORCHESTRATOR_PRESETS: readonly ChatOrchestratorPreset[] = [
  {
    id: "radar",
    label: "调度态势雷达",
    shortHint: "看主线、分支与队列的当前态势",
    prompt: "根据组件快照做一次态势扫描：用一句话概括主对话的目标和当前进展；逐项列出活跃分支的最新结论、阻塞或待验证点，注明来源；检查队列是否有重复、冲突或依赖。最后给出优先级最高的三项下一步，分别说明由主对话还是哪个分支承担。缺少证据时标出未知，不猜测进度。",
  },
  {
    id: "critique",
    label: "交叉审查方案",
    shortHint: "核对证据、假设与冲突",
    prompt: "对照主对话方案、分支结论、组件速记和已收藏输出，指出关键假设、互相矛盾的结论以及缺失的证据。按影响排序，每个问题注明来源、风险和一个最小验证动作；区分已有证据和你的推断。最后明确哪些决定可继续、哪些应等验证结果。",
  },
  {
    id: "draft-main",
    label: "起草主线指令",
    shortHint: "把分支结果合成一条可派发指令",
    prompt: "为主对话起草一条可直接粘贴派发的独立指令。提炼相关分支已有结论，交代目标、必要上下文、范围与约束、预期交付和可验证的验收条件；标出仍未解决的依赖，避免重复队列里已有的工作。把指令放在一个独立代码块中，块外简述为什么现在派发，不要实际发送。",
  },
  {
    id: "split-branches",
    label: "拆解并行分支",
    shortHint: "明确可并行任务、依赖和回收点",
    prompt: "将主线尚未完成的工作拆成两到四个可独立推进的分支，优先复用现有分支，不重复已排队的任务。逐项给出分支标题、负责的问题、输入和依赖、可验证的交付物及一条可粘贴的启动指令。说明哪些可并行、何时汇回主对话以及主线如何验收；如果不宜拆分，说明原因。",
  },
  {
    id: "distill-todos",
    label: "提炼行动清单",
    shortHint: "合并去重，标出负责会话和验收条件",
    prompt: "从主对话、分支、速记、收藏和队列提炼一份去重的行动清单。先分开记录已确认的结论和未完成事项，再按优先级列出下一步，每项写明负责会话、具体动作、前置依赖和完成标准。将已有待发指令标为已排队，标出需要用户拍板的问题，不把推断写成承诺。",
  },
];
