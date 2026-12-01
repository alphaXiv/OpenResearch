import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { afterEach, describe, test } from "node:test";
import { Activity, act, type ComponentProps } from "react";
import { galleryFetch, groups } from "../gallery/backend.ts";
import { Gallery } from "../gallery/Gallery.tsx";
import type { ChatSession, Experiment, Project, Run } from "../src/api.ts";
import { DetailDrawer } from "../src/components/DetailDrawer.tsx";
import { LogTerminal } from "../src/components/LogTerminal.tsx";
import { RunBanner } from "../src/components/run/RunBanner.tsx";
import type { LogSeek } from "../src/logWindow.ts";
import { m } from "../src/paraglide/messages.js";
import { QueryEvents } from "../src/queries/Events.tsx";
import { chooseFlag } from "../src/queries/projects.ts";
import type { ChatShownRun, Flag, RunMonitor, RunMonitorSummary } from "../src/runMonitor/types.ts";
import { createWorkspace } from "../src/workspace.tsx";
import { click, find, plain, render, serve, settle, streams, type MockEventSource } from "./render.ts";

const fixture = (name: string): RunMonitor => JSON.parse(readFileSync(new URL(`./fixtures/runMonitor/${name}.json`, import.meta.url), "utf8"));
const running = fixture("running");
const flagged = fixture("flagged");
const now = Date.now();

/** Delivers a server event on `source`, the page's first stream unless named. */
const emit = (type: string, data: unknown, source: MockEventSource = streams[0]) =>
  act(async () => { source.dispatchEvent(new MessageEvent(type, { data: JSON.stringify(data) })); });

/** The app calls the stream's `onopen`, which the mock stream never calls itself. */
const open = (source: MockEventSource) => act(async () => {
  const stream = source as unknown as EventSource;
  stream.onopen?.call(stream, new Event("open"));
});

/** The compact monitor every run carries; fields a test leaves out are absent, as from an older server. */
const summary = (extra: Partial<RunMonitorSummary> = {}) => ({
  tone: "running", whole: 0.248, headline: { name: "loss", label: "Loss", value: 2.31 }, sentence: running.sentence,
  bindings: { loss: 2.31 }, signals: running.view.signals, estimate: null, flag: null, rev: 1, generation: "g1", asOf: now, ...extra,
}) as RunMonitorSummary;

const run = (id: string, extra: Partial<Run> = {}): Run => ({
  id, experimentId: `e-${id}`, projectId: "p", chatSessionId: "s", status: "running", createdAt: now - 60_000, startedAt: now - 60_000, updatedAt: now,
  contact: null, cancelling: false, lostReason: null, host: null, backend: { kind: "local_job" }, monitor: summary(), ...extra,
});

