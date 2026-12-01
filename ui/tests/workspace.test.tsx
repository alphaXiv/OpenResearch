import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, test, type TestContext } from "node:test";
import { QueryObserver, type QueryClient } from "@tanstack/react-query";
import { act, useRef, useState } from "react";
import * as demo from "../src/api.ts";
import type { ChatSession, Experiment, Project, Run } from "../src/api.ts";
import { m } from "../src/paraglide/messages.js";
import * as live from "../src/queries/live.ts";
import { globalResumeLocation, projectResumeLocation } from "../src/routeResume.ts";
import { createWorkspaceRouter } from "../src/router.tsx";
import { normalizedPaneSearch } from "../src/routes/projects.$projectId.tsx";
import { linkedPaperId } from "../src/routes/reproduce.$.tsx";
import { createWorkspace, type Workspace } from "../src/workspace.tsx";
import * as workspace from "../src/workspaceState.ts";
import type { Pane, ProjectWorkspace, TaskWorkspace } from "../src/workspaceState.ts";
import * as tabs from "../src/workspaceTabs.ts";
import type { RightPaneSessionState } from "../src/workspaceTabs.ts";
import { clients, navigate, render, renderApp, serve, serveApp, settle, streams } from "./render.ts";

/** A promise the test settles by hand, outside React. */
function deferred<T = void>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

const fetchUrl = (input: string | URL | Request) => (input instanceof Request ? input.url : String(input));

describe("workspace data stays on its machine", () => {
  function machine(t: TestContext, id: string) {
    const created = createWorkspace(id, `/_orx/workspaces/${id}`);
    t.after(() => created.queryClient.clear());
    return created;
  }

  test("queries bind their keys and destinations before another machine is selected", async (t) => {
    const requests: string[] = [];
    t.mock.method(globalThis, "fetch", async (input: string | URL | Request) => {
      const url = fetchUrl(input);
      requests.push(url);
      return Response.json({ projects: [{ id: "same-project-id", name: url.includes("/alpha/") ? "Alpha" : "Beta" }] });
    });
    const alpha = machine(t, "alpha"), beta = machine(t, "beta");
    const options = alpha.queries.listProjectsQuery();
    const betaOptions = beta.queries.listProjectsQuery();
    await beta.queryClient.fetchQuery(betaOptions);
    await alpha.queryClient.fetchQuery(options);
    assert.deepEqual(requests, ["/_orx/workspaces/beta/api/projects", "/_orx/workspaces/alpha/api/projects"]);
    assert.equal(options.queryKey[1], "alpha");
    assert.equal(alpha.queryClient.getQueryData(options.queryKey)?.[0].name, "Alpha");
    assert.equal(beta.queryClient.getQueryData(betaOptions.queryKey)?.[0].name, "Beta");
  });

  test("a multi-step mutation stays on its initiating machine across an await", async (t) => {
    const pending = deferred<Response>();
    const writes: [string, unknown][] = [];
    t.mock.method(globalThis, "fetch", async (input: string | URL | Request, init: RequestInit = {}) => {
      const url = fetchUrl(input);
      if (url.endsWith("/ui-state") && init.method !== "POST") return pending.promise;
      writes.push([url, JSON.parse(String(init.body))]);
      return Response.json({ workspace: null });
    });
    const alpha = machine(t, "alpha"), beta = machine(t, "beta");
    const operation = (async () => {
      await alpha.api.getUiState();
      await alpha.api.updateUiState({ tourCompleted: true });
    })();
    await beta.api.updateUiState({ tourCompleted: false });
    pending.resolve(Response.json({ workspace: null }));
    await operation;
    assert.deepEqual(writes, [
      ["/_orx/workspaces/beta/api/settings/ui-state", { tourCompleted: false }],
      ["/_orx/workspaces/alpha/api/settings/ui-state", { tourCompleted: true }],
    ]);
  });

  test("a late mutation invalidates only its machine's cache", async (t) => {
    const pending = deferred<Response>();
    t.mock.method(globalThis, "fetch", () => pending.promise);
    const alpha = machine(t, "alpha"), beta = machine(t, "beta");
    const alphaKey = alpha.queries.getProjectSettingsQuery("p").queryKey;
    const betaKey = beta.queries.getProjectSettingsQuery("p").queryKey;
    alpha.queryClient.setQueryData(alphaKey, { k8sNamespace: "alpha" });
    beta.queryClient.setQueryData(betaKey, { k8sNamespace: "beta" });
    const write = alpha.api.updateProjectSettings("p", { k8sNamespace: "updated" });
    pending.resolve(Response.json({ k8sNamespace: "updated" }));
    await write;
    await new Promise(setImmediate);
    assert.equal(alpha.queryClient.getQueryState(alphaKey)?.isInvalidated, true);
    assert.equal(beta.queryClient.getQueryState(betaKey)?.isInvalidated, false);
    assert.equal(beta.queryClient.getQueryData(betaKey)?.k8sNamespace, "beta");
  });

  test("resource links and terminal URLs use the same destination and reject another machine's link", (t) => {
    const alpha = machine(t, "alpha"), beta = machine(t, "beta");
    const links = [
      alpha.api.projectFileUrl("p", "plot.png"),
      alpha.api.artifactUrl("p", "plot.png"),
      alpha.api.chatAttachmentUrl("image.png"),
      alpha.api.absoluteFileUrl("/tmp/plot.png"),
      alpha.api.overleafUploadUrl("p", "paper.tex"),
    ];
    for (const value of links) {
      assert.ok(value.startsWith("/_orx/workspaces/alpha/api/"));
      assert.equal(alpha.url(value), value);
      assert.throws(() => beta.url(value), /another workspace/);
    }
    assert.throws(() => alpha.url("http://localhost/_orx/workspaces/beta/api/projects"), /another workspace/);
    assert.equal(alpha.url("http://localhost/api/projects"), "/_orx/workspaces/alpha/api/projects");
    assert.equal(alpha.socketUrl("/_orx/ssh/connect").href, "ws://localhost/_orx/workspaces/alpha/_orx/ssh/connect");
    assert.equal(alpha.url("https://example.com/paper"), "https://example.com/paper");
  });

  test("a chat attachment is served at its folder and name, each encoded alone", (t) => {
    const { api } = machine(t, "alpha");
    assert.equal(api.chatAttachmentUrl("3f8fc1977462/my image.png"), "/_orx/workspaces/alpha/api/chat/attachments/3f8fc1977462/my%20image.png");
    assert.equal(api.chatAttachmentUrl("att-1__plot.png"), "/_orx/workspaces/alpha/api/chat/attachments/att-1__plot.png");
  });

  test("retiring a workspace aborts pending work and rejects a late parsed mutation", async (t) => {
    const pending = deferred<Response>();
    let signal: AbortSignal | null | undefined;
    t.mock.method(globalThis, "fetch", (_input: string | URL | Request, init: RequestInit = {}) => {
      signal = init.signal;
      return pending.promise;
    });
    const alpha = machine(t, "alpha"), beta = machine(t, "beta");
    const key = beta.queries.listProjectsQuery().queryKey;
    beta.queryClient.setQueryData(key, [{ id: "same", name: "Beta" } as Project]);
    const write = alpha.api.updateUiState({ tourCompleted: true });
    alpha.replaceWorkspace();
    assert.equal(signal?.aborted, true);
    pending.resolve(Response.json({ workspace: null }));
    await assert.rejects(write, { name: "AbortError" });
    assert.equal(beta.queryClient.getQueryData(key)?.[0].name, "Beta");
  });

  test("engine log reads and run actions stay on their initiating machine", async (t) => {
    const requests: string[] = [];
    t.mock.method(globalThis, "fetch", async (input: string | URL | Request) => {
      requests.push(fetchUrl(input));
      return Response.json({ kind: "data", ident: "log", start: 0, data: "", eof: true, len: 0, kept: [] });
    });
    const alpha = machine(t, "alpha"), beta = machine(t, "beta");
    await alpha.api.fetchLogPage("run", 0, 10, null);
    await beta.api.retryEngineHost("gpu-box");
    await alpha.api.abandonRun("run");
    assert.deepEqual(requests, [
      "/_orx/workspaces/alpha/api/runs/run/log?start=0&end=10",
      "/_orx/workspaces/beta/api/compute/hosts/gpu-box/retry",
      "/_orx/workspaces/alpha/api/runs/run/abandon",
    ]);
  });
});

