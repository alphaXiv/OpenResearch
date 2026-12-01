import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { after, afterEach, beforeEach, describe, test } from "node:test";
import type { IBufferRange } from "@xterm/xterm";
import { Activity, act, type ActivityProps } from "react";
import type { ChatPart, EnvRequestVar, Project, ProjectActivity, UpdateStatus } from "../src/api.ts";
import { ComposerProjectPicker } from "../src/components/ComposerProjectPicker.tsx";
import { RemoteStopDialog } from "../src/components/RemoteStopDialog.tsx";
import { showSshConfigDialog } from "../src/components/SshConfigDialog.tsx";
import { holdUpdateBanner, ServerStopped, UpdateBanner, UpdateHandoff } from "../src/components/UpdateBanner.tsx";
import { WindowControls } from "../src/components/WindowControls.tsx";
import { createDialogs } from "../src/dialog.tsx";
import { ltr } from "../src/i18n.ts";
import { m } from "../src/paraglide/messages.js";
import { createWorkspace } from "../src/workspace.tsx";
import { taskLocation } from "../src/workspaceState.ts";
import { assistantMessage, renderChat, session, userMessage } from "./chat.ts";
import { click, find, press, render, renderApp, serve, serveApp, settle, type } from "./render.ts";

type TerminalModule = typeof import("../src/components/terminal.ts");

/** What a fake xterm module reports back to the test that loaded it. */
const fakes = {
  webLinkHandler: undefined as ((event: MouseEvent, uri: string) => void) | undefined,
  terminals: [] as FakeTerminal[],
  events: [] as string[],
};

/** xterm 5.5's open() schedules a viewport initialization that fails once the terminal is disposed. */
class FakeTerminal {
  options = {};
  disposed = false;
  element?: HTMLElement;
  constructor() { fakes.terminals.push(this); }
  loadAddon() {}
  open(parent: HTMLElement) {
    this.element = parent.appendChild(document.createElement("div"));
    setTimeout(() => fakes.events.push(this.disposed ? "initialized after dispose" : "initialized"));
  }
  resize() {}
  onWriteParsed() { return { dispose() {} }; }
  onScroll() { return { dispose() {} }; }
  dispose() {
    this.disposed = true;
    fakes.events.push("disposed");
  }
}

// Each copy of terminal.ts, told apart by its query, gets the fake its test needs; the data: modules reach the test through this global.
Object.assign(globalThis, { orxTerminalFakes: { fakes, FakeTerminal } });
after(() => { Reflect.deleteProperty(globalThis, "orxTerminalFakes"); });
const fakeModules: Record<string, Record<string, string>> = {
  links: { "@xterm/addon-web-links": "export class WebLinksAddon { constructor(handler) { globalThis.orxTerminalFakes.fakes.webLinkHandler = handler; } activate() {} dispose() {} }" },
  lifecycle: { "@xterm/xterm": "export const Terminal = globalThis.orxTerminalFakes.FakeTerminal;" },
};
registerHooks({
  resolve(specifier, context, nextResolve) {
    const query = context.parentURL?.includes("/src/components/terminal.ts?") ? new URL(context.parentURL).search.slice(1) : null;
    const fake = query ? fakeModules[query]?.[specifier] : undefined;
    if (!fake) return nextResolve(specifier, context);
    return { url: `data:text/javascript,${encodeURIComponent(fake)}`, shortCircuit: true };
  },
});
const terminalWith = (fake: keyof typeof fakeModules): Promise<TerminalModule> => import(`../src/components/terminal.ts?${fake}`);

const dialog = () => document.querySelector('[role="dialog"], [role="alertdialog"]');
const dialogs = () => [...document.querySelectorAll('[role="dialog"], [role="alertdialog"]')];

afterEach(() => { delete window.ipc; });

/** Records what the page tells the desktop window. */
function desktopWindow() {
  const sent: string[] = [];
  window.ipc = { postMessage: (message) => { sent.push(message); } };
  return sent;
}

const project = (id: string, name: string, updatedAt = 1): Project => ({
  id, name, slug: id, githubOwner: "", githubRepo: "", baselineBranch: "main", repoPath: `/work/${id}`, path: `/work/${id}`,
  githubEnabled: false, artifactsDir: `/work/${id}/artifacts`, createdAt: 1, updatedAt,
});

const updateStatus = (build: string, fields: Partial<UpdateStatus> = {}): UpdateStatus => ({
  current: build, latest: null, latestTag: null, channel: "app-bundle", releaseChannel: "stable", releaseChannelsAvailable: true,
  waitingForStable: false, waitingForCanary: false, selfUpdates: true, autoUpdate: true, envDisabled: false, updateAvailable: false,
  changes: null, installedVersion: null, installedTag: null, restartRequired: false, canRestart: true, instance: `server-${build}`, build,
  ...fields,
});

