import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { QueryObserver, type QueryKey } from "@tanstack/react-query";
import { toast } from "sonner";
import type { ArtifactEntry, ChatSession, ComputeSettings, Experiment, OpenResearchAccount, ProjectFile, QueuedMessage, Run, SidebarChatPage, UiState } from "../src/api.ts";
import {
  applySidebarCards,
  mutCancelQueuedMessage,
  mutDeleteChatSession,
  mutPatchChatSession,
  mutRespondChat,
  mutRetryQueuedMessage,
  mutSelectChatBranch,
  mutSetChatConfiguration,
} from "../src/queries/chat.ts";
import { mutManageArtifactFile, mutManageProjectFile, mutSaveProjectFile } from "../src/queries/files.ts";
import { mutSaveOverleafToken } from "../src/queries/overleaf.ts";
import { mutCancelRun, mutDeleteExperiment, mutSetExperimentArchived } from "../src/queries/projects.ts";
import {
  mutDeleteEnvVar,
  mutRemoveAcpHarness,
  mutSetChatLitSources,
  mutSetComputeDefault,
  mutSetTelemetry,
  mutSignOutOpenResearch,
  mutUpdateProjectSettings,
  mutUpdateUiState,
} from "../src/queries/settings.ts";
import { createWorkspace, type Workspace } from "../src/workspace.tsx";
import { assistantMessage, codex, session } from "./chat.ts";
import { serve } from "./render.ts";

/** A server reply the test hands over when it chooses. */
function pending<T = unknown>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

const refused = (error: string, status = 400) => Response.json({ error }, { status });
const microtasks = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const nextTask = () => new Promise((resolve) => setTimeout(resolve));

function cached<TKey extends QueryKey>(workspace: Workspace, { queryKey }: { queryKey: TKey }) {
  const data = workspace.queryClient.getQueryData(queryKey);
  assert.ok(data, `nothing cached at ${JSON.stringify(queryKey)}`);
  return data;
}

const sidebarData = (sessions: ChatSession[], page: Partial<SidebarChatPage> = {}) => ({
  pages: [{ sessions, next: null, ...page }],
  pageParams: [null],
});

const uiState: UiState = {
  workspace: null,
  onboardingCompleted: true,
  tourCompleted: false,
  preferredAgent: null,
  nestedDelegation: false,
  opencodeFreeModels: false,
  opencodeReviewModel: null,
  favoriteModels: [],
  hiddenModels: [],
  hiddenAgents: [],
  modelSectionOrder: [],
  collapsedModelSections: [],
};