describe("saved locations and panes", () => {
  interface Locations { valid: string[]; invalid: string[]; legacy: string[] }
  const locations: Locations = JSON.parse(readFileSync(new URL("../../tests/contracts/locations.json", import.meta.url), "utf8"));

  const panes: Pane[] = [
    ...(["experiments", "files", "artifacts", "terminal"] as const).map((view): Pane => ({ kind: "home", view })),
    { kind: "experiment", experimentId: "experiment", view: "overview" },
    { kind: "experiment", experimentId: "experiment", view: "terminal", runId: "run" },
    { kind: "file", path: "paper.tex" },
    { kind: "file", path: "研究/figure +100%?draft#１.tex", source: "repo", sessionId: "session α", ref: "feature/分析", line: 12 },
    { kind: "file", path: "figure.svg", source: "artifacts" },
    { kind: "file", path: "/tmp/paper.tex", source: "abs", line: Number.MAX_SAFE_INTEGER },
    { kind: "code", experimentId: "experiment", branch: "main", view: "files" },
    { kind: "code", experimentId: "experiment", branch: "feature", view: "changes" },
    { kind: "plan", sessionId: "session", promptId: "prompt" },
    { kind: "subagent", sessionId: "session", spawnPartId: "part" },
    { kind: "side", sessionId: "session" },
    { kind: "side", sessionId: null },
  ];

  test("every pane variant round-trips through a concrete task URL", () => {
    for (const pane of panes) {
      assert.deepEqual(workspace.parsePane(pane), pane);
      const location = workspace.taskLocation("project α", "task % +", pane);
      assert.equal(workspace.safeLocation(location), location);
      const url = new URL(location, "http://localhost:8080");
      assert.deepEqual(workspace.parsePane(JSON.parse(url.searchParams.get("pane") ?? "null")), pane);
      assert.deepEqual(workspace.parseDestination(url.pathname), {
        kind: "task", projectId: "project α", sessionId: "task % +",
      });
      assert.equal(new URL(location, "http://localhost:9999").pathname, url.pathname);
    }
    assert.equal(workspace.taskLocation("demo", null), "/projects/demo/tasks/new");
    assert.equal(workspace.taskLocation("demo", null, null), "/projects/demo/tasks/new");
    assert.deepEqual(
      workspace.parsePane({ kind: "file", path: "paper.tex", source: null, sessionId: null, ref: null, line: null }),
      { kind: "file", path: "paper.tex" },
    );
    assert.deepEqual(
      workspace.parsePane({ kind: "experiment", experimentId: "exp", view: "overview", runId: null }),
      { kind: "experiment", experimentId: "exp", view: "overview" },
    );
  });

  test("pane validation rejects malformed identifiers, views, line numbers and extra content", () => {
    const badLines = [0, -1, 1.5, Infinity, NaN, Number.MAX_SAFE_INTEGER + 1, "12"].map((line) => ({ kind: "file", path: "file", line }));
    for (const invalid of [
      null, undefined, [], "files", {}, { kind: "unknown" },
      { kind: "home", view: "settings" },
      { kind: "experiment", experimentId: "", view: "overview" },
      { kind: "experiment", experimentId: "exp", view: "files" },
      { kind: "experiment", experimentId: "exp", view: "terminal", runId: "" },
      { kind: "file", path: "" },
      { kind: "file", path: "file", source: "remote" },
      { kind: "file", path: "file", sessionId: "" },
      { kind: "file", path: "file", ref: "" },
      ...badLines,
      { kind: "code", experimentId: "exp", branch: "", view: "files" },
      { kind: "plan", sessionId: "session", promptId: "" },
      { kind: "subagent", sessionId: "", spawnPartId: "part" },
      { kind: "side", sessionId: "" },
      { kind: "side" },
      ...panes.map((pane) => ({ ...pane, content: "do not persist file or transcript content" })),
    ]) assert.equal(workspace.parsePane(invalid), undefined, JSON.stringify(invalid));
  });

  test("only recognized concrete destinations can be saved for automatic resume", () => {
    assert.deepEqual(workspace.parseDestination("/projects/demo"), { kind: "resume", projectId: "demo" });
    assert.deepEqual(workspace.parseDestination("/projects/demo/tasks/new"), { kind: "task", projectId: "demo" });
    for (const location of locations.valid) assert.equal(workspace.safeLocation(location), location);
    for (const location of [...locations.invalid, ...locations.legacy, null, undefined, 42]) {
      assert.equal(workspace.safeLocation(location), null, String(location));
    }
    for (const tab of workspace.settingsTabs) assert.ok(locations.valid.includes(`/projects/demo/settings/${tab}`), tab);
    assert.deepEqual(workspace.parseDestination("/projects/demo/settings/harnesses"), { kind: "settings", projectId: "demo", section: "agents" });
    assert.deepEqual(workspace.parseDestination("/projects/demo/settings/projects"), { kind: "settings", projectId: "demo", section: "integrations" });
    const first = workspace.emptyProjectWorkspace();
    first.tasks.new = { tabs: [] } as unknown as TaskWorkspace;
    assert.deepEqual(workspace.emptyProjectWorkspace(), { version: 1, lastTaskId: null, lastLocation: null, tasks: {} });
  });
});