describe("closing the desktop window with work pending", () => {
  const agent = (title: string | null, extra = {}) => ({
    projectId: "project", project: "Scaling laws", sessionId: title, sideParentId: null, harness: "codex", title, resumesAfterRestart: false, ...extra,
  });
  const run = (name: string, afterQuit: string, backend = "modal_job") => ({
    projectId: "project", project: "Scaling laws", experimentId: `${name}-experiment`, runId: name, sessionId: "chat", name, backend, afterQuit,
  });
  /** The list under `heading`, by the names in its rows. */
  const listed = (heading: string) => {
    const section = [...(dialog()?.querySelectorAll("section") ?? [])].find((element) => element.querySelector("h3")?.textContent === heading);
    return section ? [...section.querySelectorAll("li button")].map((row) => row.textContent) : null;
  };
  const rows = () => [...(dialog()?.querySelectorAll("li button") ?? [])].map((row) => row.textContent);
  /** The dialog's button labelled exactly `label`; `find` would also match "Force Quit" for "Quit". */
  const button = (label: string) => [...(dialog()?.querySelectorAll("button") ?? [])].find((element) => element.textContent === label) ?? null;
  const quit = () => button(m.close_pending_quit());
  const choose = (label: string) => click(find("[role] button", label));
  /** Compares DOM nodes by identity: a failed `assert.equal` on one prints the whole document graph. */
  const same = (actual: unknown, expected: unknown) => assert.ok(actual === expected);
  const closes = (sent: string[]) => sent.filter((message) => message.startsWith("close:"));

  /** What the server reports pending while the dialog is open; a test changes it to make work finish. */
  let pending: unknown;

  /** The app as the desktop window shows it, asked about a close that found `work` pending; returns what it told the window. */
  async function requestClose(work: unknown, minimizes = false) {
    const sent = desktopWindow();
    pending = work;
    serveApp({ "GET /api/pending-work": () => pending });
    await renderApp("/");
    await ask(work, minimizes);
    return sent;
  }

  async function ask(work: unknown, minimizes = false) {
    await act(async () => { window.dispatchEvent(new CustomEvent("orx:close-request", { detail: { work, minimizes } })); });
    await settle();
  }

  test("each pending chat and experiment is listed by name under what quitting does to it", async () => {
    const sent = await requestClose({
      agents: [agent("Tune the schedule"), agent(null, { sessionId: "side", sideParentId: "chat" })],
      runs: [run("lr-sweep", "continues"), run("baseline", "reports", "hf_job")],
    });

    assert.deepEqual(listed(m.close_pending_agents()), ["Tune the scheduleScaling laws", `${m.side_chat_untitled()}Scaling laws`]);
    assert.deepEqual(listed(m.close_pending_continues()), ["lr-sweepScaling laws"]);
    assert.deepEqual(listed(m.close_pending_unsent()), ["baselineScaling laws"]);
    assert.equal(listed(m.close_pending_needs_open()), null);
    assert.equal(dialog()?.textContent?.includes(m.close_pending_blocked()), false);
    assert.equal(quit()?.disabled, false);
    same(document.activeElement, quit());
    assert.deepEqual(sent, ["close:asking"]);
  });

  test("an experiment that needs OpenResearch open says why, and only a force quit stops it", async () => {
    const backends = { local_job: m.close_pending_reason_local(), tinker_job: m.close_pending_reason_tinker(), vercel_job: m.close_pending_reason_vercel(), openresearch_job: m.close_pending_reason_box() };
    const sent = await requestClose({ agents: [], runs: Object.keys(backends).map((backend) => run(backend, "needsApp", backend)) });

    assert.deepEqual(listed(m.close_pending_needs_open()), Object.entries(backends).map(([name, reason]) => `${name}${reason}Scaling laws`));
    assert.ok(dialog()?.textContent?.includes(m.close_pending_blocked()));
    assert.ok(!quit());
    same(document.activeElement, button(m.close_pending_background()));

    await choose(m.close_pending_force_quit());
    assert.deepEqual(sent, ["close:asking", "close:quit"]);
  });

  test("the list follows the work as it finishes, and the close is dropped once nothing is left", async (t) => {
    t.mock.timers.enable({ apis: ["setInterval"] });
    const sent = await requestClose({ agents: [agent("Tune the schedule")], runs: [run("lr-sweep", "needsApp", "local_job")] });
    const poll = async () => {
      await act(async () => { t.mock.timers.tick(1_000); });
      await settle();
    };

    pending = { agents: [agent("Tune the schedule")], runs: [] };
    await poll();
    assert.equal(listed(m.close_pending_needs_open()), null);
    assert.equal(dialog()?.textContent?.includes(m.close_pending_blocked()), false);
    assert.equal(quit()?.disabled, false);

    pending = { agents: [], runs: [] };
    await poll();
    assert.ok(!dialog());
    assert.deepEqual(closes(sent), ["close:asking", "close:cancel"]);
  });

  test("opening a listed item cancels the close and shows it", async () => {
    const sent = await requestClose({ agents: [agent("Tune the schedule")], runs: [run("lr-sweep", "needsApp", "local_job")] });

    await click(find("li button", "lr-sweep"));
    assert.ok(!dialog());
    const pane = { kind: "experiment", experimentId: "lr-sweep-experiment", view: "overview", runId: "lr-sweep" } as const;
    assert.equal(location.pathname + location.search, taskLocation("project", "chat", pane));

    await ask({ agents: [agent(null, { sessionId: "side", sideParentId: "chat" })], runs: [] });
    await click(find("li button", m.side_chat_untitled()));
    assert.equal(location.pathname + location.search, taskLocation("project", "chat", { kind: "side", sessionId: "side" }));
    assert.deepEqual(closes(sent), ["close:asking", "close:cancel", "close:asking", "close:cancel"]);
  });

  test("keeping the work running is named for what the window does", async () => {
    const sent = await requestClose({ agents: [agent("Tune the schedule")], runs: [] }, true);
    assert.ok(!button(m.close_pending_background()));
    await choose(m.close_pending_minimize());
    assert.deepEqual(sent, ["close:asking", "close:background"]);
  });

  test("each choice reaches the window and closes the dialog", async () => {
    const work = { agents: [agent("Tune the schedule")], runs: [run("lr-sweep", "continues")] };
    const sent = await requestClose(work);
    await choose(m.close_pending_quit());
    assert.ok(!dialog());

    await ask(work);
    await choose(m.common_cancel());

    await ask(work);
    await press("Escape");
    await settle();

    assert.ok(!dialog());
    assert.deepEqual(sent, ["close:asking", "close:quit", "close:asking", "close:cancel", "close:asking", "close:cancel"]);
  });

  test("a repeated close while the dialog is open acknowledges without opening a second one", async () => {
    const work = { agents: [agent("Tune the schedule")], runs: [] };
    const sent = await requestClose(work);
    await ask(work);

    assert.equal(dialogs().length, 1);
    assert.deepEqual(sent, ["close:asking", "close:asking"]);
  });

  /** The app with an update waiting for a restart; returns the bodies of the restarts it asked for. */
  async function restartable(work: unknown) {
    const restarts: unknown[] = [];
    pending = work;
    serveApp({
      "GET /api/pending-work": () => pending ?? undefined,
      "GET /api/update": () => updateStatus("0.2.21", {
        latest: "0.3.0", latestTag: "v0.3.0", installedVersion: "0.3.0", installedTag: "v0.3.0", restartRequired: true, instance: "old",
      }),
      "POST /api/update/restart": (init) => {
        restarts.push(JSON.parse(String(init.body)));
        return Response.json({ error: "held for the test" }, { status: 409 });
      },
    });
    await renderApp("/");
    return restarts;
  }
  const restart = () => click(find("button", m.update_banner_restart()));

  test("restarting for an update first asks to stop the agents at work, and only then stops them", async () => {
    const restarts = await restartable({ agents: [agent("Tune the schedule")], runs: [run("lr-sweep", "needsApp", "local_job")] });

    await restart();
    assert.ok(dialog()?.textContent?.includes(m.restart_pending_title()));
    assert.deepEqual(rows(), ["Tune the scheduleScaling laws"]);
    await choose(m.common_cancel());
    assert.ok(!dialog());
    assert.deepEqual(restarts, []);

    await restart();
    await click(button(m.update_banner_restart()));
    assert.ok(!dialog());
    assert.deepEqual(restarts, [{ stopAgents: true }]);
  });

  test("agents that go on with their turn after a restart are neither listed nor stopped, but a quit lists them", async () => {
    const restarts = await restartable({ agents: [agent("Tune the schedule", { resumesAfterRestart: true }), agent("Sweep the lr")], runs: [] });
    await restart();
    assert.deepEqual(rows(), ["Sweep the lrScaling laws"]);
    await choose(m.common_cancel());

    pending = { agents: [agent("Tune the schedule", { resumesAfterRestart: true })], runs: [] };
    await restart();
    assert.ok(!dialog());
    assert.deepEqual(restarts, [{ stopAgents: true }]);

    desktopWindow();
    await ask(pending);
    assert.deepEqual(listed(m.close_pending_agents()), ["Tune the scheduleScaling laws"]);
  });

  test("experiments carry on through a restart, so they alone never ask", async () => {
    const restarts = await restartable({ agents: [], runs: [run("lr-sweep", "needsApp", "local_job"), run("baseline", "continues")] });
    await restart();
    assert.ok(!dialog());
    assert.deepEqual(restarts, [{ stopAgents: true }]);
  });

  test("a restart whose list of agents fails to load leaves the server to refuse if one is working", async () => {
    const restarts = await restartable(Response.json({ error: "store busy" }, { status: 500 }));
    await restart();
    assert.ok(!dialog());
    assert.deepEqual(restarts, [{ stopAgents: false }]);
  });

  test("a restart asked about while its agents finish is dropped", async (t) => {
    t.mock.timers.enable({ apis: ["setInterval"] });
    const restarts = await restartable({ agents: [agent("Tune the schedule")], runs: [] });
    await restart();
    assert.ok(dialog());

    pending = { agents: [], runs: [] };
    await act(async () => { t.mock.timers.tick(1_000); });
    await settle();
    assert.ok(!dialog());
    assert.deepEqual(restarts, []);
  });

  test("a close asks about what the window just counted, not an older count", async () => {
    await restartable({ agents: [], runs: [] });
    await restart();
    const sent = desktopWindow();

    pending = { agents: [agent("Tune the schedule")], runs: [] };
    await ask(pending);
    assert.deepEqual(listed(m.close_pending_agents()), ["Tune the scheduleScaling laws"]);
    assert.deepEqual(sent, ["close:asking"]);
  });
});