describe("monitor events patch the cache", () => {
  type Reply = (response: Response) => void;

  /** Answers the oldest request a test holds open, once the page has made it. */
  async function reply(replies: Reply[], body: unknown) {
    await act(async () => {
      for (let ticks = 0; replies.length === 0; ticks++) {
        assert.ok(ticks < 50, "the page never asked");
        await new Promise((resolve) => setTimeout(resolve));
      }
      replies.shift()!(Response.json(body));
    });
  }

  const { view: _view, parent: _parent, series: _series, rows: _rows, ...body } = running;
  const event = (extra: Record<string, unknown> = {}) => ({
    ...body,
    runId: "r1", rev: running.rev + 1, generation: running.generation, asOf: running.asOf + 1000, seriesRev: running.seriesRev + 1, appendFrom: running.seriesRev,
    append: { loss: [[1250, 2.3]] }, appendRows: {}, dropRows: {}, latest: { loss: 2.3 }, ...extra,
  });

  /** A page with the event stream open and run r1's monitor read once. */
  async function page() {
    serve((path) => path === "/api/runs/r1/monitor" ? running : undefined);
    const workspace = createWorkspace("test");
    const query = workspace.queries.getRunMonitorQuery("r1");
    await render(<QueryEvents />, workspace);
    await act(async () => { await workspace.queryClient.fetchQuery(query); });
    return {
      read: () => workspace.queryClient.getQueryData(query.queryKey)!,
      invalidated: () => workspace.queryClient.getQueryCache().find({ queryKey: query.queryKey })?.state.isInvalidated,
    };
  }

  const shownRun = (extra: Partial<Run> = {}) => run("r1", { updatedAt: 10, monitor: null, ...extra });
  const shownRow = (value: Run) => ({ sessionId: "s", run: value, experimentName: null }) as ChatShownRun;

  test("a monitor event extends the chart in place and ignores a repeat", async () => {
    const { read, invalidated } = await page();
    await emit("run.monitor", event());
    assert.deepEqual(read().series.loss.at(-1), [1250, 2.3]);
    assert.equal(read().latest.loss, 2.3);
    await emit("run.monitor", event());
    assert.equal(read().series.loss.filter(([x]) => x === 1250).length, 1);
    assert.equal(invalidated(), false);
  });

  test("a monitor event carries the newest line of a run still setting up", async () => {
    const { read } = await page();
    const setup = { line: "Computing initial pair counts", stage: null, startsAt: running.asOf + 60_000 };
    await emit("run.monitor", event({ append: {}, seriesRev: running.seriesRev, setup }));
    assert.deepEqual(read().setup, setup);
  });

  test("a same-view stage change applied as an event equals a fresh GET", async () => {
    const { read, invalidated } = await page();
    const fresh: RunMonitor = {
      ...running,
      rev: running.rev + 1,
      phases: [...running.phases, { name: "eval", of: null } as RunMonitor["phases"][number]],
      stageOrder: { index: 1, count: 2, first: 0 },
      progress: running.progress && { ...running.progress, phase: 1, done: 0 },
    };
    const { view: _freshView, parent: _freshParent, series: _freshSeries, rows: _freshRows, ...freshBody } = fresh;
    await emit("run.monitor", { ...freshBody, appendFrom: fresh.seriesRev, append: {}, appendRows: {}, dropRows: {} });
    assert.deepEqual(read(), fresh);
    assert.equal(invalidated(), false);
  });

  test("rows a table gained extend it in place, and a whole table never arrives in an event", async () => {
    const { read, invalidated } = await page();
    const rows = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => ({ task: `t${from + i}`, score: from + i }));
    await emit("run.monitor", event({ append: {}, appendRows: { eval: rows(0, 2) } }));
    await emit("run.monitor", event({ rev: running.rev + 2, seriesRev: running.seriesRev + 2, appendFrom: running.seriesRev + 1, append: {}, appendRows: { eval: rows(2, 3) } }));
    assert.deepEqual(read().rows.eval, rows(0, 3));
    assert.equal(invalidated(), false);
  });

  test("outcome counts are replaced on the same revision that slides the cells window", async () => {
    const { read, invalidated } = await page();
    const original = [{ outcome: "correct", category: "algebra" }];
    await emit("run.monitor", event({
      append: {},
      appendRows: { items: original },
      groups: { items: { category: [{ key: "algebra", ok: 1, n: 1 }] } },
    }));
    const rows = [{ outcome: "error", category: "proofs" }];
    const groups = { items: { category: [{ key: "proofs", ok: 0, n: 1 }] } };
    await emit("run.monitor", event({
      rev: running.rev + 2, seriesRev: running.seriesRev + 2, appendFrom: running.seriesRev + 1,
      append: {}, dropRows: { items: 1 }, appendRows: { items: rows },
      groups,
    }));
    assert.deepEqual(read().rows.items, rows);
    assert.deepEqual(read().groups, groups);
    assert.equal(invalidated(), false);
  });

  test("past the row cap a table slides: its oldest rows leave as new ones come, and nothing is read again", async () => {
    const { read, invalidated } = await page();
    const rows = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => ({ task: `t${from + i}` }));
    let rev = running.rev;
    let seriesRev = running.seriesRev;
    const next = (extra: Record<string, unknown>) => emit("run.monitor", event({ rev: ++rev, seriesRev: ++seriesRev, appendFrom: seriesRev - 1, append: {}, ...extra }));
    await next({ appendRows: { eval: rows(0, 2048) } });
    for (let from = 2048; from < 3000; from += 8) await next({ dropRows: { eval: 8 }, appendRows: { eval: rows(from, from + 8) } });
    await next({ dropRows: { eval: 2 } });
    assert.deepEqual(read().rows.eval, rows(954, 3000));
    await next({ dropRows: { train: 3 } });
    assert.deepEqual(Object.keys(read().rows), ["eval"], "a table the page never held is not made up");
    assert.equal(invalidated(), false);
  });

  test("a gap, a reset or a new generation reads the run again instead of appending", async () => {
    for (const change of [{ appendFrom: running.seriesRev + 5 }, { reset: true }, { generation: "g2" }]) {
      const { read, invalidated } = await page();
      await emit("run.monitor", event(change));
      assert.ok(invalidated(), JSON.stringify(change));
      assert.equal(read().series.loss.length, running.series.loss.length);
      streams.length = 0;
    }
  });

  test("a run update refreshes the run above its chat's composer, never with an older copy", async () => {
    serve(() => undefined);
    const workspace = createWorkspace("test");
    const shown = workspace.queries.listChatShownRunsQuery();
    const cached = () => workspace.queryClient.getQueryData(shown.queryKey)?.runs[0].run;
    workspace.queryClient.setQueryData(shown.queryKey, { source: "shown", runs: [shownRow(shownRun())] });
    await render(<QueryEvents />, workspace);
    await emit("run.updated", { run: shownRun({ updatedAt: 9, status: "done" }) });
    assert.equal(cached()?.status, "running");
    await emit("run.updated", { run: shownRun({ updatedAt: 11, monitor: summary({ tone: "flag" }) }) });
    assert.equal(cached()?.monitor?.tone, "flag");
  });

  test("a shown-runs reply older than a run update never undoes it", async () => {
    const replies: Reply[] = [];
    serve((path) => path === "/api/chat/shown-runs?includeFailures=true" ? new Promise((resolve) => replies.push(resolve)) : undefined);
    const workspace = createWorkspace("test");
    const shown = workspace.queries.listChatShownRunsQuery();
    workspace.queryClient.setQueryData(shown.queryKey, { source: "shown", runs: [shownRow(shownRun())] });
    await render(<QueryEvents />, workspace);
    const refreshed = workspace.queryClient.fetchQuery({ ...shown, staleTime: 0 });
    await emit("run.updated", { run: shownRun({ status: "done", updatedAt: 11 }) });
    await reply(replies, [shownRow(shownRun())]);
    await reply(replies, [shownRow(shownRun({ status: "done", updatedAt: 11 }))]);
    await act(() => refreshed);
    assert.equal(workspace.queryClient.getQueryData(shown.queryKey)?.runs[0].run.status, "done");
  });

  test("a monitor reply that raced an event keeps the event's points", async () => {
    const replies: Reply[] = [];
    serve((path) => path === "/api/runs/r1/monitor" ? new Promise((resolve) => replies.push(resolve)) : undefined);
    const workspace = createWorkspace("test");
    const query = workspace.queries.getRunMonitorQuery("r1");
    workspace.queryClient.setQueryData(query.queryKey, running);
    await render(<QueryEvents />, workspace);
    const refreshed = workspace.queryClient.fetchQuery({ ...query, staleTime: 0 });
    await emit("run.monitor", event());
    await reply(replies, running);
    const caughtUp = { ...running, rev: running.rev + 1, seriesRev: running.seriesRev + 1, series: { loss: [...running.series.loss, [1250, 2.3]] }, latest: { loss: 2.3 } };
    await reply(replies, caughtUp);
    await act(() => refreshed);
    const cached = workspace.queryClient.getQueryData(query.queryKey);
    assert.equal(cached?.rev, running.rev + 1);
    assert.deepEqual(cached?.series.loss.at(-1), [1250, 2.3]);
  });

  test("each shown run keeps its newer copy: a repair or a refetch never puts back an older one, and never keeps an older cached one", async () => {
    const row = (extra: Partial<Run>) => [shownRow(shownRun(extra))];
    const replies: Reply[] = [];
    serve((path) => path === "/api/chat/shown-runs?includeFailures=true" ? new Promise((resolve) => replies.push(resolve)) : undefined);
    const workspace = createWorkspace("test");
    const shown = workspace.queries.listChatShownRunsQuery();
    const cached = () => workspace.queryClient.getQueryData(shown.queryKey)!.runs[0].run;
    workspace.queryClient.setQueryData(shown.queryKey, { source: "shown", runs: row({}) });
    await render(<QueryEvents />, workspace);

    const repaired = workspace.queryClient.fetchQuery({ ...shown, staleTime: 0 });
    await emit("run.updated", { run: shownRun({ updatedAt: 11 }) });
    await reply(replies, row({}));
    await emit("run.updated", { run: shownRun({ updatedAt: 12 }) });
    await reply(replies, row({ status: "done", updatedAt: 13 }));
    await act(() => repaired);
    assert.deepEqual([cached().status, cached().updatedAt], ["done", 13], "the repair's newer row wins");

    workspace.queryClient.setQueryData(shown.queryKey, { source: "shown", runs: row({ status: "failed", updatedAt: 20 }) });
    const refetched = workspace.queryClient.fetchQuery({ ...shown, staleTime: 0 });
    await reply(replies, row({ status: "running", updatedAt: 19 }));
    await act(() => refetched);
    assert.deepEqual([cached().status, cached().updatedAt], ["failed", 20], "an older reply never replaces a newer cached row");
  });
});