describe("workspace writer", () => {
  interface Call<T> { value: T; unloading: boolean }
  const unexpected = (error: unknown) => assert.fail(String(error));

  test("coalesces layout updates and a forced flush cancels their timer", async () => {
    const calls: Call<{ panelWidth: number }>[] = [];
    const writer = workspace.createWorkspaceWriter<{ panelWidth: number }>(async (value, unloading) => calls.push({ value, unloading }), unexpected);
    writer.queue({ panelWidth: 400 }, 60_000);
    writer.queue({ panelWidth: 500 }, 60_000);
    assert.equal(calls.length, 0);
    await writer.flush();
    assert.deepEqual(calls, [{ value: { panelWidth: 500 }, unloading: false }]);
    await writer.flush();
    await writer.retry();
    assert.equal(calls.length, 1);
  });

  test("serializes saves and keeps the latest pending snapshot during unload", async () => {
    const calls: Call<string>[] = [];
    const first = deferred();
    const writer = workspace.createWorkspaceWriter<string>(async (value, unloading) => {
      calls.push({ value, unloading });
      if (value === "first") await first.promise;
    }, unexpected);
    writer.queue("first", 60_000);
    const flushing = writer.flush();
    writer.queue("intermediate", 60_000);
    writer.queue("latest", 60_000);
    await writer.flush(true);
    assert.deepEqual(calls, [{ value: "first", unloading: false }]);
    first.resolve();
    await flushing;
    assert.deepEqual(calls, [
      { value: "first", unloading: false }, { value: "latest", unloading: true },
    ]);
  });

  test("reports failed saves, retries them, and never retries over newer state", async () => {
    const calls: string[] = [];
    const errors: unknown[] = [];
    const error = new Error("disk unavailable");
    let failing = true;
    const writer = workspace.createWorkspaceWriter<string>(async (value) => {
      calls.push(value);
      if (failing) throw error;
    }, (reported) => errors.push(reported));
    writer.queue("original", 60_000);
    await writer.flush();
    assert.deepEqual(errors, [error]);
    failing = false;
    await writer.retry();
    assert.deepEqual(calls, ["original", "original"]);
    failing = true;
    writer.queue("failed", 60_000);
    await writer.flush();
    writer.queue("newer", 60_000);
    failing = false;
    await writer.retry();
    await writer.retry();
    assert.deepEqual(calls, ["original", "original", "failed", "newer"]);
  });

  test("a failed in-flight save does not discard a queued project snapshot", async () => {
    const first = deferred();
    const calls: string[] = [];
    const errors: unknown[] = [];
    const writer = workspace.createWorkspaceWriter<string>(async (value) => {
      calls.push(value);
      if (value === "first") await first.promise;
    }, (reported) => errors.push(reported));
    writer.queue("first", 60_000);
    const flushing = writer.flush();
    writer.queue("latest", 60_000);
    const error = new Error("request failed");
    first.reject(error);
    await flushing;
    assert.deepEqual(calls, ["first", "latest"]);
    assert.deepEqual(errors, [error]);
    await writer.retry();
    assert.deepEqual(calls, ["first", "latest"]);
  });

  test("retry during a newer in-flight save cannot queue an obsolete failed snapshot", async () => {
    const calls: string[] = [];
    const newer = deferred();
    const writer = workspace.createWorkspaceWriter<string>(async (value) => {
      calls.push(value);
      if (value === "failed") throw new Error("save failed");
      await newer.promise;
    }, () => {});
    writer.queue("failed", 60_000);
    await writer.flush();
    writer.queue("newer", 60_000);
    const flushing = writer.flush();
    await writer.retry();
    newer.resolve();
    await flushing;
    assert.deepEqual(calls, ["failed", "newer"]);
  });

  test("project writers remain independent and idle unload sends pending metadata immediately", async () => {
    const calls: unknown[][] = [];
    const slow = deferred();
    const first = workspace.createWorkspaceWriter<string>(async (value) => { calls.push(["first", value]); await slow.promise; }, unexpected);
    const second = workspace.createWorkspaceWriter<string>(async (value, unloading) => calls.push(["second", value, unloading]), unexpected);
    first.queue("project-one", 60_000);
    const flushing = first.flush();
    second.queue("project-two", 60_000);
    await second.flush(true);
    assert.deepEqual(calls, [["first", "project-one"], ["second", "project-two", true]]);
    slow.resolve();
    await flushing;
  });
});