describe("update and server-stopped overlays", () => {
  let loads = 0;
  /** Runs public/update-overlay.js as index.html does on each page load. */
  const loadPage = (): Promise<unknown> => import(`../public/update-overlay.js?load=${++loads}`);
  const updateOverlay = () => {
    assert.ok(window.orxUpdateOverlay, "the overlay script has loaded");
    return window.orxUpdateOverlay;
  };
  const overlay = () => document.querySelector('[role="alertdialog"]');
  const heading = () => overlay()?.querySelector("h2")?.textContent;
  const root = () => document.getElementById("root")!;
  const overlayElement = () => document.getElementById("orx-update");
  const leaving = () => overlayElement()?.hasAttribute("data-leaving");
  const record = { from: "1.0.0", to: "2.0.0", title: "Updating OpenResearch", body: "Applying an update takes 5–10 seconds." };
  const stopped = (detail?: { reason: string | null; log: string }) => act(async () => { window.dispatchEvent(new CustomEvent("orx:server-stopped", { detail })); });
  const serveBuild = (build: string, up = () => true) => serve((path) => path === "/api/update" && up() ? updateStatus(build) : undefined);
  async function showServerStopped() {
    const workspace = createWorkspace("test");
    await render(<ServerStopped workspace={workspace} />, workspace);
  }

  beforeEach(() => {
    document.body.insertAdjacentHTML("afterbegin", '<div id="root"></div>');
  });

  afterEach(() => {
    sessionStorage.clear();
    overlayElement()?.remove();
    document.getElementById("root")?.remove();
  });

  test("the next page draws the overlay the restarting page showed before anything else loads", async () => {
    await loadPage();
    updateOverlay().begin(record);
    assert.equal(overlay()?.getAttribute("aria-busy"), "true");
    assert.ok(root().inert);

    overlayElement()?.remove();
    root().inert = false;
    await loadPage();
    assert.equal(heading(), record.title);
    assert.ok(overlay()?.textContent?.includes(record.body));
    assert.ok(root().inert, "the page under it takes no input");
  });

  test("a page loaded without a restart, or long after one, shows nothing", async () => {
    await loadPage();
    assert.equal(overlay(), null);
    sessionStorage.setItem("orx:applying-update", JSON.stringify({ ...record, at: Date.now() - 60 * 60 * 1000 }));
    await loadPage();
    assert.equal(overlay(), null);
    assert.equal(sessionStorage.getItem("orx:applying-update"), null);
  });

  /** A page that loaded mid-update, over a server now running `build`. */
  async function handoff(build: string) {
    await loadPage();
    updateOverlay().begin(record);
    serveBuild(build);
    const workspace = createWorkspace("test");
    await render(<UpdateHandoff workspace={workspace} />, workspace);
    await settle();
  }

  test("the overlay goes once the new build answers", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    await handoff("2.0.0");
    await act(async () => { t.mock.timers.tick(0); });
    await settle();
    assert.ok(leaving());
    assert.equal(updateOverlay().pending(), null);
    assert.equal(root().inert, false);
    t.mock.timers.tick(150);
    assert.equal(overlayElement(), null);
  });

  test("a restart that came back on the same build says the update did not install", async (t) => {
    await handoff("1.0.0");
    assert.equal(heading(), m.update_overlay_unchanged_title());
    assert.equal(overlay()?.getAttribute("aria-busy"), "false");
    const close = find("button", m.update_overlay_close());
    assert.equal(document.activeElement, close);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    await act(async () => { close?.click(); });
    assert.ok(leaving());
    assert.equal(find("button", m.update_overlay_close()), null);
    assert.equal(updateOverlay().pending(), null);
    t.mock.timers.tick(150);
    assert.equal(overlayElement(), null);
  });

  test("every page reloads once the server runs another build", async (t) => {
    await loadPage();
    const reload = t.mock.method(window.location, "reload", () => {});
    serveBuild("1.0.0");
    const workspace = createWorkspace("test");
    await render(<UpdateHandoff workspace={workspace} />, workspace);
    await settle();
    const key = workspace.queries.getUpdateStatusQuery().queryKey;
    await act(async () => { workspace.setScopedQueryData(key, updateStatus("1.0.0", { instance: "restarted" })); });
    await settle();
    assert.equal(reload.mock.callCount(), 0, "a restart on the same build keeps the page");
    await act(async () => { workspace.setScopedQueryData(key, updateStatus("2.0.0")); });
    await settle();
    assert.equal(reload.mock.callCount(), 1);
  });

  test("a desktop page whose server stopped says why, and offers to start it again or quit", async (t) => {
    await loadPage();
    const sent = desktopWindow();
    const reload = t.mock.method(window.location, "reload", () => {});
    let up = false;
    serveBuild("1.0.0", () => up);
    await showServerStopped();

    const reason = "Another program is using port 4792. Quit it and try again.";
    const log = "orx up: starting\nexit status: 1";
    await stopped({ reason, log });
    assert.equal(heading(), m.server_stopped_title());
    assert.equal(document.getElementById(overlay()?.getAttribute("aria-describedby") ?? "")?.textContent, reason);
    assert.equal(find("summary", m.server_stopped_details())?.parentElement?.querySelector("pre")?.textContent, log);
    assert.equal(document.activeElement, find("button", m.server_stopped_restart()));
    await act(async () => { find("button", m.server_stopped_quit())?.click(); });
    assert.deepEqual(sent, ["server:asking", "app:quit"]);

    t.mock.timers.enable({ apis: ["setTimeout"] });
    await act(async () => { find("button", m.server_stopped_restart())?.click(); });
    assert.deepEqual(sent, ["server:asking", "app:quit", "server:start"]);
    assert.equal(overlay()?.getAttribute("aria-busy"), "true");
    assert.equal(find("button", m.server_stopped_restart()), null);
    assert.equal(find("summary", m.server_stopped_details()), null);
    await act(async () => { t.mock.timers.tick(500); });
    await settle();
    assert.equal(reload.mock.callCount(), 0, "the page waits for the server it started");
    up = true;
    await act(async () => { t.mock.timers.tick(500); });
    await settle();
    assert.equal(reload.mock.callCount(), 1);
  });

  test("a server that stopped without a reason, or under a window that sends none, offers the restart alone", async () => {
    await loadPage();
    await showServerStopped();

    await stopped();
    assert.ok(overlay()?.textContent?.includes(m.server_stopped_body()));
    assert.equal(find("summary", m.server_stopped_details()), null);

    await stopped({ reason: null, log: "signal: 9 (SIGKILL)" });
    assert.ok(overlay()?.textContent?.includes(m.server_stopped_body()));
    assert.ok(find("summary", m.server_stopped_details()));
  });

  test("a server that stops under the update's notice leaves only its own", async () => {
    await handoff("1.0.0");
    assert.ok(find("button", m.update_overlay_close()));
    await showServerStopped();

    await stopped({ reason: null, log: "" });
    assert.equal(heading(), m.server_stopped_title());
    assert.equal(find("button", m.update_overlay_close()), null);
    assert.ok(find("button", m.server_stopped_restart()));
  });

  test("a server that stops while an update waits on it keeps its notice past the wait", async (t) => {
    await loadPage();
    serveApp({
      "GET /api/pending-work": () => ({ agents: [], runs: [] }),
      "GET /api/update": () => updateStatus("1.0.0", { installedVersion: "2.0.0", restartRequired: true }),
      "POST /api/update/restart": () => ({}),
    });
    await renderApp("/");
    await render(<ServerStopped workspace={createWorkspace("test")} />);

    t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
    await click(find("button", m.update_banner_restart()));
    await stopped({ reason: null, log: "" });
    await act(async () => { t.mock.timers.tick(10 * 60 * 1000); });
    await settle();
    assert.equal(heading(), m.server_stopped_title());
    assert.ok(!leaving());
    assert.ok(find("button", m.server_stopped_restart()));
  });

  test("on Windows the overlay draws the caption buttons it covers, and so does the next page before it loads", async (t) => {
    Object.assign(window, { __ORX_WIN_TITLEBAR__: true });
    const sent = desktopWindow();
    t.after(() => {
      Reflect.deleteProperty(window, "__ORX_WIN_TITLEBAR__");
      document.documentElement.removeAttribute("data-maximized");
    });
    await loadPage();
    await render(<WindowControls />);
    const caption = (name: string) => document.querySelector<HTMLElement>(`#orx-update [aria-label="${name}"]`);

    updateOverlay().begin(record);
    await act(async () => { caption(m.window_close())?.click(); });
    await act(async () => { caption(m.window_minimize())?.click(); });
    assert.deepEqual(sent, ["titlebar:close", "titlebar:minimize"]);

    overlayElement()?.remove();
    await loadPage();
    assert.ok(caption(m.window_maximize()));
    document.documentElement.setAttribute("data-maximized", "");
    await settle();
    assert.equal(caption(m.window_maximize()), null);
    await act(async () => { caption(m.window_restore())?.click(); });
    assert.deepEqual(sent, ["titlebar:close", "titlebar:minimize", "titlebar:zoom"]);
  });

  test("an update that lands while the version popup is open waits for it to close, and one already shown stays", async () => {
    serve(() => undefined);
    const ready = updateStatus("1.0.0", { restartRequired: true, installedVersion: "2.0.0", installedTag: "v2.0.0" });
    const banner = () => document.querySelector(".update-banner");

    holdUpdateBanner(true);
    const view = await render(<UpdateBanner status={ready} />);
    assert.equal(banner(), null);

    await act(async () => { holdUpdateBanner(false); });
    assert.ok(banner());

    await act(async () => { holdUpdateBanner(true); });
    await view.rerender(<UpdateBanner status={ready} />);
    assert.ok(banner(), "opening the popup over a shown banner keeps it");

    await view.rerender(<UpdateBanner status={{ ...ready, installedVersion: "3.0.0", installedTag: "v3.0.0" }} />);
    assert.ok(banner(), "a newer build replaces a shown banner in place");
    await act(async () => { holdUpdateBanner(false); });
  });
});

