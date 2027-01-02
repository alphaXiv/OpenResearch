import { test } from "node:test";
import assert from "node:assert/strict";
import { toast } from "sonner";
import { act, createElement } from "react";
import { render, type, serveApp, settle } from "./render.mjs";
import {
  BranchForkError,
  CHAT_ASSISTANT_OUTPUT_LIMIT,
  CHAT_PANE_LIMITS,
  NARROW_BRANCH_DRAWER_BREAKPOINT,
  appendChatAssistantOutput,
  buildChatSessionLink,
  captureChatScrollAnchor,
  parseChatAssistantOutputs,
  removeChatAssistantOutput,
  resolveChatBranchLayoutMode,
  resolveChatPaneWidths,
  restoreChatScrollAnchor,
  stopAndForkSideChat,
} from "../src/notes/plugins/chat/chatEmbedHelpers.ts";
import { loadChatAppearance, saveChatAppearance } from "../src/notes/plugins/chat/chatAppearance.ts";
import { BlockMenuActionsContext } from "../src/notes/NotionDragHandleMenu.tsx";
import {
  ChatEmbedBlockView,
  EmbeddedChatPane,
  NotesHostContext,
} from "../src/notes/plugins/chat/NotesChatEmbed.tsx";

/** @param {unknown} v */
const unk = (v) => v;

/** @param {Element | null | undefined} el */
async function clickEl(el) {
  assert.ok(el instanceof HTMLElement);
  await act(async () => {
    el.click();
    await Promise.resolve();
  });
}

/**
 * @template T
 * @returns {{ promise: Promise<T>; resolve: (value: T) => void }}
 */
