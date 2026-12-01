import assert from "node:assert/strict";
import { afterEach, describe, test } from "node:test";
import { act } from "react";
import type { ChatSession } from "../src/api.ts";
import { m } from "../src/paraglide/messages.js";
import { deferred, renderChat, session, userMessage } from "./chat.ts";
import { click, find, renderApp, serveApp, settle, streams, type MockEventSource, type RouteHandler } from "./render.ts";

// happy-dom lays nothing out; the rail draws only the rows that fit its height.
for (const size of ["clientHeight", "clientWidth", "offsetHeight", "offsetWidth"] as const) {
  Object.defineProperty(HTMLElement.prototype, size, { configurable: true, get: () => 800 });
}

const timeout = 20_000;

const chat = (id: string, updatedAt: number, archived = false) => ({
  id, projectId: "p", harness: "codex", title: `Chat ${id}`, model: null, serviceTier: null, permissionMode: null, planMode: false,
  reasoningLevel: null, archived, busy: false, createdAt: updatedAt, updatedAt,
});
type Chat = ReturnType<typeof chat>;
type List = "inbox" | "done";
interface Totals { active: number; archived: number }

afterEach(() => localStorage.clear());

async function openInbox() {
  localStorage.setItem("sidebar-grouping", "inbox");
  localStorage.setItem("sidebar-inbox-collapsed", JSON.stringify(["done"]));
  await renderApp("/projects/p/settings/settings");
}

const rail = () => [...document.querySelectorAll<HTMLElement>(".session-rail [data-rail-key]")].map((row) => row.dataset.railKey ?? "");
const chatRows = () => rail().filter((key) => !key.startsWith("section:"));
const doneHeader = () => {
  const header = [...document.querySelectorAll<HTMLElement>(".session-rail button[aria-expanded]")].find((button) => button.textContent?.startsWith(m.chat_inbox_done()));
  assert.ok(header, "the rail has a Done section");
  return header;
};
const doneCount = () => doneHeader().textContent ?? "";
const hoverDone = async () => {
  await act(async () => { doneHeader().dispatchEvent(new PointerEvent("pointerover", { bubbles: true })); });
  await settle();
};
const openDone = () => click(doneHeader());
/** Presses chat `id`'s Done button, without waiting for its request. */
const markDone = (id: string) => act(async () => { document.querySelector<HTMLElement>(`.session-rail [data-rail-key="${id}"] .session-done-btn`)!.click(); });
const sendOn = (stream: MockEventSource | undefined, name: string, data: unknown) => {
  assert.ok(stream, "the page opened an event stream");
  return act(async () => { stream.dispatchEvent(new MessageEvent(name, { data: JSON.stringify(data) })); });
};
const send = (name: string, data: unknown) => sendOn(streams[0], name, data);
const card = (row: Chat, atWork = false) => ({ sessionId: row.id, session: row, atWork });

/** A reply the test sends later; `release` is unset until the request arrives. */
function later<T>() {
  const gate: { release?: () => Promise<void> } = {};
  const hold = (value: () => T) => new Promise<T>((resolve) => { gate.release = () => act(async () => { resolve(value()); }); });
  return { gate, hold };
}

