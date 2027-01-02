import { test } from "node:test";
import assert from "node:assert/strict";
import {
  CHAT_DISPATCH_QUEUE_LIMIT,
  CHAT_ORCHESTRATOR_CONTEXT_HEADER,
  CHAT_ORCHESTRATOR_PRESETS,
  buildChatWidgetContextSnapshot,
  enqueueChatDispatchPrompt,
  filterOutAssistantSessions,
  flattenSideTreeForContext,
  isChatOrchestratorContextAnnotation,
  moveChatDispatchPrompt,
  parseChatDispatchQueue,
  popNextMainDispatchPrompt,
  removeChatDispatchPrompt,
  serializeChatDispatchQueue,
  shouldSyncChatWidgetContext,
} from "../src/notes/plugins/chat/chatAssistantModel.ts";
import { buildSideChatTree, shareSideChatTree } from "../src/notes/plugins/chat/chatEmbedHelpers.ts";

/**
 * @param {unknown} v
 * @returns {unknown}
 */
function unk(v) {
  return v;
}

/** @param {string} s */
function isWellFormedString(s) {
  return !/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(s);
}

/**
 * @param {string} id
 * @param {"main" | "branch"} [target]
 * @param {string} [text]
 * @param {number} [createdAt]
 */
const prompt = (id, target = "main", text = id, createdAt = 1) => ({ id, target, text, createdAt });
/** @param {string} value */
const text = (value) => ({ type: "text", text: value });
/** @param {string} name */
const tool = (name) => ({ type: "tool", tool: name });
/**
 * @param {string} id
 * @param {"user" | "assistant"} role
 * @param {...Record<string, unknown>} parts
 */
const message = (id, role, ...parts) => ({ id, role, parts });
/**
 * @param {string} id
 * @param {string | null} [parent]
 * @param {Record<string, unknown>} [extra]
 */
const session = (id, parent = null, extra = {}) => ({ id, sideParentSessionId: parent, projectId: "project", ...extra });
/**
 * @param {string} id
 * @param {Record<string, unknown>} [extra]
 */
const branch = (id, extra = {}) => ({ id, title: id, depth: 0, busy: false, ...extra });
/**
 * @param {string} id
 * @param {string} value
 * @param {number} [createdAt]
 */
const output = (id, value, createdAt = 1) => ({ id, text: value, createdAt });
/** @param {Record<string, unknown>} [extra] */
const context = (extra = {}) => ({ mainSessionId: "chat_main", mainTitle: "三维重建", mainMessages: [], ...extra });

/** @param {Record<string, unknown>} extra */
const fingerprint = (extra) => buildChatWidgetContextSnapshot(context(extra)).fingerprint;

// Queue and annotation wire formats

void test("the orchestrator annotation marker is recognized only at the beginning", () => {
  assert.equal(CHAT_ORCHESTRATOR_CONTEXT_HEADER, "[Chat 组件全局调度上下文]");
  assert.ok(isChatOrchestratorContextAnnotation(CHAT_ORCHESTRATOR_CONTEXT_HEADER));
  assert.ok(isChatOrchestratorContextAnnotation(` \n${CHAT_ORCHESTRATOR_CONTEXT_HEADER}\r\n角色说明`));
  assert.equal(isChatOrchestratorContextAnnotation(`例子：\n${CHAT_ORCHESTRATOR_CONTEXT_HEADER}`), false);
  assert.equal(isChatOrchestratorContextAnnotation("[Chat 组件用户注释]"), false);
  assert.equal(isChatOrchestratorContextAnnotation(""), false);
});

void test("parseChatDispatchQueue handles empty, invalid JSON and non-array storage", () => {
  for (const raw of [undefined, null, 42, {}, "", "  ", "[", '"string"', '{"items":[]}', "null"]) {
    const label = raw === undefined ? "undefined" : JSON.stringify(raw);
    assert.deepEqual(parseChatDispatchQueue(raw), [], label);
  }
});

