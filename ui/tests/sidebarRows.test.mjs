import assert from "node:assert/strict";
import test from "node:test";
import { act } from "react";
import { m } from "../src/paraglide/messages.js";
import { find, renderApp, serveApp, settle, streams } from "./render.mjs";

// happy-dom lays nothing out; the rail draws only the rows that fit its height.
for (const size of ["clientHeight", "clientWidth", "offsetHeight", "offsetWidth"]) {
  Object.defineProperty(HTMLElement.prototype, size, { configurable: true, get: () => 800 });
}

const chat = (id, updatedAt, archived = false) => ({
  id, projectId: "p", harness: "codex", title: `Chat ${id}`, model: null, serviceTier: null, permissionMode: null, planMode: false,
  reasoningLevel: null, archived, busy: false, createdAt: updatedAt, updatedAt,
});

/**
 * Serves the sidebar's lists from `chats`; `totals: false` answers as a server too old to count both sections.
 * `hold(list, later)` can delay a page's answer, which is read when the request arrives.
 */
function serve(chats, { totals = true, patch, hold, pageSize = 50 } = {}) {
  const reads = [];
  const count = (archived) => chats.filter((row) => row.archived === archived).length;
  serveApp({
    "GET /api/projects": () => ({ projects: [{ id: "p", name: "Project", createdAt: Date.now() }] }),
    "GET /api/chat/sessions": (_, url) => {
      const params = new URL(url, location.origin).searchParams;
      if (params.get("scope") !== "sidebar") return chats.filter((row) => row.projectId === params.get("projectId"));
      const archived = params.get("archived") === "true";
      reads.push(archived ? "done" : "inbox");
      const listed = chats.filter((row) => row.archived === archived).sort((a, b) => b.updatedAt - a.updatedAt);
      const before = Number(params.get("beforeUpdatedAt") ?? Infinity);
      const sessions = listed.filter((row) => row.updatedAt < before).slice(0, pageSize);
      const next = listed.length > listed.indexOf(sessions.at(-1)) + 1 ? { updatedAt: sessions.at(-1).updatedAt, id: sessions.at(-1).id } : null;
      const page = { sessions, next, total: listed.length, ...totals && { totals: { active: count(false), archived: count(true) } } };
      const held = hold?.(archived ? "done" : "inbox", params.has("beforeId"));
      return held ? held.then(() => page) : page;
    },
    ...Object.fromEntries(chats.map((row) => [`PATCH /api/chat/sessions/${row.id}`, (init) => patch?.(row, JSON.parse(init.body)) ?? { session: Object.assign(row, JSON.parse(init.body)) }])),
  });
  return { reads, totals: () => ({ active: count(false), archived: count(true) }) };
}

async function openInbox() {
  localStorage.setItem("sidebar-grouping", "inbox");
  localStorage.setItem("sidebar-inbox-collapsed", JSON.stringify(["done"]));
  await renderApp("/projects/p/settings/settings");
}

const rail = () => [...document.querySelectorAll(".session-rail [data-rail-key]")].map((row) => row.dataset.railKey);
const doneHeader = () => [...document.querySelectorAll(".session-rail button[aria-expanded]")].find((button) => button.textContent.startsWith(m.chat_inbox_done()));
const send = (name, data) => act(async () => streams[0].dispatchEvent(new MessageEvent(name, { data: JSON.stringify(data) })));

/** The events a server sends when a chat is marked done somewhere else. */
async function markedDoneElsewhere(row, totals) {
  row.archived = true;
  await send("chat.session", { session: row });
  await send("chat.sidebar", { cards: [{ sessionId: row.id, session: row, atWork: false }], totals: totals() });
  await settle();
}

test("Done reads its chats only once hovered, and counts them from the inbox's answer", { timeout: 20_000 }, async () => {
  const { reads } = serve([chat("a", 3), chat("b", 2), chat("old", 1, true)]);
  try {
    await openInbox();
    assert.deepEqual(reads, ["inbox"]);
    assert.ok(doneHeader().textContent.includes("1"), "Done counts the chat it holds");

    await act(async () => doneHeader().dispatchEvent(new PointerEvent("pointerover", { bubbles: true })));
    await settle();
    assert.deepEqual(reads, ["inbox", "done"]);
  } finally {
    localStorage.clear();
  }
});