function deferred() {
  /** @type {(value: T) => void} */
  let resolve = () => {};
  /** @type {Promise<T>} */
  const promise = new Promise((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

/** @param {Record<string, unknown>} [overrides] */
function defaultChatBlockProps(overrides = {}) {
  return {
    sessionId: "chat_main",
    projectId: "proj_1",
    title: "三维重建收敛实验",
    customTitle: "",
    collapsed: false,
    sideMapOpen: false,
    showSideMapButton: true,
    showOpenBlockTabButton: true,
    showFloatButton: true,
    showFullscreenButton: true,
    showPinButton: true,
    widthPx: 0,
    heightPx: 420,
    mainPanePct: 0,
    mapPanePct: 0,
    assistantX: 0.985,
    assistantY: 0.78,
    assistantNotes: "",
    assistantOutputs: "",
    assistantSessionId: "",
    assistantWide: false,
    assistantQueue: "",
    assistantAutoDispatch: false,
    composerDensity: "standard",
    chatTheme: "inherit",
    heightMode: "normal",
    ...overrides,
  };
}

/** @typedef {{ id: string; type: string; props: ReturnType<typeof defaultChatBlockProps> }} ChatBlock */

/** @param {ChatBlock} initialBlock */
function makeFakeEditor(initialBlock) {
  /** @type {ChatBlock} */
  let currentBlock = structuredClone(initialBlock);
  /** @type {Array<{ props?: Partial<ChatBlock["props"]> }>} */
  const updates = [];
  let deleted = false;
  return {
    isEditable: true,
    get document() {
      return deleted ? [] : [currentBlock];
    },
    get currentBlock() {
      return currentBlock;
    },
    updates,
    markDeleted() {
      deleted = true;
    },
    /** @param {string} id */
    getBlock(id) {
      if (deleted || id !== currentBlock.id) return undefined;
      return currentBlock;
    },
    /**
     * @param {string | { id: string }} target
     * @param {{ props?: Partial<ChatBlock["props"]> }} patch
     */
    updateBlock(target, patch) {
      const id = typeof target === "string" ? target : target.id;
      if (deleted || id !== currentBlock.id) throw new Error("Block not found");
      currentBlock = {
        ...currentBlock,
        props: { ...currentBlock.props, ...(patch.props ?? {}) },
      };
      updates.push(structuredClone(patch));
    },
    removeBlocks() {
      deleted = true;
    },
    /** @param {string} md */
    tryParseMarkdownToBlocks(md) {
      return Promise.resolve([{ id: "extracted_1", type: "paragraph", content: md }]);
    },
    /** @type {Array<{ blocks: readonly Record<string, unknown>[]; ref: unknown; placement?: string }>} */
    insertedBlocks: [],
    /**
     * @param {readonly Record<string, unknown>[]} blocks
     * @param {unknown} ref
     * @param {string} [placement]
     */
    insertBlocks(blocks, ref, placement) {
      this.insertedBlocks.push({ blocks: [...blocks], ref, placement });
    },
  };
}

// 1. stopAndForkSideChat state machine (`bug-7bd1aa86dad4375f9e509947`)

void test("stopAndForkSideChat forks immediately when parent session is idle", async () => {
  let interrupted = 0;
  const statuses = [];
  const res = await stopAndForkSideChat({
    parentSessionId: "chat_main",
    rootSessionId: "chat_main",
    isInitiallyBusy: false,
    interruptChat: () => {
      interrupted += 1;
      return Promise.resolve();
    },
    openSideChat: (sid) => Promise.resolve({ id: `side_of_${sid}` }),
    onStatusChange: (s) => statuses.push(s),
  });
  assert.equal(interrupted, 0);
  assert.equal(res.session.id, "side_of_chat_main");
  assert.equal(res.stoppedParent, false);
  assert.equal(res.reparentedUnder, null);
  assert.equal(statuses.at(-1), null);
});

void test("stopAndForkSideChat stops busy parent, emits >5s slow-stop status, polls until idle, and then forks", async () => {
  const statuses = [];
  let slowCalls = 0;
  let pollCalls = 0;
  let interruptDone = false;

  const res = await stopAndForkSideChat({
    parentSessionId: "chat_acp",
    rootSessionId: "chat_acp",
    isInitiallyBusy: true,
    slowNoticeMs: 15,
    pollIntervalMs: 10,
    timeoutMs: 500,
    interruptChat: async () => {
      await new Promise((r) => setTimeout(r, 30));
      interruptDone = true;
    },
    getChatSession: (id) => {
      pollCalls += 1;
      return Promise.resolve({ id, busy: pollCalls < 2 });
    },
    openSideChat: (sid) => {
      assert.equal(interruptDone, true, "must not fork before interrupt completes");
      assert.ok(pollCalls >= 2, "must not fork before idle is confirmed");
      return Promise.resolve({ id: `fork_${sid}` });
    },
    onStatusChange: (s) => statuses.push(s),
    onSlowStop: () => {
      slowCalls += 1;
    },
  });

  assert.equal(res.session.id, "fork_chat_acp");
  assert.equal(res.stoppedParent, true);
  assert.equal(res.slowStopNotified, true);
  assert.equal(slowCalls, 1);
  assert.ok(statuses.some((s) => typeof s === "string" && s.includes("正在停止当前生成")));
  assert.ok(statuses.some((s) => typeof s === "string" && s.includes("停止较慢")));
  assert.equal(statuses.at(-1), null);
});

void test("stopAndForkSideChat resolves immediately on live busy=false chat event without extra poll wait", async () => {
  /** @type {((event: { type: string; sessionId: string; busy: boolean }) => void) | null} */
  let emitEvent = null;
  const res = await stopAndForkSideChat({
    parentSessionId: "chat_fast",
    isInitiallyBusy: true,
    pollIntervalMs: 5_000,
    timeoutMs: 500,
    subscribeChatEvents: (listener) => {
      emitEvent = listener;
      return () => {
        emitEvent = null;
      };
    },
    interruptChat: () => {
      emitEvent?.({ type: "busy", sessionId: "chat_fast", busy: false });
      return Promise.resolve();
    },
    getChatSession: () => Promise.resolve({ id: "chat_fast", busy: true }),
    openSideChat: () => Promise.resolve({ id: "side_fast" }),
  });
  assert.equal(res.session.id, "side_fast");
  assert.equal(unk(emitEvent), null, "unsubscribed event listener");
});

void test("stopAndForkSideChat surfaces explicit errors on interrupt failure or stop timeout and aborts cleanly on unmount", async () => {
  // Interrupt failure
  let forkedOnErr = false;
  await assert.rejects(
    () =>
      stopAndForkSideChat({
        parentSessionId: "chat_1",
        isInitiallyBusy: true,
        interruptChat: () => Promise.reject(new Error("ACP 通道断开")),
        openSideChat: () => {
          forkedOnErr = true;
          return Promise.resolve({ id: "never" });
        },
      }),
    (err) => err instanceof BranchForkError && err.code === "interrupt_failed" && err.message.includes('ACP 通道断开'),
  );
  assert.equal(forkedOnErr, false);

  // Stop timeout
  await assert.rejects(
    () =>
      stopAndForkSideChat({
        parentSessionId: "chat_hung",
        isInitiallyBusy: true,
        slowNoticeMs: 10,
        pollIntervalMs: 10,
        timeoutMs: 45,
        interruptChat: () => Promise.resolve(),
        getChatSession: () => Promise.resolve({ id: "chat_hung", busy: true }),
        openSideChat: () => {
          forkedOnErr = true;
          return Promise.resolve({ id: "never" });
        },
      }),
    (err) => err instanceof BranchForkError && err.code === "stop_timeout" && err.message.includes('超时'),
  );
  assert.equal(forkedOnErr, false);

  // Unmount abort mid-flight
  const ac = new AbortController();
  const postAbortStatuses = [];
  const pending = stopAndForkSideChat({
    parentSessionId: "chat_unmount",
    isInitiallyBusy: true,
    signal: ac.signal,
    pollIntervalMs: 15,
    timeoutMs: 1_000,
    interruptChat: async () => {
      setTimeout(() => ac.abort(), 10);
      await new Promise((r) => setTimeout(r, 40));
    },
    getChatSession: () => Promise.resolve({ id: "chat_unmount", busy: true }),
    openSideChat: () => {
      forkedOnErr = true;
      return Promise.resolve({ id: "never" });
    },
    onStatusChange: (s) => {
      if (ac.signal.aborted) postAbortStatuses.push(s);
    },
  });
  await assert.rejects(pending, (err) => err instanceof Error && err.name === "AbortError");
  assert.equal(forkedOnErr, false);
  assert.deepEqual(postAbortStatuses, []);
});

void test("fork waits for the requested parent to explicitly report idle", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let reads = 0;
  let forked = false;
  /** @type {Array<(event: { type: string; sessionId: string; busy: boolean }) => void>} */
  const eventHandlers = [];
  const operation = stopAndForkSideChat({
    parentSessionId: "parent",
    isInitiallyBusy: true,
    interruptChat: () => Promise.resolve(),
    subscribeChatEvents: (handler) => { eventHandlers.push(handler); return () => {}; },
    getChatSession: () => {
      if (++reads === 1) return Promise.resolve({ id: "parent" });
      return Promise.resolve({ id: "another", busy: false });
    },
    openSideChat: () => { forked = true; return Promise.resolve({ id: "child" }); },
    pollIntervalMs: 50,
  });
  await settle();
  t.mock.timers.tick(50);
  await settle();
  assert.equal(reads, 2);
  assert.equal(forked, false);
  assert.equal(eventHandlers.length, 1);
  eventHandlers[0]({ type: "busy", sessionId: "parent", busy: false });
  assert.equal((await operation).session.id, "child");
});

void test("a late busy reply cannot restart polling after the branch deadline", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  /** @type {{ promise: Promise<void>; resolve: (value: void) => void }} */
  const started = deferred();
  /** @type {{ promise: Promise<{ id: string; busy: boolean }>; resolve: (value: { id: string; busy: boolean }) => void }} */
  const reply = deferred();
  let reads = 0;
  const operation = stopAndForkSideChat({
    parentSessionId: "parent",
    isInitiallyBusy: true,
    interruptChat: () => Promise.resolve(),
    getChatSession: () => {
      reads++;
      started.resolve();
      return reply.promise;
    },
    openSideChat: () => assert.fail("forked after deadline"),
    pollIntervalMs: 50,
    timeoutMs: 200,
  });
  await started.promise;
  t.mock.timers.tick(200);
  await assert.rejects(operation, (e) => e instanceof BranchForkError && e.code === "stop_timeout");
  reply.resolve({ id: "parent", busy: true });
  await Promise.resolve();
  t.mock.timers.tick(50);
  await Promise.resolve();
  assert.equal(reads, 1);
});

void test("stopAndForkSideChat falls back to root session and records reparent target when backend forbids nested side-chat fork", async () => {
  const calls = [];
  const res = await stopAndForkSideChat({
    parentSessionId: "side_lvl1",
    rootSessionId: "chat_root",
    isInitiallyBusy: false,
    interruptChat: () => Promise.resolve(),
    openSideChat: (sid) => {
      calls.push(sid);
      if (sid === "side_lvl1") {
        return Promise.reject(new Error("a side chat cannot open its own side chat"));
      }
      return Promise.resolve({ id: "side_lvl2" });
    },
  });
  assert.deepEqual(calls, ["side_lvl1", "chat_root"]);
  assert.equal(res.session.id, "side_lvl2");
  assert.equal(res.reparentedUnder, "side_lvl1");
});

void test("saveChatAppearance tolerates storage failures", (t) => {
  t.mock.method(localStorage, "setItem", () => {
    throw new DOMException("QuotaExceededError", "QuotaExceededError");
  });
  assert.doesNotThrow(() => saveChatAppearance({ composerDensity: "compact", chatTheme: "dark" }));
  assert.deepEqual(loadChatAppearance(), { composerDensity: "standard", chatTheme: "inherit" });
});

// 2. EmbeddedChatPane streaming token throttling & scroll anti-fight (`@hunter-e2e` #15)

void test("EmbeddedChatPane keeps latestMarkdownRef live without per-token onMetaChange storm and respects upward user scroll", async () => {
  let servedMessages = [
    { id: "m1", role: "user", parts: [{ type: "text", text: "解释收敛条件" }] },
    { id: "m2", role: "assistant", parts: [{ type: "text", text: "Token 1" }] },
  ];
  serveApp({
    "GET /api/chat/sessions/chat_stream/messages": () => ({
      messages: servedMessages,
      queued: [],
      activeLeafId: null,
    }),
    "GET /api/harnesses": () => ({ harnesses: [] }),
    "GET /api/usage": () => ({ plans: [], agents: [] }),
  });

  const metaEvents = [];
  const latestMdRef = { current: null };

  const view = await render(
    createElement(EmbeddedChatPane, {
      sessionId: "chat_stream",
      session: {
        id: "chat_stream",
        projectId: "proj_1",
        harness: "codex",
        title: "流式测试",
        busy: true,
        archived: false,
        createdAt: 1,
        updatedAt: 1,
      },
      projectId: "proj_1",
      heightPx: 260,
      editable: true,
      initialBusy: true,
      onExtractMarkdown: () => {},
      onMetaChange: (meta) => metaEvents.push(meta),
      latestMarkdownRef: latestMdRef,
    }),
  );
  await settle();
  assert.equal(latestMdRef.current, "Token 1");
  const countAfterInitialLoad = metaEvents.length;

  // Simulate tall scrollable transcript and user scrolling upward near bottom
  const scroller = view.container.querySelector(".orx-chat-embed-transcript");
  assert.ok(scroller);
  Object.defineProperty(scroller, "scrollHeight", { configurable: true, get: () => 1000 });
  Object.defineProperty(scroller, "clientHeight", { configurable: true, get: () => 260 });
  scroller.scrollTop = 740; // at bottom (1000 - 740 - 260 = 0)

  // User wheels up by 20px (still within 48px of bottom — old code fought user and yanked back to 740!)
  await act(async () => {
    scroller.dispatchEvent(new WheelEvent("wheel", { deltaY: -24, bubbles: true }));
    scroller.scrollTop = 720;
    scroller.dispatchEvent(new Event("scroll", { bubbles: true }));
    await Promise.resolve();
  });
  assert.equal(scroller.scrollTop, 720);

  // Stream 3 consecutive token deltas into query cache while busy === true
  const {queryKey} = view.workspace.queries.getChatMessagesQuery("chat_stream");
  for (const tokenText of ["Token 1 Token 2", "Token 1 Token 2 Token 3", "Token 1 Token 2 Token 3 Token 4"]) {
    servedMessages = [
      servedMessages[0],
      { id: "m2", role: "assistant", parts: [{ type: "text", text: tokenText }] },
    ];
    await act(async () => {
      view.workspace.queryClient.setQueryData(queryKey, {
        messages: servedMessages,
        queued: [],
        activeLeafId: null,
      });
      await Promise.resolve();
    });
    await settle();
  }

  // 1) latestMarkdownRef has the newest token immediately
  assert.equal(latestMdRef.current, "Token 1 Token 2 Token 3 Token 4");
  // 2) ZERO extra onMetaChange calls during token deltas!
  assert.equal(unk(metaEvents.length), countAfterInitialLoad);
  // 3) User's upward scroll position (720) was NOT yanked back to 740!
  assert.equal(scroller.scrollTop, 720);
});

// 3. `bug-3d04e5508ed77f45bfea2ac1` & `bug-30a03d03cbdc7e500c0e632a` on createChatEmbedBlock

void test("createChatEmbedBlock flushes pending assistantNotes on visibilitychange, pagehide, and unmount, and renders 24x24 header controls", async (t) => {
  serveApp({
    "GET /api/chat/sessions/chat_main/messages": () => ({
      messages: [{ id: "m1", role: "assistant", parts: [{ type: "text", text: "最新结论" }] }],
      queued: [],
      activeLeafId: null,
    }),
    "GET /api/chat/sessions": () => ({
      sessions: [
        {
          id: "chat_main",
          projectId: "proj_1",
          harness: "codex",
          title: "三维重建收敛实验",
          busy: false,
          archived: false,
          createdAt: 10,
          updatedAt: 20,
        },
      ],
    }),
    "GET /api/projects": () => ({ projects: [{ id: "proj_1", name: "Proxy2Policy" }] }),
    "GET /api/harnesses": () => ({ harnesses: [] }),
    "GET /api/usage": () => ({ plans: [], agents: [] }),
  });

  const editor = makeFakeEditor({
    id: "block_chat_1",
    type: "chatEmbed",
    props: defaultChatBlockProps(),
  });

  const renderBlock = () =>
    createElement(
      NotesHostContext.Provider,
      {
        value: {
          currentNoteId: "note_1",
          currentProjectId: "proj_1",
        },
      },
      createElement(
        BlockMenuActionsContext.Provider,
        { value: { onOpenBlockTab: () => {} } },
        createElement(ChatEmbedBlockView, {
          block: editor.currentBlock,
          editor,
          contentRef: () => {},
        }),
      ),
    );

  const view = await render(renderBlock());
  await settle();

  // Verify all 5 toggleable header controls + "持续修改" + "更多对话操作" share 24x24 (h-6 w-6) sizing
  const expectedHeaderLabels = [
    "侧边对话导图",
    "持续修改",
    "在独立标签页打开",
    "全屏展开",
    "常驻显示工具栏",
    "更多对话操作",
  ];
  for (const label of expectedHeaderLabels) {
    const btn = view.container.querySelector(`button[aria-label="${label}"]`);
    assert.ok(btn, `expected header button "${label}"`);
    assert.match(btn.className, /\bh-6\b/);
    assert.match(btn.className, /\bw-6\b/);
  }

  const iterate = view.container.querySelector('button[aria-label="持续修改"]');
  await clickEl(iterate);
  const denied = t.mock.method(navigator.clipboard, "writeText", () => Promise.reject(new Error("Clipboard denied")));
  const count = toast.getToasts().length;
  await clickEl(view.container.querySelector('button[title="复制持续修改指令"]'));
  assert.deepEqual(
    toast.getToasts().slice(count).map((item) => ("type" in item ? item.type : undefined)),
    ["error"],
  );
  denied.mock.restore();
  await clickEl(iterate);

  // Open "更多对话操作" and toggle one of the 5 controls (`showFloatButton`)
  const moreBtn = view.container.querySelector('button[aria-label="更多对话操作"]');
  await clickEl(moreBtn);
  assert.equal(moreBtn.getAttribute("aria-expanded"), "true");
  const floatCheckboxLabel = [...view.container.querySelectorAll("label")].find((el) =>
    el.textContent.includes("置为悬浮组件"),
  );
  assert.ok(floatCheckboxLabel);
  const floatCheckbox = floatCheckboxLabel.querySelector('input[type="checkbox"]');
  assert.ok(floatCheckbox instanceof HTMLInputElement);
  assert.equal(floatCheckbox.checked, true);
  await clickEl(floatCheckbox);
  assert.equal(editor.currentBlock.props.showFloatButton, false);

  // Open floating assistant -> switch to "速记" tab -> type without waiting for 450ms debounce
  const assistantTrigger = view.container.querySelector("[data-folio-assistant-trigger]");
  assert.ok(assistantTrigger);
  await clickEl(assistantTrigger);

  const scratchTab = view.container.querySelector('[data-assistant-tab="scratchpad"]');
  assert.ok(scratchTab);
  await clickEl(scratchTab);

  const scratchTextarea = view.container.querySelector('textarea[aria-label="组件速记"]');
  assert.ok(scratchTextarea instanceof HTMLTextAreaElement);
  await type(scratchTextarea, "第一段未满防抖时间的速记");
  // Immediately after typing (<450ms), debounce has NOT written to block props yet
  assert.equal(editor.currentBlock.props.assistantNotes, "");

  // 1) visibilitychange -> hidden flushes immediately!
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
  await act(async () => {
    document.dispatchEvent(new Event("visibilitychange"));
    await Promise.resolve();
  });
  assert.equal(editor.currentBlock.props.assistantNotes, "第一段未满防抖时间的速记");
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });

  // 2) pagehide flushes immediately!
  await type(scratchTextarea, "第二段关闭页面前的速记");
  assert.equal(editor.currentBlock.props.assistantNotes, "第一段未满防抖时间的速记");
  await act(async () => {
    window.dispatchEvent(new Event("pagehide"));
    await Promise.resolve();
  });
  assert.equal(editor.currentBlock.props.assistantNotes, "第二段关闭页面前的速记");

  // 3) Unmount (rapid note switch) flushes immediately!
  await type(scratchTextarea, "第三段切走笔记瞬间的速记");
  assert.equal(editor.currentBlock.props.assistantNotes, "第二段关闭页面前的速记");
  await view.unmount();
  assert.equal(editor.currentBlock.props.assistantNotes, "第三段切走笔记瞬间的速记");
});