void test("the parser trims prompts, skips corrupt targets and IDs, and keeps the first valid duplicate ID", () => {
  const raw = Object.freeze([
    null, "legacy", { text: "缺少 ID", target: "main" }, prompt(" "), prompt("blank", "main", " \n "),
    { id: "bad-target", target: "unexpected", text: "绝不能派发", createdAt: 1 }, { id: "missing-target", text: "绝不能派发" },
    Object.freeze(prompt("a", "branch", "  分支工作\n", 5)), prompt("a", "main", "重复 ID"),
    prompt("b", "main", "主线工作", Infinity), { id: "c", target: "branch", text: "缺少时间" },
  ]);
  assert.deepEqual(parseChatDispatchQueue(raw), [
    prompt("a", "branch", "分支工作", 5), prompt("b", "main", "主线工作", 0), prompt("c", "branch", "缺少时间", 0),
  ]);
  assert.equal(raw[7].text, "  分支工作\n");
});

void test("serializeChatDispatchQueue round-trips both targets without changing order or text", () => {
  const items = Object.freeze([prompt("branch", "branch", '检查\n"条件"', 20), prompt("main", "main", "合并😀", 5)]);
  const serialized = serializeChatDispatchQueue(items);
  assert.equal(typeof serialized, "string");
  assert.deepEqual(JSON.parse(serialized), items);
  assert.deepEqual(parseChatDispatchQueue(serialized), items);
  assert.equal(serializeChatDispatchQueue([]), "[]");
});

void test("reading and writing oversized queues retains the first twenty valid items", () => {
  assert.equal(CHAT_DISPATCH_QUEUE_LIMIT, 20);
  const items = Array.from({ length: 25 }, (_, i) => prompt(`item-${i}`, "main", `第 ${i} 条`, 50 - i));
  const expected = items.slice(0, 20);
  assert.deepEqual(parseChatDispatchQueue(JSON.stringify([null, ...items])), expected);
  assert.deepEqual(JSON.parse(serializeChatDispatchQueue(items)), expected);
});

void test("enqueue trims prompts, ignores blanks and defaults to the main target and current time", (t) => {
  t.mock.method(Date, "now", () => 4650);
  const raw = enqueueChatDispatchPrompt("", " \n 主线问题 \t");
  const [item] = parseChatDispatchQueue(raw);
  assert.ok(item.id);
  assert.deepEqual(item, prompt(item.id, "main", "主线问题", 4650));
  assert.equal(unk(enqueueChatDispatchPrompt(raw, " \t\n", "branch", 1)), raw);
  assert.equal(enqueueChatDispatchPrompt("broken", " \n"), "[]");
});

void test("enqueue is FIFO even when timestamps are equal or decrease, and prevents ID collisions", (t) => {
  t.mock.method(Math, "random", () => 0.5);
  let raw = enqueueChatDispatchPrompt([], "最早", "branch", 300);
  raw = enqueueChatDispatchPrompt(raw, "其次", "main", 300);
  raw = enqueueChatDispatchPrompt(raw, "最后", "main", 100);
  const items = parseChatDispatchQueue(raw);
  assert.deepEqual(unk(items.map(({ text, createdAt }) => [text, createdAt])), [["最早", 300], ["其次", 300], ["最后", 100]]);
  assert.equal(new Set(items.map(({ id }) => id)).size, 3);
});

void test("enqueue deduplicates only consecutive identical trimmed text and target", () => {
  const first = enqueueChatDispatchPrompt("", "整理结论", "main", 1);
  assert.equal(unk(enqueueChatDispatchPrompt(first, " 整理结论\n", "main", 2)), first);
  const second = enqueueChatDispatchPrompt(first, "整理结论", "branch", 3);
  const third = enqueueChatDispatchPrompt(second, "整理结论", "main", 4);
  assert.deepEqual(unk(parseChatDispatchQueue(third).map(({ text, target, createdAt }) => [text, target, createdAt])), [
    ["整理结论", "main", 1], ["整理结论", "branch", 3], ["整理结论", "main", 4],
  ]);
});

void test("enqueue never evicts a staged item when the queue is full", () => {
  let raw = "";
  for (let i = 1; i <= 20; i += 1) raw = enqueueChatDispatchPrompt(raw, `待发 ${i}`, "main", i);
  assert.equal(unk(enqueueChatDispatchPrompt(raw, "超出上限", "branch", 21)), raw);
  const items = parseChatDispatchQueue(raw);
  assert.equal(items.length, 20);
  assert.equal(items[0].text, "待发 1");
  assert.equal(items[19].text, "待发 20");
  const afterRemoval = removeChatDispatchPrompt(raw, items[0].id);
  assert.equal(parseChatDispatchQueue(enqueueChatDispatchPrompt(afterRemoval, "新末项")).at(-1)?.text, "新末项");
});