describe("chat mutations", () => {
  const blocked: QueuedMessage = { id: "q1", text: "later", dispatchState: "blocked", error: "agent offline", nextRetryAt: null };

  function setup() {
    const workspace = createWorkspace("chat-mutations");
    const { queryClient, queries } = workspace;
    const sessions = queries.listChatSessionsQuery("p");
    const sidebar = queries.listSidebarChatSessionsQuery("active");
    const messages = queries.getChatMessagesQuery("s");
    queryClient.setQueryData(sessions.queryKey, [session("s"), session("t")]);
    queryClient.setQueryData(sidebar.queryKey, sidebarData([session("s", { updatedAt: 2 }), session("t")]));
    queryClient.setQueryData(messages.queryKey, {
      messages: [assistantMessage("m1", []), assistantMessage("m2", [])],
      queued: [blocked],
      activeLeafId: "m2",
    });

    const reply = pending();
    serve((path, init) => {
      if ((init.method ?? "GET") !== "GET") return reply.promise.then((body) => body instanceof Response ? body.clone() : body);
      if (path.startsWith("/api/chat/sessions?")) return { sessions: queryClient.getQueryData(sessions.queryKey) };
      if (path === "/api/chat/sessions/s/messages") return queryClient.getQueryData(messages.queryKey);
    });
    return {
      workspace,
      reply,
      sessionIds: () => cached(workspace, sessions).map((row) => row.id),
      sidebarIds: () => cached(workspace, sidebar).pages.flatMap((page) => page.sessions.map((row) => row.id)),
      busy: () => cached(workspace, sessions).find((row) => row.id === "s")?.busy,
      snapshot: () => cached(workspace, messages),
    };
  }

  test("a deleted chat leaves the project list and the sidebar at once", async () => {
    const { workspace, reply, sessionIds, sidebarIds } = setup();
    const deleted = mutDeleteChatSession.runAsHeadlessPromise(workspace, session("s"), {});
    assert.deepEqual(sessionIds(), ["t"]);
    assert.deepEqual(sidebarIds(), ["t"]);

    reply.resolve({ ok: true });
    await deleted;
    assert.deepEqual(sessionIds(), ["t"]);
    assert.ok(workspace.deletedSessionIds.has("s"));
  });

  test("a refused delete brings the chat back and reports why", async () => {
    const { workspace, reply, sessionIds, sidebarIds } = setup();
    const deleted = mutDeleteChatSession.runAsHeadlessPromise(workspace, session("s"), {});
    reply.resolve(refused("This chat is still running.", 409));
    await assert.rejects(deleted, { message: "This chat is still running." });
    assert.deepEqual(sessionIds(), ["s", "t"]);
    assert.deepEqual(sidebarIds(), ["s", "t"]);
    assert.ok(!workspace.deletedSessionIds.has("s"));
  });

  test("a removed queued message disappears at once and returns if the server keeps it", async () => {
    const { workspace, reply, snapshot } = setup();
    const removed = mutCancelQueuedMessage.runAsHeadlessPromise(workspace, "s", "q1", {});
    assert.deepEqual(snapshot().queued, []);
    reply.resolve(refused("That message is already being sent.", 409));
    await assert.rejects(removed, { message: "That message is already being sent." });
    assert.deepEqual(snapshot().queued, [blocked]);
  });

  test("retrying a blocked message shows it queued, and blocked again if refused", async () => {
    const { workspace, reply, snapshot } = setup();
    const retried = mutRetryQueuedMessage.runAsHeadlessPromise(workspace, "s", "q1", {});
    assert.equal(snapshot().queued[0].dispatchState, "queued");
    assert.equal(snapshot().queued[0].error, null);
    reply.resolve(refused("The agent is not signed in.", 409));
    await assert.rejects(retried, { message: "The agent is not signed in." });
    assert.deepEqual(snapshot().queued, [blocked]);
  });

  test("an answer turns the chat busy at once and idle again if refused", async () => {
    const { workspace, reply, busy } = setup();
    const answered = mutRespondChat.runAsHeadlessPromise(workspace, session("s"), { promptId: "ask", answers: ["A"] }, {});
    assert.equal(busy(), true);
    reply.resolve(refused("This question was already answered.", 409));
    await assert.rejects(answered, { message: "This question was already answered." });
    assert.equal(busy(), false);
  });

  test("a fork switch shows at once and returns to the shown branch if refused", async () => {
    const { workspace, reply, snapshot } = setup();
    const switched = mutSelectChatBranch.runAsHeadlessPromise(workspace, "s", "m1", {});
    assert.equal(snapshot().activeLeafId, "m1");
    reply.resolve(refused("A turn is running.", 409));
    await assert.rejects(switched, { message: "A turn is running." });
    assert.equal(snapshot().activeLeafId, "m2");
  });

  test("an agent setting shows at once in either configuration shape and rolls back if refused", async () => {
    interface Shapes {
      configOptions?: { currentValue: string }[];
      models?: { currentModelId: string };
    }
    const configOptions = { configOptions: [{ id: "effort", type: "select", name: "Effort", currentValue: "low", options: [] }] };
    const legacy = { models: { currentModelId: "small", availableModels: [] } };
    const cases: [object, string, string, (configuration: Shapes) => string | undefined][] = [
      [configOptions, "effort", "high", (configuration) => configuration.configOptions?.[0].currentValue],
      [legacy, "model", "large", (configuration) => configuration.models?.currentModelId],
    ];
    for (const [nativeConfiguration, optionId, value, shown] of cases) {
      const { workspace, reply } = setup();
      const options = workspace.queries.listChatSessionsQuery("p");
      workspace.queryClient.setQueryData(options.queryKey, [session("s", { nativeConfiguration })]);
      // `nativeConfiguration` is the agent's own JSON, typed `unknown` on the wire.
      const configuration = () => cached(workspace, options)[0].nativeConfiguration as Shapes;

      const saved = mutSetChatConfiguration.runAsHeadlessPromise(workspace, session("s"), optionId, value, {});
      assert.equal(shown(configuration()), value);
      reply.resolve(refused("That choice is not available.", 409));
      await assert.rejects(saved, { message: "That choice is not available." });
      assert.deepEqual(configuration(), nativeConfiguration);
    }
  });
});