// 4. Fullscreen expand/collapse reading-anchor preservation (`bug-e5568cea018c00e7ae56bd39`)

void test("captureChatScrollAnchor and restoreChatScrollAnchor preserve bottom snap and mid-transcript message anchor across layout reflow", () => {
  const scroller = document.createElement("div");
  const rows = ["m1", "m2", "m3", "m4"].map((id, idx) => {
    const row = document.createElement("div");
    row.setAttribute("data-chat-message-id", id);
    Object.defineProperty(row, "offsetTop", { configurable: true, get: () => idx * 250 });
    Object.defineProperty(row, "offsetHeight", { configurable: true, get: () => 240 });
    scroller.appendChild(row);
    return row;
  });
  let scrollHeight = 1000;
  let clientHeight = 260;
  Object.defineProperty(scroller, "scrollHeight", { configurable: true, get: () => scrollHeight });
  Object.defineProperty(scroller, "clientHeight", { configurable: true, get: () => clientHeight });

  // Case A: User is reading latest message at the bottom -> entering taller fullscreen snaps cleanly to bottom.
  scroller.scrollTop = 740;
  const bottomAnchor = captureChatScrollAnchor(scroller, true);
  assert.equal(bottomAnchor.wasAtBottom, true);

  scrollHeight = 1600;
  clientHeight = 640;
  scroller.scrollTop = 0; // simulate fresh portal mount at 0
  const restoredBottom = restoreChatScrollAnchor(scroller, bottomAnchor);
  assert.equal(restoredBottom, 960);
  assert.equal(scroller.scrollTop, 960);

  // Case B: User scrolled up to 50% of message m2 -> after reflow stretches m2 to top=420, height=320, restore lands on 50% of m2.
  scrollHeight = 1000;
  clientHeight = 260;
  scroller.scrollTop = 370; // m2 starts at 250, height 240 -> (370-250)/240 = 0.5
  const midAnchor = captureChatScrollAnchor(scroller, false);
  assert.equal(midAnchor.wasAtBottom, false);
  assert.equal(midAnchor.anchorMessageId, "m2");
  assert.equal(midAnchor.anchorOffsetRatio, 0.5);

  Object.defineProperty(rows[1], "offsetTop", { configurable: true, get: () => 420 });
  Object.defineProperty(rows[1], "offsetHeight", { configurable: true, get: () => 320 });
  scrollHeight = 1800;
  clientHeight = 500;
  scroller.scrollTop = 0;
  const restoredMid = restoreChatScrollAnchor(scroller, midAnchor);
  assert.equal(restoredMid, 580);
  assert.equal(scroller.scrollTop, 580);
});