describe("project workspace tabs and hydration", () => {
  type HostProps = Parameters<Workspace["projects"]["useProjectWorkspace"]>[0];
  type HostResult = ReturnType<Workspace["projects"]["useProjectWorkspace"]>;
  interface World { props: Omit<HostProps, "state" | "apply" | "getScroll">; state: RightPaneSessionState }
  interface HostBackend {
    load: (id: string) => unknown;
    save?: (id: string, state: ProjectWorkspace) => Promise<unknown>;
  }

  const clean = <T,>(value: T): T => JSON.parse(JSON.stringify(value));

  /** Mounts useProjectWorkspace the way a project page does, over a backend whose project layouts `load` reads and `save` stores. */
  async function host({ load, save = async () => {} }: HostBackend) {
    const local = createWorkspace("local");
    serve(async (path, init) => {
      const id = decodeURIComponent(path.match(/^\/api\/projects\/([^/]+)\/ui-state$/)?.[1] ?? "");
      if (!id) return;
      if (init.method !== "POST") return load(id);
      const state: ProjectWorkspace = JSON.parse(String(init.body));
      await save(id, state);
      return state;
    });
    const readiness: boolean[] = [];
    const scroll: TaskWorkspace["scroll"] = {};
    let setWorld!: (update: (world: World) => World) => void;
    let state!: RightPaneSessionState;
    let result!: HostResult;
    function Host() {
      const [world, set] = useState<World>(() => ({
        props: { projectId: "p", taskKey: "one", isTask: true, firstDemoOpen: false, location: "/projects/p/tasks/one", pane: undefined, sourceModes: {}, revision: 0 },
        state: tabs.initialRightPaneSessionState(),
      }));
      const apply = useRef<HostProps["apply"]>((next, saved, restored) => set((current) => {
        if (restored) {
          Object.assign(scroll, saved?.scroll);
          Object.assign(current.props.sourceModes, saved?.sourceModes);
        }
        return { ...current, state: next };
      })).current;
      setWorld = set;
      state = world.state;
      result = local.projects.useProjectWorkspace({ ...world.props, state: world.state, apply, getScroll: () => scroll });
      readiness.push(result.ready);
      return null;
    }
    const { unmount } = await render(<Host />, local);
    await settle();
    return {
      readiness,
      scroll,
      workspace: local,
      projects: local.projects,
      get result() { return result; },
      get state() { return state; },
      async navigate(projectId: string, taskKey: string, pane: Pane | undefined) {
        await act(() => setWorld(({ props, state: current }) => ({
          props: { ...props, projectId, taskKey, pane, location: workspace.taskLocation(projectId, taskKey === "new" ? null : taskKey, pane) },
          state: {
            ...current,
            rightTab: pane ? tabs.paneTab(pane) : "experiments",
            panelOpen: Boolean(pane),
            selectedRunId: pane?.kind === "experiment" ? pane.runId ?? null : null,
          },
        })));
        await settle();
      },
      unmount,
    };
  }

  const file: Pane = { kind: "file", path: "paper.tex", branchLabel: "experiment-branch", line: 8 };
  const code: Pane = { kind: "code", experimentId: "exp", branch: "experiment-branch", view: "changes" };
  function savedTask(panes: Pane[] = [file, code]) {
    let state = panes.reduce((current, pane) => tabs.applyPane(current, pane), tabs.initialRightPaneSessionState());
    state = tabs.applyPane(state, panes[0]);
    state.rightTab = tabs.paneTab(panes[0]);
    state.panelOpen = true;
    return tabs.rememberWorkspace(state, {}, {});
  }
  const projectWith = (tasks: Record<string, TaskWorkspace>): ProjectWorkspace => ({ ...workspace.emptyProjectWorkspace(), tasks });
  const cachedTask = (app: Awaited<ReturnType<typeof host>>, task: string) => app.projects.getCachedProjectWorkspace("p")?.tasks[task];

  test("all tab variants retain ordering, preview, history, expansion and view metadata", () => {
    const panes: Pane[] = [
      file,
      code,
      { kind: "experiment", experimentId: "exp", view: "terminal", runId: "old" },
      { kind: "plan", sessionId: "one", promptId: "plan" },
      { kind: "subagent", sessionId: "one", spawnPartId: "spawn" },
      { kind: "side", sessionId: "two" },
      { kind: "side", sessionId: null },
    ];
    const saved = savedTask(panes);
    saved.previewKey = tabs.rightTabKey(tabs.paneTab(file));
    saved.expanded = { files: ["src"], [tabs.rightTabKey(tabs.paneTab(code))]: ["src/utils"] };
    saved.scroll = { file: { top: 100, left: 8 } };
    saved.sourceModes = { file: true };
    saved.panelMax = true;
    saved.treeViewport = { x: 24, y: -18, zoom: 1.4 };
    const restored = tabs.restoreWorkspace(saved, file);
    assert.deepEqual(clean(tabs.rememberWorkspace(restored, saved.scroll, saved.sourceModes)), clean(saved));
    const selected = tabs.applyPane(restored, { ...code, view: "files" });
    assert.equal(selected.fileTabs, restored.fileTabs);
    assert.equal(selected.expTabs, restored.expTabs);
    assert.equal(selected.subagentTabs, restored.subagentTabs);
    assert.equal(selected.sideTabs, restored.sideTabs);
    assert.deepEqual([...selected.codeTabs[0].toggled], ["src/utils"]);
    const line = tabs.applyPane(restored, { ...file, line: 20 });
    assert.equal(line.fileTabs[0].branchLabel, "experiment-branch");
    assert.equal(line.fileTabs[0].line, 20);
  });

  test("demo defaults open the welcome pane and keep figures and literature closed", () => {
    assert.equal(tabs.defaultTaskWorkspace("ordinary", true), undefined);
    assert.equal(tabs.defaultTaskWorkspace(demo.DEMO_MAIN_SESSION_ID, false), undefined);
    assert.deepEqual(tabs.defaultTaskWorkspace(demo.DEMO_MAIN_SESSION_ID, true)?.active, { kind: "home", view: "experiments" });
    assert.equal(tabs.defaultTaskWorkspace(demo.DEMO_FIGURE_SESSION_ID, false), undefined);
    assert.equal(tabs.initialRightPaneSessionState(demo.DEMO_FIGURE_SESSION_ID, true).panelOpen, false);
    assert.equal(tabs.defaultTaskWorkspace(demo.DEMO_LITERATURE_SESSION_ID, false), undefined);
  });

  test("delayed hydration cannot save defaults or apply a previous project response", async () => {
    const a = deferred<ProjectWorkspace>(), b = deferred<ProjectWorkspace>();
    const writes: string[] = [];
    const app = await host({ load: (id) => id === "p" ? a.promise : b.promise, save: async (id) => { writes.push(id); } });
    assert.equal(app.result.ready, false);
    assert.equal(writes.length, 0);
    await app.navigate("other", "two", undefined);
    b.resolve(projectWith({ two: savedTask() }));
    await settle();
    assert.equal(app.result.ready, true);
    assert.equal(app.state.fileTabs[0].path, "paper.tex");
    a.resolve(projectWith({ one: savedTask([{ kind: "file", path: "wrong.txt" }]) }));
    await settle();
    assert.equal(app.state.fileTabs[0].path, "paper.tex");
    assert(writes.every((id) => id === "other"));
    await app.unmount();
  });

  test("pane history keeps task readiness and saved tabs; task switches restore the target snapshot", async () => {
    const writes: string[] = [];
    const saved = projectWith({ one: savedTask(), two: savedTask([{ kind: "home", view: "artifacts" }, { kind: "home", view: "terminal" }]) });
    const app = await host({ load: () => saved, save: async (id) => { writes.push(id); } });
    assert.equal(app.state.panelOpen, false);
    assert.equal(cachedTask(app, "one")?.active, null, "a chat shown without a pane is remembered as closed");
    app.readiness.length = 0;
    await app.navigate("p", "one", { ...file, line: 23 });
    assert(app.readiness.every(Boolean));
    assert.equal(app.state.fileTabs[0].line, 23);
    await app.navigate("p", "two", undefined);
    assert.equal(app.state.fileTabs.length, 0);
    assert.equal(app.state.artifactsTabOpen, true);
    assert.equal(app.state.terminalTabOpen, true);
    const remembered = cachedTask(app, "one")?.active;
    assert.equal(remembered?.kind === "file" ? remembered.line : null, 23, "an open panel is remembered when switching chats");
    await app.navigate("p", "one", undefined);
    assert.equal(app.state.fileTabs[0].line, 23);
    assert.equal(app.state.panelOpen, false);
    assert.equal(cachedTask(app, "one")?.active, null, "returning to a chat without a pane saves it closed");
    assert(writes.length > 0);
    await app.unmount();
  });

  test("a panel closed in a chat stays closed after switching away and back", async () => {
    const saved = projectWith({ one: savedTask(), two: savedTask([{ kind: "home", view: "artifacts" }]) });
    const app = await host({ load: () => saved });
    const remembered = (task: string) => cachedTask(app, task)?.active ?? undefined;
    await app.navigate("p", "one", file);
    await app.navigate("p", "two", remembered("two"));
    await app.navigate("p", "one", remembered("one"));
    assert.equal(app.state.panelOpen, true);
    await app.navigate("p", "one", undefined);
    await app.navigate("p", "two", remembered("two"));
    assert.equal(cachedTask(app, "one")?.active, null);
    await app.navigate("p", "one", remembered("one"));
    assert.equal(app.state.panelOpen, false);
    assert.equal(app.state.fileTabs[0].path, "paper.tex");
    await app.unmount();
  });

  test("failed hydration stays read-only until a successful retry", async () => {
    let fail = true;
    const writes: string[] = [];
    const app = await host({
      load: () => fail ? Response.json({ error: "offline" }, { status: 503 }) : projectWith({ one: savedTask() }),
      save: async (id) => { writes.push(id); },
    });
    assert.equal(app.result.error, "offline");
    assert.equal(app.result.ready, false);
    assert.equal(writes.length, 0);
    fail = false;
    await act(() => app.result.retry());
    await settle();
    assert.equal(app.result.error, null);
    assert.equal(app.result.ready, true);
    assert.equal(app.state.fileTabs[0].path, "paper.tex");
    await app.unmount();
  });

  test("creating a task moves its workspace and retains an explicitly closed pane", async () => {
    const key = tabs.fileScrollKey("p", null, tabs.paneTab(file) as tabs.FileViewDef);
    const saved = savedTask();
    saved.scroll[key] = { top: 75, left: 0 };
    saved.sourceModes[key] = true;
    const app = await host({ load: () => projectWith({ new: saved }) });
    await app.navigate("p", "new", undefined);
    app.scroll[key] = { top: 500, left: 2 };
    app.result.capture();
    app.projects.inheritNewTaskWorkspace("p", "created");
    await app.navigate("p", "created", undefined);
    const document = app.projects.getCachedProjectWorkspace("p");
    const newKey = tabs.fileScrollKey("p", "created", tabs.paneTab(file) as tabs.FileViewDef);
    assert.equal(document?.tasks.new, undefined);
    assert.equal(document?.lastTaskId, "created");
    assert.equal(document?.lastLocation, "/projects/p/tasks/created");
    assert.equal(app.state.panelOpen, false);
    assert.equal(document?.tasks.created.scroll[newKey].top, 500);
    assert.equal(document?.tasks.created.sourceModes[newKey], true);
    await app.unmount();
  });

  test("unmount captures scroll changes that are still awaiting their debounce", async () => {
    const writes: ProjectWorkspace[] = [];
    const app = await host({ load: () => projectWith({ one: savedTask() }), save: async (_id, state) => { writes.push(state); } });
    const key = tabs.fileScrollKey("p", "one", tabs.paneTab(file) as tabs.FileViewDef);
    app.scroll[key] = { top: 500, left: 2 };
    await app.unmount();
    await settle();
    assert.equal(writes.at(-1)?.tasks.one.scroll[key].top, 500);
  });

  test("changing runtimes drops queued writes from the previous database", async () => {
    const first = deferred();
    const writes: ProjectWorkspace[] = [];
    const app = await host({ load: () => projectWith({ one: savedTask() }), save: async (_id, state) => { writes.push(state); await first.promise; } });
    await app.navigate("p", "one", file);
    assert.equal(writes.length, 1);
    app.workspace.replaceWorkspace();
    first.resolve();
    await settle();
    assert.equal(writes.length, 1);
    assert.equal(app.projects.getCachedProjectWorkspace("p"), undefined);
    await app.unmount();
  });

  test("selected run descriptors survive tab-close fallback history", () => {
    const overview: Pane = { kind: "experiment", experimentId: "exp", view: "overview" };
    const pinned: Pane = { ...overview, runId: "older-run" };
    let state = tabs.applyPane(tabs.initialRightPaneSessionState(), overview);
    state = tabs.applyPane(state, pinned);
    state = tabs.applyPane(state, file);
    const history = state.tabHistory.filter((tab) => tabs.rightTabKey(tab) !== tabs.rightTabKey(tabs.paneTab(file)));
    assert.deepEqual(tabs.tabPane(history.at(-1)!), pinned);
    const cleared = tabs.applyPane(state, overview);
    const last = tabs.tabPane(cleared.tabHistory.at(-1)!);
    assert.equal(last.kind === "experiment" ? last.runId : null, undefined);
  });

  test("prototype names in task URLs cannot hydrate inherited object values", async () => {
    for (const key of ["constructor", "__proto__", "toString"]) {
      assert.equal(workspace.getTaskWorkspace(workspace.emptyProjectWorkspace(), key), undefined);
      const app = await host({ load: () => workspace.emptyProjectWorkspace() });
      await app.navigate("p", key, undefined);
      assert.equal(app.result.ready, true);
      assert.equal(app.state.fileTabs.length, 0);
      await app.unmount();
    }
  });

  test("deep-linked tabs participate in close fallback after hydration", () => {
    let state = tabs.restoreWorkspace(undefined, file);
    state = tabs.applyPane(state, code);
    const fallback = state.tabHistory.filter((tab) => tabs.rightTabKey(tab) !== tabs.rightTabKey(tabs.paneTab(code))).at(-1);
    assert.deepEqual(clean(tabs.tabPane(fallback!)), file);
    const saved = savedTask([file, code]);
    assert.equal(tabs.rightTabKey(tabs.restoreWorkspace(saved, code).tabHistory.at(-1)!), tabs.rightTabKey(tabs.paneTab(code)));
    assert.deepEqual(tabs.restoreWorkspace(saved, undefined).tabHistory.map(tabs.rightTabKey), saved.history);
  });

  test("session refresh removes missing tasks while preserving concurrent live events", async () => {
    const chat = (id: string) => ({ id }) as ChatSession;
    const requests = [deferred<ChatSession[]>(), deferred<ChatSession[]>()];
    let calls = 0;
    serve((path) => path === "/api/chat/sessions?projectId=p" ? requests[calls++].promise.then((sessions) => ({ sessions })) : undefined);
    const { queryClient, queries } = createWorkspace("local");
    const options = queries.listChatSessionsQuery("p");
    queryClient.setQueryData(options.queryKey, [chat("old"), chat("deleted-offline")]);
    const read = queryClient.fetchQuery({ ...options, staleTime: 0 });
    live.markLiveUpdate(queryClient, options.queryKey, "created-live");
    requests[0].resolve([chat("old")]);
    for (let i = 0; i < 20; i++) await Promise.resolve();
    live.markLiveUpdate(queryClient, options.queryKey, "created-live");
    live.markLiveUpdate(queryClient, options.queryKey, "deleted-live");
    queryClient.setQueryData(options.queryKey, [chat("created-live"), chat("old")]);
    requests[1].resolve([chat("old"), chat("deleted-live")]);
    assert.deepEqual((await read).map((row) => row.id), ["created-live", "old"]);
    queryClient.clear();
  });
});

