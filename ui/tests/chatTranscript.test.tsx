import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import type { DetachedWindowAPI } from "happy-dom";
import { act, type ComponentProps } from "react";
import type { ChatMessage, ChatPart, FailureCause, Harness } from "../src/api.ts";
import { Message, type FailureActions } from "../src/components/ChatPanel.tsx";
import { autoDir } from "../src/i18n.ts";
import { setLocale } from "../src/locale.ts";
import { m } from "../src/paraglide/messages.js";
import { SHELL_TOOL } from "../src/queries/chatState.ts";
import { assistantMessage, codex, composer, deferred, emit, refused, renderChat, session, settle, userMessage, type RecordedRequest } from "./chat.ts";
import { find, press, render, type as typeInto, type RouteHandler } from "./render.ts";

const steering: Harness = { ...codex, supportsSteering: true };
const pane = (descriptor: Record<string, string>) => `?pane=${encodeURIComponent(JSON.stringify(descriptor))}`;
const sentTo = (chat: { requests: RecordedRequest[] }, suffix: string) => chat.requests.filter(({ request }) => request.endsWith(suffix));

describe("transcript virtualization", () => {
  const observers = new Set<TestResizeObserver>();
  class TestResizeObserver implements ResizeObserver {
    readonly callback: ResizeObserverCallback;
    readonly targets = new Set<Element>();
    constructor(callback: ResizeObserverCallback) {
      this.callback = callback;
      observers.add(this);
    }
    observe(target: Element) { this.targets.add(target); }
    unobserve(target: Element) { this.targets.delete(target); }
    disconnect() { observers.delete(this); }
  }
  const { ResizeObserver: NativeResizeObserver } = globalThis;
  before(() => { globalThis.ResizeObserver = TestResizeObserver; });
  after(() => { globalThis.ResizeObserver = NativeResizeObserver; });

  /** Tells every observer of `element` that it resized, optionally reporting its new border box. */
  const resize = (element: Element, blockSize?: number) => act(async () => {
    const entries: ResizeObserverEntry[] = blockSize === undefined ? [] : [{
      target: element,
      borderBoxSize: [{ blockSize, inlineSize: 800 }],
      contentBoxSize: [],
      devicePixelContentBoxSize: [],
      contentRect: new DOMRect(),
    }];
    for (const observer of [...observers]) if (observer.targets.has(element)) observer.callback(entries, observer);
  });

  /** Twenty rows, each as tall (800px, as every element measures here) as the viewport. */
  const exchanges = (id: string) => Array.from({ length: 20 }, (_, index) => index % 2
    ? assistantMessage(`${id}-${index}`, `Reply ${index}`, `${id}-${index - 1}`)
    : userMessage(`${id}-${index}`, `Question ${index}`, index ? `${id}-${index - 1}` : null));

  const thread = () => [...document.querySelectorAll<HTMLElement>('[role="region"]')].find((region) => region.getAttribute("aria-label")?.startsWith("Chat "))!;
  const rows = () => [...document.querySelectorAll<HTMLElement>("[data-message-id]")].map((row) => row.dataset.messageId);
  const atBottom = () => document.querySelector<HTMLElement>(`button[aria-label="${m.chat_scroll_to_bottom()}"]`)!.inert;
  const article = (id: string) => document.querySelector<HTMLElement>(`[role="article"][data-message-id="${id}"]`)!;
  const focusedRow = () => document.activeElement?.closest<HTMLElement>("[role=article]")?.dataset.messageId ?? null;
  const focus = (id: string) => act(async () => { article(id).focus(); });

  async function scrollTo(top: number) {
    const viewport = thread();
    await act(async () => {
      viewport.scrollTop = top;
      viewport.dispatchEvent(new Event("scroll"));
    });
    await settle();
  }

  async function renderHistory() {
    const transcripts = { s: exchanges("s"), other: exchanges("other") };
    const chat = await renderChat("/projects/p/tasks/s", { sessions: [session("s"), session("other")], transcripts });
    for (const element of [thread(), thread().firstElementChild!]) {
      Object.defineProperty(element, "scrollHeight", { configurable: true, get: () => 16_000 });
    }
    return { chat, transcripts };
  }

  /** Selects `text` in the transcript, as a reader dragging over it does; null clears the selection. */
  const select = (text: string | null) => act(async () => {
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    if (!text) return;
    const walker = document.createTreeWalker(thread(), NodeFilter.SHOW_TEXT);
    while (walker.nextNode() && !(walker.currentNode as Text).data.includes(text));
    const range = document.createRange();
    range.selectNodeContents(walker.currentNode);
    selection.addRange(range);
  });

  test("virtual history retains selections and dirty forms, then releases closed forms and absent rows", async () => {
    const { transcripts } = await renderHistory();
    await select("Reply 19");
    await scrollTo(0);
    assert.ok(rows().includes("s-0"));
    assert.ok(rows().includes("s-19"), "a selection outside the viewport stays copyable");
    assert.equal(rows().includes("s-17"), false);
    await select(null);
    await scrollTo(16_000);
    await scrollTo(0);
    assert.equal(rows().includes("s-19"), false);

    await scrollTo(16_000);
    const edit = async () => {
      await act(async () => { find(`[data-message-id="s-18"] button[aria-label="${m.chat_panel_edit_and_re_send()}"]`)!.click(); });
      await typeInto(find<HTMLTextAreaElement>('[data-message-id="s-18"] textarea')!, "Question 18, revised");
      await act(async () => { thread().focus(); });
      await scrollTo(0);
    };
    await edit();
    assert.ok(rows().includes("s-18"), "an unsent edit outside the viewport keeps its draft");
    await act(async () => { find('[data-message-id="s-18"] button', m.chat_panel_cancel())!.click(); });
    await scrollTo(16_000);
    await scrollTo(0);
    assert.equal(rows().includes("s-18"), false);

    await scrollTo(16_000);
    await edit();
    transcripts.s = transcripts.s.slice(0, 18);
    await emit("resync.required", {});
    assert.equal(rows().includes("s-18"), false);
    assert.ok(rows().includes("s-0"));
  });

  test("tool labels refresh after stream replacement and locale change", async () => {
    const tool = (status: "running" | "completed") => assistantMessage("a1", [{ id: "tool-1", type: "tool", tool: "bash", state: { status, input: { command: "ls" } } }], "u1");
    await renderChat("/projects/p/tasks/s", { sessions: [session("s", { busy: true })], transcripts: { s: [userMessage("u1", "list"), tool("running")] } });
    const label = () => document.querySelector('[data-message-id="a1"]')?.textContent;
    const before = label();
    await emit("chat.message", { sessionId: "s", message: tool("completed") });
    await emit("chat.busy", { sessionId: "s", busy: false });
    const completed = label();
    assert.notEqual(completed, before);
    try {
      await act(async () => { await setLocale("es"); });
      await settle();
      assert.notEqual(label(), completed);
    } finally {
      await act(async () => { await setLocale("en"); });
    }
  });

  test("a standalone approval leaves open activity and its details visible", async () => {
    const activity: ChatPart[] = [
      { id: "failed-read", type: "tool", tool: "Read", state: { status: "error", input: { file_path: "results" }, error: "The path is a directory" } },
      { id: "read-config", type: "tool", tool: "Read", state: { status: "completed", input: { file_path: "config.toml" } } },
    ];
    await renderChat("/projects/p/tasks/s", {
      sessions: [session("s", { busy: true })],
      transcripts: { s: [userMessage("u1", "Inspect the results"), { ...assistantMessage("a1", activity, "u1"), completedAt: null }] },
    });
    await act(async () => { find(`button[aria-label="${m.chat_expand_tool_activity()}"]`)!.click(); });
    await act(async () => { find('[data-part-id="failed-read"] button[aria-expanded="false"]')!.click(); });
    const detailIsVisible = () => {
      const detail = find('[data-message-id="a1"] [data-part-id="failed-read"]', "The path is a directory");
      return detail !== null && !detail.closest('[aria-hidden="true"]');
    };
    assert.equal(detailIsVisible(), true);

    const prompt = { id: "approval", type: "prompt", prompt: { kind: "permission", tool: "Read", toolInput: { file_path: "notes.txt" }, resolved: false } } satisfies ChatPart;
    const approval: ChatMessage = { ...assistantMessage("a2", [prompt], "a1"), completedAt: null };
    await emit("chat.message", { sessionId: "s", message: approval });
    assert.ok(find("button", m.chat_panel_allow()));
    assert.equal(detailIsVisible(), true);

    await emit("chat.message", { sessionId: "s", message: { ...approval, parts: [{ ...prompt, prompt: { ...prompt.prompt, resolved: true } }] } });
    assert.equal(find("button", m.chat_panel_allow()), null);
    assert.equal(detailIsVisible(), true);
  });

  test("a focused article stays mounted outside the viewport only while it holds focus", async () => {
    await renderHistory();
    await focus("s-19");
    await scrollTo(0);
    assert.ok(rows().includes("s-19"));
    await act(async () => { thread().focus(); });
    await settle();
    assert.equal(rows().includes("s-19"), false, "a screen reader moving focus while reading retains nothing");
  });

  test("an opened disclosure stays open after its row scrolls away and back", async () => {
    const transcript = exchanges("s");
    transcript[19] = assistantMessage("s-19", [{ id: "question", type: "prompt", prompt: { kind: "question", question: "Which color?", resolved: true, approved: false } }], "s-18");
    await renderChat("/projects/p/tasks/s", { transcripts: { s: transcript } });
    Object.defineProperty(thread(), "scrollHeight", { configurable: true, get: () => 16_000 });
    const details = () => document.querySelector<HTMLDetailsElement>('[data-message-id="s-19"] details');
    await act(async () => {
      details()!.open = true;
      details()!.dispatchEvent(new Event("toggle"));
    });
    await scrollTo(0);
    assert.equal(details(), null);
    await scrollTo(16_000);
    assert.equal(details()?.open, true);
  });

  test("ordinary clicks and typing outside a form retain nothing", async () => {
    await renderHistory();
    await act(async () => { article("s-19").dispatchEvent(new MouseEvent("click", { bubbles: true })); });
    await act(async () => { article("s-19").dispatchEvent(new Event("input", { bubbles: true })); });
    await scrollTo(0);
    assert.equal(rows().includes("s-19"), false);
  });

  test("feed keys move focus between articles and leave the feed", async () => {
    await renderHistory();
    const key = async (name: string, init: KeyboardEventInit = {}) => (await press(name, document.activeElement!, init)).defaultPrevented;
    await focus("s-18");
    assert.equal(await key("PageUp"), true);
    assert.equal(focusedRow(), "s-17");
    assert.equal(await key("PageDown"), true);
    assert.equal(await key("PageDown"), true);
    assert.equal(focusedRow(), "s-19");
    assert.equal(await key("PageDown"), false, "the last article lets the page scroll");
    for (const init of [{ ctrlKey: true }, { shiftKey: true }]) assert.equal(await key("PageUp", init), false);
    assert.equal(focusedRow(), "s-19");

    assert.equal(await key("Home", { ctrlKey: true }), true);
    assert.equal(document.activeElement, thread());
    await focus("s-19");
    assert.equal(await key("End", { ctrlKey: true }), true);
    assert.equal(document.activeElement, document.querySelector('[data-onboarding="composer"] .cm-content'));
  });

  test("viewport and footer resizing preserve the bottom pin without moving a reader", async () => {
    await renderHistory();
    const viewport = thread();
    assert.equal(atBottom(), true);
    viewport.scrollTop = 0;
    await resize(viewport);
    assert.ok(viewport.scrollTop > 0, "a pinned transcript follows a resize to the end");

    await scrollTo(4_000);
    assert.equal(atBottom(), false);
    const reading = viewport.scrollTop;
    await resize(viewport);
    await resize(viewport.firstElementChild!);
    assert.equal(viewport.scrollTop, reading);
    assert.equal(atBottom(), false);
  });

  test("a scroll the browser makes while the pane resizes keeps the bottom pin", async () => {
    await renderHistory();
    const viewport = thread();
    let width = 1_440;
    Object.defineProperty(viewport, "clientWidth", { configurable: true, get: () => width });
    Object.defineProperty(viewport, "clientHeight", { configurable: true, get: () => 800 });
    await scrollTo(16_000 - 800);
    assert.equal(atBottom(), true);
    width = 420;
    await scrollTo(0);
    await resize(viewport);
    assert.ok(viewport.scrollTop > 0, "a narrowed window keeps the transcript at its end");
    await scrollTo(viewport.scrollTop);
    assert.equal(atBottom(), true);
  });

  test("opening a different conversation pins it to the bottom", async () => {
    const { chat } = await renderHistory();
    await scrollTo(0);
    assert.equal(atBottom(), false);
    await chat.navigate("/projects/p/tasks/other");
    assert.equal(atBottom(), true);
    assert.ok(rows().includes("other-19"));
  });

  test("the bottom pin follows every scroll except the virtualizer's own", async () => {
    await renderHistory();
    const viewport = thread();
    let height = 16_000;
    Object.defineProperty(viewport, "scrollHeight", { configurable: true, get: () => height });
    const scrolled = () => act(async () => { viewport.dispatchEvent(new Event("scroll")); });
    /** Rows above the viewport measure taller, so the end moves past where the transcript last scrolled. */
    const grow = () => { height += 4_000; };

    await resize(viewport);
    grow();
    await scrolled();
    const short = viewport.scrollTop;
    await resize(viewport);
    assert.ok(viewport.scrollTop > short, "measuring rows above keeps a streaming chat pinned");

    grow();
    await scrolled();
    await scrolled();
    const reading = viewport.scrollTop;
    await resize(viewport);
    assert.equal(viewport.scrollTop, reading, "a screen reader or focus moving the view unpins it");

    await scrollTo(height - 800);
    grow();
    await resize(viewport);
    assert.equal(viewport.scrollTop, height - 800, "scrolling back to the end pins it again");

    await scrolled();
    await scrollTo(height - 802);
    grow();
    await resize(viewport.firstElementChild!);
    assert.equal(viewport.scrollTop, height - 4_802, "a trackpad's first pixels up let go of the end");
  });

  test("row estimates are computed once per response group", async () => {
    await renderChat("/projects/p/tasks/s", { sessions: [session("s", { busy: true })], transcripts: { s: exchanges("s") } });
    // Estimating a row measures the column it wraps in, so each estimate costs a layout read.
    let reads = 0;
    Object.defineProperty(thread().firstElementChild!, "clientWidth", { configurable: true, get: () => { reads++; return 800; } });
    for (const text of ["Reply 19, streaming", "Reply 19, streaming on"]) {
      await emit("chat.message", { sessionId: "s", message: assistantMessage("s-19", text, "s-18") });
    }
    assert.equal(reads, 0, "a streamed reply leaves the unchanged rows' estimates alone");
  });

  test("a row growing above the view keeps a scroll that hasn't reported yet", async () => {
    await renderHistory();
    const bottom = thread().scrollTop;
    await scrollTo(bottom - 2_500);
    await scrollTo(bottom - 2_000);
    thread().scrollTop = bottom - 2_200;
    await resize(find('[data-message-id="s-15"]')!, 1_000);
    await settle();
    assert.equal(thread().scrollTop, bottom - 2_000);
  });
});