void test("remove deletes by ID, preserving the other entries and normalizing no-ops", () => {
  const items = Object.freeze([prompt("first"), prompt("middle", "branch"), prompt("last")]);
  assert.deepEqual(parseChatDispatchQueue(removeChatDispatchPrompt(items, "middle")), [items[0], items[2]]);
  assert.equal(unk(removeChatDispatchPrompt(items, "missing")), serializeChatDispatchQueue(items));
  assert.equal(removeChatDispatchPrompt("invalid", "missing"), "[]");
});

void test("move swaps with one adjacent item in either direction, including across targets", () => {
  const items = Object.freeze([prompt("first"), prompt("middle", "branch"), prompt("last")]);
  const down = moveChatDispatchPrompt(items, "first", "down");
  assert.deepEqual(parseChatDispatchQueue(down), [items[1], items[0], items[2]]);
  const up = moveChatDispatchPrompt(down, "last", "up");
  assert.deepEqual(parseChatDispatchQueue(up), [items[1], items[2], items[0]]);
  assert.equal(unk(moveChatDispatchPrompt(up, "middle", "up")), up);
  assert.equal(unk(moveChatDispatchPrompt(up, "first", "down")), up);
  assert.equal(unk(moveChatDispatchPrompt(up, "missing", "down")), up);
  assert.equal(moveChatDispatchPrompt("invalid", "first", "up"), "[]");
});

void test("pop drains main prompts in queue order while preserving branch prompts and their order", () => {
  const items = [prompt("b1", "branch"), prompt("m1"), prompt("b2", "branch"), prompt("m2")];
  const first = popNextMainDispatchPrompt(serializeChatDispatchQueue(items));
  assert.deepEqual(first.item, items[1]);
  assert.deepEqual(parseChatDispatchQueue(first.remainingRaw), [items[0], items[2], items[3]]);
  const reordered = moveChatDispatchPrompt(enqueueChatDispatchPrompt(first.remainingRaw, "m3", "main", 0), "m2", "down");
  const second = popNextMainDispatchPrompt(reordered);
  assert.equal(second.item.text, "m3");
  const third = popNextMainDispatchPrompt(second.remainingRaw);
  assert.deepEqual(third.item, items[3]);
  assert.deepEqual(popNextMainDispatchPrompt(third.remainingRaw), {
    item: null, remainingRaw: serializeChatDispatchQueue([items[0], items[2]]),
  });
});

void test("pop returns a null item and serialized empty state for malformed or exhausted storage", () => {
  for (const raw of [null, "", "oops", "[]", []]) {
    assert.deepEqual(popNextMainDispatchPrompt(raw), { item: null, remainingRaw: "[]" });
  }
});

// Session ancestry and branch summaries

void test("filterOutAssistantSessions returns a shallow copy without a configured assistant", () => {
  const sessions = Object.freeze([session("main"), session("side", "main")]);
  for (const id of [undefined, null, ""]) {
    const result = filterOutAssistantSessions(sessions, id);
    assert.notEqual(result, sessions);
    assert.deepEqual(result, sessions);
    assert.equal(unk(result[0]), sessions[0]);
  }
});

void test("assistant filtering removes deep descendants in any input order but preserves the other sessions", () => {
  const sessions = Object.freeze([
    session("great-grandchild", "grandchild"), session("peer", "main"), session("grandchild", "child"),
    session("assistant", "main"), session("main"), session("child", "assistant"), session("peer-child", "peer"),
    session("orphan", "unknown"),
  ]);
  const visible = filterOutAssistantSessions(sessions, "assistant");
  assert.deepEqual(unk(visible.map(({ id }) => id)), ["peer", "main", "peer-child", "orphan"]);
  assert.equal(unk(visible[0]), sessions[1]);
});

void test("assistant filtering handles cycles that contain the assistant and retains unrelated cycles", () => {
  const sessions = [
    session("assistant", "b"), session("a", "assistant"), session("b", "a"), session("c", "b"),
    session("other1", "other2"), session("other2", "other1"), session("self", "self"),
  ];
  assert.deepEqual(unk(filterOutAssistantSessions(sessions, "assistant")), sessions.slice(4));
  assert.deepEqual(unk(filterOutAssistantSessions(sessions, "self")), sessions.slice(0, -1));
});