test("a chat marked done elsewhere moves on the server's card, without re-reading either list", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2), chat("old", 1, true)];
  const { reads, totals } = serve(chats);
  try {
    await openInbox();
    await markedDoneElsewhere(chats[0], totals);
    assert.ok(!rail().includes("a"));
    assert.ok(doneHeader().textContent.includes("2"));

    await act(async () => doneHeader().click());
    await settle();
    assert.deepEqual(rail().filter((key) => !key.startsWith("section:")), ["b", "a", "old"]);
    assert.deepEqual(reads, ["inbox", "done"]);
  } finally {
    localStorage.clear();
  }
});

test("an older server, which sends no cards, still has the lists re-read when a chat changes", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2), chat("old", 1, true)];
  const { reads } = serve(chats, { totals: false });
  try {
    await openInbox();
    assert.deepEqual(reads.toSorted(), ["done", "inbox"], "Done is read for its count");

    chats[0].archived = true;
    await send("chat.busy", { sessionId: "a", busy: false });
    await settle();
    assert.ok(!rail().includes("a"));
    assert.deepEqual(reads.toSorted(), ["done", "done", "inbox", "inbox"]);
  } finally {
    localStorage.clear();
  }
});

test("a card read before a Done click lands does not put the chat back in the inbox", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2)];
  let land;
  const { totals } = serve(chats, { patch: (row, body) => new Promise((resolve) => { land = () => resolve({ session: Object.assign(row, body) }); }) });
  try {
    await openInbox();
    const stale = { ...chats[0] };
    await act(async () => document.querySelector(`.session-rail [data-rail-key="a"] .session-done-btn`).click());
    await settle();
    assert.ok(!rail().includes("a"));

    await send("chat.sidebar", { cards: [{ sessionId: "a", session: stale, atWork: false }], totals: totals() });
    await settle();
    assert.ok(!rail().includes("a"), "the card from before the click keeps it in Done");
    assert.ok(doneHeader().textContent.includes("1"));

    await act(async () => land());
    await settle();
    await markedDoneElsewhere(chats[0], totals);
    assert.ok(!rail().includes("a"));
  } finally {
    localStorage.clear();
  }
});

test("a list read that started before a card does not undo it", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2)];
  let release;
  const { totals } = serve(chats, { hold: (list) => list === "inbox" && !release ? new Promise((resolve) => { release = resolve; }) : undefined });
  try {
    await openInbox();
    await markedDoneElsewhere(chats[0], totals);
    await act(async () => release());
    await settle();
    assert.deepEqual(rail().filter((key) => !key.startsWith("section:")), ["b"]);
    assert.ok(doneHeader().textContent.includes("1"));
  } finally {
    localStorage.clear();
  }
});

test("a refused Done puts back only its own chat", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2), chat("c", 1)];
  let refuse;
  serve(chats, {
    patch: (row, body) => row.id === "a"
      ? new Promise((resolve) => { refuse = () => resolve(Response.json({ error: "The chat is gone." }, { status: 404 })); })
      : { session: Object.assign(row, body) },
  });
  try {
    await openInbox();
    const done = (id) => act(async () => document.querySelector(`.session-rail [data-rail-key="${id}"] .session-done-btn`).click());
    await done("a");
    await done("b");
    await act(async () => refuse());
    await settle();
    assert.deepEqual(rail().filter((key) => !key.startsWith("section:")), ["a", "c"]);
    assert.ok(doneHeader().textContent.includes("1"));
  } finally {
    localStorage.clear();
  }
});

test("Done counts a move in flight until a card shows it", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2), chat("c", 1)];
  let land;
  const { totals } = serve(chats, { patch: (row, body) => new Promise((resolve) => { land = () => resolve({ session: Object.assign(row, body) }); }) });
  try {
    await openInbox();
    const before = totals();
    await act(async () => document.querySelector(`.session-rail [data-rail-key="a"] .session-done-btn`).click());
    await send("chat.sidebar", { cards: [{ sessionId: "b", session: { ...chats[1], title: "Renamed" }, atWork: false }], totals: before });
    await settle();
    assert.ok(doneHeader().textContent.includes("1"), "a card read before the move still counts it");

    chats[0].archived = true;
    await send("chat.sidebar", { cards: [{ sessionId: "a", session: chats[0], atWork: false }], totals: totals() });
    await settle();
    assert.ok(doneHeader().textContent.includes("1"), "the move's own card is not counted twice");
    await act(async () => land());
    await settle();
    assert.ok(doneHeader().textContent.includes("1"));
  } finally {
    localStorage.clear();
  }
});