describe("find in chat by keyboard", () => {
  const ids = ["one", "two", "three"];
  /** Three exchanges whose replies all mention "warmup". */
  const exchanges = (chat: string) => ids.flatMap((id, index) => [
    userMessage(`${chat}-u-${id}`, `Question ${id}`, index ? `${chat}-a-${ids[index - 1]}` : null),
    assistantMessage(`${chat}-a-${id}`, `The warmup ${id}`, `${chat}-u-${id}`),
  ]);
  const results = (chat: string) => ({
    hits: ids.map((id) => ({
      sessionId: chat, projectId: "p", messageId: `${chat}-a-${id}`, partId: null, spawnPartId: null, role: "assistant", createdAt: 1,
      chatTitle: `Chat ${chat}`, archived: false, onActiveBranch: true, snippet: `The warmup ${id}`,
    })),
    cursor: null, indexing: false, requiresLongerQuery: false,
  });

  /** The main chat, or the side chat open in the right pane. */
  const main = () => [...document.querySelectorAll<HTMLElement>(".chat-pane")].find((section) => !section.closest(".right-pane"))!;
  const side = () => document.querySelector<HTMLElement>(".right-pane .chat-pane")!;
  const preview = () => document.querySelector<HTMLElement>(".right-pane [data-workspace-content]")!;

  /** One chat's find box and the transcript it searches. */
  function finder(chat: () => HTMLElement, searchRoot = chat) {
    const field = () => chat().querySelector<HTMLInputElement>("[role=search] input[role=combobox]")!;
    return {
      field,
      get expanded() { return field().getAttribute("aria-expanded") === "true"; },
      get status() { return chat().querySelector("[role=search] [role=status]")?.textContent; },
      /** The transcript row the last opened result jumped to. */
      get target() { return chat().querySelector<HTMLElement>("[data-search-target=true]")?.dataset.messageId ?? null; },
      article: (id: string | null) => chat().querySelector<HTMLElement>(`[role=article][data-message-id="${id}"]`)!,
      /** Selects "warmup" in this chat's transcript and opens find, which searches for the selection. */
      async open() {
        const text = [...chat().querySelectorAll(".msg-assistant .md")].flatMap((element) => {
          const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
          const nodes: Text[] = [];
          while (walker.nextNode()) nodes.push(walker.currentNode as Text);
          return nodes;
        }).find((node) => node.data.includes("warmup"))!;
        const range = document.createRange();
        range.setStart(text, text.data.indexOf("warmup"));
        range.setEnd(text, text.data.indexOf("warmup") + "warmup".length);
        await act(async () => {
          window.getSelection()!.removeAllRanges();
          window.getSelection()!.addRange(range);
        });
        await act(async () => { searchRoot().querySelector<HTMLElement>(`button[aria-label="${m.chat_search_title()}"]`)!.click(); });
        await settle();
      },
    };
  }
  const mainFind = finder(main, () => document.querySelector<HTMLElement>(".workspace-tools")!);
  const sideFind = finder(side);

  /** Presses `key` on `target` and lets the jump it starts render; reports whether the page claimed the key. */
  async function key(name: string, target: EventTarget, modifiers: KeyboardEventInit = {}) {
    const event = await press(name, target, modifiers);
    await settle();
    return event.defaultPrevented;
  }

  const sessions = [session("s"), session("side", { sideParentSessionId: "s" })];
  const transcripts = { s: exchanges("s"), side: exchanges("side") };
  const searchRoute: RouteHandler = (_init, path) => results(new URL(path, location.href).searchParams.get("sessionId") ?? "s");

  /** Renders the main chat at `search`, with the side chat as its side conversation, and opens find there. */
  async function renderFind(search = "", routes: Record<string, RouteHandler> = {}) {
    const chat = await renderChat(`/projects/p/tasks/s${search}`, { sessions, transcripts, routes: { "GET /api/search": searchRoute, ...routes } });
    await mainFind.open();
    return chat;
  }

  test("find shortcuts keep navigating after focus moves into the transcript", async () => {
    await renderFind();
    assert.equal(await key("Enter", mainFind.field()), true);
    assert.equal(mainFind.target, "s-a-one");

    const reached: string[] = [];
    main().querySelector(".chat-thread")!.addEventListener("keydown", (event) => { reached.push((event as KeyboardEvent).key); });
    const steps: [string, KeyboardEventInit, string][] = [
      ["F3", {}, "s-a-two"],
      ["F3", { shiftKey: true }, "s-a-one"],
      ["g", { metaKey: true }, "s-a-two"],
      ["g", { ctrlKey: true, shiftKey: true }, "s-a-one"],
    ];
    for (const [name, modifiers, expected] of steps) {
      await act(async () => { mainFind.article(mainFind.target).focus(); });
      assert.equal(await key(name, document.activeElement!, modifiers), true);
      assert.equal(mainFind.target, expected);
    }
    assert.deepEqual(reached, [], "the transcript never sees a find key, which would cancel the jump it starts");
  });

  test("the main find box yields to side-chat search and handles preview panes", async () => {
    const chat = await renderFind(pane({ kind: "side", sessionId: "side" }));
    await sideFind.open();
    assert.equal(await key("F3", sideFind.field()), true);
    assert.equal(sideFind.target, "side-a-one");
    assert.equal(mainFind.target, null, "the main find box leaves a side chat's keys to its own search");
    assert.equal(mainFind.expanded, true);

    await act(async () => { main().querySelector<HTMLElement>(`[role=search] button[aria-label="${m.chat_search_close()}"]`)!.click(); });
    await act(async () => { mainFind.article("s-a-one").focus(); });
    assert.equal(await key("F3", document.activeElement!), false);
    assert.equal(sideFind.status, "1 of 3", "the side chat's search leaves the main chat's keys alone");

    await chat.unmount();
    await renderFind(pane({ kind: "home", view: "experiments" }));
    await act(async () => { preview().focus(); });
    assert.equal(await key("F3", preview()), true);
    assert.equal(mainFind.target, "s-a-one", "a preview pane has no find box of its own, so the main one answers");
  });

  test("typing, composition, other modifiers, and inert find boxes retain their keys", async (t) => {
    await renderFind(pane({ kind: "home", view: "experiments" }));
    assert.equal(await key("Enter", mainFind.field()), true);
    await act(async () => { mainFind.article("s-a-one").focus(); });
    const ignored: [string, KeyboardEventInit][] = [["g", {}], ["f", {}], ["f", { metaKey: true, ctrlKey: true }], ["F3", { isComposing: true }], ["F3", { altKey: true }], ["F3", { ctrlKey: true }]];
    for (const [name, modifiers] of ignored) {
      assert.equal(await key(name, document.activeElement!, modifiers), false, `${name} ${JSON.stringify(modifiers)}`);
    }
    assert.equal(mainFind.target, "s-a-one");
    assert.equal(mainFind.status, "1 of 3");

    // A narrow window covers the chat with the open panel, which leaves it inert.
    const { happyDOM } = window as unknown as { happyDOM: DetachedWindowAPI };
    const { innerWidth } = window;
    t.after(() => happyDOM.setInnerWidth(innerWidth));
    await act(async () => { happyDOM.setInnerWidth(600); });
    await settle();
    assert.ok(mainFind.field().closest("[inert]"));
    assert.equal(await key("F3", document.body), false);
    assert.equal(mainFind.target, "s-a-one");
  });

  test("the expanded result picker opens its selected result before iterating", async () => {
    await renderFind();
    assert.equal(await key("ArrowDown", mainFind.field()), true);
    assert.equal(mainFind.status, "2 of 3");
    assert.equal(mainFind.expanded, true);
    assert.equal(mainFind.target, null);

    assert.equal(await key("F3", mainFind.field()), true);
    assert.equal(mainFind.target, "s-a-two");
    assert.equal(mainFind.expanded, false);
    assert.equal(await key("F3", mainFind.field(), { shiftKey: true }), true);
    assert.equal(mainFind.target, "s-a-one");
  });

  test("Mod+F refocuses the existing find box while reading a preview", async () => {
    await renderFind(pane({ kind: "home", view: "experiments" }));
    assert.equal(await key("Enter", mainFind.field()), true);
    assert.equal(mainFind.expanded, false);
    await act(async () => { preview().focus(); });

    const field = mainFind.field();
    field.setSelectionRange(0, 0);
    assert.equal(await key("f", preview(), { metaKey: true }), true);
    assert.equal(document.activeElement, field, "focus returns to the find box");
    assert.deepEqual([field.selectionStart, field.selectionEnd], [0, "warmup".length]);
    assert.equal(mainFind.expanded, true);
  });

  test("Enter pressed while results catch up opens the first result once they arrive", async () => {
    const reply = deferred();
    let first = true;
    await renderFind("", {
      "GET /api/search": (init, path) => {
        if (!first) return searchRoute(init, path);
        first = false;
        return reply.promise;
      },
    });
    assert.equal(await key("Enter", mainFind.field()), true);
    assert.equal(mainFind.target, null);

    await reply.resolve(results("s"));
    assert.equal(mainFind.target, "s-a-one");
    assert.equal(mainFind.expanded, false);

    assert.equal(await key("f", mainFind.field(), { metaKey: true }), true);
    await act(async () => { main().querySelector<HTMLElement>("[role=search] button[aria-pressed]:not([aria-pressed=true])")!.click(); });
    await settle();
    assert.equal(mainFind.status, "1 of 3");
    assert.equal(mainFind.expanded, true, "a queued Enter opens once");
  });
});