void test("assistant filtering still removes descendants when the assistant row is missing", () => {
  const visible = session("main");
  assert.deepEqual(unk(filterOutAssistantSessions([
    session("child", "assistant"), visible, session("grandchild", "child"),
  ], "assistant")), [visible]);
});

void test("flattenSideTreeForContext is depth-first and uses selection, titles, harness and model", () => {
  const { roots } = buildSideChatTree([
    session("a", "main", { title: " 方法验证 ", model: "model-a", harness: "pi", busy: true, updatedAt: 2 }),
    session("a1", "a", { title: " \n", updatedAt: 2 }), session("a1a", "a1"), session("a2", "a", { title: "对照组" }),
    session("b", "main", { title: "资料来源", updatedAt: 1 }),
  ], "main");
  const summaries = flattenSideTreeForContext(roots, { selectedSideId: "a1" });
  assert.deepEqual(unk(summaries.map(({ id, depth }) => [id, depth])), [["a", 0], ["a1", 1], ["a1a", 2], ["a2", 1], ["b", 0]]);
  assert.deepEqual(summaries[0], {
    id: "a", title: "方法验证", depth: 0, busy: true, harness: "pi", model: "model-a", selected: false,
    latestReplyExcerpt: null, messageCount: undefined,
  });
  assert.deepEqual(summaries[1], {
    id: "a1", title: "未命名分支", depth: 1, busy: false, harness: null, model: null, selected: true,
    latestReplyExcerpt: null, messageCount: undefined,
  });
});

void test("branch summaries use the latest assistant Markdown with prose and distinguish empty histories from unloaded ones", () => {
  const { roots } = buildSideChatTree([session("a", "main"), session("b", "main"), session("c", "main")], "main");
  const messages = new Map([
    ["a", [message("1", "assistant", text("旧回复")), message("2", "assistant", text(" **新回复** "), text(" 要点 ")),
      message("3", "assistant", tool("read")), message("4", "user", text("后来提问"))]],
    ["b", []],
  ]);
  assert.deepEqual(flattenSideTreeForContext(roots, { messagesBySessionId: messages }).map((summary) => (
    [summary.messageCount, summary.latestReplyExcerpt]
  )), [[4, "**新回复**\n\n要点"], [0, null], [undefined, null]]);
});

void test("branch excerpts respect the 220-unit cap and don't split emoji", () => {
  const { roots } = buildSideChatTree([session("a", "main"), session("b", "main")], "main");
  const exact = "字".repeat(220);
  const messages = new Map([
    ["a", [message("1", "assistant", text(`${"字".repeat(218)}😀还有后续`))]],
    ["b", [message("2", "assistant", text(exact))]],
  ]);
  const [clipped, whole] = flattenSideTreeForContext(roots, { messagesBySessionId: messages });
  assert.equal(clipped.latestReplyExcerpt, `${"字".repeat(218)}…`);
  assert.ok(clipped.latestReplyExcerpt.length <= 220);
  assert.ok(isWellFormedString(clipped.latestReplyExcerpt));
  assert.equal(whole.latestReplyExcerpt, exact);
  assert.deepEqual(flattenSideTreeForContext([]), []);
});

void test("branch flattening handles deep input and a repeated node without recursion", () => {
  const root = { session: session("root"), depth: 0, children: [] };
  let current = root;
  for (let depth = 1; depth <= 12000; depth += 1) {
    const next = { session: session(`s${depth}`), depth, children: [] };
    current.children.push(next);
    current = next;
  }
  current.children.push(root);
  const summaries = flattenSideTreeForContext([root]);
  assert.equal(summaries.length, 12001);
  assert.equal(summaries.at(-1).depth, 12000);
});