describe("run log events", () => {
  test("run logs reach entity observers once and unsubscribe on unmount", async () => {
    const workspace = createWorkspace("local");
    const logs: unknown[] = [];
    function Observer() {
      workspace.events.useOrxEvents({ onRun() {}, onRunLog: (event) => logs.push(event) });
      return null;
    }
    const view = await render(<Observer />, workspace);
    const event = { runId: "fresh-run", dataBase64: "bG9n", offset: 0 };
    workspace.events.emitEntity.onRunLog(event);
    assert.deepEqual(logs, [event]);

    await view.unmount();
    workspace.events.emitEntity.onRunLog(event);
    assert.equal(logs.length, 1);
  });

  test("returning to a retained workspace repairs events missed while its stream was closed", async () => {
    const workspace = createWorkspace("alpha", "/_orx/workspaces/alpha");
    let repairs = 0, authProbes = 0;
    workspace.events.onHarnessAuth(() => authProbes++);
    function Stream() {
      workspace.events.useOrxEventStream({ onRun() {}, onReconnect: () => repairs++ });
      return null;
    }
    const page = (mode: "visible" | "hidden") => <Activity mode={mode}><Stream /></Activity>;
    const { rerender } = await render(page("visible"), workspace);
    await open(streams[0]);
    assert.equal(repairs, 0);
    await rerender(page("hidden"));
    assert.equal(streams[0].readyState, 2);

    await rerender(page("visible"));
    assert.equal(new URL(streams[1].url, location.href).pathname, "/_orx/workspaces/alpha/api/events");
    await open(streams[1]);
    assert.equal(repairs, 1);
    assert.equal(authProbes, 0);
  });

  test("the stream fans engine log growth to its run and host updates to its own subscribers", async () => {
    const [local, remote] = [createWorkspace("local"), createWorkspace("remote", "/_orx/workspaces/remote")];
    function Stream() {
      local.events.useOrxEventStream({ onRun() {} });
      return null;
    }
    await render(<Stream />, local);
    const [source] = streams;
    const remoteHosts: unknown[] = [];
    remote.events.onEngineHost((host) => remoteHosts.push(host));
    local.events.requestHostConnect("gpu-box");
    assert.equal(local.events.takeHostConnect(), "gpu-box");
    assert.equal(remote.events.pendingHostConnect(), null);

    const grown: unknown[] = [];
    const stopLog = local.events.onRunLog("engine-run", (event) => grown.push(event));
    const growth = { runId: "engine-run", dataBase64: "", offset: 4096 };
    await emit("run.log", growth, source);
    await emit("run.log", { ...growth, runId: "other-run" }, source);
    assert.deepEqual(grown, [growth]);
    stopLog();

    const hosts: unknown[] = [];
    const stopHosts = local.events.onEngineHost((host) => hosts.push(host));
    const host = { alias: "gpu-box", status: "backoff", class: "key", sinceMs: 1, nextRetryMs: 2, cause: "timed out" };
    await emit("host.updated", host, source);
    await emit("host.updated", { status: "live" }, source);
    assert.deepEqual(hosts, [host]);
    assert.deepEqual(remoteHosts, []);
    stopHosts();
    await emit("host.updated", host, source);
    assert.equal(hosts.length, 1);
  });
});