describe("turn failures in a message", () => {
  const renderMessage = async (message: ChatMessage, props: Partial<ComponentProps<typeof Message>> = {}) => {
    const { container } = await render(
      <Message message={message} activePermissionId={null} forkDisabled={false} branchDisabled={false} onFork={() => {}} onSelectFork={() => {}} onRecover={() => {}} {...props} />,
    );
    return container;
  };
  const reply = (parts: ChatPart[], id = "msg-1"): ChatMessage => ({ id, role: "assistant", parts, createdAt: 0, completedAt: 1000 });
  const count = (container: HTMLElement, text: string) => (container.textContent ?? "").split(text).length - 1;
  const headlines = (container: HTMLElement) => [...container.querySelectorAll(".turn-failure p")].map((p) => p.textContent);
  const buttons = (container: HTMLElement, label: string) => [...container.querySelectorAll("button")].filter((element) => element.textContent === label);

  const detail = "API Error: Connection dropped (ECONNRESET)";
  const bash: ChatPart = { id: "tool-1", type: "tool", tool: "Bash", state: { status: "completed", input: { command: "echo ready" } } };
  const apiError: ChatPart = { id: "api-error-1", type: "tool", tool: "api_error", state: { status: "error", error: detail } };
  const recovery = {
    id: "turn-recovery", type: "tool", tool: "error",
    state: { status: "error", error: detail, input: { turnId: "turn-1", errorKind: "claude_terminal", recoveryAction: "continue" } },
  } satisfies ChatPart;

  test("a full message presents one nonfatal transport status with details and recovery", async () => {
    const html = await renderMessage(reply([bash, apiError, recovery]));
    assert.equal(count(html, m.chat_panel_temporary_api_error()), 1);
    assert.equal(count(html, "Connection dropped"), 1);
    assert.ok(html.textContent?.includes(m.chat_continue()));
    assert.equal(count(html, m.chat_turn_incomplete()), 0);
  });

  test("a transport status stays visible outside a preceding collapsed tool group", async () => {
    const html = await renderMessage(reply([bash, bash, apiError]));
    assert.equal(count(html, m.chat_panel_temporary_api_error()), 1);
    assert.equal(count(html, "Connection dropped"), 1);
    assert.equal(count(html, m.chat_turn_incomplete()), 0);
  });

  test("a nontransport failure headlines its own error", async () => {
    const html = await renderMessage(reply([bash, { ...apiError, tool: "error" }, recovery]));
    assert.equal(count(html, m.chat_turn_incomplete()), 0);
    assert.equal(headlines(html)[0], detail);
    assert.equal(count(html, m.chat_panel_temporary_api_error()), 0);
  });

  test("unrelated errors are not absorbed into recovery", async () => {
    const html = await renderMessage(reply([apiError, { ...recovery, state: { ...recovery.state, error: "Other failure" } }]));
    assert.equal(count(html, m.chat_panel_temporary_api_error()), 1);
    assert.deepEqual(headlines(html), [m.chat_panel_temporary_api_error(), "Other failure"]);
  });

  test("local send uncertainty is visible in an alert", async () => {
    const warning = "Send not confirmed. Check the conversation before sending again: network";
    const html = await renderMessage(reply([{ id: "p0", type: "tool", tool: "error", state: { status: "error", error: warning } }], "local-senderr-1"));
    assert.ok(html.querySelector('[role="alert"]')?.textContent?.includes("Send not confirmed"));
    assert.equal(html.querySelector("details"), null);
  });

  const renderFailure = async (input: Record<string, unknown>, failure?: FailureActions, error = "claude: Not logged in · Please run /login") => {
    const recovered: [string, string][] = [];
    const container = await renderMessage(
      reply([{ id: "turn-recovery", type: "tool", tool: "error", state: { status: "error", error, input: { turnId: "turn-2", ...input } } }], "msg-2"),
      { onRecover: (turnId, action) => { recovered.push([turnId, action]); }, failure },
    );
    const button = (label: string) => buttons(container, label)[0];
    return { container, button, recovered };
  };

  const claudeAgent: Harness = { ...codex, id: "claude-code", name: "Claude Code", authState: "needsLogin" };

  test("a sign-in failure names the agent and signs in with one button that sends the turn again", async () => {
    const fixes: unknown[][] = [];
    const failure: FailureActions = {
      agent: () => claudeAgent,
      fix: (cause, input) => cause === "sign_in" ? () => { fixes.push([input.turnId, input.recoveryAction]); } : undefined,
    };
    const { container, button, recovered } = await renderFailure({ errorKind: "claude_signed_out", cause: "sign_in", recoveryAction: "retry" }, failure);
    assert.ok(container.textContent?.includes(m.chat_failure_signed_out({ name: autoDir("Claude Code") })));
    assert.equal(count(container, m.chat_turn_incomplete()), 0);
    const signIn = button(m.harness_setup_login());
    assert.ok(signIn && !signIn.closest("details"), "the sign-in sits outside the error details");
    assert.ok(!button(m.app_retry()), "signing in sends the turn again by itself");
    signIn.click();
    assert.deepEqual(fixes, [["turn-2", "retry"]]);
    assert.deepEqual(recovered, []);
  });

  test("a sign-in failure names the agent it ran on, not the chat's current one", async () => {
    const signedOutCodex: Harness = { ...codex, authState: "needsLogin" };
    const failure: FailureActions = { agent: (input) => input.harness === "codex" ? signedOutCodex : claudeAgent, fix: () => undefined };
    const { container } = await renderFailure({ errorKind: "codex_terminal", cause: "sign_in", recoveryAction: "retry", harness: "codex" }, failure);
    assert.ok(container.textContent?.includes(m.chat_failure_signed_out({ name: autoDir("Codex") })));
  });

  test("a sign-in failure waits for the composer's sign-in while its agent is signed out, and offers Retry once it is not", async () => {
    const input = { errorKind: "codex_terminal", cause: "sign_in", recoveryAction: "retry" };
    const signedOut = await renderFailure(input, { agent: () => claudeAgent, fix: () => undefined });
    assert.ok(!signedOut.button(m.harness_setup_login()));
    assert.ok(!signedOut.button(m.app_retry()));

    const signedInElsewhere = await renderFailure(input, { agent: () => ({ ...claudeAgent, authState: "ready" }), fix: () => undefined });
    const retry = signedInElsewhere.button(m.app_retry());
    assert.ok(retry, "an agent signed in some other way can send the turn again");
    retry.click();
    assert.deepEqual(signedInElsewhere.recovered, [["turn-2", "retry"]]);
  });

  test("an unrecognized failure headlines its error and keeps its recovery outside any details", async () => {
    // A newer server may name a cause this dashboard doesn't know yet.
    for (const cause of [undefined, "new_failure_cause" as FailureCause]) {
      const { container, button, recovered } = await renderFailure({ errorKind: "adapter_error", cause, recoveryAction: "continue" }, undefined, "claude exited mid-turn");
      assert.equal(headlines(container)[0], "claude exited mid-turn");
      assert.equal(container.querySelector("details"), null);
      const resume = button(m.chat_continue());
      assert.ok(resume);
      resume.click();
      assert.deepEqual(recovered, [["turn-2", "continue"]]);
    }

    const { container } = await renderFailure({ errorKind: "adapter_error", recoveryAction: "continue" }, undefined, "claude exited mid-turn\nexit status 137");
    assert.equal(headlines(container)[0], "claude exited mid-turn");
    assert.ok(container.querySelector("details")?.textContent?.includes("exit status 137"));
  });

  test("only the last turn in a row offers recovery, and neither a compaction nor a resolved approval takes a turn's place", async () => {
    const failed = (id: string) => reply([{ id: "turn-recovery", type: "tool", tool: "error", state: { status: "error", error: `${id} failed`, input: { turnId: id, errorKind: "adapter_error", recoveryAction: "continue" } } }], id);
    const responses = [failed("older"), failed("newer")];
    const recovered: string[] = [];
    const container = await renderMessage(responses[1], { responseMessages: responses, onRecover: (turnId) => { recovered.push(turnId); } });
    assert.ok(container.textContent?.includes("older failed"));
    const resume = buttons(container, m.chat_continue());
    assert.equal(resume.length, 1);
    resume[0].click();
    assert.deepEqual(recovered, ["newer"]);

    const compacted: ChatMessage = { id: "compacted", role: "assistant", parts: [{ id: "c", type: "tool", tool: "compacted", state: { status: "completed" } }], createdAt: 1, completedAt: 1 };
    const afterCompaction = await renderMessage(compacted, { responseMessages: [failed("only"), compacted] });
    assert.ok(buttons(afterCompaction, m.chat_continue()).length > 0, "a compaction takes no turn's place");

    const approval: ChatMessage = { id: "approval", role: "assistant", parts: [{ id: "p", type: "prompt", prompt: { kind: "permission", resolved: false, options: [] }, state: { status: "completed" } }], createdAt: 2, completedAt: 2 };
    const afterApproval = await renderMessage(approval, { responseMessages: [failed("only"), approval] });
    assert.ok(buttons(afterApproval, m.chat_continue()).length > 0, "a resolved approval takes no turn's place");
  });

  const openCodeFreeLimit = "Free usage limit reached. Connect a provider or subscribe to OpenCode Go to keep going, or switch models.";

  test("a usage-limited OpenCode turn offers Try again outside the raw error", async () => {
    const { container, button, recovered } = await renderFailure({ errorKind: "opencode_terminal", cause: "usage_limit", recoveryAction: "continue" }, undefined, openCodeFreeLimit);
    assert.ok(container.textContent?.includes(m.chat_session_limit_reached()));
    const tryAgain = button(m.chat_try_again());
    assert.ok(tryAgain && !tryAgain.closest("details"), "Try again sits outside the raw error");
    tryAgain.click();
    assert.deepEqual(recovered, [["turn-2", "continue"]]);
  });

  test("a usage limit recorded before the cause existed still reads as one and recovers", async () => {
    const { container, button, recovered } = await renderFailure({ errorKind: "opencode_terminal", recoveryAction: "continue" }, undefined, openCodeFreeLimit);
    assert.ok(container.textContent?.includes(m.chat_session_limit_reached()));
    button(m.chat_try_again()).click();
    assert.deepEqual(recovered, [["turn-2", "continue"]]);
  });
});