void test("buildSideChatTree orders siblings by createdAt and shareSideChatTree reuses unchanged nodes", () => {
  const rows = [
    { id: "b", projectId: "p1", title: "B", sideParentSessionId: "root", createdAt: 10, updatedAt: 999 },
    { id: "a", projectId: "p1", title: "A", sideParentSessionId: "root", createdAt: 20, updatedAt: 1 },
    { id: "a1", projectId: "p1", title: "A1", sideParentSessionId: "a", createdAt: 30 },
  ];
  const first = buildSideChatTree(rows, "root");
  assert.deepEqual(unk(first.roots.map((node) => node.session.id)), ["b", "a"]);

  // Only updatedAt moved: the whole tree is structurally shared.
  const bumped = buildSideChatTree(rows.map((row) => ({ ...row, updatedAt: (row.updatedAt ?? 0) + 5 })), "root");
  assert.equal(unk(shareSideChatTree(first.roots, bumped.roots)), first.roots);

  // A busy flip on a grandchild replaces its ancestors but keeps the untouched sibling.
  const busy = buildSideChatTree(rows.map((row) => (row.id === "a1" ? { ...row, busy: true } : row)), "root");
  const shared = shareSideChatTree(first.roots, busy.roots);
  assert.notEqual(shared, first.roots);
  assert.equal(unk(shared[0]), first.roots[0]);
  assert.notEqual(shared[1], first.roots[1]);
  assert.equal(shared[1].children[0].session.busy, true);

  // A new fork appends after existing siblings while reusing existing nodes.
  const added = buildSideChatTree([...rows, { id: "c", projectId: "p1", sideParentSessionId: "root", createdAt: 40 }], "root");
  const withNew = shareSideChatTree(first.roots, added.roots);
  assert.deepEqual(unk(withNew.map((node) => node.session.id)), ["b", "a", "c"]);
  assert.equal(unk(withNew[0]), first.roots[0]);
  assert.equal(unk(withNew[1]), first.roots[1]);
});

// Context formatting, bounded recent history, and synchronization

void test("snapshot contains an independent copilot role, main metadata and chronological text plus compact tools", () => {
  const snapshot = buildChatWidgetContextSnapshot(context({
    mainHarness: "pi", mainModel: "model-main", mainBusy: true,
    mainMessages: [
      message("question", "user", text("进展如何？"), { type: "annotation", text: "不应出现在快照" }),
      message("answer", "assistant", text("第一段"), tool("read"), { type: "tool", name: "search" }, text("第二段"), tool("read")),
      message("tool-only", "assistant", tool("write")),
    ],
  }));
  assert.ok(snapshot.wireText.startsWith(`${CHAT_ORCHESTRATOR_CONTEXT_HEADER}\n`));
  assert.ok(isChatOrchestratorContextAnnotation(snapshot.wireText));
  assert.match(snapshot.wireText, /独立调度副驾（Orchestrator Copilot）/);
  assert.match(snapshot.wireText, /主对话、全部思维导图分支（Mind-Map）、组件速记、已收藏输出和待发调度队列/);
  assert.match(snapshot.wireText, /\[主对话\]\n标题: 三维重建\n会话 ID: chat_main\nHarness\/模型: pi \/ model-main\n状态: 运行中\n消息数: 3/);
  assert.match(snapshot.wireText, /用户: 进展如何？\n助手: 第一段\n\n第二段\n\[工具: read, search\]\n助手: \[工具: write\]/);
  assert.doesNotMatch(snapshot.wireText, /不应出现在快照|前略/);
  assert.equal(snapshot.summaryLabel, "主对话 3条");
  assert.equal(snapshot.mainTurnCount, 3);
});

void test("snapshot displays tree hierarchy and statuses, scratchpad, saved outputs and FIFO dispatch context", () => {
  const snapshot = buildChatWidgetContextSnapshot(context({
    mainMessages: [message("1", "user", text("主线"))],
    branches: [branch("分析", { busy: true, harness: "pi", model: "fast", messageCount: 4 }),
      branch("假设", { depth: 1, latestReplyExcerpt: " 已验证\n两组。 ", messageCount: 0 })],
    selectedBranchId: "假设",
    scratchpad: " \n 临时记录\n第二行 \t ",
    savedOutputs: [output("out", " 关键\n结论 ")],
    queuedPrompts: [prompt("q1", "branch", "核对假设"), prompt("q2", "main", "汇总结论")],
  }));
  assert.match(snapshot.wireText, /\[思维导图分支\]\n- 分析 \[运行中\] pi \/ fast 4条消息\n  - 假设 \[当前查看\] 0条消息 · 最新结论: 已验证 两组。/);
  assert.match(snapshot.wireText, /\[组件速记\]\n临时记录\n第二行\n\n\[已收藏关键输出\]\n- 关键 结论/);
  assert.match(snapshot.wireText, /\[待发调度队列\]\n1\. \[新分支\] 核对假设\n2\. \[主对话\] 汇总结论/);
  assert.equal(snapshot.summaryLabel, "主对话 1条 · 2分支 · 待发2");
  assert.deepEqual([snapshot.mainTurnCount, snapshot.branchCount, snapshot.busyBranchCount, snapshot.queuedCount], [1, 2, 1, 2]);
});