void test("ChatEmbedBlockView preserves bottom & mid-transcript reading anchors across fullscreen expand and collapse", async () => {
  const messages = Array.from({ length: 6 }, (_, i) => ({
    id: `msg_${i + 1}`,
    role: i % 2 === 0 ? "user" : "assistant",
    parts: [{ type: "text", text: `第 ${i + 1} 条完整消息内容` }],
  }));
  serveApp({
    "GET /api/projects": () => ({ projects: [{ id: "proj_1", name: "研究项目" }] }),
    "GET /api/chat/sessions": () => ({
      sessions: [{ id: "chat_main", projectId: "proj_1", harness: "codex", title: "锚点验证", busy: false, archived: false, createdAt: 1, updatedAt: 1 }],
    }),
    "GET /api/projects/proj_1/chats": () => ({
      sessions: [{ id: "chat_main", projectId: "proj_1", harness: "codex", title: "锚点验证", busy: false, archived: false, createdAt: 1, updatedAt: 1 }],
    }),
    "GET /api/chat/sessions/chat_main/messages": () => ({ messages, queued: [], activeLeafId: null }),
    "GET /api/harnesses": () => ({ harnesses: [] }),
    "GET /api/usage": () => ({ plans: [], agents: [] }),
  });

  const editor = makeFakeEditor({ id: "blk_fs_anchor", type: "chatEmbed", props: defaultChatBlockProps() });
  const view = await render(
    createElement(
      NotesHostContext.Provider,
      { value: { currentProjectId: "proj_1", currentSessionId: null, preferredHarness: "codex", preferredModel: null } },
      createElement(ChatEmbedBlockView, { block: editor.currentBlock, editor }),
    ),
  );
  await settle();

  const inlineScroller = view.container.querySelector(".orx-chat-embed-transcript");
  assert.ok(inlineScroller instanceof HTMLElement);
  const inlineRows = [...inlineScroller.querySelectorAll("[data-chat-message-id]")];
  assert.equal(inlineRows.length, 6);
  inlineRows.forEach((row, idx) => {
    Object.defineProperty(row, "offsetTop", { configurable: true, get: () => idx * 200 });
    Object.defineProperty(row, "offsetHeight", { configurable: true, get: () => 180 });
  });
  Object.defineProperty(inlineScroller, "scrollHeight", { configurable: true, get: () => 1200 });
  Object.defineProperty(inlineScroller, "clientHeight", { configurable: true, get: () => 300 });
  inlineScroller.scrollTop = 900; // exact bottom

  // Enter fullscreen while at bottom -> portal renders and snaps to bottom (not jumping up!)
  const expandBtn = view.container.querySelector('button[aria-label="全屏展开"]');
  await clickEl(expandBtn);
  const fsCard = document.body.querySelector('[data-chat-fullscreen="true"]');
  assert.ok(fsCard instanceof HTMLElement);
  const fsScroller = fsCard.querySelector(".orx-chat-embed-transcript");
  assert.ok(fsScroller instanceof HTMLElement);
  const fsRows = [...fsScroller.querySelectorAll("[data-chat-message-id]")];
  assert.equal(fsRows.length, 6);
  fsRows.forEach((row, idx) => {
    Object.defineProperty(row, "offsetTop", { configurable: true, get: () => idx * 240 });
    Object.defineProperty(row, "offsetHeight", { configurable: true, get: () => 220 });
  });
  Object.defineProperty(fsScroller, "scrollHeight", { configurable: true, get: () => 1440 });
  Object.defineProperty(fsScroller, "clientHeight", { configurable: true, get: () => 640 });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 40));
  });
  assert.equal(fsScroller.scrollTop, 800, "fullscreen enter stayed snapped at bottom");

  // Scroll up in fullscreen to msg_3 (top=480, height=220, scrollTop=590 -> 0.5 offset), then exit fullscreen
  await act(async () => {
    fsScroller.dispatchEvent(new WheelEvent("wheel", { deltaY: -120, bubbles: true }));
    fsScroller.scrollTop = 590;
    fsScroller.dispatchEvent(new Event("scroll", { bubbles: true }));
    await Promise.resolve();
  });
  const collapseBtn = fsCard.querySelector('button[aria-label="退出全屏"]');
  await clickEl(collapseBtn);
  assert.equal(document.body.querySelector('[data-chat-fullscreen="true"]'), null);

  const restoredInlineScroller = view.container.querySelector(".orx-chat-embed-transcript");
  assert.ok(restoredInlineScroller instanceof HTMLElement);
  const restoredRows = [...restoredInlineScroller.querySelectorAll("[data-chat-message-id]")];
  restoredRows.forEach((row, idx) => {
    Object.defineProperty(row, "offsetTop", { configurable: true, get: () => idx * 200 });
    Object.defineProperty(row, "offsetHeight", { configurable: true, get: () => 180 });
  });
  Object.defineProperty(restoredInlineScroller, "scrollHeight", { configurable: true, get: () => 1200 });
  Object.defineProperty(restoredInlineScroller, "clientHeight", { configurable: true, get: () => 300 });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 40));
  });
  // msg_3 in inline layout is at offsetTop=400, offsetHeight=180 -> 400 + 0.5*180 = 490
  assert.equal(restoredInlineScroller.scrollTop, 490, "fullscreen exit restored exact msg_3 reading anchor");
});