describe("chat session settings", () => {
  const row = (id: string, title: string, fields: Partial<ChatSession> = {}) => session(id, { title, ...fields });

  function setup() {
    const workspace = createWorkspace("mutations");
    const options = workspace.queries.listChatSessionsQuery("p");
    workspace.queryClient.setQueryData(options.queryKey, [row("s", "Old"), row("t", "Other")]);
    const reply = pending();
    const requests: string[] = [];
    serve((path, init) => {
      requests.push(`${init.method ?? "GET"} ${path}`);
      if (init.method === "PATCH") return reply.promise;
      if (path.startsWith("/api/chat/sessions?")) return { sessions: [row("s", "Old"), row("t", "Other")] };
    });
    const titles = () => cached(workspace, options).map((row) => row.title);
    return { workspace, reply, requests, titles };
  }

  /** Seeds the sidebar's inbox with s and an older t, and Done with `done`; reads either list back. */
  function sidebar(workspace: Workspace, done: ChatSession[]) {
    const lists = { active: [row("s", "Old"), row("t", "Other", { updatedAt: 0 })], archived: done };
    for (const filter of ["active", "archived"] as const) {
      const { queryKey } = workspace.queries.listSidebarChatSessionsQuery(filter);
      workspace.queryClient.setQueryData(queryKey, sidebarData(lists[filter], { total: lists[filter].length }));
    }
    return (filter: keyof typeof lists) => {
      const [page] = cached(workspace, workspace.queries.listSidebarChatSessionsQuery(filter)).pages;
      return { ids: page.sessions.map((row) => row.id), total: page.total };
    };
  }

  test("a chat setting shows at once and keeps the server's row", async () => {
    const { workspace, reply, titles } = setup();
    const saved = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { title: "New" }, {});
    assert.deepEqual(titles(), ["New", "Other"]);
    reply.resolve({ session: row("s", "New (trimmed)") });
    await saved;
    assert.deepEqual(titles(), ["New (trimmed)", "Other"]);
  });

  test("a refused chat setting rolls back and reports the server's message", async () => {
    const { workspace, reply, titles } = setup();
    const saved = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { title: " " }, {});
    reply.resolve(refused("A chat needs a title."));
    await assert.rejects(saved, { message: "A chat needs a title." });
    assert.deepEqual(titles(), ["Old", "Other"]);
  });

  test("a message sent after a setting waits for it", async () => {
    const { workspace, reply, requests } = setup();
    const saved = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { permissionMode: "auto" }, {});
    const sent = workspace.chat.serialize(async () => { requests.push("send"); });
    await microtasks();
    assert.deepEqual(requests, ["PATCH /api/chat/sessions/s"]);

    reply.resolve({ session: row("s", "Old", { permissionMode: "auto" }) });
    await Promise.all([saved, sent]);
    assert.deepEqual(requests, ["PATCH /api/chat/sessions/s", "send"]);
  });

  test("a message sent while two settings are pending waits for both", async () => {
    const { workspace, reply, requests } = setup();
    const first = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { permissionMode: "auto" }, {});
    const second = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { planMode: true }, {});
    const sent = workspace.chat.serialize(async () => { requests.push("send"); });
    reply.resolve({ session: row("s", "Old") });
    await Promise.all([first, second, sent]);
    assert.deepEqual(requests, ["PATCH /api/chat/sessions/s", "PATCH /api/chat/sessions/s", "send"]);
  });

  test("a refused setting still lets the next message through", async () => {
    const { workspace, reply, requests } = setup();
    const first = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { title: " " }, {});
    const second = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { planMode: true }, {});
    const sent = workspace.chat.serialize(async () => { requests.push("send"); });
    reply.resolve(refused("A chat needs a title."));
    await assert.rejects(first);
    await assert.rejects(second);
    await sent;
    assert.deepEqual(requests, ["PATCH /api/chat/sessions/s", "send"]);
  });

  test("marking a chat done moves it from the inbox to Done at once", async () => {
    const { workspace, reply } = setup();
    const list = sidebar(workspace, [row("newer", "Newer", { archived: true, updatedAt: 2 }), row("older", "Older", { archived: true, updatedAt: 0 })]);
    const saved = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { archived: true }, {});
    assert.deepEqual(list("active"), { ids: ["t"], total: 1 });
    assert.deepEqual(list("archived"), { ids: ["newer", "s", "older"], total: 3 });
    reply.resolve({ session: row("s", "Old", { archived: true }) });
    await saved;
  });

  test("a refused mark-done puts the chat back in the inbox", async () => {
    const { workspace, reply } = setup();
    const list = sidebar(workspace, []);
    const saved = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { archived: true }, {});
    reply.resolve(refused("The chat is gone.", 404));
    await assert.rejects(saved, { message: "The chat is gone." });
    assert.deepEqual(list("active"), { ids: ["s", "t"], total: 2 });
    assert.deepEqual(list("archived"), { ids: [], total: 0 });
  });

  test("a chat marked done that sorts past Done's loaded pages counts without showing", async () => {
    const { workspace, reply } = setup();
    const list = sidebar(workspace, [row("newer", "Newer", { archived: true, updatedAt: 2 })]);
    const { queryKey } = workspace.queries.listSidebarChatSessionsQuery("archived");
    workspace.queryClient.setQueryData(queryKey, (data) => data && { ...data, pages: [{ ...data.pages[0], next: { updatedAt: 2, id: "newer" }, total: 5 }] });

    const saved = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { archived: true }, {});
    assert.deepEqual(list("archived"), { ids: ["newer"], total: 6 });
    reply.resolve({ session: row("s", "Old", { archived: true }) });
    await saved;
  });

  test("a setting on a chat the sidebar does not list leaves the sidebar alone, also when refused", async () => {
    const { workspace, reply } = setup();
    const list = sidebar(workspace, []);
    const { queryKey } = workspace.queries.listSidebarChatSessionsQuery("active");
    // A side chat sits in its project's list but not the sidebar's.
    workspace.queryClient.setQueryData(queryKey, (data) => data && { ...data, pages: [{ ...data.pages[0], sessions: data.pages[0].sessions.filter((row) => row.id !== "t") }] });

    const saved = mutPatchChatSession.runAsHeadlessPromise(workspace, row("t", "Other"), { archived: true }, {});
    assert.deepEqual(list("active").ids, ["s"]);
    reply.resolve(refused("Nope."));
    await assert.rejects(saved);
    assert.deepEqual(list("active").ids, ["s"]);
    assert.deepEqual(list("archived").ids, []);
  });

  test("a move in flight on one machine leaves another machine's counts alone", async () => {
    const { workspace, reply } = setup();
    sidebar(workspace, []);
    const other = createWorkspace("other");
    const otherList = sidebar(other, []);

    const saved = mutPatchChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), { archived: true }, {});
    const scope = other.queries.listSidebarChatSessionsQuery("active").queryKey.slice(0, -2);
    applySidebarCards(other.queryClient, scope, { type: "sidebar", cards: [{ sessionId: "t", session: row("t", "Other"), atWork: false }], totals: { active: 2, archived: 0 } });
    assert.deepEqual(otherList("archived").total, 0);
    reply.resolve({ session: row("s", "Old", { archived: true }) });
    await saved;
  });

  test("deleting a chat re-reads neither list, and a list a resync invalidated still waits for its read", async () => {
    const { workspace } = setup();
    const list = sidebar(workspace, [row("old", "Old", { archived: true })]);
    serve((_, init) => init.method === "DELETE" ? { ok: true } : undefined);
    const options = (filter: "active" | "archived") => workspace.queries.listSidebarChatSessionsQuery(filter);
    const state = (filter: "active" | "archived") => workspace.queryClient.getQueryState(options(filter).queryKey);
    // A server that streams cards counts both sections on every page.
    for (const filter of ["active", "archived"] as const) {
      workspace.queryClient.setQueryData(options(filter).queryKey, (data) => data && { ...data, pages: [{ ...data.pages[0], totals: { active: 2, archived: 1 } }] });
    }

    await workspace.queryClient.invalidateQueries({ queryKey: options("archived").queryKey, refetchType: "none" });
    await mutDeleteChatSession.runAsHeadlessPromise(workspace, row("s", "Old"), {});
    await microtasks();
    assert.deepEqual(list("active").ids, ["t"]);
    assert.equal(state("active")?.isInvalidated, false);
    assert.equal(state("archived")?.isInvalidated, true);
  });
});