describe("pickers and dialogs that guard their work", () => {
  const showSsh = async (save: () => unknown = () => ({ ok: true })) => {
    const saves: unknown[] = [];
    let closed = 0;
    let content = "Host original";
    serve(async (path, init) => {
      if (path !== "/api/settings/ssh/config") return;
      if (init.method !== "PUT") return { path: "/tmp/config", content };
      const body = JSON.parse(String(init.body)) as { content: string };
      saves.push(body);
      const reply = await save();
      if (!(reply instanceof Response) || reply.ok) content = body.content;
      return reply;
    });
    const { workspace } = await render(null);
    await act(async () => { showSshConfigDialog(workspace.dialogs, () => { closed++; }); });
    await settle();
    return { workspace, saves, closed: () => closed, editor: () => document.querySelector<HTMLTextAreaElement>('[role="dialog"] textarea')! };
  };
  const dialogButton = (label: string) => find<HTMLButtonElement>('[role="dialog"] button', label);
  const buttonIn = (element: Element | undefined, label: string) => [...(element?.querySelectorAll("button") ?? [])].find((button) => button.textContent === label) ?? null;

  test("the project picker prioritizes the current project, then recent activity, and selects the requested project", async () => {
    const selections: string[] = [];
    const activity: ProjectActivity = { projectId: "older", activeAgents: 0, totalAgents: 0, runningExperiments: 0, totalExperiments: 0, lastMessageAt: null, lastActivityAt: 30 };
    await render(<ComposerProjectPicker
      projects={[project("older", "Older", 1), project("current", "Current", 2), project("newer", "Newer", 20)]}
      activity={[activity]}
      projectId="current"
      projectName="Current"
      onSelect={(id) => { selections.push(id); }}
      onNewProject={() => {}}
      onImport={() => {}}
      onOpenSettings={() => {}}
    />);
    await click(find("button", "Current"));
    const choices = [...document.querySelectorAll<HTMLElement>('[role="dialog"] [data-nav]')].slice(0, 3);
    assert.deepEqual(choices.map((choice) => choice.textContent), ["Current", "Older", "Newer"]);
    await click(choices[1]);
    assert.deepEqual(selections, ["older"]);
  });

  test("remote stop cancellation is blocked while stopping, including Escape", async () => {
    let closed = 0;
    let finishStop = () => {};
    const { workspace } = await render(null);
    const show = () => act(async () => workspace.dialogs.showCustomDialog({
      component: RemoteStopDialog,
      props: { host: "research", preview: { instanceId: "i", attachmentCount: 1, activeTurnCount: 0, pendingPermissionCount: 0, queuedMessageCount: 0, activeRunCount: 0 }, currentClientAttached: true },
      onCancel: () => { closed++; },
      onConfirm: () => new Promise<void>((resolve) => { finishStop = resolve; }),
    }));
    await show();
    await click(dialogButton(m.remote_stop_confirm_action()));
    assert.equal(dialogButton(m.settings_page_cancel())?.disabled, true);
    await press("Escape");
    assert.equal(closed, 0);
    assert.equal(dialogs().length, 1);

    finishStop();
    await settle();
    assert.equal(dialogs().length, 0);
    await show();
    await press("Escape");
    await settle();
    assert.equal(closed, 1);
  });

  test("SSH saves retain optimistic concurrency and block Escape while saving", async () => {
    let finishSave = (_reply: unknown) => {};
    const ssh = await showSsh(() => new Promise((resolve) => { finishSave = resolve; }));
    assert.equal(dialogButton(m.common_save())?.disabled, true);
    await type(ssh.editor(), "Host edited");
    await click(dialogButton(m.common_save()));
    assert.deepEqual(ssh.saves, [{ content: "Host edited", previousContent: "Host original" }]);
    assert.equal(dialogButton(m.settings_page_cancel())?.disabled, true);
    await press("Escape");
    await settle();
    assert.equal(dialogs().length, 1);
    assert.equal(ssh.closed(), 0);

    finishSave({ ok: true });
    await settle();
    const { queryClient, queries } = ssh.workspace;
    assert.deepEqual(queryClient.getQueryData(queries.getSshConfigQuery().queryKey), { path: "/tmp/config", content: "Host edited" });
    await press("Escape");
    await settle();
    assert.equal(ssh.closed(), 1);
    assert.equal(dialogs().length, 0);
  });

  const outsideClick = () => act(async () => {
    document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    document.body.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
    document.body.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  for (const [trigger, dismiss] of [
    ["Escape", () => press("Escape")],
    ["outside click", outsideClick],
    ["cancel button", () => click(dialogButton(m.settings_page_cancel()))],
  ] as const) {
    test(`SSH ${trigger} waits for discard consent and retains the draft when declined`, async () => {
      const ssh = await showSsh();
      await type(ssh.editor(), "edited");
      await dismiss();
      await settle();
      assert.equal(dialogs().length, 2);
      assert.match(dialogs()[1].textContent ?? "", new RegExp(m.ssh_config_discard_changes()));

      const sshCancel = () => buttonIn(dialogs()[0], m.settings_page_cancel());
      assert.equal(sshCancel()?.disabled, true);

      await click(buttonIn(dialogs()[1], m.common_cancel()));
      assert.equal(sshCancel()?.disabled, false);
      assert.equal(dialogs().length, 1);
      assert.equal(ssh.editor().value, "edited");
      assert.equal(ssh.closed(), 0);

      await dismiss();
      await settle();
      await click(find("button", m.common_confirm()));
      assert.equal(dialogs().length, 0);
      assert.equal(ssh.closed(), 1);
    });
  }

  /** A page holding `manager`'s dialogs, shown or hidden as a workspace is. */
  const page = (manager: ReturnType<typeof createDialogs>, mode: ActivityProps["mode"]) => <Activity mode={mode}><manager.DialogManager /></Activity>;

  test("returning to a hidden workspace removes dialogs dismissed while it was hidden", async () => {
    const manager = createDialogs();
    const { rerender } = await render(page(manager, "visible"));
    let finish = () => {};
    const show = (title: string, onConfirm: () => void | Promise<void>) => act(async () => { manager.showConfirmDialog({ title, description: undefined, onConfirm, onCancel: "close" }); });
    await show("Connect", () => new Promise<void>((resolve) => { finish = resolve; }));
    await click(dialogButton(m.common_confirm()));

    await rerender(page(manager, "hidden"));
    await act(async () => { finish(); });
    await show("Keep open", () => {});
    await rerender(page(manager, "visible"));
    await settle();
    assert.deepEqual(dialogs().map((element) => element.textContent?.includes("Keep open")), [true]);
  });

  test("a dialog shown for a workspace that has never been on screen opens once it is", async () => {
    const manager = createDialogs();
    const { rerender } = await render(page(manager, "hidden"));
    await act(async () => { manager.showConfirmDialog({ title: "Move chat", description: undefined, onConfirm: () => {}, onCancel: "close" }); });
    await settle();
    assert.equal(dialogs().length, 0);

    await rerender(page(manager, "visible"));
    await settle();
    assert.deepEqual(dialogs().map((element) => element.textContent?.includes("Move chat")), [true]);
  });
});

describe("environment variable requests", () => {
  const request = (variables: EnvRequestVar[], extra = {}): ChatPart => ({
    id: "env_1",
    type: "prompt",
    prompt: { kind: "env", resolved: false, nativeId: "env_1", question: "Logging the sweep to W&B", variables, ...extra },
  });
  interface SavedEnv { vars: unknown[]; projectVars: unknown[] }

  /** Chat `s`, its agent waiting on `card`; the server holds `saved` for project `p`. */
  async function waiting(card: ChatPart, saved: SavedEnv = { vars: [], projectVars: [] }) {
    const chat = await renderChat("/projects/p/tasks/s", {
      sessions: [session("s", { busy: true })],
      transcripts: { s: [userMessage("u1", "start the sweep"), assistantMessage("a1", [card], "u1")] },
      routes: {
        "GET /api/settings/env": () => saved,
        "POST /api/chat/sessions/s/respond": () => ({ ok: true }),
      },
    });
    const form = () => document.querySelector("form.env")!;
    return {
      form,
      text: () => form().textContent ?? "",
      field: (name: string) => form().querySelector<HTMLInputElement>(`input[aria-label="${m.a11y_value_for({ name: ltr(name) })}"]`)!,
      button: (label: string) => [...form().querySelectorAll("button")].find((element) => element.textContent === label) ?? null,
      answers: () => chat.requests.filter(({ request }) => request === "POST /api/chat/sessions/s/respond").map(({ body }) => body),
      interrupted: () => chat.requests.some(({ request }) => request === "POST /api/chat/sessions/s/interrupt"),
    };
  }

  test("an env card saves to this project by default and warns on a mismatch without blocking", async (t) => {
    const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    let reportValidation = (_names: string[]) => {};
    Object.defineProperty(globalThis, "Worker", {
      configurable: true,
      value: class {
        onmessage: ((event: { data: string[] }) => void) | null = null;
        postMessage() { reportValidation = (names) => this.onmessage?.({ data: names }); }
        terminate() {}
      },
    });
    t.after(() => {
      if (original) Object.defineProperty(globalThis, "Worker", original);
      else Reflect.deleteProperty(globalThis, "Worker");
    });

    const view = await waiting(request([
      { name: "WANDB_API_KEY", description: "From wandb.ai/authorize", secret: true, pattern: "^[0-9a-f]{40}$", example: "40 hex characters" },
      { name: "WANDB_PROJECT", secret: false },
    ]));

    assert.ok(view.text().includes("Logging the sweep to W&B"));
    assert.ok(view.text().includes("From wandb.ai/authorize"));
    assert.equal(view.field("WANDB_API_KEY").type, "password");
    assert.equal(view.field("WANDB_PROJECT").type, "text");
    assert.equal(view.button(m.common_save())?.disabled, true);

    await type(view.field("WANDB_API_KEY"), "not-hex");
    assert.equal(view.button(m.common_save())?.disabled, false);
    const warning = m.chat_env_mismatch_example({ example: ltr("40 hex characters") });
    assert.ok(!view.text().includes(warning));
    await act(async () => { reportValidation(["WANDB_API_KEY"]); });
    assert.ok(view.text().includes(warning));
    assert.equal(view.button(m.common_save())?.disabled, false);

    const scope = m.chat_env_this_project();
    const trigger = view.button(scope);
    assert.equal(trigger?.getAttribute("aria-haspopup"), "menu");
    assert.equal(trigger?.closest("p")?.textContent, m.chat_env_footer({ scope }));
    await click(view.button(m.common_save()));

    assert.deepEqual(view.answers(), [{
      promptId: "env_1",
      approve: true,
      env: [{ name: "WANDB_API_KEY", value: "not-hex", scope: "project", mismatched: true }],
    }]);
  });

  test("choosing all projects on the env card applies to each value entered", async () => {
    const view = await waiting(request([
      { name: "HF_TOKEN", secret: true },
      { name: "WANDB_PROJECT", secret: false },
    ]), { vars: [{ key: "HF_TOKEN", maskedValue: "hf_…abcd", inProcessEnv: false }], projectVars: [] });

    assert.ok(!view.text().includes(m.chat_env_saved()));
    await type(view.field("HF_TOKEN"), "hf_test");
    await type(view.field("WANDB_PROJECT"), "sweeps");
    const trigger = view.button(m.chat_env_this_project());
    await click(trigger);
    assert.ok(find('[role="menuitemradio"][aria-checked="true"]', m.chat_env_save_to_project()));
    await press("Escape");
    assert.equal(trigger?.getAttribute("aria-expanded"), "false");
    assert.equal(view.interrupted(), false);

    await click(trigger);
    await click(find('[role="menuitemradio"]', m.chat_env_save_for_all_projects()));

    assert.deepEqual(view.answers(), []);
    const scope = m.chat_env_all_projects();
    const selected = view.button(scope);
    assert.equal(selected?.getAttribute("aria-expanded"), "false");
    assert.equal(selected?.closest("p")?.textContent, m.chat_env_footer({ scope }));
    assert.ok(view.text().includes(m.chat_env_saved()));
    await click(view.button(m.common_save()));
    assert.deepEqual(view.answers(), [{
      promptId: "env_1",
      approve: true,
      env: [
        { name: "HF_TOKEN", value: "hf_test", scope: "global", mismatched: false },
        { name: "WANDB_PROJECT", value: "sweeps", scope: "global", mismatched: false },
      ],
    }]);
  });

  test("declining an env card sends no values, and a saved variable is marked", async () => {
    const view = await waiting(
      request([{ name: "HF_TOKEN", secret: true }]),
      { vars: [], projectVars: [{ key: "HF_TOKEN", maskedValue: "hf_…abcd", inProcessEnv: false }] },
    );
    assert.ok(view.text().includes(m.chat_env_saved()));
    await click(view.button(m.chat_env_decline()));
    assert.deepEqual(view.answers(), [{ promptId: "env_1", approve: false }]);
  });

  test("valid names shared with object properties start blank and can be saved", async () => {
    const names = ["constructor", "toString", "__proto__"];
    const view = await waiting(request(names.map((name) => ({ name, secret: false }))));

    for (const name of names) assert.equal(view.field(name).value, "");
    assert.ok(view.button(m.common_save())?.disabled);
    await type(view.field("__proto__"), "configured");
    await click(view.button(m.common_save()));

    assert.deepEqual(view.answers(), [{
      promptId: "env_1",
      approve: true,
      env: [{ name: "__proto__", value: "configured", scope: "project", mismatched: false }],
    }]);
  });

  test("an answered env card records where each variable went, never its value", async () => {
    await renderChat("/projects/p/tasks/s", {
      transcripts: { s: [userMessage("u1", "start"), assistantMessage("a1", [request([
        { name: "WANDB_API_KEY", secret: true, savedTo: "global" },
        { name: "WANDB_ENTITY", secret: false },
      ], { resolved: true, approved: true })], "u1")] },
    });
    const text = document.body.textContent ?? "";
    assert.ok(text.includes(m.chat_env_saved_global({ name: ltr("WANDB_API_KEY") })));
    assert.ok(text.includes(m.chat_env_left_unset({ name: ltr("WANDB_ENTITY") })));
    assert.equal(document.querySelector("form.env"), null);
  });
});

describe("terminal", () => {
  test("OSC 8 and plain terminal links open HTTP URLs without a confirmation", async (t) => {
    const { mountTerminal } = await terminalWith("links");
    const opened = t.mock.method(window, "open", () => null);
    const { terminal, dispose } = mountTerminal(document.body.appendChild(document.createElement("div")), false, true);
    t.after(dispose);
    const { linkHandler } = terminal.options;
    assert.ok(linkHandler && fakes.webLinkHandler, "both kinds of link have a handler");
    const event = new MouseEvent("click");
    const range: IBufferRange = { start: { x: 1, y: 1 }, end: { x: 12, y: 2 } };
    linkHandler.activate(event, "https://example.com/sign-in", range);
    fakes.webLinkHandler(event, "http://localhost:3000/callback");
    linkHandler.activate(event, "javascript:alert(1)", range);
    assert.deepEqual(opened.mock.calls.map(({ arguments: [url] }) => String(url)), ["https://example.com/sign-in", "http://localhost:3000/callback"]);
    assert.ok(opened.mock.calls.every(({ arguments: [, target, features] }) => target === "_blank" && features === "noopener,noreferrer"));

    terminal.resize(12, 4);
    await new Promise<void>((resolve) => { terminal.write("https://example.com/path", resolve); });
    linkHandler.hover?.(event, "https://example.com/path", range);
    assert.equal(terminal.element?.getAttribute("title"), null, "a visible URL needs no tooltip, even when wrapped");
    linkHandler.hover?.(event, "https://elsewhere.example", range);
    assert.equal(terminal.element?.getAttribute("title"), "https://elsewhere.example");
    linkHandler.leave?.(event, "https://elsewhere.example", range);
    assert.equal(terminal.element?.getAttribute("title"), null);
  });

  test("immediate unmount lets xterm initialize before disposal and removes only its own element", async () => {
    const { mountTerminal } = await terminalWith("lifecycle");
    const tick = () => new Promise<void>((resolve) => { setTimeout(resolve, 10); });
    const wrap = document.body.appendChild(document.createElement("div"));
    const first = mountTerminal(wrap, false);
    first.dispose();
    const second = mountTerminal(wrap, false);
    assert.deepEqual([...wrap.children], [second.terminal.element]);
    await tick();
    assert.deepEqual(fakes.events, ["initialized", "disposed", "initialized"]);

    second.dispose();
    await tick();
    assert.equal(wrap.children.length, 0);
    assert.equal(fakes.terminals.at(-1)?.disposed, true);
    wrap.remove();
  });
});

describe("announcement banner", () => {
  const live = { id: "2026-12-01-a1b2c3d4", message: "Tell us how you use OpenResearch", link: { label: "Book a call", url: "https://example.com/book" } };
  const serveAnnouncement = (announcement: unknown, dismiss: () => unknown = () => ({ ok: true })) => {
    const events: { name?: string; announcement?: string; action?: string }[] = [];
    const dismissed: unknown[] = [];
    serveApp({
      "GET /api/announcement": () => ({ announcement }),
      "POST /api/announcement/dismiss": (init) => { dismissed.push(JSON.parse(String(init.body))); return dismiss(); },
      "POST /api/telemetry/event": (init) => { events.push(JSON.parse(String(init.body))); return { ok: true }; },
    });
    return { dismissed, reported: () => events.filter((event) => event.name === "announcement").map(({ action }) => action) };
  };
  const message = () => find("span", live.message);
  const dismissButton = () => document.querySelector<HTMLButtonElement>(`button[aria-label="${m.announcement_banner_dismiss()}"]`);
  const link = () => find<HTMLAnchorElement>("a", live.link.label);
  // Each test's announcement has its own id: the banner reports each id shown once per page load.

  test("shows the live announcement and dismissing it hides it for good", async () => {
    const { dismissed, reported } = serveAnnouncement(live);
    await renderApp("/");
    assert.ok(message());
    assert.equal(link()?.href, live.link.url);

    await click(dismissButton());
    assert.equal(message(), null);
    assert.equal(dismissButton(), null);
    assert.deepEqual(dismissed, [{ id: live.id }]);
    assert.deepEqual(reported(), ["shown", "dismissed"]);
  });

  test("opening its link counts as dismissing it", async () => {
    const { dismissed, reported } = serveAnnouncement({ ...live, id: "2026-12-01-linked" });
    await renderApp("/");
    link()?.addEventListener("click", (event) => event.preventDefault());
    await click(link());
    assert.equal(message(), null);
    assert.deepEqual(dismissed, [{ id: "2026-12-01-linked" }]);
    assert.deepEqual(reported(), ["shown", "clicked"]);
  });

  test("a dismissal that fails to save keeps the banner and says why", async () => {
    serveAnnouncement({ ...live, id: "2026-12-01-failed" }, () => Response.json({ error: "The store is read-only." }, { status: 500 }));
    await renderApp("/");
    await click(dismissButton());
    assert.ok(message());
    assert.match(find('[role="alert"]', "The store is read-only.")?.textContent ?? "", /read-only/);
  });

  const day = (offset: number) => {
    const date = new Date();
    date.setDate(date.getDate() + offset);
    return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
  };

  test("an announcement still shows on its last day", async () => {
    serveAnnouncement({ ...live, id: "2026-12-01-today", until: day(0) });
    await renderApp("/");
    assert.ok(message());
  });

  test("an announcement past its last day stays hidden", async () => {
    serveAnnouncement({ ...live, id: "2026-12-01-yesterday", until: day(-1) });
    await renderApp("/");
    assert.equal(message(), null);
  });
});