type DrawerProps = ComponentProps<typeof DetailDrawer>;
const drawerProps = {
  experiments: [],
  project: {} as Project,
  parentExperiment: null,
  onSelectRun() {},
  onOpenView() {},
  onOpenCode() {},
  onOpenExperiment() {},
  onOpenFile() {},
} satisfies Partial<DrawerProps>;
const experiment = (id: string, extra: Partial<Experiment> = {}) => ({ id, projectId: "p", slug: "lr", ...extra }) as Experiment;

describe("log seek into a real terminal", () => {
  const { evidence } = flagged.flags[0] as Flag & { evidence: NonNullable<Flag["evidence"]> };
  const from = evidence.from!;
  const filler = (n: number, bytes: number) => Array.from({ length: n }, (_, i) => `step ${i + 1} ok`.padEnd(bytes - 1, ".")).join("\n") + "\n";
  // A short log whose line 91 starts at the evidence's first byte.
  const width = Math.floor(evidence.byteFrom / (from - 1));
  const short = filler(from - 2, width);
  const before = short + `step ${from - 1} ok`.padEnd(evidence.byteFrom - short.length - 1, ".") + "\n";
  const log = before + evidence.lines.join("\n") + "\n" + filler(40, 40);
  assert.equal(before.length, evidence.byteFrom);

  /** Serves run r1's log as file `ident`; a read naming another file is told it was replaced. */
  function serveLog(ident = evidence.ident) {
    serve((path) => {
      if (path === "/api/compute/hosts") return [];
      const read = path.match(/^\/api\/runs\/r1\/log\?(.*)$/);
      if (!read) return undefined;
      const query = new URLSearchParams(read[1]);
      if (query.has("ident") && query.get("ident") !== ident) return { kind: "reset", info: { ident, len: log.length } };
      const start = Number(query.get("start"));
      const end = Math.min(Number(query.get("end")), log.length);
      return { kind: "data", ident, start, data: Buffer.from(log.slice(start, end)).toString("base64"), eof: end >= log.length, len: log.length, kept: [[0, log.length]] };
    });
  }

  /** The lines the terminal shows, top first, once they contain `text`. */
  async function shown(container: HTMLElement, text: string) {
    for (let tries = 0; tries < 100; tries++) {
      const rows = [...container.querySelectorAll(".xterm-rows > div")].map((row) => (row.textContent ?? "").trimEnd());
      if (rows.some((row) => row.includes(text))) return rows.filter(Boolean);
      await new Promise((resolve) => setImmediate(resolve));
      await settle();
    }
    assert.fail(`the terminal never showed ${text}`);
  }

  const logRun = run("r1", { experimentId: "e1", createdAt: 1, backend: null, monitor: undefined });
  const drawer = (props: Partial<DrawerProps> = {}) => (
    <DetailDrawer {...drawerProps} experiment={experiment("e1")} view="terminal" runs={[logRun]} selectedRunId="r1" {...props} />
  );

  test("opening evidence on a short log that is already open shows the cited lines at the top, and only that viewer jumps", async () => {
    serveLog();
    const taken: LogSeek[] = [];
    const { container, rerender } = await render(drawer());
    assert.ok((await shown(container, "step 40 ok")).at(-1)?.startsWith("step 40 ok"), "the open log follows its end");

    const seek = { runId: "r1", at: evidence.byteFrom, ident: evidence.ident };
    await rerender(drawer({ logSeek: seek, onLogSeekTaken: (value) => taken.push(value) }));
    const rows = await shown(container, "::orx::");
    assert.equal(rows[0], evidence.lines[0], "the cited line is the first the user sees");
    assert.deepEqual(taken, [seek], "taken once");
    assert.ok(find("button", m.log_follow()), "the log offers to follow again");

    const other = await render(<LogTerminal run={logRun} />);
    assert.ok((await shown(other.container, "step 40 ok")).at(-1)?.startsWith("step 40 ok"), "a viewer the seek wasn't given follows the end");
  });

  test("evidence from a log replaced since it was cited opens the new log at its end and says why", async () => {
    serveLog("2-200");
    const { container } = await render(drawer({ logSeek: { runId: "r1", at: evidence.byteFrom, ident: evidence.ident } }));
    await shown(container, "step 40 ok");
    assert.ok(find('[role="status"]', m.log_replaced_since_cited()));
  });
});