describe("inbox and Done", () => {
  /**
   * Serves the sidebar's lists from `chats`; `totals: false` answers as a server too old to count both sections.
   * `hold(list, later)` can delay a page's answer, which is read when the request arrives.
   */
  function serve(chats: Chat[], { totals = true, patch, hold, pageSize = 50 }: {
    totals?: boolean;
    patch?: (row: Chat, body: Partial<Chat>) => unknown;
    hold?: (list: List, later: boolean) => Promise<unknown> | undefined;
    pageSize?: number;
  } = {}) {
    const reads: List[] = [];
    const count = (archived: boolean) => chats.filter((row) => row.archived === archived).length;
    const counted = (): Totals => ({ active: count(false), archived: count(true) });
    serveApp({
      "GET /api/projects": () => ({ projects: [{ id: "p", name: "Project", createdAt: Date.now() }] }),
      "GET /api/chat/sessions": (_, url) => {
        const params = new URL(url, location.origin).searchParams;
        if (params.get("scope") !== "sidebar") return chats.filter((row) => row.projectId === params.get("projectId"));
        const list: List = params.get("archived") === "true" ? "done" : "inbox";
        reads.push(list);
        const listed = chats.filter((row) => row.archived === (list === "done")).sort((a, b) => b.updatedAt - a.updatedAt);
        const before = Number(params.get("beforeUpdatedAt") ?? Infinity);
        const sessions = listed.filter((row) => row.updatedAt < before).slice(0, pageSize);
        const last = sessions.at(-1);
        const next = last && listed.length > listed.indexOf(last) + 1 ? { updatedAt: last.updatedAt, id: last.id } : null;
        const page = { sessions, next, total: listed.length, ...(totals ? { totals: counted() } : {}) };
        const held = hold?.(list, params.has("beforeId"));
        return held ? held.then(() => page) : page;
      },
      ...Object.fromEntries(chats.map((row) => [`PATCH /api/chat/sessions/${row.id}`, (init: RequestInit) => {
        const body = JSON.parse(String(init.body)) as Partial<Chat>;
        return patch?.(row, body) ?? { session: Object.assign(row, body) };
      }])),
    });
    return { reads, totals: counted };
  }
  const doneReads = (reads: List[]) => reads.filter((list) => list === "done").length;

  /** The events a server sends when a chat is marked done somewhere else. */
  async function markedDoneElsewhere(row: Chat, totals: () => Totals) {
    row.archived = true;
    await send("chat.session", { session: row });
    await send("chat.sidebar", { cards: [card(row)], totals: totals() });
    await settle();
  }

  /** A Done the server answers only once the test calls the gate's `release`. */
  const heldDone = () => {
    const { gate, hold } = later<unknown>();
    return { gate, patch: (row: Chat, body: Partial<Chat>) => hold(() => ({ session: Object.assign(row, body) })) };
  };
  const refusedDone = () => {
    const { gate, hold } = later<unknown>();
    return { gate, patch: () => hold(() => Response.json({ error: "The chat is gone." }, { status: 404 })) };
  };

  test("Done reads its chats only once hovered, and counts them from the inbox's answer", { timeout }, async () => {
    const { reads } = serve([chat("a", 3), chat("b", 2), chat("old", 1, true)]);
    await openInbox();
    assert.deepEqual(reads, ["inbox"]);
    assert.ok(doneCount().includes("1"), "Done counts the chat it holds");

    await hoverDone();
    assert.deepEqual(reads, ["inbox", "done"]);
  });

  test("a chat marked done elsewhere moves on the server's card, without re-reading either list", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2), chat("old", 1, true)];
    const { reads, totals } = serve(chats);
    await openInbox();
    await markedDoneElsewhere(chats[0], totals);
    assert.ok(!rail().includes("a"));
    assert.ok(doneCount().includes("2"));

    await openDone();
    assert.deepEqual(chatRows(), ["b", "a", "old"]);
    assert.deepEqual(reads, ["inbox", "done"]);
  });

  test("an older server, which sends no cards, still has the lists re-read when a chat changes", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2), chat("old", 1, true)];
    const { reads } = serve(chats, { totals: false });
    await openInbox();
    assert.deepEqual([...reads].sort(), ["done", "inbox"], "Done is read for its count");

    chats[0].archived = true;
    await send("chat.busy", { sessionId: "a", busy: false });
    await settle();
    assert.ok(!rail().includes("a"));
    assert.deepEqual([...reads].sort(), ["done", "done", "inbox", "inbox"]);
  });

  test("a card read before a Done click lands does not put the chat back in the inbox", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2)];
    const done = heldDone();
    const { totals } = serve(chats, { patch: done.patch });
    await openInbox();
    const stale = { ...chats[0] };
    await markDone("a");
    await settle();
    assert.ok(!rail().includes("a"));

    await send("chat.sidebar", { cards: [card(stale)], totals: totals() });
    await settle();
    assert.ok(!rail().includes("a"), "the card from before the click keeps it in Done");
    assert.ok(doneCount().includes("1"));

    await done.gate.release?.();
    await settle();
    await markedDoneElsewhere(chats[0], totals);
    assert.ok(!rail().includes("a"));
  });

  test("a list read that started before a card does not undo it", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2)];
    const { gate, hold } = later<void>();
    const { totals } = serve(chats, { hold: (list) => list === "inbox" && !gate.release ? hold(() => {}) : undefined });
    await openInbox();
    await markedDoneElsewhere(chats[0], totals);
    await gate.release?.();
    await settle();
    assert.deepEqual(chatRows(), ["b"]);
    assert.ok(doneCount().includes("1"));
  });

  test("a refused Done puts back only its own chat", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2), chat("c", 1)];
    const refused = refusedDone();
    serve(chats, { patch: (row, body) => row.id === "a" ? refused.patch() : { session: Object.assign(row, body) } });
    await openInbox();
    await markDone("a");
    await markDone("b");
    await refused.gate.release?.();
    await settle();
    assert.deepEqual(chatRows(), ["a", "c"]);
    assert.ok(doneCount().includes("1"));
  });

  test("Done counts a move in flight until a card shows it", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2), chat("c", 1)];
    const done = heldDone();
    const { totals } = serve(chats, { patch: done.patch });
    await openInbox();
    const before = totals();
    await markDone("a");
    await send("chat.sidebar", { cards: [card({ ...chats[1], title: "Renamed" })], totals: before });
    await settle();
    assert.ok(doneCount().includes("1"), "a card read before the move still counts it");

    chats[0].archived = true;
    await send("chat.sidebar", { cards: [card(chats[0])], totals: totals() });
    await settle();
    assert.ok(doneCount().includes("1"), "the move's own card is not counted twice");
    await done.gate.release?.();
    await settle();
    assert.ok(doneCount().includes("1"));
  });

  for (const [after, step] of [
    ["a card", (chats: Chat[], totals: () => Totals) => markedDoneElsewhere(chats[0], totals)],
    ["a Done click", async () => { await markDone("a"); await settle(); }],
    ["a busy change", async () => { await send("chat.busy", { sessionId: "old", busy: false }); await settle(); }],
  ] as const) {
    test(`Done read before a resync is read again when opened, even after ${after}`, { timeout }, async () => {
      const chats = [chat("a", 3), chat("b", 2), chat("old", 1, true)];
      const { reads, totals } = serve(chats);
      await openInbox();
      await hoverDone();
      await send("resync.required", {});
      await settle();
      await step(chats, totals);

      const before = doneReads(reads);
      await openDone();
      assert.equal(doneReads(reads), before + 1);
    });
  }

  test("a card that lands while the next page loads stays applied to the pages before it", { timeout }, async () => {
    const chats = [chat("a", 4), chat("b", 3), chat("c", 2), chat("d", 1)];
    const { gate, hold } = later<void>();
    const { totals } = serve(chats, { pageSize: 2, hold: (list, next) => list === "inbox" && next && !gate.release ? hold(() => {}) : undefined });
    await openInbox();
    assert.ok(gate.release, "the rail asks for the next page");
    await markedDoneElsewhere(chats[0], totals);
    await gate.release();
    await settle();
    assert.deepEqual(chatRows(), ["b", "c", "d"]);
  });

  test("a chat past the loaded pages joins Working once it starts work", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2), chat("old", 1)];
    serve(chats, { pageSize: 2, hold: (_, next) => next ? new Promise(() => {}) : undefined });
    await openInbox();
    assert.ok(!rail().includes("old"));
    await send("chat.sidebar", { cards: [card({ ...chats[2], busy: true }, true)], totals: { active: 3, archived: 0 } });
    await settle();
    assert.ok(rail().includes("old"));
  });

  test("a refused Done keeps a newer card's changes to that chat", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2)];
    const refused = refusedDone();
    const { totals } = serve(chats, { patch: refused.patch });
    await openInbox();
    await markDone("a");
    chats[0].title = "Renamed";
    await send("chat.sidebar", { cards: [card(chats[0])], totals: totals() });
    await refused.gate.release?.();
    await settle();
    assert.ok(document.querySelector(`.session-rail [data-rail-key="a"]`)?.textContent?.includes("Renamed"));
  });

  test("a chat restored into the loaded range shows after the row that ended the page has left", { timeout }, async () => {
    const chats = [chat("a", 5), chat("b", 4), chat("c", 2), chat("r", 4.5, true)];
    const { totals } = serve(chats, { pageSize: 2, hold: (_, next) => next ? new Promise(() => {}) : undefined });
    await openInbox();
    await markedDoneElsewhere(chats[1], totals);
    chats[3].archived = false;
    await send("chat.sidebar", { cards: [card(chats[3])], totals: totals() });
    await settle();
    assert.deepEqual(chatRows().slice(0, 2), ["a", "r"]);
  });

  test("two moves in flight shown in one card batch are counted once", { timeout }, async () => {
    const chats = [chat("a", 3), chat("b", 2), chat("c", 1)];
    const lands: (() => void)[] = [];
    const { totals } = serve(chats, { patch: (row, body) => new Promise((resolve) => { lands.push(() => resolve({ session: Object.assign(row, body) })); }) });
    await openInbox();
    for (const id of ["a", "b"]) {
      await markDone(id);
      await settle();
    }
    const countedTwo = () => doneCount().includes("2") && !doneCount().includes("3");
    assert.ok(doneCount().includes("2"));

    chats[0].archived = true;
    chats[1].archived = true;
    await send("chat.sidebar", { cards: chats.slice(0, 2).map((row) => card(row)), totals: totals() });
    await settle();
    assert.ok(countedTwo());
    for (const land of lands) await act(async () => { land(); });
    await settle();
    assert.ok(countedTwo());
  });
});