describe("project mutations", () => {
  const run = (id: string, experimentId: string): Run => ({
    id,
    experimentId,
    projectId: "p",
    status: "running",
    createdAt: 1,
    updatedAt: 1,
    contact: null,
    cancelling: false,
    lostReason: null,
    host: null,
  });
  const experiment = (id: string, parentExperimentId: string | null = null, archived = false): Experiment => ({
    id,
    projectId: "p",
    parentExperimentId,
    slug: id,
    branchName: id,
    runCommand: "python train.py",
    agentStatus: "idle",
    createdAt: 1,
    updatedAt: 1,
    archived,
  });

  /** A workspace whose writes each wait for the test to answer them. */
  function setup() {
    const workspace = createWorkspace("project-mutations");
    const replies: ReturnType<typeof pending>[] = [];
    serve((_path, init) => {
      if ((init.method ?? "GET") === "GET") return [];
      const reply = pending();
      replies.push(reply);
      return reply.promise;
    });
    return { workspace, replies };
  }

  test("a preference picked twice in a row is not undone by the first reply", async () => {
    const { workspace, replies } = setup();
    const options = workspace.queries.getUiStateQuery();
    workspace.queryClient.setQueryData(options.queryKey, uiState);
    const codexAgent = { harness: "codex", model: null, permissionMode: null, reasoningLevel: null } as const;
    const claudeAgent = { harness: "claude-code", model: "opus", permissionMode: null, reasoningLevel: null } as const;

    const first = mutUpdateUiState.runAsHeadlessPromise(workspace, { preferredAgent: codexAgent }, {});
    const second = mutUpdateUiState.runAsHeadlessPromise(workspace, { preferredAgent: claudeAgent }, {});
    assert.deepEqual(cached(workspace, options).preferredAgent, claudeAgent);

    replies[0].resolve({ ...uiState, preferredAgent: { ...codexAgent, permissionMode: "default" } });
    await first;
    assert.deepEqual(cached(workspace, options).preferredAgent, claudeAgent);
    while (replies.length < 2) await nextTask();
    replies[1].resolve({ ...uiState, preferredAgent: { ...claudeAgent, permissionMode: "default" } });
    await second;
    assert.deepEqual(cached(workspace, options).preferredAgent, { ...claudeAgent, permissionMode: "default" });
  });

  test("deleting an experiment removes it and its runs until the server refuses", async () => {
    const { workspace, replies } = setup();
    const experiments = workspace.queries.listExperimentsQuery("p");
    const runs = workspace.queries.listRunsQuery("p");
    workspace.queryClient.setQueryData(experiments.queryKey, [experiment("a"), experiment("b")]);
    workspace.queryClient.setQueryData(runs.queryKey, [run("r1", "a"), run("r2", "b")]);

    const deleted = mutDeleteExperiment.runAsHeadlessPromise(workspace, { id: "a", projectId: "p" }, {});
    assert.deepEqual(cached(workspace, experiments).map((row) => row.id), ["b"]);
    assert.deepEqual(cached(workspace, runs).map((row) => row.id), ["r2"]);

    replies[0].resolve(refused("Experiment a has a live run."));
    await assert.rejects(deleted, { message: "Experiment a has a live run." });
    assert.deepEqual(cached(workspace, experiments).map((row) => row.id), ["a", "b"]);
    assert.deepEqual(cached(workspace, runs).map((row) => row.id), ["r1", "r2"]);
  });

  test("archiving a region marks the experiments the server names", async () => {
    const { workspace, replies } = setup();
    const experiments = workspace.queries.listExperimentsQuery("p");
    workspace.queryClient.setQueryData(experiments.queryKey, [experiment("a", null, true), experiment("b", "a", true), experiment("c")]);

    const restored = mutSetExperimentArchived.runAsHeadlessPromise(workspace, { id: "b", projectId: "p" }, "region", false, {});
    replies[0].resolve({ ids: ["a", "b"] });
    await restored;
    assert.deepEqual(cached(workspace, experiments).map((row) => row.archived), [false, false, false]);
  });

  test("stopping a run shows it stopping wherever the run is listed", () => {
    const { workspace } = setup();
    const runs = workspace.queries.listRunsQuery("p");
    const shown = workspace.queries.listChatShownRunsQuery();
    workspace.queryClient.setQueryData(runs.queryKey, [run("r1", "a"), run("r2", "a")]);
    workspace.queryClient.setQueryData(shown.queryKey, { source: "shown", runs: [{ sessionId: "s", run: run("r1", "a"), experimentName: null }] });

    void mutCancelRun.runAsHeadlessPromise(workspace, { id: "r1", projectId: "p" }, {});
    assert.deepEqual(cached(workspace, runs).map((row) => row.cancelling), [true, false]);
    assert.equal(cached(workspace, shown).runs[0].run.cancelling, true);
  });

  test("renaming an artifact folder moves everything inside it", () => {
    const { workspace } = setup();
    const artifacts = workspace.queries.getArtifactsQuery("p");
    const file = (path: string): ArtifactEntry => ({ name: path.split("/").at(-1) ?? path, path, isDir: false, size: 1, modifiedAt: 1 });
    const folder = (path: string, children: ArtifactEntry[]): ArtifactEntry => ({ ...file(path), isDir: true, size: 0, children });
    workspace.queryClient.setQueryData(artifacts.queryKey, {
      dir: "/a",
      truncated: false,
      entries: [folder("figs", [file("figs/loss.png"), folder("figs/old", [file("figs/old/a.png")])]), file("report.md")],
    });

    void mutManageArtifactFile.runAsHeadlessPromise(workspace, "p", "figs/old", { action: "rename", newName: "archive" }, {});
    const [figs] = cached(workspace, artifacts).entries;
    const children = figs.children ?? [];
    assert.deepEqual(children.map((entry) => entry.path), ["figs/loss.png", "figs/archive"]);
    assert.equal(children[1].name, "archive");
    assert.deepEqual(children[1].children?.map((entry) => entry.path), ["figs/archive/a.png"]);

    void mutManageArtifactFile.runAsHeadlessPromise(workspace, "p", "report.md", { action: "delete" }, {});
    assert.deepEqual(cached(workspace, artifacts).entries.map((entry) => entry.path), ["figs"]);
  });

  test("renaming and deleting in a chat's worktree updates its file list", () => {
    const { workspace } = setup();
    const tree = workspace.queries.getCodeTreeQuery("p", { sessionId: "s" });
    workspace.queryClient.setQueryData(tree.queryKey, { root: "worktree", branch: "b", truncated: false, entries: ["a.py", "src/main.py", "src/util.py", "z.py"] });

    void mutManageProjectFile.runAsHeadlessPromise(workspace, "p", "s", "src", { action: "rename", newName: "lib" }, {});
    assert.deepEqual(cached(workspace, tree).entries, ["a.py", "lib/main.py", "lib/util.py", "z.py"]);
    void mutManageProjectFile.runAsHeadlessPromise(workspace, "p", "s", "z.py", { action: "delete" }, {});
    assert.deepEqual(cached(workspace, tree).entries, ["a.py", "lib/main.py", "lib/util.py"]);
  });

  test("a saved file's new version reaches every open view of it", async () => {
    const { workspace, replies } = setup();
    const notes = (content: string, version: string): ProjectFile => ({
      path: "notes.md", content, version, root: "worktree", truncated: false, binary: false, notFound: false, presentation: "text",
    });
    const repoTab = workspace.queries.resolvedFileQuery("p", "notes.md", "repo", "s");
    const artifactTab = workspace.queries.resolvedFileQuery("p", "notes.md", "artifacts", "s");
    const otherChat = workspace.queries.resolvedFileQuery("p", "notes.md", "repo", "t");
    for (const options of [repoTab, artifactTab, otherChat]) {
      workspace.queryClient.setQueryData(options.queryKey, { source: "checkout", file: notes("old", "v1") });
    }

    const saved = mutSaveProjectFile.runAsHeadlessPromise(workspace, "p", "s", "notes.md", "new", "v1", {});
    replies[0].resolve({ ok: true, root: "worktree", bytesWritten: 3, version: "v2" });
    await saved;
    assert.deepEqual([repoTab, artifactTab].map((options) => cached(workspace, options).file), [notes("new", "v2"), notes("new", "v2")]);
    assert.equal(cached(workspace, otherChat).file.version, "v1");
  });
});