// 5. Frameless chrome, 24x24 toolbar visibility switches, copy new-button prompt, and 复制链接 (`bug-30a03d03cbdc7e500c0e632a` + `bug-1fbaef904bdaeda5d4d8f25e`)

void test("ChatEmbedBlockView uses single-border frameless chrome, persists 5 toolbar toggles, copies AI button prompt, and labels 复制链接 without Copy2AI", async (t) => {
  serveApp({
    "GET /api/projects": () => ({ projects: [{ id: "proj_1", name: "项目" }] }),
    "GET /api/chat/sessions": () => ({
      sessions: [
        { id: "chat_main", projectId: "proj_1", harness: "codex", title: "顶部工具栏验证", busy: false, archived: false, createdAt: 1, updatedAt: 1 },
        { id: "side_1", projectId: "proj_1", sideParentSessionId: "chat_main", harness: "codex", title: "已有分支", busy: false, archived: false, createdAt: 2, updatedAt: 2 },
      ],
    }),
    "GET /api/projects/proj_1/chats": () => ({
      sessions: [
        { id: "chat_main", projectId: "proj_1", harness: "codex", title: "顶部工具栏验证", busy: false, archived: false, createdAt: 1, updatedAt: 1 },
        { id: "side_1", projectId: "proj_1", sideParentSessionId: "chat_main", harness: "codex", title: "已有分支", busy: false, archived: false, createdAt: 2, updatedAt: 2 },
      ],
    }),
    "GET /api/chat/sessions/chat_main/messages": () => ({
      messages: [{ id: "m1", role: "assistant", parts: [{ type: "text", text: "最终实验结论：提升 4.2%" }] }],
      queued: [],
      activeLeafId: null,
    }),
    "GET /api/harnesses": () => ({ harnesses: [] }),
    "GET /api/usage": () => ({ plans: [], agents: [] }),
  });

  /** @type {string[]} */
  const copiedTexts = [];
  t.mock.method(navigator.clipboard, "writeText", (/** @type {string} */ text) => {
    copiedTexts.push(text);
    return Promise.resolve();
  });

  const editor = makeFakeEditor({ id: "blk_chrome", type: "chatEmbed", props: defaultChatBlockProps() });
  const renderBlock = () =>
    createElement(
      NotesHostContext.Provider,
      { value: { currentProjectId: "proj_1", currentSessionId: null, preferredHarness: "codex", preferredModel: null } },
      createElement(
        BlockMenuActionsContext.Provider,
        { value: { onOpenBlockTab: () => {} } },
        createElement(ChatEmbedBlockView, { block: editor.currentBlock, editor }),
      ),
    );

  const view = await render(renderBlock());
  await settle();

  // Frameless outer wrapper (bg-transparent) + single clean inner card frame (zero 框套框 double card)
  const rootCard = view.container.querySelector(".orx-chat-embed");
  assert.ok(rootCard);
  assert.match(rootCard.className, /\bbg-transparent\b/);
  assert.equal(view.container.querySelectorAll("[data-chat-card-frame]").length, 1);

  // Branch toggle button is uniform 24x24 (h-6 w-6) and has NO wide branch-count pill inside button or title
  const branchBtn = view.container.querySelector('button[aria-label="侧边对话导图"]');
  assert.ok(branchBtn);
  assert.match(branchBtn.className, /\bh-6\b/);
  assert.match(branchBtn.className, /\bw-6\b/);
  assert.equal(branchBtn.textContent.trim(), "");
  const titleBtn = view.container.querySelector("button.orx-capsule-title-btn");
  assert.ok(titleBtn);
  assert.equal(titleBtn.textContent.includes("1"), false);

  // Zero "Copy2AI" copy anywhere inside Chat
  assert.equal(/copy2ai/i.test(view.container.textContent), false);

  // Open "更多" menu -> all 5 toolbar visibility checkboxes directly visible + "新建按钮（复制提示词）" + "复制链接"
  const moreBtn = view.container.querySelector('button[aria-label="更多对话操作"]');
  await clickEl(moreBtn);
  const checkboxLabels = [...view.container.querySelectorAll('[role="group"][aria-label="顶部按钮"] label')].map((el) =>
    el.textContent.trim(),
  );
  assert.deepEqual(unk(checkboxLabels), ["侧边对话导图", "在独立标签页打开", "置为悬浮组件", "全屏展开", "固定工具栏"]);

  // Copy link ("复制链接") works and matches buildChatSessionLink
  const copyLinkBtn = [...view.container.querySelectorAll("button")].find((btn) => btn.textContent.includes("复制链接"));
  assert.ok(copyLinkBtn);
  await clickEl(copyLinkBtn);
  assert.equal(copiedTexts.at(-1), buildChatSessionLink("chat_main", "proj_1"));

  // Copy new toolbar button AI prompt
  await clickEl(moreBtn);
  const copyPromptBtn = [...view.container.querySelectorAll("button")].find((btn) =>
    btn.textContent.includes("新建按钮") || btn.textContent.includes("Copy new button prompt"),
  );
  assert.ok(copyPromptBtn);
  await clickEl(copyPromptBtn);
  assert.match(copiedTexts.at(-1), /CHAT_HEADER_BUTTONS/);
  assert.match(copiedTexts.at(-1), /CapsuleIconButton/);

  // Hide side-map button via checkbox -> persisted & removed from topbar on rerender
  await clickEl(moreBtn);
  const sideMapCheckbox = [...view.container.querySelectorAll("label")]
    .find((el) => el.textContent.includes("侧边对话导图"))
    ?.querySelector('input[type="checkbox"]');
  assert.ok(sideMapCheckbox instanceof HTMLInputElement);
  await clickEl(sideMapCheckbox);
  assert.equal(editor.currentBlock.props.showSideMapButton, false);
  await view.rerender(renderBlock());
  assert.equal(view.container.querySelector('button[aria-label="侧边对话导图"]'), null);
});