void test("snapshot omits empty sections, reports idle and accepts explicit branch selection", () => {
  const empty = buildChatWidgetContextSnapshot(context({ scratchpad: " \n ", branches: [], savedOutputs: [], queuedPrompts: [] }));
  assert.match(empty.wireText, /状态: 空闲\n消息数: 0$/);
  assert.doesNotMatch(empty.wireText, /\[(思维导图分支|组件速记|已收藏关键输出|待发调度队列)\]/);
  assert.equal(empty.summaryLabel, "主对话 0条");
  assert.deepEqual([empty.mainTurnCount, empty.branchCount, empty.busyBranchCount, empty.queuedCount], [0, 0, 0, 0]);
  const selected = buildChatWidgetContextSnapshot(context({ branches: [branch("试验", { selected: true })] }));
  assert.match(selected.wireText, /试验 \[当前查看\]/);
});

void test("scratchpad is clipped cleanly and only the five newest saved outputs are included", () => {
  const outputs = Object.freeze([1, 6, 5, 2, 8, 0, 7, 3, 4].map((n) => output(`out-${n}`, `收藏-${n}`, n)));
  const snapshot = buildChatWidgetContextSnapshot(context({ scratchpad: `${"速".repeat(1198)}😀溢出`, savedOutputs: outputs }));
  const [, scratch, saved] = /\[组件速记\]\n([^\n]+)\n\n\[已收藏关键输出\]\n([\s\S]+)$/.exec(snapshot.wireText);
  assert.equal(scratch, `${"速".repeat(1198)}…`);
  assert.equal(saved, "- 收藏-8\n- 收藏-7\n- 收藏-6\n- 收藏-5\n- 收藏-4");
  assert.deepEqual(unk(outputs.map(({ createdAt }) => createdAt)), [1, 6, 5, 2, 8, 0, 7, 3, 4]);
});

void test("the budget omits entire older messages and retains an intact chronological suffix", () => {
  const early = Array.from({ length: 8 }, (_, i) => message(`old-${i}`, "user", text(`早期-${i}:${"旧".repeat(450)}`)));
  const late = [message("new1", "user", text("请复核新结果")),
    message("new2", "assistant", text(`新证据：${  "研".repeat(600)}`), tool("read"))];
  const snapshot = buildChatWidgetContextSnapshot(context({ mainMessages: [...early, ...late], maxChars: 1200 }));
  assert.ok(snapshot.wireText.length <= 1200);
  assert.equal(snapshot.mainTurnCount, 10);
  assert.match(snapshot.wireText, /消息数: 10\n…前略 8 条早期消息…\n用户: 请复核新结果\n助手: 新证据：/);
  assert.ok(snapshot.wireText.endsWith(`${"研".repeat(600)}\n[工具: read]`));
  assert.doesNotMatch(snapshot.wireText, /早期-\d/);
});

void test("optional content yields space to keep the newest turn whole when it can fit", () => {
  const newest = `最新回复${"结".repeat(795)}完整末尾`;
  const snapshot = buildChatWidgetContextSnapshot(context({
    maxChars: 1200,
    mainMessages: [message("old", "user", text("旧".repeat(900))), message("new", "assistant", text(newest))],
    branches: Array.from({ length: 100 }, (_, i) => branch(`branch-${i}`, { latestReplyExcerpt: "结论".repeat(100) })),
    scratchpad: "笺".repeat(5000),
    savedOutputs: [output("a", "存".repeat(5000))],
    queuedPrompts: [prompt("q", "main", "发".repeat(5000))],
  }));
  assert.ok(snapshot.wireText.length <= 1200);
  assert.ok(snapshot.wireText.includes(`…前略 1 条早期消息…\n助手: ${newest}\n`));
  for (const heading of ["[思维导图分支]", "[组件速记]", "[已收藏关键输出]", "[待发调度队列]"]) {
    assert.ok(snapshot.wireText.includes(heading), heading);
  }
});