describe("settings mutations", () => {
  const offline = () => refused("OpenResearch is not running.", 503);
  const variable = (key: string) => ({ key, maskedValue: "••••", inProcessEnv: false });

  /** A workspace whose writes wait on `reply` and whose reads answer from `reads`. */
  function setup(reads: Record<string, unknown> = {}) {
    const workspace = createWorkspace("settings-mutations");
    const reply = pending();
    const requests: unknown[] = [];
    serve((path, init) => {
      if (!init.method || init.method === "GET") return reads[path];
      requests.push(init.body ? JSON.parse(String(init.body)) : null);
      return reply.promise;
    });
    return { workspace, reply, requests };
  }

  /** Saves the first write as `saved`, refuses the next, and fails every read. */
  function serveSaveThenRefuse(saved: unknown) {
    const answers = [saved, offline()];
    serve((_path, init) => (!init.method || init.method === "GET" ? offline() : answers.shift()));
  }

  test("a deleted variable leaves the list at once and comes back when the server refuses", async () => {
    const { workspace, reply } = setup({ "/api/settings/env": { vars: [variable("A"), variable("B")] } });
    const options = workspace.queries.getEnvVarsQuery();
    workspace.queryClient.setQueryData(options.queryKey, { vars: [variable("A"), variable("B")] });

    const deleted = mutDeleteEnvVar.runAsHeadlessPromise(workspace, "A", undefined, {});
    assert.deepEqual(cached(workspace, options).vars.map((entry) => entry.key), ["B"]);
    reply.resolve(refused("A is set by the environment."));
    await assert.rejects(deleted, { message: "A is set by the environment." });
    assert.deepEqual(cached(workspace, options).vars.map((entry) => entry.key), ["A", "B"]);
  });

  test("a project's variable leaves only that project's list, and a global save reaches every view", async () => {
    const { workspace, reply } = setup();
    const global = workspace.queries.getEnvVarsQuery();
    const project = workspace.queries.getEnvVarsQuery("p");
    workspace.queryClient.setQueryData(global.queryKey, { vars: [variable("A")] });
    workspace.queryClient.setQueryData(project.queryKey, { vars: [variable("A")], projectVars: [variable("A"), variable("B")] });

    const deleted = mutDeleteEnvVar.runAsHeadlessPromise(workspace, "A", "p", {});
    assert.deepEqual(cached(workspace, project).projectVars?.map((entry) => entry.key), ["B"]);
    assert.deepEqual(cached(workspace, project).vars.map((entry) => entry.key), ["A"]);
    assert.deepEqual(cached(workspace, global).vars.map((entry) => entry.key), ["A"]);

    reply.resolve({ vars: [variable("A"), variable("C")], projectVars: [variable("B")] });
    await deleted;
    assert.deepEqual(cached(workspace, global).vars.map((entry) => entry.key), ["A", "C"]);
    assert.deepEqual(cached(workspace, project).projectVars?.map((entry) => entry.key), ["B"]);
  });

  test("a new default for all projects shows at once in every project and keeps each project's own", async () => {
    const { workspace, reply } = setup();
    const following = workspace.queries.getComputeSettingsQuery("p");
    const pinned = workspace.queries.getComputeSettingsQuery("q");
    const settings: ComputeSettings = { defaultBackend: "local", defaultFlavor: null, configuredDefaultBackend: "local", configuredDefaultFlavor: null, targets: [] };
    workspace.queryClient.setQueryData(following.queryKey, { ...settings, projectDefault: null });
    workspace.queryClient.setQueryData(pinned.queryKey, { ...settings, projectDefault: { backend: "k8s" } });

    const saved = mutSetComputeDefault.runAsHeadlessPromise(workspace, { backend: "modal", flavor: "A100" }, {});
    assert.equal(cached(workspace, following).configuredDefaultBackend, "modal");
    assert.equal(cached(workspace, pinned).defaultFlavor, "A100");
    reply.resolve({ ...settings, defaultBackend: "modal", configuredDefaultBackend: "modal", defaultFlavor: "a100", configuredDefaultFlavor: "a100" });
    await saved;
    assert.equal(cached(workspace, following).defaultFlavor, "a100");
    assert.deepEqual(cached(workspace, pinned).projectDefault, { backend: "k8s" });
  });

  test("a project's settings change at once, return to the default on null, and roll back when refused", async () => {
    const { workspace, reply, requests } = setup();
    const options = workspace.queries.getProjectSettingsQuery("p");
    workspace.queryClient.setQueryData(options.queryKey, { compute: { backend: "k8s" }, disabledLitSources: ["pubmed"] });

    const reset = mutUpdateProjectSettings.runAsHeadlessPromise(workspace, "p", { compute: null }, {});
    assert.deepEqual(cached(workspace, options), { disabledLitSources: ["pubmed"] });
    await microtasks();
    assert.deepEqual(requests, [{ compute: null }]);

    reply.resolve(refused("Project p is not registered in the orx store."));
    await assert.rejects(reset);
    assert.deepEqual(cached(workspace, options), { compute: { backend: "k8s" }, disabledLitSources: ["pubmed"] });
  });

  test("two quick source toggles in a project both reach the server, in order, each carrying the other", async () => {
    const { workspace, reply, requests } = setup();
    const options = workspace.queries.getProjectSettingsQuery("p");
    workspace.queryClient.setQueryData(options.queryKey, {});

    const first = mutUpdateProjectSettings.runAsHeadlessPromise(workspace, "p", { disabledLitSources: ["openalex"] }, {});
    const second = mutUpdateProjectSettings.runAsHeadlessPromise(workspace, "p", { disabledLitSources: [...cached(workspace, options).disabledLitSources ?? [], "pubmed"] }, {});
    assert.deepEqual(cached(workspace, options), { disabledLitSources: ["openalex", "pubmed"] });
    await microtasks();
    assert.deepEqual(requests, [{ disabledLitSources: ["openalex"] }]);

    reply.resolve({ disabledLitSources: ["openalex", "pubmed"] });
    await Promise.all([first, second]);
    assert.deepEqual(requests.at(-1), { disabledLitSources: ["openalex", "pubmed"] });
  });

  test("a chat's own sources show at once and return to its project's when the server refuses", async () => {
    const { workspace, reply, requests } = setup();
    const options = workspace.queries.getChatLitSourcesQuery("chat");
    workspace.queryClient.setQueryData(options.queryKey, { disabledLitSources: null });

    const changed = mutSetChatLitSources.runAsHeadlessPromise(workspace, "chat", ["pubmed"], {});
    assert.deepEqual(cached(workspace, options), { disabledLitSources: ["pubmed"] });
    await microtasks();
    assert.deepEqual(requests, [{ disabledLitSources: ["pubmed"] }]);

    reply.resolve(refused("chat not found"));
    await assert.rejects(changed);
    assert.deepEqual(cached(workspace, options), { disabledLitSources: null });
  });

  test("signing out shows the account signed out before the server answers", async () => {
    const { workspace, reply } = setup();
    const options = workspace.queries.getOpenResearchAccountQuery();
    const signedIn: OpenResearchAccount = { loggedIn: true, apiUrl: "https://openresearch.sh", user: { id: "u", email: "a@b.c", firstName: null, lastName: null, alphaxivUrl: null } };
    workspace.queryClient.setQueryData(options.queryKey, signedIn);

    const signedOut = mutSignOutOpenResearch.runAsHeadlessPromise(workspace, {});
    assert.equal(cached(workspace, options).loggedIn, false);
    reply.resolve(refused("Could not reach openresearch.sh."));
    await assert.rejects(signedOut);
    assert.deepEqual(cached(workspace, options), signedIn);
  });

  test("a saved Overleaf token shows in Settings and on every open paper", async () => {
    const { workspace, reply } = setup();
    const settings = workspace.queries.getOverleafSettingsQuery();
    const paper = workspace.queries.getOverleafStateQuery("p", "paper.tex");
    workspace.queryClient.setQueryData(settings.queryKey, { hasToken: false, hasSession: false });
    workspace.queryClient.setQueryData(paper.queryKey, { hasToken: false, hasSession: false, link: null });

    const saved = mutSaveOverleafToken.runAsHeadlessPromise(workspace, "olp_token", {});
    reply.resolve({ hasToken: true });
    await saved;
    assert.equal(cached(workspace, settings).hasToken, true);
    assert.equal(cached(workspace, paper).hasToken, true);
  });

  test("a removed ACP agent leaves both the agent list and its definitions at once", async () => {
    const { workspace, reply } = setup({ "/api/harnesses/acp": [], "/api/harnesses": { harnesses: [] } });
    const definitions = workspace.queries.listAcpHarnessesQuery();
    const harnesses = workspace.queries.getHarnessesQuery();
    workspace.queryClient.setQueryData(definitions.queryKey, [{ id: "acp:a", name: "Kimi", executable: "kimi", arguments: ["acp"] }]);
    workspace.queryClient.setQueryData(harnesses.queryKey, [{ ...codex, id: "acp:a", name: "Kimi" }, codex]);

    const removed = mutRemoveAcpHarness.runAsHeadlessPromise(workspace, "acp:a", {});
    assert.deepEqual(workspace.queryClient.getQueryData(definitions.queryKey), []);
    assert.deepEqual(workspace.queryClient.getQueryData(harnesses.queryKey)?.map((harness) => harness.id), ["codex"]);
    reply.resolve({ ok: true });
    await removed;
  });

  test("analytics turned off stays off when turning it back on fails and so does the refresh", async () => {
    const workspace = createWorkspace("telemetry-refused");
    const options = workspace.queries.getTelemetryQuery();
    const shown = { preferenceEnabled: true, locked: false, reason: null };
    workspace.queryClient.setQueryData(options.queryKey, { ...shown, enabled: true });
    serveSaveThenRefuse({ ...shown, enabled: false, preferenceEnabled: false });
    const closeSettings = new QueryObserver(workspace.queryClient, options).subscribe(() => {});

    const off = mutSetTelemetry.runAsHeadlessPromise(workspace, false, {});
    const on = mutSetTelemetry.runAsHeadlessPromise(workspace, true, {});
    await off;
    await assert.rejects(on, { message: "OpenResearch is not running." });
    await microtasks();
    assert.deepEqual(workspace.queryClient.getQueryData(options.queryKey), { ...shown, enabled: false, preferenceEnabled: false });
    closeSettings();
  });

  test("a source a project turned off stays off when turning it back on fails and so does the refresh", async () => {
    const workspace = createWorkspace("lit-sources-refused");
    const options = workspace.queries.getProjectSettingsQuery("p");
    workspace.queryClient.setQueryData(options.queryKey, {});
    serveSaveThenRefuse({ disabledLitSources: ["openalex"] });
    const closeSettings = new QueryObserver(workspace.queryClient, options).subscribe(() => {});

    const off = mutUpdateProjectSettings.runAsHeadlessPromise(workspace, "p", { disabledLitSources: ["openalex"] }, {});
    const on = mutUpdateProjectSettings.runAsHeadlessPromise(workspace, "p", { disabledLitSources: [] }, {});
    await off;
    await assert.rejects(on, { message: "OpenResearch is not running." });
    await microtasks();
    assert.deepEqual(workspace.queryClient.getQueryData(options.queryKey), { disabledLitSources: ["openalex"] });
    closeSettings();
  });
});