describe("chats on other machines", () => {
  const gateway = "/_orx/workspaces/s1";
  const remoteKey = "s1\u0000r";
  const remoteRow = () => {
    const row = document.querySelector<HTMLElement>(`[data-machine="local"] .session-rail [data-rail-key="${remoteKey}"]`);
    assert.ok(row, "gpu-box's chat is in this computer's inbox");
    return row;
  };
  const remoteStream = () => streams.find((stream) => stream.url.startsWith(gateway));
  const unread = () => remoteRow().querySelector(".text-title-unread");
  /** The card's visible text, without its tooltips. */
  const shownText = () => {
    const shown = remoteRow().cloneNode(true) as HTMLElement;
    for (const tooltip of shown.querySelectorAll("[popover]")) tooltip.remove();
    return shown.textContent ?? "";
  };

  /** Serves this computer with chat "a" and one connected machine, gpu-box, with chat "r"; `remoteUi` is gpu-box's settings and `remoteChat` what it says of "r". */
  function serveTwoMachines({ remoteUi = {}, session: sessionFields = {}, remoteChat = { busy: true } }: {
    remoteUi?: Record<string, unknown>;
    session?: Record<string, unknown>;
    remoteChat?: Partial<Chat>;
  } = {}) {
    const session = {
      id: "s1", host: "gpu-box", user: null, status: "connected", version: "test", buildId: null, dashboardProtocol: 9, gatewayUrl: gateway,
      error: null, repairCommand: null, installPaths: null, uiPreferences: { theme: null, locale: null }, canStartNewHost: false, updateAvailable: false,
      ...sessionFields,
    };
    const page = (sessions: Chat[]) => ({ sessions, next: null, total: sessions.length, totals: { active: sessions.length, archived: 0 } });
    const sidebar = (sessions: Chat[]) => (url: string) => new URL(url, location.origin).searchParams.get("archived") === "true" ? page([]) : page(sessions);
    const saved: unknown[] = [];
    const reads: string[] = [];
    serveApp({
      "GET /api/projects": () => ({ projects: [{ id: "p", name: "Project", createdAt: Date.now() }] }),
      "GET /api/chat/sessions": (_, url) => sidebar([chat("a", 3)])(url),
      "GET /api/remote/sessions": () => ({ sessions: [session] }),
      "GET /api/remote/hosts": () => ({ hosts: [{ host: "gpu-box" }] }),
      [`GET ${gateway}/api/projects`]: () => ({ projects: [{ id: "rp", name: "Sweep", createdAt: Date.now() }] }),
      [`GET ${gateway}/api/chat/sessions`]: (_, url) => {
        reads.push(url);
        return sidebar([{ ...chat("r", 2), projectId: "rp", ...remoteChat }])(url);
      },
      [`GET ${gateway}/api/chat/shown-runs`]: () => ({ runs: [], failedSessions: [] }),
      [`GET ${gateway}/api/settings/ui-state`]: () => ({ onboardingCompleted: true, ...remoteUi }),
      [`POST ${gateway}/api/settings/ui-state`]: (init) => {
        const body = JSON.parse(String(init.body)) as Record<string, unknown>;
        saved.push(body);
        return Object.assign(remoteUi, body);
      },
      [`GET ${gateway}/_orx/runtime`]: () => ({ kind: "ssh", version: "test", buildChannel: "stable", session }),
    });
    return { saved, reads };
  }

  /** Opens Connect to remote from the machine switcher, then gpu-box's icon picker. */
  async function openMachineIconPicker() {
    await click(document.querySelector<HTMLElement>('[data-machine="local"] [data-machine-switcher]'));
    await click(find('[role="menuitem"]', m.remote_dialog_title()));
    await click(document.querySelector<HTMLElement>(`[role="dialog"] button[aria-label="${m.icon_change()}"]`));
  }

  test("a connected machine's chats list in this computer's inbox, stay live, and open on their machine", { timeout }, async () => {
    serveTwoMachines();
    await openInbox();
    assert.deepEqual(chatRows().sort(), ["a", remoteKey].sort());
    assert.ok(remoteRow().textContent?.includes("gpu-box"), "the card names the machine its chat is on");
    assert.ok(!unread());

    assert.ok(remoteStream(), "the remote machine's events stream while it is hidden");
    await sendOn(remoteStream(), "chat.busy", { sessionId: "r", busy: false });
    await settle();
    assert.ok(unread(), "a reply that finished on the remote reads as unread");

    await click(remoteRow().querySelector<HTMLElement>(".session-row"));
    assert.equal(document.querySelector<HTMLElement>('[data-machine="s1"]')?.hidden, false);
    assert.equal(document.querySelector<HTMLElement>('[data-machine="local"]')?.hidden, true);
  });

  test("a reply that finished while a machine's events were cut off reads as unread once its lists are read again", { timeout }, async () => {
    const remoteChat = { busy: true };
    serveTwoMachines({ remoteChat });
    await openInbox();
    assert.ok(!unread());

    remoteChat.busy = false;
    await sendOn(remoteStream(), "resync.required", {});
    await settle();
    assert.ok(unread());
  });

  test("a disconnected machine offers Reconnect without reading through its gateway", { timeout }, async () => {
    const { reads } = serveTwoMachines({ session: { status: "disconnected" } });
    await openInbox();
    const reconnect = [...document.querySelectorAll('[data-machine="local"] .session-rail button')].find((button) => button.textContent === "Reconnect");
    assert.ok(reconnect, "the machine's row offers to reconnect");
    await hoverDone();
    assert.equal(reads.length, 0, "nothing is read through a gateway that isn't connected");
    assert.equal(document.querySelector(`[data-machine="local"] .session-rail [data-rail-key="${remoteKey}"]`), null);
  });

  test("a machine's icon stands in for its name on its chats' cards", { timeout }, async () => {
    serveTwoMachines({ remoteUi: { machineIcon: { emoji: "🛰️", color: "blue" } } });
    await openInbox();
    assert.ok(remoteRow().textContent?.includes("🛰️"));
    assert.ok(!shownText().includes("gpu-box"), "the icon replaces the host's name");
    assert.ok(remoteRow().querySelector(".session-row")?.getAttribute("aria-label")?.includes("gpu-box"), "the card still names its machine");
  });

  test("a machine's icon is chosen in Connect to remote and saved on the machine", { timeout }, async () => {
    const { saved } = serveTwoMachines({ remoteUi: { machineIcon: null } });
    await openInbox();
    await openMachineIconPicker();
    await click(document.querySelector<HTMLElement>(`[role="radio"][aria-label="${m.icon_glyph_lab()}"]`));
    assert.deepEqual(saved, [{ machineIcon: { glyph: "flask-conical" } }], "the pick is saved to gpu-box's own settings");
    assert.ok(!shownText().includes("gpu-box"), "its cards show the icon in place of the name");
  });

  test("a machine too old to keep an icon offers its update in the picker", { timeout }, async () => {
    serveTwoMachines({ session: { updateAvailable: true } });
    await openInbox();
    await openMachineIconPicker();
    assert.ok(find("p", m.remote_icon_needs_update({ host: "gpu-box" }).slice(0, 10)), "it says why there are no icons");
    assert.ok(find("button", m.remote_update()), "with the update that adds them");
  });
});