describe("project page panes follow runs and destinations", () => {
  interface ProjectPage { experiments?: Experiment[]; runs?: () => Run[] | Promise<Run[]> }

  /** The project chat page over a backend whose experiments and run list are these; `emit` sends a server event. */
  async function projectPage({ experiments = [], runs = () => [] }: ProjectPage = {}) {
    serveApp({
      "GET /api/projects": () => ({ projects: [{ id: "p", name: "Project" }] }),
      "GET /api/projects/p/experiments": () => ({ experiments }),
      "GET /api/projects/p/runs": async () => ({ runs: await runs() }),
    });
    const view = await renderApp("/projects/p/tasks/new");
    return {
      ...view,
      pane: () => JSON.parse(new URLSearchParams(location.search).get("pane") ?? "null"),
      content: () => document.querySelector(".right-pane [data-workspace-content]")?.textContent ?? null,
      async emit(type: string, data: unknown) {
        await act(async () => { streams[0].dispatchEvent(new MessageEvent(type, { data: JSON.stringify(data) })); });
        await settle();
      },
    };
  }

  const logs = (runId: string, text = "log") => ({ runId, dataBase64: btoa(text), offset: 0 });
  const runningRun = (id: string, projectId = "p") => ({ id, projectId, experimentId: "exp", status: "running", createdAt: 1, updatedAt: 2 }) as Run;

  test("a newly running experiment leaves the chat pane unchanged", async () => {
    const app = await projectPage({ runs: () => [runningRun("historical")] });
    await app.emit("run.updated", { run: runningRun("new") });
    assert.equal(app.pane(), null);
    await app.emit("run.log", logs("new", ""));
    assert.equal(app.pane(), null);
    await app.emit("run.log", logs("new"));
    assert.equal(app.pane(), null);

    const files: Pane = { kind: "home", view: "files" };
    await navigate(workspace.taskLocation("p", null, files));
    await app.emit("run.updated", { run: runningRun("files-run") });
    await app.emit("run.log", logs("files-run"));
    await app.emit("run.log", logs("new", "more"));
    await app.emit("run.updated", { run: runningRun("historical") });
    await app.emit("run.log", logs("historical"));
    await app.emit("run.log", logs("unknown"));
    await app.emit("run.updated", { run: runningRun("other-project", "other") });
    await app.emit("run.log", logs("other-project"));
    assert.deepEqual(app.pane(), files);

    await navigate("/projects/p/tasks/new");
    await app.emit("run.log", logs("early-log"));
    await app.emit("run.updated", { run: runningRun("early-log") });
    assert.equal(app.pane(), null);
  });

  test("a run baseline resolving after the project page unmounts cannot navigate", async () => {
    const baseline = deferred<Run[]>();
    const app = await projectPage({ runs: () => baseline.promise });
    await app.emit("run.updated", { run: runningRun("new") });
    await app.emit("run.log", logs("new"));
    assert.equal(app.pane(), null);
    await app.unmount();
    baseline.resolve([]);
    await settle();
    assert.equal(location.pathname + location.search, "/projects/p/tasks/new");
  });

  test("code destinations cannot silently substitute another experiment branch", async () => {
    const unavailable = m.model_picker_unavailable();
    const experiment = { id: "exp", projectId: "p", slug: "exp", branchName: "expected", runCommand: "", agentStatus: "", createdAt: 1, updatedAt: 1, archived: false } as unknown as Experiment;
    for (const [experimentId, branch, available] of [["exp", "wrong", false], ["exp", "expected", true], ["missing", "expected", false]] as const) {
      const app = await projectPage({ experiments: [experiment] });
      await navigate(workspace.taskLocation("p", null, { kind: "code", experimentId, branch, view: "changes" }));
      assert.equal(app.content()?.includes(unavailable), !available, `${experimentId}@${branch}`);
      await app.unmount();
    }
  });
});