test("Done read before a resync is read again when opened, even after a card", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("old", 1, true)];
  const { reads, totals } = serve(chats);
  try {
    await openInbox();
    await act(async () => doneHeader().dispatchEvent(new PointerEvent("pointerover", { bubbles: true })));
    await settle();
    await send("resync.required", {});
    await settle();
    await markedDoneElsewhere(chats[0], totals);

    const before = reads.filter((list) => list === "done").length;
    await act(async () => doneHeader().click());
    await settle();
    assert.equal(reads.filter((list) => list === "done").length, before + 1);
  } finally {
    localStorage.clear();
  }
});

test("a card that lands while the next page loads stays applied to the pages before it", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 4), chat("b", 3), chat("c", 2), chat("d", 1)];
  let release;
  const { totals } = serve(chats, { pageSize: 2, hold: (list, later) => list === "inbox" && later && !release ? new Promise((resolve) => { release = resolve; }) : undefined });
  try {
    await openInbox();
    assert.ok(release, "the rail asks for the next page");
    await markedDoneElsewhere(chats[0], totals);
    await act(async () => release());
    await settle();
    assert.deepEqual(rail().filter((key) => !key.startsWith("section:")), ["b", "c", "d"]);
  } finally {
    localStorage.clear();
  }
});

test("a chat past the loaded pages joins Working once it starts work", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2), chat("old", 1)];
  serve(chats, { pageSize: 2, hold: (_, later) => later ? new Promise(() => {}) : undefined });
  try {
    await openInbox();
    assert.ok(!rail().includes("old"));
    await send("chat.sidebar", { cards: [{ sessionId: "old", session: { ...chats[2], busy: true }, atWork: true }], totals: { active: 3, archived: 0 } });
    await settle();
    assert.ok(rail().includes("old"));
  } finally {
    localStorage.clear();
  }
});

test("a refused Done keeps a newer card's changes to that chat", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2)];
  let refuse;
  const { totals } = serve(chats, { patch: () => new Promise((resolve) => { refuse = () => resolve(Response.json({ error: "The chat is gone." }, { status: 404 })); }) });
  try {
    await openInbox();
    await act(async () => document.querySelector(`.session-rail [data-rail-key="a"] .session-done-btn`).click());
    chats[0].title = "Renamed";
    await send("chat.sidebar", { cards: [{ sessionId: "a", session: chats[0], atWork: false }], totals: totals() });
    await act(async () => refuse());
    await settle();
    assert.ok(document.querySelector(`.session-rail [data-rail-key="a"]`)?.textContent.includes("Renamed"));
  } finally {
    localStorage.clear();
  }
});

test("Done read before a resync is read again when opened, even after a Done click", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2), chat("old", 1, true)];
  const { reads } = serve(chats);
  try {
    await openInbox();
    await act(async () => doneHeader().dispatchEvent(new PointerEvent("pointerover", { bubbles: true })));
    await settle();
    await send("resync.required", {});
    await settle();
    await act(async () => document.querySelector(`.session-rail [data-rail-key="a"] .session-done-btn`).click());
    await settle();

    const before = reads.filter((list) => list === "done").length;
    await act(async () => doneHeader().click());
    await settle();
    assert.equal(reads.filter((list) => list === "done").length, before + 1);
  } finally {
    localStorage.clear();
  }
});

test("Done read before a resync is read again when opened, even after a busy change", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("old", 1, true)];
  const { reads } = serve(chats);
  try {
    await openInbox();
    await act(async () => doneHeader().dispatchEvent(new PointerEvent("pointerover", { bubbles: true })));
    await settle();
    await send("resync.required", {});
    await settle();
    await send("chat.busy", { sessionId: "old", busy: false });
    await settle();

    const before = reads.filter((list) => list === "done").length;
    await act(async () => doneHeader().click());
    await settle();
    assert.equal(reads.filter((list) => list === "done").length, before + 1);
  } finally {
    localStorage.clear();
  }
});

test("a chat restored into the loaded range shows after the row that ended the page has left", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 5), chat("b", 4), chat("c", 2), chat("r", 4.5, true)];
  const { totals } = serve(chats, { pageSize: 2, hold: (_, later) => later ? new Promise(() => {}) : undefined });
  try {
    await openInbox();
    await markedDoneElsewhere(chats[1], totals);
    chats[3].archived = false;
    await send("chat.sidebar", { cards: [{ sessionId: "r", session: chats[3], atWork: false }], totals: totals() });
    await settle();
    assert.deepEqual(rail().filter((key) => !key.startsWith("section:")).slice(0, 2), ["a", "r"]);
  } finally {
    localStorage.clear();
  }
});