void test("an oversized single turn and large metadata obey the default, custom and minimum budgets", () => {
  const extra = {
    mainTitle: "题😀".repeat(1000), mainSessionId: "i".repeat(1000),
    mainHarness: "h".repeat(1000), mainModel: "m".repeat(1000),
    mainMessages: [message("recent", "assistant", text(`仍保留最新回复 ${"😀".repeat(8000)}`))],
  };
  for (const [requested, effective] of [[undefined, 12000], [NaN, 12000], [800, 1200], [0, 1200], [-1, 1200], [1450.9, 1450]]) {
    const { wireText } = buildChatWidgetContextSnapshot(context({ ...extra, maxChars: requested }));
    assert.ok(wireText.length <= effective && wireText.length >= effective - 1, String(requested));
    assert.ok(isWellFormedString(wireText));
    assert.ok(wireText.startsWith(`${CHAT_ORCHESTRATOR_CONTEXT_HEADER}\n`));
    assert.match(wireText, /消息数: 1\n助手: 仍保留最新回复/);
    assert.ok(wireText.endsWith("…"));
    assert.doesNotMatch(wireText, /前略 0/);
  }
});

void test("a short transcript leaves its unused budget available to branch context", () => {
  const latestReplyExcerpt = "证".repeat(180);
  const { wireText } = buildChatWidgetContextSnapshot(context({
    maxChars: 1200,
    mainMessages: [message("short", "user", text("状态？"))],
    branches: Array.from({ length: 4 }, (_, i) => branch(`试验 ${i}`, { latestReplyExcerpt })),
  }));
  assert.ok(wireText.length <= 1200);
  assert.match(wireText, /用户: 状态？\n\n\[思维导图分支\]/);
  assert.ok(wireText.endsWith(`- 试验 3 · 最新结论: ${latestReplyExcerpt}`));
});

void test("large optional sections also respect the budget when no messages are available", () => {
  const { wireText } = buildChatWidgetContextSnapshot(context({
    maxChars: 1200,
    branches: Array.from({ length: 300 }, (_, i) => branch(`a-${i}`, { depth: i, latestReplyExcerpt: "研".repeat(500) })),
    scratchpad: `备用笔记${"🚀".repeat(1000)}`,
    savedOutputs: Array.from({ length: 5 }, (_, i) => output(`o-${i}`, `证据${"\n重".repeat(300)}`)),
    queuedPrompts: Array.from({ length: 20 }, (_, i) => prompt(`q-${i}`, "branch", `后续${"😀".repeat(300)}`)),
  }));
  assert.ok(wireText.length <= 1200);
  assert.ok(isWellFormedString(wireText));
  assert.match(wireText, /\[思维导图分支\]\n- a-0/);
  assert.match(wireText, /\[组件速记\]\n备用笔记/);
  assert.match(wireText, /\[已收藏关键输出\]\n- 证据/);
  assert.match(wireText, /\[待发调度队列\]\n1\. \[新分支\] 后续/);
});

void test("fingerprint is deterministic across copies, whitespace around the scratchpad and empty optional defaults", () => {
  const input = context({ mainMessages: [message("a", "assistant", text("检验完成"), tool("read"))], scratchpad: "速记" });
  const a = buildChatWidgetContextSnapshot(input);
  const b = buildChatWidgetContextSnapshot({
    ...structuredClone(input), mainBusy: false, branches: [], savedOutputs: [], queuedPrompts: [],
    selectedBranchId: null, mainHarness: null, mainModel: null, scratchpad: " \n速记\t ", maxChars: 12000,
  });
  assert.deepEqual(unk(a), b);
  assert.match(a.fingerprint, /^[\da-f]{8}:1:0:0$/);
});

void test("fingerprint changes for main metadata, turn ID, role, same-length edits and tool additions or renames", () => {
  const mainMessages = [message("a", "assistant", text("甲乙"), tool("read"))];
  const base = { mainMessages };
  for (const patch of [
    { mainSessionId: "other" }, { mainTitle: "新标题" }, { mainHarness: "pi" }, { mainModel: "model" },
    { mainBusy: true }, { maxChars: 1200 },
    { mainMessages: [message("b", "assistant", text("甲乙"), tool("read"))] },
    { mainMessages: [message("a", "user", text("甲乙"), tool("read"))] },
    { mainMessages: [message("a", "assistant", text("丙丁"), tool("read"))] },
    { mainMessages: [message("a", "assistant", text("甲乙"), tool("read"), tool("read"))] },
    { mainMessages: [message("a", "assistant", text("甲乙"), tool("scan"))] },
  ]) assert.notEqual(fingerprint({ ...base, ...patch }), fingerprint(base), JSON.stringify(patch));
});