describe("routes", () => {
  async function match(path: string) {
    const router = createWorkspaceRouter(createWorkspace("routes"), path);
    await router.load();
    return router;
  }
  const leaf = (router: Awaited<ReturnType<typeof match>>) => router.state.matches.at(-1)!;

  /** The query client the app reads through, found by the app's own request for its saved state. */
  const appClient = (family: string): QueryClient => {
    const found = [...clients].find((client) => client.getQueryCache().findAll().some((entry) => entry.queryKey[2] === family));
    assert.ok(found, `no query client has read ${family}`);
    return found;
  };

  test("real file routes distinguish task/new, task IDs, project index, and settings", async () => {
    for (const [path, routeId] of [
      ["/", "/"],
      ["/projects", "/projects/"],
      ["/projects/p", "/projects/$projectId/"],
      ["/projects/p/tasks/new", "/projects/$projectId/tasks/new"],
      ["/projects/p/tasks/old", "/projects/$projectId/tasks/$sessionId"],
      ["/projects/p/skills", "/projects/$projectId/skills"],
      ["/projects/p/settings/settings", "/projects/$projectId/settings/$tab"],
      ["/remote-launch", "/remote-launch"],
    ]) {
      const router = await match(path);
      assert.equal(leaf(router).routeId, routeId, path);
      assert.equal(leaf(router).status, "success", path);
    }
    for (const path of ["/projects/p/settings/git", "/projects/p/settings/unknown", "/projects/p/tasks/%00"]) {
      const invalid = await match(path);
      assert(invalid.state.matches.some((route) => route.status === "notFound"), path);
    }
  });

  test("reproduce links carry arXiv and alphaXiv-exclusive ids through the path exactly", async () => {
    for (const [path, id] of [
      ["/reproduce/2401.10000", "2401.10000"],
      ["/reproduce/1706.03762v2", "1706.03762v2"],
      ["/reproduce/hep-th/9901001", "hep-th/9901001"],
      ["/reproduce/2610.learning-spectrum-matched-shellsort", "2610.learning-spectrum-matched-shellsort"],
      ["/reproduce/a/b/c", null],
      ["/reproduce/a%20b", null],
    ]) {
      const route = leaf(await match(path!));
      assert.equal(route.routeId, "/reproduce/$", path!);
      const params: { _splat?: string } = route.params;
      assert.equal(linkedPaperId(params._splat), id, path!);
    }
  });

  test("a .orx file opened with the app reaches the import page with its path", async () => {
    const route = leaf(await match("/open?file=%2FUsers%2Fada%2Ftiny%20lm.orx"));
    assert.equal(route.routeId, "/open");
    assert.deepEqual(route.search, { file: "/Users/ada/tiny lm.orx" });
  });

  test("a published link opened with the app reaches the import page with its slug", async () => {
    const route = leaf(await match("/open?shared=a1B2c3D4e5F6"));
    assert.equal(route.routeId, "/open");
    assert.deepEqual(route.search, { shared: "a1B2c3D4e5F6" });
  });

  test("project search validates every pane variant and rejects malformed panes", async () => {
    const panes: unknown[] = [
      { kind: "home", view: "files" },
      { kind: "experiment", experimentId: "experiment", view: "terminal", runId: "run" },
      { kind: "file", path: "notes.md", line: 3 },
      { kind: "code", experimentId: "experiment", branch: "main", view: "changes" },
      { kind: "plan", sessionId: "task", promptId: "prompt" },
      { kind: "subagent", sessionId: "task", spawnPartId: "part" },
    ];
    for (const pane of [...panes, { kind: "unknown" }, "broken", null]) {
      const router = await match(`/projects/p/tasks/task?${new URLSearchParams({ pane: JSON.stringify(pane) })}`);
      const { search } = router.matchRoutes(router.state.location).at(-1)!;
      assert.deepEqual("pane" in search ? search.pane : undefined, workspace.parsePane(pane));
    }
    const closed = leaf(await match("/projects/p/tasks/task")).search;
    assert.equal("pane" in closed ? closed.pane : undefined, undefined);
  });

  /** A backend whose saved locations, chat sessions and projects are these. */
  function resumeBackend(
    lastLocation: string | null,
    sessions: Partial<ChatSession>[] = [],
    projects: { id: string }[] = [{ id: "p" }],
    tasks: Record<string, Partial<TaskWorkspace>> = {},
    overrides: Parameters<typeof serveApp>[0] = {},
  ) {
    serveApp({
      "GET /api/settings/ui-state": () => ({ workspace: { lastLocation } }),
      "GET /api/projects/p/ui-state": () => ({ version: 1, lastLocation, tasks }),
      "GET /api/projects": () => ({ projects }),
      "GET /api/chat/sessions": () => ({ sessions }),
      ...overrides,
    });
  }

  test("global resume preserves settings and archived task links, and falls back to an available project for stale redirects", async () => {
    for (const [location, sessions, expected] of [
      ["/projects/p/settings/storage", [], "/projects/p/settings/storage"],
      ["/projects/p/tasks/old", [{ id: "old", projectId: "p", archived: true }], "/projects/p/tasks/old"],
      ["/projects/p/tasks/deleted", [], "/projects/p/tasks/new"],
      ["/projects/deleted/tasks/new", [], "/projects/p/tasks/new"],
      ["/projects/p", [], "/projects/p/tasks/new"],
      ["//elsewhere.test", [], "/projects/p/tasks/new"],
      [null, [], "/projects/p/tasks/new"],
    ] satisfies [string | null, Partial<ChatSession>[], string][]) {
      resumeBackend(location, sessions);
      assert.equal(await globalResumeLocation(createWorkspace("resume")), expected, String(location));
    }
  });

  test("project resume uses API order, keeps remembered pane, and falls back to new when all tasks are archived", async () => {
    const pane: Pane = { kind: "file", path: "notes.md" };
    const sessions = [{ id: "archived", archived: true }, { id: "latest", archived: false }, { id: "older", archived: false }];
    resumeBackend("/projects/p/tasks/deleted", sessions, undefined, { latest: { active: pane } });
    assert.equal(await projectResumeLocation("p", createWorkspace("resume")), workspace.taskLocation("p", "latest", pane));
    resumeBackend("/projects/other/settings/git", [{ id: "archived", archived: true }]);
    assert.equal(await projectResumeLocation("p", createWorkspace("resume")), "/projects/p/tasks/new");
  });

  test("resume uses the current database response and current queued preference; failed reads never become defaults", async () => {
    const saved = "/projects/p/settings/git";
    const queued = createWorkspace("resume");
    resumeBackend(saved);
    queued.persistence.globalWorkspaceWriter.queue({ lastLocation: "/projects/p/skills", railOpen: true, panelWidth: 400, experimentsView: "tree" });
    assert.equal(await globalResumeLocation(queued), "/projects/p/skills");
    resumeBackend(saved, [], [{ id: "other" }]);
    assert.equal(await globalResumeLocation(createWorkspace("resume")), "/projects/other/tasks/new");
    const offline = () => Response.json({ error: "offline" }, { status: 503 });
    const failing = createWorkspace("resume");
    resumeBackend(saved, [], undefined, {}, { "GET /api/settings/ui-state": offline, "GET /api/projects/p/ui-state": offline });
    await assert.rejects(globalResumeLocation(failing), /offline/);
    await assert.rejects(projectResumeLocation("p", failing), /offline/);
  });

  test("malformed pane cleanup removes only the invalid pane and leaves valid descriptors unchanged", () => {
    assert.equal(normalizedPaneSearch("?pane=not-json"), "");
    assert.equal(normalizedPaneSearch("?pane=%7B%7D&other=1"), "?other=1");
    const valid = new URLSearchParams({ pane: JSON.stringify({ kind: "home", view: "files" }) });
    assert.equal(normalizedPaneSearch(`?${valid}`), null);
    assert.equal(normalizedPaneSearch(`?${valid}&${valid}`), "");
  });

  for (const projectId of [undefined, "p"]) {
    for (const cancellation of ["observer removed", "write invalidation", "route left"]) {
      test(`${projectId ? "project" : "global"} resume handles ${cancellation} without a navigation error`, async () => {
        let first = true;
        let signal: AbortSignal | null | undefined;
        const read = projectId ? "GET /api/projects/p/ui-state" : "GET /api/settings/ui-state";
        const saved = projectId ? { version: 1, lastLocation: null, tasks: {} } : { workspace: { lastLocation: null } };
        resumeBackend(null, [], undefined, {}, {
          [read]: (init) => {
            if (!first) return saved;
            first = false;
            signal = init.signal;
            return new Promise(() => {});
          },
        });
        await renderApp(projectId ? `/projects/${projectId}` : "/");
        const family = projectId ? "getProjectUiState" : "getUiState";
        const queryClient = appClient(family);
        const queryKey = queryClient.getQueryCache().findAll().find((entry) => entry.queryKey[2] === family)!.queryKey;
        if (cancellation === "route left") await navigate("/projects/p/skills");
        if (cancellation === "observer removed") new QueryObserver(queryClient, { queryKey, enabled: false }).subscribe(() => {})();
        else await act(() => queryClient.cancelQueries({ queryKey }));
        await settle();

        assert.equal(signal?.aborted, true);
        assert.equal(location.pathname, cancellation === "route left" ? "/projects/p/skills" : "/projects/p/tasks/new");
      });
    }
  }

  test("resume still exposes real failures instead of automatically retrying them", async () => {
    let attempts = 0;
    resumeBackend(null, [], undefined, {}, {
      "GET /api/projects/p/ui-state": () => { attempts++; return Response.json({ error: "HTTP 503" }, { status: 503 }); },
    });
    const { container } = await renderApp("/projects/p");
    const afterRender = attempts;
    await settle();
    // The resume loader and the workspace hook each ask once; a failed query is not cached between them.
    assert.ok(afterRender <= 2);
    assert.equal(attempts, afterRender);
    assert.equal(appClient("getProjectUiState").isFetching(), 0);
    assert.match(container.textContent ?? "", /HTTP 503/);
    assert.equal(location.pathname, "/projects/p");
  });
});