describe("ui-state writes", () => {
  /** A workspace over a server that applies each ui-state write as it arrives and answers when the test says. */
  async function setup() {
    let server: UiState = { ...uiState, modelSectionOrder: ["openai", "anthropic"] };
    const posts: (() => void)[] = [];
    let offline = false;
    serve((path, init) => {
      if (path !== "/api/settings/ui-state") return undefined;
      if (init.method !== "POST") return structuredClone(server);
      if (offline) return Response.json({ error: "offline" }, { status: 503 });
      server = { ...server, ...JSON.parse(String(init.body)) };
      const snapshot = structuredClone(server);
      return new Promise((resolve) => posts.push(() => resolve(snapshot)));
    });
    const workspace = createWorkspace("test");
    const { queryClient } = workspace;
    const options = workspace.queries.getUiStateQuery();
    await queryClient.fetchQuery(options);
    return {
      posts,
      goOffline: () => { offline = true; },
      /** Saves as the app does, alerting on failure; resolves whether it saved. */
      saveUiState: (change: Parameters<typeof mutUpdateUiState.runWithOptions>[1]) => new Promise<boolean>((resolve) => {
        mutUpdateUiState.runWithOptions(workspace, change, { onSettled: ({ status }) => resolve(status === "success") });
      }),
      cache: () => cached(workspace, options),
      setPreferredAgent: () => queryClient.setQueryData(options.queryKey, (state) => state && { ...state, preferredAgent }),
      respond: async (index: number) => { posts[index](); await nextTask(); await nextTask(); },
      server: () => server,
      queryClient,
      options,
    };
  }

  const preferredAgent = { harness: "codex", model: "gpt-5.6-sol", permissionMode: null, reasoningLevel: null } as const;
  const alerts = () => toast.getToasts().map((item) => "title" in item ? item.title : undefined);

  test("a hide answered before a later reorder keeps the reorder", async () => {
    const app = await setup();

    void app.saveUiState({ hiddenModels: ["a"] });
    void app.saveUiState({ modelSectionOrder: ["anthropic", "openai"] });
    assert.deepEqual(app.cache().modelSectionOrder, ["anthropic", "openai"]);
    // Each write waits for the one before it.
    await nextTask();
    assert.equal(app.posts.length, 1);

    await app.respond(0);
    assert.deepEqual(app.cache().modelSectionOrder, ["anthropic", "openai"]);
    assert.equal(app.posts.length, 2);

    await app.respond(1);
    assert.deepEqual(app.server().hiddenModels, ["a"]);
    assert.deepEqual(app.server().modelSectionOrder, ["anthropic", "openai"]);
    assert.deepEqual(app.cache().hiddenModels, ["a"]);
    assert.deepEqual(app.cache().modelSectionOrder, ["anthropic", "openai"]);
  });

  test("quick hides each build on the last, so none comes back", async () => {
    const app = await setup();
    const hide = (id: string) => app.saveUiState({ hiddenModels: [...app.cache().hiddenModels, id] });

    void hide("a");
    void hide("b");
    await nextTask();
    await app.respond(0);
    assert.deepEqual(app.cache().hiddenModels, ["a", "b"]);

    void hide("c");
    await app.respond(1);
    assert.deepEqual(app.cache().hiddenModels, ["a", "b", "c"]);
    await app.respond(2);
    assert.deepEqual(app.server().hiddenModels, ["a", "b", "c"]);
    assert.deepEqual(app.cache().hiddenModels, ["a", "b", "c"]);
  });

  test("a write that fails reverts and says why", async () => {
    const app = await setup();
    const unsubscribe = new QueryObserver(app.queryClient, app.options).subscribe(() => {});
    app.goOffline();

    const saved = app.saveUiState({ favoriteModels: ["claude opus"] });
    assert.deepEqual(app.cache().favoriteModels, ["claude opus"]);
    assert.equal(await saved, false);
    await nextTask();
    assert.deepEqual(alerts(), ["offline"]);
    assert.deepEqual(app.cache().favoriteModels, []);
    unsubscribe();
  });

  test("an answer never overwrites a field another writer saved meanwhile", async () => {
    const app = await setup();

    void app.saveUiState({ hiddenModels: ["a"] });
    await nextTask();
    app.setPreferredAgent();

    await app.respond(0);
    assert.deepEqual(app.cache().preferredAgent, preferredAgent);
    assert.deepEqual(app.cache().hiddenModels, ["a"]);
  });

  test("a failed write never overwrites a field another writer saved meanwhile", async () => {
    const app = await setup();
    app.goOffline();

    const hidden = app.saveUiState({ hiddenModels: ["a"] });
    app.setPreferredAgent();
    assert.equal(await hidden, false);
    assert.deepEqual(app.cache().preferredAgent, preferredAgent);
    assert.deepEqual(app.cache().hiddenModels, []);
  });

  test("a failed write reverts only its own fields", async () => {
    const app = await setup();

    void app.saveUiState({ favoriteModels: ["claude opus"] });
    await nextTask();
    app.goOffline();
    const hidden = app.saveUiState({ hiddenModels: ["a"] });
    await app.respond(0);
    assert.equal(await hidden, false);
    assert.deepEqual(app.cache().favoriteModels, ["claude opus"]);
    assert.deepEqual(app.cache().hiddenModels, []);
  });

  test("quick writes that all fail restore the server's value, not an earlier unsaved one", async () => {
    const app = await setup();
    app.goOffline();

    const first = app.saveUiState({ hiddenModels: ["a"] });
    const second = app.saveUiState({ hiddenModels: [...app.cache().hiddenModels, "b"] });
    assert.equal(await first, false);
    assert.equal(await second, false);
    await nextTask();
    assert.deepEqual(app.cache().hiddenModels, []);
  });

  test("a failed write after a saved one restores the saved value", async () => {
    const app = await setup();

    const first = app.saveUiState({ hiddenModels: ["a"] });
    await nextTask();
    app.goOffline();
    const second = app.saveUiState({ hiddenModels: [...app.cache().hiddenModels, "b"] });
    await app.respond(0);
    assert.equal(await first, true);
    assert.equal(await second, false);
    await nextTask();
    assert.deepEqual(app.cache().hiddenModels, ["a"]);
  });
});