describe("detail drawer run and file destinations", () => {
  const drawerRun = (id: string, experimentId: string, createdAt: number) => run(id, { experimentId, createdAt, status: "done", monitor: undefined });
  const runs = [
    drawerRun("run-old", "experiment-a", 1),
    drawerRun("run-new", "experiment-a", 2),
    drawerRun("foreign-run", "experiment-b", 3),
  ];
  const props = {
    ...drawerProps,
    experiment: experiment("experiment-a", { projectId: "project-a", slug: "example" }),
    view: "terminal",
    runs,
    selectedRunId: null,
    onSelectRun: () => assert.fail("render must not navigate"),
  } satisfies Partial<DrawerProps>;

  /** Renders the drawer over a backend holding chat `sessions`; returns the runs whose logs it read. */
  async function show(overrides: Partial<DrawerProps>, sessions: Partial<ChatSession>[] = []) {
    const logs: string[] = [];
    serve((path) => {
      const log = path.match(/^\/api\/runs\/([^/]+)\/log/);
      if (log) {
        logs.push(log[1]);
        return { generation: "g", offset: 0, dataBase64: "", nextOffset: 0, eof: true };
      }
      if (path === "/api/compute/hosts") return [];
      if (path.startsWith("/api/chat/sessions")) return { sessions };
      if (path.startsWith("/api/projects/project-a/code-tree")) return { root: "repo", branch: "main", entries: ["notes.md"] };
      if (path === "/api/trackio/projects/project-a/runs") return { dashboardUrl: null, project: "p", runs: [] };
    });
    const { container } = await render(<DetailDrawer {...props} {...overrides} />);
    await settle();
    return { container, logs };
  }

  test("terminal uses newest only when the URL omits a run", async () => {
    assert.deepEqual((await show({})).logs, ["run-new"]);
    assert.deepEqual((await show({ selectedRunId: "run-old" })).logs, ["run-old"]);
  });

  test("missing and foreign explicit runs render unavailable without substituting another run", async () => {
    for (const id of ["missing-run", "foreign-run"]) {
      const { container, logs } = await show({ selectedRunId: id });
      assert.deepEqual(logs, []);
      assert.match(container.textContent ?? "", new RegExp(m.model_picker_unavailable()));
    }
  });

  async function openDescribedFile(sessions: Partial<ChatSession>[]) {
    const opened: unknown[][] = [];
    const described = { ...props.experiment, description: '<file path="notes.md" />', chatSessionId: "chat-a", createdAt: 1 };
    const { container } = await show({ view: "overview", experiment: described, onOpenFile: (...args) => opened.push(args) }, sessions);
    const chip = container.querySelector<HTMLButtonElement>(".file-chip");
    assert.equal(chip?.disabled, false);
    await click(chip);
    return opened[0];
  }

  test("a file reference in the overview description opens the file in the experiment's chat", async () => {
    assert.deepEqual((await openDescribedFile([{ id: "chat-a", harness: "claude-code" }])).slice(0, 2), ["notes.md", "chat-a"]);
  });

  test("a file reference opens without the chat once the chat is deleted", async () => {
    assert.deepEqual((await openDescribedFile([{ id: "chat-b" }])).slice(0, 2), ["notes.md", null]);
  });
});