void test("fingerprint changes for every contextual branch field, selection, scratchpad, saved and queue fields", () => {
  const base = {
    branches: [branch("branch-a", { latestReplyExcerpt: "结论甲" })],
    savedOutputs: [output("out-a", "已读甲")],
    queuedPrompts: [prompt("queue-a", "main", "随后甲"), prompt("queue-b", "branch", "随后乙")],
    scratchpad: "甲",
  };
  for (const patch of [
    ...[{ id: "branch-b" }, { title: "新标题" }, { depth: 1 }, { busy: true }, { model: "model" }, { harness: "pi" },
      { selected: true }, { latestReplyExcerpt: "结论乙" }, { messageCount: 2 }].map((change) => (
      { branches: [{ ...base.branches[0], ...change }] }
    )),
    { selectedBranchId: "branch-a" }, { scratchpad: "乙" },
    { savedOutputs: [output("out-b", "已读甲")] }, { savedOutputs: [output("out-a", "已读乙")] },
    { queuedPrompts: [prompt("queue-c", "main", "随后甲"), base.queuedPrompts[1]] },
    { queuedPrompts: [prompt("queue-a", "main", "随后丙"), base.queuedPrompts[1]] },
    { queuedPrompts: [prompt("queue-a", "branch", "随后甲"), base.queuedPrompts[1]] },
    { queuedPrompts: [...base.queuedPrompts].reverse() },
  ]) assert.notEqual(fingerprint({ ...base, ...patch }), fingerprint(base), JSON.stringify(patch));
});

void test("fingerprint includes semantic content outside the excerpted wire budget", () => {
  const input = context({
    maxChars: 1200,
    mainMessages: [message("old", "user", text(`甲${"长".repeat(1500)}`)), message("new", "assistant", text("新回复"))],
    scratchpad: "记".repeat(1300),
  });
  const before = buildChatWidgetContextSnapshot(input);
  for (const patch of [
    { scratchpad: `${input.scratchpad}补充` },
    { mainMessages: [message("old", "user", text(`乙${"长".repeat(1500)}`)), input.mainMessages[1]] },
  ]) {
    const after = buildChatWidgetContextSnapshot({ ...input, ...patch });
    assert.equal(unk(after.wireText), before.wireText);
    assert.notEqual(after.fingerprint, before.fingerprint);
  }
});

void test("shouldSyncChatWidgetContext syncs the first, changed or forced snapshot, but not an identical one", () => {
  const a = fingerprint({});
  const b = fingerprint({ mainBusy: true });
  assert.equal(shouldSyncChatWidgetContext(undefined, a), true);
  assert.equal(shouldSyncChatWidgetContext(null, a), true);
  assert.equal(shouldSyncChatWidgetContext("", a), true);
  assert.equal(shouldSyncChatWidgetContext(a, b), true);
  assert.equal(shouldSyncChatWidgetContext(a, a), false);
  assert.equal(shouldSyncChatWidgetContext(a, a, false), false);
  assert.equal(shouldSyncChatWidgetContext(a, a, true), true);
});

void test("presets have five distinct Chinese actions with actionable task-specific prompts", () => {
  assert.deepEqual(CHAT_ORCHESTRATOR_PRESETS.map(({ id }) => id), ["radar", "critique", "draft-main", "split-branches", "distill-todos"]);
  assert.equal(new Set(CHAT_ORCHESTRATOR_PRESETS.map(({ label }) => label)).size, 5);
  const specialties = [/分支.*队列.*优先级/, /假设.*证据.*验证/, /主对话.*验收.*代码块/, /分支.*依赖.*交付物/, /行动清单.*负责会话.*已排队/];
  for (const [index, preset] of CHAT_ORCHESTRATOR_PRESETS.entries()) {
    assert.match(preset.label, /^\p{Script=Han}{4,8}$/u);
    assert.ok(preset.shortHint.trim().length > 4);
    assert.ok(preset.prompt.length > 70);
    assert.match(preset.prompt, specialties[index]);
  }
});