describe("route preloading", () => {
  const rowFor = (title: string) => {
    const row = [...document.querySelectorAll<HTMLElement>(".session-row")].find((el) => el.textContent?.includes(title));
    assert.ok(row, `sidebar row for ${title}`);
    return row;
  };

  function withSidebar(sessions: ChatSession[], routes: Record<string, RouteHandler> = {}) {
    return {
      sessions,
      routes: {
        "GET /api/chat/sessions": (_init: RequestInit, url: string) => {
          const params = new URL(url, location.origin).searchParams;
          if (params.get("scope") === "sidebar") {
            const archived = params.get("archived") === "true";
            const listed = sessions.filter((row) => row.archived === archived);
            return {
              sessions: listed,
              next: null,
              total: listed.length,
              totals: { active: sessions.filter((r) => !r.archived).length, archived: sessions.filter((r) => r.archived).length },
            };
          }
          return { sessions: sessions.filter((row) => row.projectId === params.get("projectId")) };
        },
        ...routes,
      },
    };
  }

  test("switching chats holds the previous chat during a fast load instead of flashing a skeleton", async (t) => {
    const secondHistory = deferred();
    await renderChat("/projects/p/tasks/first", {
      ...withSidebar([session("first"), session("second")], {
        "GET /api/chat/sessions/second/messages": () => secondHistory.promise,
      }),
      transcripts: { first: [userMessage("u1", "first thread")] },
    });
    assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /first thread/);

    t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
    await click(rowFor("Chat second"));
    await act(async () => { t.mock.timers.tick(499); });
    await settle();
    // Still under defaultPendingMs (500ms): keep the previous conversation visible with no skeleton flash.
    assert.equal(document.querySelector(".chat-loading"), null);
    assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /first thread/);

    await secondHistory.resolve({ messages: [userMessage("u2", "second thread")], queued: [], activeLeafId: "u2" });
    assert.equal(location.pathname, "/projects/p/tasks/second");
    assert.equal(document.querySelector(".chat-loading"), null);
    assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /second thread/);
  });

  test("hovering a sidebar chat preloads its transcript so clicking opens immediately without a second fetch", async () => {
    let reads = 0;
    await renderChat("/projects/p/tasks/first", {
      ...withSidebar([session("first"), session("second")], {
        "GET /api/chat/sessions/second/messages": () => {
          reads++;
          return { messages: [userMessage("u2", "preloaded thread")], queued: [], activeLeafId: "u2" };
        },
      }),
      transcripts: { first: [userMessage("u1", "first thread")] },
    });

    await act(async () => {
      rowFor("Chat second").dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    });
    await settle();
    assert.equal(reads, 1);

    await click(rowFor("Chat second"));
    assert.equal(location.pathname, "/projects/p/tasks/second");
    assert.equal(document.querySelector(".chat-loading"), null);
    assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /preloaded thread/);
    assert.equal(reads, 1);
  });

  test("a chat switch that takes longer than pendingMs shows the in-pane skeleton instead of a full-page spinner", async (t) => {
    const slow = deferred();
    await renderChat("/projects/p/tasks/first", {
      ...withSidebar([session("first"), session("second")], {
        "GET /api/chat/sessions/second/messages": () => slow.promise,
      }),
      transcripts: { first: [userMessage("u1", "first thread")] },
    });

    t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
    await click(rowFor("Chat second"));
    await act(async () => { t.mock.timers.tick(499); });
    await settle();
    assert.equal(document.querySelector(".chat-loading"), null);

    await act(async () => { t.mock.timers.tick(1); });
    await settle();
    assert.ok(document.querySelector(".chat-pane .chat-loading"), "in-pane skeleton appears after pendingMs");
    assert.ok(document.querySelector(".session-rail"), "sidebar stays mounted while chat loads");

    await slow.resolve({ messages: [userMessage("u2", "slow thread")], queued: [], activeLeafId: "u2" });
    await act(async () => { t.mock.timers.tick(250); });
    await settle();
    assert.equal(document.querySelector(".chat-loading"), null);
    assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /slow thread/);
  });

  test("a failed chat load on switch still opens the chat and reports the error with Retry", async () => {
    await renderChat("/projects/p/tasks/first", {
      ...withSidebar([session("first"), session("broken")], {
        "GET /api/chat/sessions/broken/messages": () => Response.json({ error: "transcript unreadable" }, { status: 500 }),
      }),
      transcripts: { first: [userMessage("u1", "first thread")] },
    });

    await click(rowFor("Chat broken"));
    assert.equal(location.pathname, "/projects/p/tasks/broken");
    assert.match(document.querySelector('[role="alert"]')?.textContent ?? "", /transcript unreadable/);
    assert.ok(find("button", m.app_retry()));
  });

  test("hovering Settings and its tabs preloads their route data before click", async () => {
    let defaultsReads = 0;
    await renderChat("/projects/p/tasks/first", {
      ...withSidebar([session("first")], {
        "GET /api/settings/projects": () => {
          defaultsReads++;
          return { githubForNewProjects: false, ghInstalled: true, githubAuthenticated: false };
        },
      }),
      transcripts: { first: [userMessage("u1", "first thread")] },
    });

    const settingsButton = document.querySelector<HTMLElement>(`button[aria-label="${m.settings_page_settings()}"]`);
    await click(settingsButton);
    assert.equal(defaultsReads, 0);

    const integrationsTab = find('[role="tab"]', m.settings_page_integrations());
    assert.ok(integrationsTab, "Integrations tab is visible");
    await act(async () => {
      integrationsTab.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    });
    await settle();
    assert.equal(defaultsReads, 1);

    await click(integrationsTab);
    assert.equal(location.pathname, "/projects/p/settings/integrations");
    assert.equal(document.querySelector('[aria-busy="true"]'), null);
  });
});