describe("run banner flag choices", () => {
  afterEach(() => window.sessionStorage.clear());

  const item = (value: Run) => ({ sessionId: "s", run: value, experimentName: value.id, experimentSlug: `lr-${value.id}`, runNo: 1, runCount: 1 });
  const named = (label: string) => [...document.querySelectorAll("button")].find((element) => plain(element.textContent) === plain(label)) ?? null;
  const button = (label: string) => find<HTMLButtonElement>(`button[aria-label="${label}"]`);
  const waitingRun = () => run("r1", { monitor: summary({ tone: "flag", flag: { id: "f1", state: "waiting" } }) });
  const ask = () => named(m.run_flag_ask({ agent: "Claude" }));

  /** Chat s's banner over `runs` as the shown-runs query holds them; `update` replaces them as an event would. */
  async function banner(runs: Run[], workspace = createWorkspace("test")) {
    const { queryKey } = workspace.queries.listChatShownRunsQuery();
    const hold = (next: Run[]) => workspace.queryClient.setQueryData(queryKey, { source: "shown", runs: next.map(item) });
    hold(runs);
    const view = await render(<RunBanner sessionId="s" agent="Claude" onOpenRunPage={() => {}} />, workspace);
    return { ...view, update: (next: Run[]) => act(async () => { hold(next); }) };
  }

  interface Choice { requestId: string; choice: string }

  /** Today's server with run r1 flagged and waiting; each flag answer waits until the test gives it. */
  function heldFlag(monitor = () => flagged) {
    const choices: Choice[] = [];
    const answers: ((response: Response | Promise<Response>) => void)[] = [];
    serve((path, init) => {
      const request = `${init.method ?? "GET"} ${path}`;
      if (request === "GET /api/settings/ui-state") return { onboardingCompleted: true };
      if (request === "GET /api/compute/hosts") return [];
      if (request === "GET /api/runs/r1/monitor") return monitor();
      if (request === "POST /api/runs/r1/flag") {
        choices.push(JSON.parse(String(init.body)));
        return new Promise((resolve) => answers.push(resolve));
      }
    });
    const answer = (body: unknown, status = 200) => act(async () => { answers.shift()!(Response.json(body, { status })); });
    const lose = () => act(async () => { answers.shift()!(Promise.reject(new TypeError("Failed to fetch"))); });
    return { choices, answer, lose };
  }

  const askReply = (flag: RunMonitorSummary["flag"] | Flag, rev: number) => ({ flag, run: run("r1", { monitor: summary({ tone: "flag", rev, flag: flag as RunMonitorSummary["flag"] }) }) });

  test("Ask retries reuse the request id and a new Ask after handback gets a new id", async () => {
    const { choices, answer } = heldFlag();
    const workspace = createWorkspace("test");
    await banner([waitingRun()], workspace);
    await settle();
    const first = ask()!;
    await act(async () => { first.click(); first.click(); });
    await act(async () => { named(m.experiments_stop_run())!.click(); });
    assert.equal(choices.length, 1, "one choice in flight, whatever is pressed");
    await answer({ error: "The server is restarting." }, 503);
    await settle();
    await click(first);
    assert.equal(choices.length, 2);
    assert.equal(choices[1].requestId, choices[0].requestId);
    assert.equal(choices[1].choice, "ask");
    const queued: Flag = { ...flagged.flags[0], state: "asking" };
    await answer(askReply(queued, flagged.rev + 1));
    await settle();
    assert.equal(ask(), null);
    const { queryKey } = workspace.queries.getRunMonitorQuery("r1");
    await act(async () => { workspace.queryClient.setQueryData(queryKey, { ...flagged, rev: flagged.rev + 2 }); });
    await settle();
    await click(ask());
    assert.equal(choices.length, 3);
    assert.notEqual(choices[2].requestId, choices[1].requestId, "a new Ask after the handback wakes the agent again");
    await answer(askReply(queued, flagged.rev + 3));
    await settle();
  });

  for (const by of ["agent", "user"] as const) {
    test(`a lost Ask reply gets a new request id when the ${by}'s Ask returns to waiting`, async () => {
      const { choices, answer, lose } = heldFlag();
      const workspace = createWorkspace("test");
      const { queryKey } = workspace.queries.getRunMonitorQuery("r1");
      const view = await banner([waitingRun()], workspace);
      await settle();
      await click(ask());

      const handedBack: Flag = { ...flagged.flags[0], handback: 11, choice: { by, c: "ask", at: now } };
      await view.update([run("r1", { monitor: summary({ tone: "flag", flag: handedBack as RunMonitorSummary["flag"], rev: flagged.rev + 2 }) })]);
      await lose();
      await settle();
      assert.equal(workspace.queryClient.getQueryData(queryKey)?.rev, flagged.rev, "the full monitor still lags");
      await click(ask());
      await answer(askReply({ ...handedBack, state: "asking" }, flagged.rev + 3));
      assert.equal(choices.length, 2);
      assert.notEqual(choices[0].requestId, choices[1].requestId);
    });
  }

  test("a late Ask reply keeps the newer waking status", async () => {
    let monitor = flagged;
    const { answer } = heldFlag(() => monitor);
    const workspace = createWorkspace("test");
    const { container } = await banner([waitingRun()], workspace);
    await render(<QueryEvents />, workspace);
    await settle();
    await click(ask());

    const queued: Flag = { ...flagged.flags[0], state: "asking", choice: { by: "user", c: "ask", at: now } };
    const waking: Flag = { ...queued, state: "waking" };
    const wakingSummary = summary({ tone: "flag", generation: "g2", rev: flagged.rev + 2, flag: waking as RunMonitorSummary["flag"] });
    monitor = { ...flagged, generation: wakingSummary.generation, rev: wakingSummary.rev, asOf: wakingSummary.asOf, flags: [waking] };
    await emit("run.updated", { run: run("r1", { monitor: wakingSummary }) }, streams.at(-1));
    const { queryKey } = workspace.queries.getRunMonitorQuery("r1");
    await act(async () => { await workspace.queryClient.refetchQueries({ queryKey, exact: true }); });
    await settle();
    const status = () => container.querySelector('[data-run-frame] [role="status"]')?.textContent ?? "";
    const beforeReply = status();

    await answer(askReply(queued, flagged.rev + 1));
    await settle();
    assert.match(beforeReply, /Waking/);
    assert.match(status(), /Waking/);
    const shown = workspace.queries.listChatShownRunsQuery();
    assert.equal(workspace.queryClient.getQueryData(shown.queryKey)?.runs[0].run.monitor?.rev, wakingSummary.rev);
  });

  test("a refused Keep going stays where it was, says why and keeps focus", async () => {
    const { choices, answer } = heldFlag();
    await banner([waitingRun()]);
    await settle();
    const keep = named(m.run_flag_keep_going())!;
    keep.focus();
    await click(keep);
    assert.equal(choices[0].choice, "keep");
    assert.ok(named(m.run_flag_keep_going()), "the choice waits for the server's answer in place");
    await answer({ error: "This flag was already answered." }, 409);
    await settle();
    assert.ok(find('[role="alert"]', "This flag was already answered."));
    assert.equal(document.activeElement, named(m.run_flag_keep_going()));
  });

  test("a choice's answer settles only its own flag: a newer flag keeps its choices", async () => {
    const { answer } = heldFlag();
    const workspace = createWorkspace("test");
    const { queryKey } = workspace.queries.getRunMonitorQuery("r1");
    await banner([waitingRun()], workspace);
    await settle();
    await click(named(m.run_flag_keep_going()));
    await act(async () => { workspace.queryClient.setQueryData(queryKey, { ...flagged, rev: flagged.rev + 2, flagId: "f2", flags: [{ ...flagged.flags[0], id: "f2" }] }); });
    await answer({ flag: { ...flagged.flags[0], state: "kept" }, run: waitingRun() });
    await settle();
    assert.equal(workspace.queryClient.getQueryData(queryKey)?.flagId, "f2");
    assert.ok(named(m.run_flag_keep_going()), "the newer flag still asks");
  });

  test("a choice on its way is never forgotten, however long its answer takes, and is let go once answered", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const { choices, answer } = heldFlag();
    // Its own workspace: a second request would queue behind the first, and must not hold up later tests.
    const workspace = createWorkspace("pending");
    const { queryKey } = workspace.queries.flagChoiceQuery("r1", "f1");
    const keep = () => act(async () => {
      void chooseFlag(workspace, { id: "r1" }, "f1", "keep", () => {});
    });
    await keep();
    await act(async () => { t.mock.timers.tick(2 * 3_600_000); });
    await keep();
    await answer({ flag: { ...flagged.flags[0], state: "kept" }, run: waitingRun() });
    await settle();
    assert.equal(choices.length, 1, "nothing on screen, and still one request");
    await act(async () => { t.mock.timers.tick(2 * 3_600_000); });
    assert.equal(workspace.queryClient.getQueryData(queryKey), undefined);
  });

  test("a choice belongs to its flag: collapsing and reopening the strip neither sends it again nor forgets why it was refused", async () => {
    const { choices, answer } = heldFlag();
    const reopen = async () => {
      await click(button(m.run_show_less()));
      await click(button(m.run_show_more()));
    };
    await banner([waitingRun()]);
    await settle();
    await click(named(m.run_flag_keep_going()));
    await reopen();
    await act(async () => {
      named(m.run_flag_keep_going())!.click();
      named(m.experiments_stop_run())!.click();
    });
    await answer({ flag: flagged.flags[0], run: waitingRun() });
    await settle();
    assert.equal(choices.length, 1, "presses while the answer was on its way sent nothing, before or after it came back");

    await click(named(m.run_flag_keep_going()));
    assert.notEqual(choices[1].requestId, choices[0].requestId, "the acknowledged choice gets a new request");
    await answer({ error: "This flag was already answered." }, 409);
    await settle();
    await reopen();
    assert.ok(find('[role="alert"]', "This flag was already answered."), "the refusal outlives the strip that pressed it");
    await click(named(m.run_flag_keep_going()));
    assert.equal(choices[2].requestId, choices[1].requestId, "trying again is the same request");
    await answer({ flag: { ...flagged.flags[0], state: "kept" }, run: waitingRun() });
    await settle();
  });
});