test("two moves in flight shown in one card batch are counted once", { timeout: 20_000 }, async () => {
  const chats = [chat("a", 3), chat("b", 2), chat("c", 1)];
  const lands = [];
  const { totals } = serve(chats, { patch: (row, body) => new Promise((resolve) => { lands.push(() => resolve({ session: Object.assign(row, body) })); }) });
  try {
    await openInbox();
    const done = (id) => act(async () => document.querySelector(`.session-rail [data-rail-key="${id}"] .session-done-btn`).click());
    await done("a");
    await settle();
    await done("b");
    await settle();
    assert.ok(doneHeader().textContent.includes("2"));

    chats[0].archived = true;
    chats[1].archived = true;
    await send("chat.sidebar", { cards: chats.slice(0, 2).map((row) => ({ sessionId: row.id, session: row, atWork: false })), totals: totals() });
    await settle();
    assert.ok(doneHeader().textContent.includes("2") && !doneHeader().textContent.includes("3"));
    for (const land of lands) await act(async () => land());
    await settle();
    assert.ok(doneHeader().textContent.includes("2") && !doneHeader().textContent.includes("3"));
  } finally {
    localStorage.clear();
  }
});

const gateway = "/_orx/workspaces/s1";

/** Serves this computer with chat "a" and one connected machine, gpu-box, with chat "r"; `remoteUi` is gpu-box's settings and `remoteChat` what it says of "r". */
function serveTwoMachines({ remoteUi = {}, session: sessionFields = {}, remoteChat = { busy: true } } = {}) {
  const session = {
    id: "s1", host: "gpu-box", user: null, status: "connected", version: "test", buildId: null, dashboardProtocol: 9, gatewayUrl: gateway,
    error: null, repairCommand: null, installPaths: null, uiPreferences: { theme: null, locale: null }, canStartNewHost: false, updateAvailable: false,
    ...sessionFields,
  };
  const page = (sessions) => ({ sessions, next: null, total: sessions.length, totals: { active: sessions.length, archived: 0 } });
  const sidebar = (sessions) => (_, url) => new URL(url, location.origin).searchParams.get("archived") === "true" ? page([]) : page(sessions);
  const saved = [];
  const reads = [];
  serveApp({
    "GET /api/projects": () => ({ projects: [{ id: "p", name: "Project", createdAt: Date.now() }] }),
    "GET /api/chat/sessions": sidebar([chat("a", 3)]),
    "GET /api/remote/sessions": () => ({ sessions: [session] }),
    "GET /api/remote/hosts": () => ({ hosts: [{ host: "gpu-box" }] }),
    [`GET ${gateway}/api/projects`]: () => ({ projects: [{ id: "rp", name: "Sweep", createdAt: Date.now() }] }),
    [`GET ${gateway}/api/chat/sessions`]: (init, url) => {
      reads.push(url);
      return sidebar([{ ...chat("r", 2), projectId: "rp", ...remoteChat }])(init, url);
    },
    [`GET ${gateway}/api/chat/shown-runs`]: () => ({ runs: [], failedSessions: [] }),
    [`GET ${gateway}/api/settings/ui-state`]: () => ({ onboardingCompleted: true, ...remoteUi }),
    [`POST ${gateway}/api/settings/ui-state`]: (init) => {
      saved.push(JSON.parse(init.body));
      return Object.assign(remoteUi, JSON.parse(init.body));
    },
    [`GET ${gateway}/_orx/runtime`]: () => ({ kind: "ssh", version: "test", buildChannel: "stable", session }),
  });
  return { saved, reads };
}

const remoteKey = "s1\u0000r";
const remoteRow = () => document.querySelector(`[data-machine="local"] .session-rail [data-rail-key="${remoteKey}"]`);

test("a connected machine's chats list in this computer's inbox, stay live, and open on their machine", { timeout: 20_000 }, async () => {
  serveTwoMachines();
  try {
    await openInbox();
    assert.deepEqual(rail().filter((key) => !key.startsWith("section:")).toSorted(), ["a", remoteKey].toSorted());
    assert.ok(remoteRow().textContent.includes("gpu-box"), "the card names the machine its chat is on");
    assert.ok(!remoteRow().querySelector(".text-title-unread"));

    const remoteStream = streams.find((stream) => stream.url.startsWith(gateway));
    assert.ok(remoteStream, "the remote machine's events stream while it is hidden");
    await act(async () => remoteStream.dispatchEvent(new MessageEvent("chat.busy", { data: JSON.stringify({ sessionId: "r", busy: false }) })));
    await settle();
    assert.ok(remoteRow().querySelector(".text-title-unread"), "a reply that finished on the remote reads as unread");

    await act(async () => remoteRow().querySelector(".session-row").click());
    await settle();
    assert.equal(document.querySelector('[data-machine="s1"]').hidden, false);
    assert.equal(document.querySelector('[data-machine="local"]').hidden, true);
  } finally {
    localStorage.clear();
  }
});