describe("launching a new chat", () => {
  const threadText = () => document.querySelector(".chat-thread")?.textContent ?? "";
  const bodyText = () => document.body.textContent ?? "";

  /** A new chat whose creation and first history read answer when the test says. */
  async function launch() {
    const created = deferred();
    const history = deferred();
    const chat = await renderChat("/projects/p/tasks/new", {
      sessions: [session("other"), session("fresh")],
      routes: {
        "POST /api/chat/sessions": () => created.promise,
        "GET /api/chat/sessions/fresh/messages": () => history.promise,
        "POST /api/chat/sessions/fresh/message": () => ({ ok: true }),
      },
    });
    await composer().type("map the loss landscape");
    await composer().send();
    return { chat, created, history };
  }

  test("a new chat shows the sent message and its setup before the chat exists", async () => {
    const { chat, created, history } = await launch();
    assert.match(threadText(), /map the loss landscape/);
    assert.ok(threadText().includes(m.chat_setting_up_worktree()));
    assert.ok([...document.querySelectorAll('[role="status"]')].some((region) => region.textContent === m.chat_setting_up_worktree()));
    assert.equal(document.querySelector(".chat-loading"), null);

    await created.resolve({ session: session("fresh") });
    assert.equal(location.pathname, "/projects/p/tasks/fresh");
    assert.ok(threadText().includes(m.chat_setting_up_worktree()));
    assert.equal(document.querySelector(".chat-loading"), null);

    await history.resolve({ messages: [], queued: [], activeLeafId: null });
    assert.equal(threadText().split("map the loss landscape").length, 2);
    assert.equal(chat.sent()[0].text, "map the loss landscape");

    // The agent has said nothing yet, so its first turn is still setting up.
    await emit("chat.message", { sessionId: "fresh", message: userMessage("u1", "map the loss landscape") });
    assert.ok(threadText().includes(m.chat_setting_up_worktree()));
    assert.ok(!threadText().includes(m.chat_thinking()));

    await emit("chat.message", { sessionId: "fresh", message: { ...assistantMessage("a1", [{ id: "r1", type: "reasoning", text: "" }], "u1"), completedAt: undefined } });
    assert.ok(!threadText().includes(m.chat_setting_up_worktree()));
  });

  test("a new chat opened while the last one loads starts empty", async () => {
    const { chat, created } = await launch();
    await created.resolve({ session: session("fresh") });
    await chat.navigate("/projects/p/tasks/new");
    assert.doesNotMatch(bodyText(), /map the loss landscape/);
    assert.ok(bodyText().includes(m.chat_panel_what_should_we_research()));
  });

  test("leaving a new chat before it exists ends its launch", async () => {
    const { chat, created } = await launch();
    await chat.navigate("/projects/p/tasks/other");
    await chat.navigate("/projects/p/tasks/new");
    assert.doesNotMatch(bodyText(), /map the loss landscape/);
    await created.resolve({ session: session("fresh") });
    assert.equal(location.pathname, "/projects/p/tasks/new");
    assert.doesNotMatch(bodyText(), /map the loss landscape/);
  });

  test("a chat that cannot be created takes its sent message back to the composer", async () => {
    const { created } = await launch();
    await created.resolve(Response.json({ error: "creation failed" }, { status: 500 }));
    assert.equal(document.querySelector(".chat-thread"), null);
    assert.equal(composer().draft, "map the loss landscape");
  });
});