// 6. Narrow-width branch overlay drawer (<760px) vs split pane (>=760px) (`bug-4dfe302c8eba7fae50231c88`)

void test("resolveChatBranchLayoutMode and ChatEmbedBlockView switch between overlay drawer (<760px) and protected split pane (>=760px)", async (t) => {
  assert.equal(NARROW_BRANCH_DRAWER_BREAKPOINT, 760);
  assert.equal(resolveChatBranchLayoutMode(600, false), "single");
  assert.equal(resolveChatBranchLayoutMode(759, true), "drawer");
  assert.equal(resolveChatBranchLayoutMode(760, true), "split");
  assert.equal(resolveChatBranchLayoutMode(0, true), "split");

  const split3 = resolveChatPaneWidths({ main: 0.45, map: 0.3 }, 900, true, true);
  assert.ok(split3.mainPx >= CHAT_PANE_LIMITS.minMainPx);
  assert.ok(split3.mapPx >= CHAT_PANE_LIMITS.minMapPx);
  assert.ok(split3.sidePx >= CHAT_PANE_LIMITS.minSidePx);

  serveApp({
    "GET /api/projects": () => ({ projects: [{ id: "proj_1", name: "项目" }] }),
    "GET /api/chat/sessions": () => ({
      sessions: [{ id: "chat_main", projectId: "proj_1", harness: "codex", title: "窄屏抽屉", busy: false, archived: false, createdAt: 1, updatedAt: 1 }],
    }),
    "GET /api/projects/proj_1/chats": () => ({
      sessions: [{ id: "chat_main", projectId: "proj_1", harness: "codex", title: "窄屏抽屉", busy: false, archived: false, createdAt: 1, updatedAt: 1 }],
    }),
    "GET /api/chat/sessions/chat_main/messages": () => ({
      messages: [{ id: "m1", role: "assistant", parts: [{ type: "text", text: "```\nconst longCodeLine = 1;\n```" }] }],
      queued: [],
      activeLeafId: null,
    }),
    "GET /api/harnesses": () => ({ harnesses: [] }),
    "GET /api/usage": () => ({ plans: [], agents: [] }),
  });

  // Mock narrow pane width (620px < 760px)
  const rectMock = t.mock.method(HTMLElement.prototype, "getBoundingClientRect", () => ({
    x: 0, y: 0, top: 0, left: 0, right: 620, bottom: 420, width: 620, height: 420, toJSON: () => ({}),
  }));

  const editor = makeFakeEditor({
    id: "blk_narrow",
    type: "chatEmbed",
    props: defaultChatBlockProps({ sideMapOpen: true }),
  });
  const view = await render(
    createElement(
      NotesHostContext.Provider,
      { value: { currentProjectId: "proj_1", currentSessionId: null, preferredHarness: "codex", preferredModel: null } },
      createElement(ChatEmbedBlockView, { block: editor.currentBlock, editor }),
    ),
  );
  await settle();

  const paneWrap = view.container.querySelector("[data-chat-branch-layout]");
  assert.ok(paneWrap);
  assert.equal(paneWrap.getAttribute("data-chat-branch-layout"), "drawer");
  assert.ok(view.container.querySelector('[data-chat-branch-drawer="overlay"]'));
  assert.ok(view.container.querySelector("[data-chat-branch-scrim]"));
  assert.equal(view.container.querySelector('[data-chat-pane-divider="main"]'), null);

  // Clicking scrim closes the overlay drawer cleanly
  await clickEl(view.container.querySelector("[data-chat-branch-scrim]"));
  assert.equal(view.container.querySelector('[data-chat-branch-drawer="overlay"]'), null);
  rectMock.mock.restore();
});