test("a reply that finished while a machine's events were cut off reads as unread once its lists are read again", { timeout: 20_000 }, async () => {
  const remoteChat = { busy: true };
  serveTwoMachines({ remoteChat });
  try {
    await openInbox();
    assert.ok(!remoteRow().querySelector(".text-title-unread"));

    remoteChat.busy = false;
    const remoteStream = streams.find((stream) => stream.url.startsWith(gateway));
    await act(async () => remoteStream.dispatchEvent(new MessageEvent("resync.required", { data: "{}" })));
    await settle();
    assert.ok(remoteRow().querySelector(".text-title-unread"));
  } finally {
    localStorage.clear();
  }
});

test("a disconnected machine offers Reconnect without reading through its gateway", { timeout: 20_000 }, async () => {
  const { reads } = serveTwoMachines({ session: { status: "disconnected" } });
  try {
    await openInbox();
    const machineRow = () => [...document.querySelectorAll('[data-machine="local"] .session-rail button')].find((button) => button.textContent === "Reconnect");
    assert.ok(machineRow(), "the machine's row offers to reconnect");
    await act(async () => doneHeader().dispatchEvent(new PointerEvent("pointerover", { bubbles: true })));
    await settle();
    assert.equal(reads.length, 0, "nothing is read through a gateway that isn't connected");
    assert.ok(!remoteRow());
  } finally {
    localStorage.clear();
  }
});

test("a machine's icon stands in for its name on its chats' cards", { timeout: 20_000 }, async () => {
  serveTwoMachines({ remoteUi: { machineIcon: { emoji: "🛰️", color: "blue" } } });
  try {
    await openInbox();
    assert.ok(remoteRow().textContent.includes("🛰️"));
    const shown = remoteRow().cloneNode(true);
    shown.querySelectorAll("[popover]").forEach((tooltip) => tooltip.remove());
    assert.ok(!shown.textContent.includes("gpu-box"), "the icon replaces the host's name");
    assert.ok(remoteRow().querySelector(".session-row").getAttribute("aria-label").includes("gpu-box"), "the card still names its machine");
  } finally {
    localStorage.clear();
  }
});

/** Opens Connect to remote from the machine switcher, then gpu-box's icon picker. */
async function openMachineIconPicker() {
  await act(async () => document.querySelector('[data-machine="local"] [data-machine-switcher]').click());
  await settle();
  await act(async () => find('[role="menuitem"]', m.remote_dialog_title()).click());
  await settle();
  const dialog = document.querySelector('[role="dialog"]');
  await act(async () => dialog.querySelector(`button[aria-label="${m.icon_change()}"]`).click());
  await settle();
}

test("a machine's icon is chosen in Connect to remote and saved on the machine", { timeout: 20_000 }, async () => {
  const { saved } = serveTwoMachines({ remoteUi: { machineIcon: null } });
  try {
    await openInbox();
    await openMachineIconPicker();
    await act(async () => document.querySelector(`[role="radio"][aria-label="${m.icon_glyph_lab()}"]`).click());
    await settle();
    assert.deepEqual(saved, [{ machineIcon: { glyph: "flask-conical" } }], "the pick is saved to gpu-box's own settings");
    const shown = remoteRow().cloneNode(true);
    shown.querySelectorAll("[popover]").forEach((tooltip) => tooltip.remove());
    assert.ok(!shown.textContent.includes("gpu-box"), "its cards show the icon in place of the name");
  } finally {
    localStorage.clear();
  }
});

test("a machine too old to keep an icon offers its update in the picker", { timeout: 20_000 }, async () => {
  serveTwoMachines({ session: { updateAvailable: true } });
  try {
    await openInbox();
    await openMachineIconPicker();
    assert.ok(find("p", m.remote_icon_needs_update({ host: "gpu-box" }).slice(0, 10)), "it says why there are no icons");
    assert.ok(find("button", m.remote_update()), "with the update that adds them");
  } finally {
    localStorage.clear();
  }
});