describe("run strip gallery", () => {
  test("every run gallery specimen renders the composer output", async (t) => {
    // A chart sizes itself to its box, which happy-dom never lays out.
    for (const size of ["clientHeight", "clientWidth", "offsetHeight", "offsetWidth"] as const) {
      t.mock.getter(HTMLElement.prototype, size, () => 800);
    }
    const errors = t.mock.method(console, "error");
    globalThis.fetch = galleryFetch;
    const { container } = await render(<Gallery />);
    await settle();

    const entries = groups.flatMap(({ specimens }) => specimens);
    assert.equal(container.querySelectorAll("[data-specimen]").length, entries.length);
    for (const entry of entries) {
      const specimen = container.querySelector(`[data-specimen="${entry.id}"] [data-specimen-output]`);
      const banner = specimen?.querySelector("section[aria-label]");
      assert.ok(specimen && banner, entry.label);
      const sentence = banner.querySelector('[data-part="sentence"], button[aria-haspopup="dialog"][aria-expanded]')
        ?? [...banner.querySelectorAll('[role="status"]')].find((status) => status.textContent?.trim());
      assert.ok(sentence?.textContent?.trim(), entry.label);
      for (const chart of banner.querySelectorAll('svg[role="img"]')) {
        assert.ok(chart.querySelector("path, circle, rect"), `${entry.label}: chart draws no marks`);
      }
      if (entry.pin === "stage") {
        assert.ok(specimen.querySelector('[role="dialog"]')?.textContent?.trim(), entry.label);
      }
      if (entry.pin === "eta" || entry.pin === "stop") {
        assert.ok(specimen.querySelector('[role="tooltip"]')?.textContent?.trim(), entry.label);
      }
    }
    assert.ok(errors.mock.calls.every(({ arguments: [message] }) => message !== "run view block failed to draw"));
  });
});