// 7. Component-bottom Sparkles Quick-Capture Assistant (`bug-3d04e5508ed77f45bfea2ac1` & `bug-89e389c85e79a35b349cc4e4`)

void test("ChatEmbedBlockView anchors Sparkles quick-capture assistant in component footer with scratchpad, 20-item saved outputs, and quick commands", async (t) => {
  // Verify helper reverse-chronological ordering, 20-item cap, and delete
  let packed = "";
  for (let i = 1; i <= 23; i += 1) {
    packed = appendChatAssistantOutput(packed, `结论 #${i}`, 1000 + i);
  }
  const parsed20 = parseChatAssistantOutputs(packed);
  assert.equal(parsed20.length, CHAT_ASSISTANT_OUTPUT_LIMIT);
  assert.equal(parsed20[0].text, "结论 #23");
  assert.equal(parsed20.at(-1).text, "结论 #4");
  const afterRemove = parseChatAssistantOutputs(removeChatAssistantOutput(packed, parsed20[0].id));
  assert.equal(afterRemove.length, 19);
  assert.equal(afterRemove[0].text, "结论 #22");

  /** @type {string[]} */
  const sentMessages = [];
  serveApp({
    "GET /api/projects": () => ({ projects: [{ id: "proj_1", name: "项目" }] }),
    "GET /api/chat/sessions": () => ({
      sessions: [{ id: "chat_main", projectId: "proj_1", harness: "codex", title: "底部助手验证", busy: false, archived: false, createdAt: 1, updatedAt: 1 }],
    }),
    "GET /api/projects/proj_1/chats": () => ({
      sessions: [{ id: "chat_main", projectId: "proj_1", harness: "codex", title: "底部助手验证", busy: false, archived: false, createdAt: 1, updatedAt: 1 }],
    }),
    "GET /api/chat/sessions/chat_main/messages": () => ({
      messages: [
        { id: "m1", role: "user", parts: [{ type: "text", text: "总结实验" }] },
        { id: "m2", role: "assistant", parts: [{ type: "text", text: "核心结论：显存下降 31%，精度持平。" }] },
      ],
      queued: [],
      activeLeafId: null,
    }),
    "POST /api/chat/sessions/chat_main/message": ({ body }) => {
      sentMessages.push(typeof body === "string" ? body : "");
      return { ok: true, turn: { turnId: "t_1" } };
    },
    "GET /api/harnesses": () => ({ harnesses: [] }),
    "GET /api/usage": () => ({ plans: [], agents: [] }),
  });

  /** @type {string[]} */
  const copied = [];
  t.mock.method(navigator.clipboard, "writeText", (/** @type {string} */ text) => {
    copied.push(text);
    return Promise.resolve();
  });

  const editor = makeFakeEditor({ id: "blk_bottom_asst", type: "chatEmbed", props: defaultChatBlockProps() });
  const view = await render(
    createElement(
      NotesHostContext.Provider,
      { value: { currentProjectId: "proj_1", currentSessionId: null, preferredHarness: "codex", preferredModel: null } },
      createElement(ChatEmbedBlockView, { block: editor.currentBlock, editor }),
    ),
  );
  await settle();

  // Assistant lives strictly inside the component bottom footer, NEVER position: fixed
  const bottomHost = view.container.querySelector("[data-chat-bottom-assistant]");
  assert.ok(bottomHost);
  assert.equal(/\bfixed\b/.test(bottomHost.className), false);
  const trigger = bottomHost.querySelector("[data-folio-assistant-trigger]");
  assert.ok(trigger);
  assert.equal(/\bfixed\b/.test(trigger.className), false);
  assert.equal(view.container.querySelector("[data-assistant-output-badge]"), null);
  // Subtle Enter / Shift+Enter hint is rendered in composer
  assert.equal(view.container.textContent.includes("Enter 发送 · Shift+Enter 换行"), true);

  // Open compact upward popover (anchored inside component, not fixed)
  await clickEl(trigger);
  const panel = bottomHost.querySelector("[data-folio-assistant-panel]");
  assert.ok(panel);
  assert.equal(/\bfixed\b/.test(panel.className), false);
  assert.match(panel.className, /\bbottom-full\b/);

  // Quick command buttons present
  assert.ok(panel.querySelector('[data-assistant-action="summarize"]'));
  assert.ok(panel.querySelector('[data-assistant-action="todos"]'));
  assert.ok(panel.querySelector('[data-assistant-action="extract-latest"]'));
  assert.ok(panel.querySelector('[data-assistant-action="open-mindmap-branch"]'));

  // 1) 速记: "存入最新回复" appends latest reply and flushes to assistantNotes; "插入笔记" inserts into editor
  const appendLatestBtn = [...panel.querySelectorAll("button")].find((b) => b.textContent.includes("存入最新回复"));
  await clickEl(appendLatestBtn);
  assert.match(editor.currentBlock.props.assistantNotes, /核心结论：显存下降 31%/);

  const insertNoteBtn = [...panel.querySelectorAll("button")].find((b) => b.textContent.trim() === "插入笔记");
  await clickEl(insertNoteBtn);
  assert.equal(editor.insertedBlocks.length, 1);

  // 2) 收藏输出: switch to 收藏 tab -> 收藏最新回复 -> badge shows 1 -> 复制 & 删除
  await clickEl(trigger);
  const outputsTab = view.container.querySelector('[data-assistant-tab="outputs"]');
  await clickEl(outputsTab);
  const saveLatestBtn = [...view.container.querySelectorAll("button")].find((b) => b.textContent.includes("收藏最新回复"));
  await clickEl(saveLatestBtn);
  const savedList = parseChatAssistantOutputs(editor.currentBlock.props.assistantOutputs);
  assert.equal(savedList.length, 1);
  assert.equal(savedList[0].text, "核心结论：显存下降 31%，精度持平。");
  const badge = view.container.querySelector("[data-assistant-output-badge]");
  assert.ok(badge);
  assert.equal(badge.textContent.trim(), "1");

  await clickEl(view.container.querySelector('button[aria-label="复制这条收藏"]'));
  assert.equal(copied.at(-1), "核心结论：显存下降 31%，精度持平。");

  await clickEl(view.container.querySelector('button[aria-label="删除这条收藏"]'));
  assert.equal(parseChatAssistantOutputs(editor.currentBlock.props.assistantOutputs).length, 0);
  assert.equal(view.container.querySelector("[data-assistant-output-badge]"), null);

  // 3) 快捷指令 "总结对话" sends summary prompt to bound chat
  await clickEl(view.container.querySelector('[data-assistant-action="summarize"]'));
  assert.equal(sentMessages.length, 1);
  assert.match(sentMessages[0] ?? "", /总结本对话/);
});