describe("a chat's checkout", () => {
  test("a chat without a worktree says where its changes land, and a restore is told in the turn", async () => {
    const restored: ChatPart = { id: "worktree-restored", type: "tool", tool: "worktree_restored", state: { status: "completed", input: { head: "exp/lr-sweep", kept: null } } };
    await renderChat("/projects/p/tasks/s", {
      sessions: [session("s", { projectCheckout: true }), session("other")],
      transcripts: { s: [userMessage("u1", "Try a lower learning rate"), assistantMessage("a1", [restored, { id: "answer", type: "text", phase: "final_answer", text: "Lowered it to 3e-4." }], "u1")] },
    });
    assert.ok(find('[role="note"]', m.chat_no_worktree_title()));
    assert.ok(find('[role="status"][data-worktree-restored]', "exp/lr-sweep"));
    assert.ok(find('[data-message-id="a1"]', "Lowered it to 3e-4."));
  });

  test("a chat in its own worktree shows no banner", async () => {
    await renderChat("/projects/p/tasks/s", { sessions: [session("s", { projectCheckout: false })] });
    assert.equal(find('[role="note"]', m.chat_no_worktree_title()), null);
  });
});

describe("a pending plan", () => {
  const plan = (id: string, synthesized = false) => assistantMessage(id, [{
    id: `${id}-plan`, type: "prompt",
    prompt: { kind: "plan", plan: "Inspect the inputs before making changes.", resolved: false, synthesized },
  }], "u1");
  const activeReply = (parentId: string): ChatMessage => ({ ...assistantMessage("working", "Inspecting the inputs.", parentId), completedAt: null });
  const planStrip = () => document.querySelector(".plan-strip") !== null;
  const accept = async () => {
    await act(async () => { find("button", m.plan_strip_accept_plan())!.click(); });
    await settle();
  };
  const answerOf = (init: RequestInit) => JSON.parse(String(init.body)) as { promptId: string; approve: boolean };
  const steer = async (index = 0) => {
    await composer(index).type("Also inspect the metadata");
    await composer(index).send();
  };

  for (const synthesized of [false, true]) {
    for (const started of [false, true]) {
      test(`an older ${synthesized ? "synthesized" : "native"} plan cannot block steering ${started ? "during" : "before"} the next reply`, async () => {
        const messages = [userMessage("u1", "Make a plan"), plan("old", synthesized), userMessage("u2", "Inspect the inputs", "old")];
        if (started) messages.push(activeReply("u2"));
        const chat = await renderChat("/projects/p/tasks/s", {
          sessions: [session("s", { busy: true, planMode: true })],
          harnesses: [steering],
          transcripts: { s: messages },
          routes: { "POST /api/chat/sessions/s/message": () => ({ ok: true }) },
        });
        assert.equal(planStrip(), false);
        await steer();
        assert.equal(chat.sent()[0].mode, "steer");
      });
    }
  }

  test("an obsolete plan cannot block steering in a side chat", async () => {
    const chat = await renderChat(`/projects/p/tasks/parent${pane({ kind: "side", sessionId: "s" })}`, {
      sessions: [session("parent"), session("s", { busy: true, planMode: true })],
      harnesses: [steering],
      transcripts: { s: [userMessage("u1", "Make a plan"), plan("old"), userMessage("u2", "Inspect the inputs", "old"), activeReply("u2")] },
      routes: { "POST /api/chat/sessions/s/message": () => ({ ok: true }) },
    });
    assert.equal(planStrip(), false);
    await steer(1);
    assert.equal(chat.sent()[0].mode, "steer");
  });

  test("a current plan stays pending when a message is only queued, then clears when a new turn arrives", async () => {
    const chat = await renderChat("/projects/p/tasks/s", {
      sessions: [session("s", { busy: true, planMode: true })],
      harnesses: [steering],
      transcripts: { s: [userMessage("u1", "Make a plan"), plan("current")] },
      routes: { "POST /api/chat/sessions/s/message": () => ({ ok: true }) },
    });
    assert.ok(planStrip());
    await emit("chat.queued", { sessionId: "s", items: [{ id: "q1", text: "Wait for the plan" }] });
    assert.ok(planStrip());
    await composer().type("A follow-up while the plan is pending");
    await composer().send();
    assert.equal(chat.sent()[0].mode, undefined);

    await emit("chat.message", { sessionId: "s", message: userMessage("u2", "Inspect the inputs", "current") });
    await emit("chat.message", { sessionId: "s", message: activeReply("u2") });
    assert.equal(planStrip(), false);
    await steer();
    assert.equal(chat.sent()[1].mode, "steer");
  });

  for (const synthesized of [false, true]) {
    for (const outcome of ["success", "exit failure", "request failure"]) {
      test(`a ${synthesized ? "synthesized" : "native"} plan stays actionable through shell ${outcome}`, async () => {
        const pending = deferred();
        const current = plan("current", synthesized);
        const messages = [userMessage("u1", "Make a plan"), current];
        const shell: ChatMessage = {
          id: "shell", role: "user", parentId: "current", createdAt: 4,
          parts: [{ id: "p0", type: "tool", tool: SHELL_TOOL, state: {
            status: outcome === "success" ? "completed" : "error",
            input: { command: "git status", exitCode: outcome === "success" ? 0 : 1 },
            output: "Shell command finished.",
          } }],
        };
        const chat = await renderChat("/projects/p/tasks/s", {
          transcripts: { s: messages },
          routes: {
            "POST /api/chat/sessions/s/shell": () => pending.promise,
            "POST /api/chat/sessions/s/respond": (init) => {
              const answer = answerOf(init);
              assert.equal(answer.promptId, "current-plan");
              assert.equal(answer.approve, true);
              current.parts[0].prompt = { ...current.parts[0].prompt!, resolved: true, approved: true };
              return { ok: true };
            },
          },
        });
        const assertApproval = () => {
          assert.ok(find("button", m.plan_strip_accept_plan()));
          assert.ok(find("button", m.plan_strip_reject()));
        };
        await composer().type("!git status");
        await composer().send();
        assert.deepEqual(sentTo(chat, "/shell").map(({ body }) => body), [{ command: "git status" }]);
        assertApproval();
        if (outcome === "request failure") {
          await pending.resolve(refused("Shell unavailable"));
          assert.ok(document.body.textContent?.includes("Shell unavailable"));
        } else {
          messages.push(shell);
          await pending.resolve({ message: shell });
          assertApproval();
          await chat.navigate("/projects/p/tasks/new");
          await chat.navigate("/projects/p/tasks/s");
        }
        assertApproval();
        await accept();
        assert.equal(sentTo(chat, "/respond").length, 1);
        assert.equal(planStrip(), false);
      });
    }
  }

  for (const synthesized of [false, true]) {
    test(`accepting a ${synthesized ? "synthesized" : "native"} plan cannot uncover an older approval box`, async () => {
      let current: ChatMessage = { ...plan("current", synthesized), parentId: "u2" };
      let messages = [userMessage("u1", "Make a plan"), plan("old"), userMessage("u2", "Refine the plan", "old"), current];
      const sessions = [session("s", { planMode: true })];
      const chat = await renderChat("/projects/p/tasks/s", {
        sessions,
        harnesses: [steering],
        routes: {
          "GET /api/chat/sessions/s/messages": () => ({ messages, queued: [], activeLeafId: messages.at(-1)?.id ?? null }),
          "POST /api/chat/sessions/s/respond": (init) => {
            const answer = answerOf(init);
            assert.equal(answer.promptId, "current-plan");
            assert.equal(answer.approve, true);
            current = { ...current, parts: current.parts.map((part) => ({ ...part, prompt: { ...part.prompt!, resolved: true, approved: true } })) };
            messages = [...messages.slice(0, -1), current];
            sessions[0] = { ...sessions[0], planMode: false, busy: true };
            return { ok: true };
          },
          "POST /api/chat/sessions/s/message": () => ({ ok: true }),
        },
      });
      await accept();
      assert.equal(sentTo(chat, "/respond").length, 1);
      assert.equal(planStrip(), false);
      assert.equal(messages[1].parts[0].prompt?.resolved, false);
      await emit("chat.message", { sessionId: "s", message: current });
      assert.equal(planStrip(), false);

      const implementation = userMessage("u3", "Implement the plan.", "current");
      const working = activeReply("u3");
      messages = [...messages, implementation, working];
      await emit("chat.session", { session: sessions[0] });
      await emit("chat.message", { sessionId: "s", message: implementation });
      await emit("chat.message", { sessionId: "s", message: working });
      await chat.navigate("/projects/p/tasks/new");
      await chat.navigate("/projects/p/tasks/s");
      assert.equal(planStrip(), false);
      await steer();
      assert.equal(chat.sent()[0].mode, "steer");
    });
  }

  test("a failed plan acceptance keeps the current approval box available", async () => {
    const chat = await renderChat("/projects/p/tasks/s", {
      transcripts: { s: [userMessage("u1", "Make a plan"), plan("current")] },
      routes: { "POST /api/chat/sessions/s/respond": () => refused("Plan acceptance failed") },
    });
    await accept();
    assert.equal(sentTo(chat, "/respond").length, 1);
    assert.ok(planStrip());
    assert.ok(document.body.textContent?.includes("Plan acceptance failed"));
  });
});