// 8. Selection quote popover clarity ("发送评论" / "暂存多条" / "分支追问" / "摘录") & CodexCommentDialog hint

void test("EmbeddedChatPane selection popover labels 发送评论 / 暂存多条 / 分支追问 and stages multiple quotes directly", async (t) => {
  serveApp({
    "GET /api/chat/sessions/chat_sel/messages": () => ({
      messages: [
        { id: "m1", role: "assistant", parts: [{ type: "text", text: "梯度裁剪阈值在 1.0 时最稳定。" }] },
      ],
      queued: [],
      activeLeafId: null,
    }),
    "GET /api/harnesses": () => ({ harnesses: [] }),
    "GET /api/usage": () => ({ plans: [], agents: [] }),
  });

  const view = await render(
    createElement(EmbeddedChatPane, {
      sessionId: "chat_sel",
      session: {
        id: "chat_sel",
        projectId: "proj_1",
        harness: "codex",
        title: "划选测试",
        busy: false,
        archived: false,
        createdAt: 1,
        updatedAt: 1,
      },
      projectId: "proj_1",
      heightPx: 260,
      editable: true,
      onExtractMarkdown: () => {},
      onStartSideBranch: () => Promise.resolve(true),
    }),
  );
  await settle();

  const pane = view.container.querySelector(".orx-chat-embed-transcript");
  assert.ok(pane instanceof HTMLElement);
  const bodyEl = pane.querySelector('[data-embed-message-body="assistant"]');
  assert.ok(bodyEl instanceof HTMLElement);

  t.mock.method(pane, "getBoundingClientRect", () => new DOMRect(20, 100, 500, 320));
  t.mock.method(Range.prototype, "getClientRects", () => [new DOMRect(40, 156, 120, 18)]);

  await act(async () => {
    const range = document.createRange();
    range.setStartBefore(bodyEl);
    range.setEndAfter(bodyEl);
    const sel = window.getSelection();
    assert.ok(sel);
    sel.removeAllRanges();
    sel.addRange(range);
    document.dispatchEvent(new Event("selectionchange"));
    await Promise.resolve();
  });

  const popover = document.body.querySelector(".orx-chat-selection-action");
  assert.ok(popover instanceof HTMLElement);
  const labels = [...popover.querySelectorAll("button")].map((b) => b.textContent.trim());
  assert.deepEqual(unk(labels), ["发送评论", "分支追问", "摘录"]);

  // Clicking "发送评论" opens CodexCommentDialog with 暂存多条 / 分支追问 / 发送评论 + Enter/Shift+Enter hint
  const commentBtn = [...popover.querySelectorAll("button")].find((b) => b.textContent.trim() === "发送评论");
  await clickEl(commentBtn);
  const dialog = document.body.querySelector(".orx-codex-comment-dialog");
  assert.ok(dialog instanceof HTMLElement);
  assert.equal(dialog.textContent.includes("暂存多条"), true);
  assert.equal(dialog.textContent.includes("分支追问"), true);
  assert.equal(dialog.textContent.includes("发送评论"), true);
  assert.equal(dialog.textContent.includes("Enter 发送 · Shift+Enter 换行"), true);

  // Clicking "暂存多条" stages the quote directly into composer annotations
  const stageBtn = [...dialog.querySelectorAll("button")].find((b) => b.textContent.trim() === "暂存多条");
  await clickEl(stageBtn);
  assert.equal(view.container.textContent.includes("已暂存 1 处划线引用"), true);
});
