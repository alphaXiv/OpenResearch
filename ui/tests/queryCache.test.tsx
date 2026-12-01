import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, test } from "node:test";
import { QueryObserver, type QueryClient } from "@tanstack/react-query";
import { act } from "react";
import type { ChatMessage, ChatPart, ChatSession, ComputeSettings, Project } from "../src/api.ts";
import { QueryEvents } from "../src/queries/Events.tsx";
import * as live from "../src/queries/live.ts";
import { createWorkspace, type Workspace } from "../src/workspace.tsx";
import { session } from "./chat.ts";
import { render, serve, settle as settleView, streams } from "./render.ts";

/** A promise the test settles by hand, outside React. */
function deferred<T>() {
  let resolve!: (value: T | Promise<T>) => void;
  const promise = new Promise<T>((yes) => { resolve = yes; });
  return { promise, resolve };
}

/** Lets resolved fetches and the cache's reactions to them run, without React. */
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };

/** Serves each request whose path starts with a route's prefix with that route's reply. */
function backend(routes: Record<string, (init: RequestInit) => unknown>) {
  serve((path, init) => {
    const route = Object.keys(routes).find((prefix) => path.startsWith(prefix));
    return route && routes[route](init);
  });
}

const project = (id: string, name = id) => ({ id, name }) as Project;
const message = (id: string, fields: Partial<ChatMessage> = {}): ChatMessage => ({ id, role: "assistant", parts: [], createdAt: 1, ...fields });
const transcript = (messages: ChatMessage[] = [], activeLeafId: string | null = messages.at(-1)?.id ?? null) => ({ messages, queued: [], activeLeafId });
const queuedItem = (id: string) => ({ id, text: "" });
const computeSettings = (defaultFlavor: string): ComputeSettings => ({ defaultBackend: null, defaultFlavor, targets: [] });

describe("query cache", () => {
  let workspace: Workspace;
  let client: QueryClient;
  let queries: Workspace["queries"];
  let invalidation: Workspace["invalidation"];
  let chatStore: Workspace["chat"];
  beforeEach(() => {
    workspace = createWorkspace("cache");
    ({ queryClient: client, queries, invalidation, chat: chatStore } = workspace);
  });
  afterEach(() => client.clear());

  test("a hidden machine keeps its data for an hour, and none once its workspace is retired", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout", "Date"], now: 10_000 });
    backend({ "/api/projects": () => ({ projects: [project("p")] }) });
    const options = queries.listProjectsQuery();
    const observer = new QueryObserver(client, options);
    let off = observer.subscribe(() => {});
    await settle();
    off();
    t.mock.timers.tick(3_599_000);
    assert.ok(client.getQueryData(options.queryKey));
    off = observer.subscribe(() => {});
    assert.equal(observer.getCurrentResult().data?.[0].id, "p");
    await settle();
    off();
    t.mock.timers.tick(3_600_000);
    assert.equal(client.getQueryData(options.queryKey), undefined);
    off = observer.subscribe(() => {});
    await settle();
    off();
    workspace.replaceWorkspace();
    await settle();
    assert.equal(client.getQueryData(options.queryKey), undefined);
  });

  test("hidden transcripts retain stream updates and retired lifetimes reject later events", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout", "Date"], now: 10_000 });
    backend({ "/api/chat/sessions/s/messages": () => transcript() });
    const options = queries.getChatMessagesQuery("s");
    await client.fetchQuery(options);
    t.mock.timers.tick(300_000);
    client.setQueryData(options.queryKey, (data) => data && { ...data, activeLeafId: "event" });
    t.mock.timers.tick(300_000);
    assert.equal(client.getQueryData(options.queryKey)?.activeLeafId, "event");
    workspace.replaceWorkspace();
    await settle();
    workspace.setScopedQueryData(options.queryKey, (data) => data && { ...data, activeLeafId: "late-event" });
    assert.equal(client.getQueryCache().find({ queryKey: options.queryKey }), undefined);
  });

  test("replacement cancels reads and prevents late results from repopulating the retired cache", async () => {
    const pending = deferred<Project[]>();
    let signal: AbortSignal | null | undefined;
    backend({ "/api/projects": (init) => { signal = init.signal; return pending.promise.then((projects) => ({ projects })); } });
    const old = queries.listProjectsQuery();
    const read = client.fetchQuery(old).catch(() => null);
    assert.equal(signal?.aborted, false);
    workspace.replaceWorkspace();
    assert.equal(signal?.aborted, true);
    pending.resolve([project("old")]);
    await read;
    assert.equal(client.getQueryData(old.queryKey), undefined);
    assert.equal(workspace.isCurrentScope(old.queryKey), false);
  });

  test("snapshot repair is bounded while preserving events during the second read", async () => {
    const requests = [deferred<Project[]>(), deferred<Project[]>()];
    let calls = 0;
    backend({ "/api/projects": () => requests[calls++].promise.then((projects) => ({ projects })) });
    const options = queries.listProjectsQuery();
    const read = client.fetchQuery(options);
    live.markLiveUpdate(client, options.queryKey, "p");
    requests[0].resolve([project("p", "old")]);
    await settle();
    assert.equal(calls, 2);
    live.markLiveUpdate(client, options.queryKey, "p");
    client.setQueryData(options.queryKey, [project("p", "streamed")]);
    requests[1].resolve([project("p", "intermediate")]);
    assert.deepEqual(await read, [project("p", "streamed")]);
    assert.equal(calls, 2);
  });

  test("session deletion during a read cannot resurrect its row", async () => {
    const pending = deferred<ChatSession[]>();
    backend({ "/api/chat/sessions?projectId=p": () => pending.promise.then((sessions) => ({ sessions })) });
    const options = queries.listChatSessionsQuery("p");
    const read = client.fetchQuery(options);
    invalidation.removeSession("s");
    pending.resolve([session("s")]);
    assert.deepEqual(await read, []);
  });

  test("live bounded previews refresh their existing source key without retaining versions", async () => {
    let calls = 0;
    backend({ "/api/projects/p/file": () => ({ path: "x", content: String(++calls), notFound: false }) });
    const options = queries.resolvedFileQuery("p", "x", "repo");
    assert.equal((await client.fetchQuery(options)).file?.content, "1");
    await client.invalidateQueries(options);
    assert.equal((await client.fetchQuery(options)).file?.content, "2");
    assert.equal(client.getQueryCache().getAll().length, 2);
  });

  test("background transcripts retain updates without rerendering the visible chat", async () => {
    const snapshot = transcript();
    const rows = [session("active"), session("background", { busy: true })];
    client.setQueryData(queries.listChatSessionsQuery("p").queryKey, rows);
    for (const id of ["active", "background"]) client.setQueryData(queries.getChatMessagesQuery(id).queryKey, snapshot);
    backend({
      "/api/chat/sessions?projectId=p": () => ({ sessions: rows }),
      "/api/chat/sessions/active/messages": () => snapshot,
      "/api/chat/sessions/background/messages": () => client.getQueryData(queries.getChatMessagesQuery("background").queryKey),
    });
    let renders = 0;
    let visible!: ReturnType<Workspace["chat"]["useChatState"]>[0];
    function Chat({ id }: { id: string }) {
      [visible] = chatStore.useChatState("p", id);
      renders++;
      return <div>{visible.messagesBySession[id]?.map((row) => row.id).join(",")}</div>;
    }
    const view = await render(<Chat id="active" />, workspace);
    await settleView();
    const before = renders;
    await act(() => {
      for (let i = 0; i < 100; i++) {
        const reply = message("reply", { parts: [{ id: "text", type: "text", text: String(i) }] });
        chatStore.dispatchChat("p", { type: "upsertMessage", sessionId: "background", message: reply }, true);
      }
      chatStore.dispatchChat("p", { type: "setQueued", sessionId: "background", items: [queuedItem("queued")] }, true);
    });
    await settleView();
    assert.equal(renders, before);
    assert.deepEqual(Object.keys(visible.messagesBySession), ["active"]);
    const stored = client.getQueryData(queries.getChatMessagesQuery("background").queryKey);
    assert.equal(stored?.messages[0].parts[0].text, "99");
    assert.equal(stored?.queued[0].id, "queued");
    await view.rerender(<Chat id="background" />);
    await settleView();
    assert.equal(view.container.textContent, "reply");
    assert.equal(visible.messagesBySession.background[0].parts[0].text, "99");
    assert.equal(visible.queuedBySession.background[0].id, "queued");
  });

  test("resync bursts share a refresh and repair a gap reported during it", async () => {
    const requests: ReturnType<typeof deferred<{ projects: Project[] }>>[] = [];
    backend({ "/api/projects": () => { const request = deferred<{ projects: Project[] }>(); requests.push(request); return request.promise; } });
    const options = queries.listProjectsQuery();
    client.setQueryData(options.queryKey, []);
    const observer = new QueryObserver(client, options);
    const off = observer.subscribe(() => {});
    const first = invalidation.repairLiveQueries();
    await settle();
    for (let i = 0; i < 20; i++) assert.equal(invalidation.repairLiveQueries(), first);
    assert.equal(requests.length, 1);
    requests[0].resolve({ projects: [project("before-gap")] });
    await settle();
    assert.equal(requests.length, 2);
    requests[1].resolve({ projects: [project("after-gap")] });
    await first;
    assert.equal(requests.length, 2);
    assert.equal(client.getQueryData(options.queryKey)?.[0].id, "after-gap");
    off();
  });

  for (const cached of [false, true]) {
    test(`resync repairs a pending ${cached ? "cached" : "cold"} read without rejecting its caller`, async () => {
      const requests: (ReturnType<typeof deferred<{ projects: Project[] }>> & { signal: AbortSignal | null | undefined })[] = [];
      backend({
        "/api/projects": (init) => {
          const request = deferred<{ projects: Project[] }>();
          requests.push({ ...request, signal: init.signal });
          return request.promise;
        },
      });
      const options = queries.listProjectsQuery();
      if (cached) client.setQueryData(options.queryKey, []);
      const observer = new QueryObserver(client, options);
      const off = observer.subscribe(() => {});
      const read = client.fetchQuery({ ...options, staleTime: 0 });
      await settle();
      const repair = invalidation.repairLiveQueries();
      await settle();
      assert.equal(requests[0].signal?.aborted, cached);
      if (!cached) {
        assert.equal(requests.length, 1);
        requests[0].resolve({ projects: [project("before-gap")] });
        assert.equal((await read)[0].id, "before-gap");
        await settle();
      }
      assert.equal(requests.length, 2);
      requests[1].resolve({ projects: [project("repaired")] });
      await repair;
      requests[0].resolve({ projects: [project("stale")] });
      if (cached) assert.equal((await read)[0].id, "repaired");
      assert.equal(client.getQueryData(options.queryKey)?.[0].id, "repaired");
      off();
    });
  }

  test("reconnect preserves a side-chat send waiting on its cold history", async () => {
    const history = deferred<ReturnType<typeof transcript>>();
    let sends = 0;
    backend({ "/api/chat/sessions/side/messages": () => history.promise });
    const send = client.fetchQuery(queries.getChatMessagesQuery("side")).then(() => { sends++; });
    await invalidation.repairLiveQueries();
    history.resolve(transcript());
    await send;
    assert.equal(sends, 1);
  });

  test("retiring a scope rejects a refresh even when it had cached data", async () => {
    const pending = deferred<Project[]>();
    backend({ "/api/projects": () => pending.promise.then((projects) => ({ projects })) });
    const options = queries.listProjectsQuery();
    client.setQueryData(options.queryKey, [project("old")]);
    const read = client.fetchQuery({ ...options, staleTime: 0 });
    const rejected = assert.rejects(read);
    workspace.replaceWorkspace();
    pending.resolve([project("late")]);
    await rejected;
    await settle();
    assert.equal(client.getQueryData(options.queryKey), undefined);
  });

  test("cold chat repair preserves message order, queue, and branch events without a third read", async () => {
    const requests = [deferred<ReturnType<typeof transcript>>(), deferred<ReturnType<typeof transcript>>()];
    let calls = 0;
    backend({ "/api/chat/sessions/s/messages": () => requests[calls++].promise });
    const options = queries.getChatMessagesQuery("s");
    const first = message("one");
    const second = message("two", { parentId: "one", createdAt: 2 });
    const baseline = transcript([first]);
    const read = client.fetchQuery(options);
    chatStore.dispatchChat("p", { type: "upsertMessage", sessionId: "s", message: first }, true);
    assert.equal(client.getQueryData(options.queryKey), undefined);
    requests[0].resolve(baseline);
    await settle();
    assert.equal(calls, 2);
    chatStore.dispatchChat("p", { type: "upsertMessage", sessionId: "s", message: second }, true);
    chatStore.dispatchChat("p", { type: "setQueued", sessionId: "s", items: [queuedItem("queue")] }, true);
    chatStore.dispatchChat("p", { type: "activeLeaf", sessionId: "s", leafId: "two" }, true);
    requests[1].resolve(baseline);
    const result = await read;
    assert.deepEqual(result.messages.map((row) => row.id), ["one", "two"]);
    assert.deepEqual(result.queued, [queuedItem("queue")]);
    assert.equal(result.activeLeafId, "two");
    assert.equal(calls, 2);
  });

  test("a pending local turn survives reconciliation regardless of server clock skew", async () => {
    const snapshot = transcript([message("server", { role: "user", createdAt: Date.now() + 999999 })]);
    backend({ "/api/chat/sessions/s/messages": () => snapshot });
    const options = queries.getChatMessagesQuery("s");
    client.setQueryData(options.queryKey, snapshot);
    chatStore.dispatchChat("p", { type: "optimisticUser", sessionId: "s", text: "next", attachments: [], annotations: [] });
    const localId = client.getQueryData(options.queryKey)?.activeLeafId;
    const result = await client.fetchQuery({ ...options, staleTime: 0 });
    assert.deepEqual(result.messages.map((row) => row.id), ["server", localId]);
    assert.equal(result.activeLeafId, localId);
  });

  test("compaction's initial response cannot overwrite a newer streamed result", () => {
    for (const status of ["completed", "error"] as const) {
      const options = queries.getChatMessagesQuery(status);
      const runningPart: ChatPart = { id: "compacted", type: "tool", tool: "compacted", state: { status: "running" } };
      const running = message("compact", { parentId: "previous", parts: [runningPart] });
      const finished: ChatMessage = {
        ...running,
        completedAt: 2,
        parts: [{ ...runningPart, state: { status, ...(status === "error" ? { error: "Could not compact" } : {}) } }],
      };
      const dispatch = (next: ChatMessage, onlyIfMissing = false) => chatStore.dispatchChat("p", {
        type: "upsertMessage", sessionId: status, message: next, onlyIfMissing,
      });
      dispatch(running, true);
      assert.deepEqual(client.getQueryData(options.queryKey)?.messages, [running]);
      dispatch(finished);
      chatStore.dispatchChat("p", { type: "activeLeaf", sessionId: status, leafId: "another-branch" });
      dispatch(running, true);
      const result = client.getQueryData(options.queryKey);
      assert.deepEqual(result?.messages, [finished]);
      assert.equal(result?.activeLeafId, "another-branch");
      // Live updates can still reopen a message when a turn is retried.
      dispatch(running);
      assert.deepEqual(client.getQueryData(options.queryKey)?.messages, [running]);
    }
  });

  test("write invalidation stays scoped and excludes immutable commit bodies", async () => {
    const current = workspace.workspaceScope();
    const key = (family: string, ...args: unknown[]) => [...current, family, ...args];
    const entries = [
      key("getSkills"), key("listUserSkills"), key("getComputeSettings"),
      key("getProjectFile", "p", "x", {}), key("getProjectFile", "other", "x", {}),
      key("getProjectFile", "p", "x", { ref: "a".repeat(40) }),
      key("getRunDiff", "r"), key("getExperimentDiff", "e"),
    ];
    for (const entry of entries) client.setQueryData(entry, {});
    client.setQueryData(key("listRuns", "p"), [{ id: "r" }]);
    client.setQueryData(key("listExperiments", "p"), [{ id: "e" }]);
    const invalid = (index: number) => client.getQueryState(entries[index])?.isInvalidated;
    const { invalidateWrite } = invalidation;
    invalidateWrite("/api/projects/p/open", current);
    assert(entries.every((_, i) => !invalid(i)));
    invalidateWrite("/api/projects/p/file", current);
    await settle();
    assert.equal(invalid(3), true);
    assert.equal(invalid(4), false);
    assert.equal(invalid(5), false);
    assert.equal(invalid(6), true);
    assert.equal(invalid(7), true);
    invalidateWrite("/api/user-skills?name=example", current);
    await settle();
    assert.equal(invalid(0), true);
    assert.equal(invalid(1), true);
    invalidateWrite("/api/settings/ssh/config", current);
    await settle();
    assert.equal(invalid(2), true);
  });

  test("a settings write cancels a cold imperative read before it can cache old readiness", async () => {
    const pending = deferred<ComputeSettings>();
    let signal: AbortSignal | null | undefined;
    backend({ "/api/settings/compute": (init) => { signal = init.signal; return pending.promise; } });
    const options = queries.getComputeSettingsQuery();
    const read = client.fetchQuery(options);
    const rejected = assert.rejects(read);
    invalidation.invalidateWrite("/api/settings/hf", workspace.workspaceScope());
    assert.equal(signal?.aborted, true);
    pending.resolve(computeSettings("old"));
    await rejected;
    await settle();
    assert.equal(client.getQueryData(options.queryKey), undefined);
  });

  test("write cancellation preserves the observed success state during refetch", async () => {
    const pending = deferred<ComputeSettings>();
    backend({ "/api/settings/compute": () => pending.promise });
    const options = queries.getComputeSettingsQuery();
    client.setQueryData(options.queryKey, computeSettings("observed"));
    const observer = new QueryObserver(client, options);
    const errors: unknown[] = [];
    const off = observer.subscribe((result) => { if (result.isError) errors.push(result.error); });
    const read = client.fetchQuery({ ...options, staleTime: 0 });
    invalidation.invalidateWrite("/api/settings/hf", workspace.workspaceScope());
    await settle();
    assert.equal(observer.getCurrentResult().data?.defaultFlavor, "observed");
    assert.deepEqual(errors, []);
    pending.resolve(computeSettings("observed"));
    await read;
    await settle();
    off();
  });

  test("a turn sent during a cold history load survives older server history", async () => {
    const pending = deferred<ReturnType<typeof transcript>>();
    const snapshot = transcript([message("history", { role: "user" })]);
    let calls = 0;
    backend({ "/api/chat/sessions/s/messages": () => ++calls === 1 ? pending.promise : snapshot });
    const options = queries.getChatMessagesQuery("s");
    const read = client.fetchQuery(options);
    chatStore.dispatchChat("p", { type: "optimisticUser", sessionId: "s", text: "new", attachments: [], annotations: [] });
    const local = client.getQueryData(options.queryKey)?.activeLeafId;
    pending.resolve(snapshot);
    const result = await read;
    assert.deepEqual(result.messages.map((row) => row.id), ["history", local]);
    assert.equal(result.activeLeafId, local);
  });

  test("sidebar pages preserve indicators arriving during cold and subsequent page reads", async () => {
    function Stream() {
      workspace.events.useOrxEventStream({ onRun() {} });
      return null;
    }
    await render(<Stream />, workspace);
    const emit = (type: string, data: unknown) => streams[0].dispatchEvent(new MessageEvent(type, { data: JSON.stringify(data) }));
    type Page = { sessions: ChatSession[]; next: unknown };
    const requests: ReturnType<typeof deferred<Page>>[] = [];
    backend({ "/api/chat/sessions?scope=sidebar": () => { const request = deferred<Page>(); requests.push(request); return request.promise; } });

    for (const cursor of [null, { updatedAt: 10, id: "older" }]) {
      const pending = queries.readSidebarChatPage("active", cursor, new AbortController().signal);
      await settle();
      await act(() => {
        emit("chat.busy", { sessionId: "chat", busy: true });
        emit("chat.busy", { sessionId: "chat", busy: false });
        emit("chat.usage", { sessionId: "chat", usage: { tokens: 42 } });
      });
      requests.at(-1)!.resolve({ sessions: [session("chat", { busy: true }), session("other", { busy: true })], next: cursor });
      const page = await pending;
      assert.equal(page.sessions[0].busy, false);
      assert.deepEqual(page.sessions[0].contextUsage, { tokens: 42 });
      assert.equal(page.sessions[1].busy, true);
      assert.deepEqual(page.next, cursor);
    }
    const pending = queries.readSidebarChatPage("active", null, new AbortController().signal);
    await settle();
    requests.at(-1)!.resolve(Promise.reject(new Error("offline")));
    await assert.rejects(pending, /offline/);
  });

  test("account queries read the owning laptop's cache inside another machine's page", async () => {
    const remote = createWorkspace("remote");
    const key = workspace.workspaceKey("getOpenResearchAccount");
    client.setQueryData(key, { loggedIn: true, user: { id: "owner", firstName: "Laptop account" } });
    remote.queryClient.setQueryData(key, { loggedIn: true, user: { id: "wrong", firstName: "Wrong cache" } });
    function Identity() {
      return <span>{queries.useOpenResearchAccount().data?.user?.firstName}</span>;
    }
    const { container } = await render(<Identity />, remote);
    assert.equal(container.textContent, "Laptop account");
  });

  test("session updates preserve a background chat's pending input summary", async () => {
    const key = queries.listChatSessionsQuery("p").queryKey;
    client.setQueryData(key, [session("waiting", { awaitingInput: true })]);
    await render(<QueryEvents />, workspace);
    const update = { session: { id: "waiting", projectId: "p", title: "New title", updatedAt: 2 } };
    await act(() => { streams[0].dispatchEvent(new MessageEvent("chat.session", { data: JSON.stringify(update) })); });
    assert.equal(client.getQueryData(key)?.[0].awaitingInput, true);
    assert.equal(client.getQueryData(key)?.[0].title, "New title");
  });

  test("a background input summary survives live events during both list reads", async () => {
    const requests: ReturnType<typeof deferred<{ sessions: ChatSession[] }>>[] = [];
    backend({ "/api/chat/sessions?projectId=p": () => { const request = deferred<{ sessions: ChatSession[] }>(); requests.push(request); return request.promise; } });
    const options = queries.listChatSessionsQuery("p");
    client.setQueryData(options.queryKey, [session("s", { awaitingInput: false })]);
    const read = client.fetchQuery({ ...options, staleTime: 0 });
    live.markLiveUpdate(client, options.queryKey, "s");
    requests[0].resolve({ sessions: [session("s", { awaitingInput: false })] });
    await settle();
    live.markLiveUpdate(client, options.queryKey, "s");
    client.setQueryData(options.queryKey, [session("s", { awaitingInput: false, contextUsage: { usedTokens: 42 } })]);
    requests[1].resolve({ sessions: [session("s", { awaitingInput: true })] });
    const rows = await read;
    assert.equal(rows[0].awaitingInput, true);
    assert.equal(rows[0].contextUsage?.usedTokens, 42);
  });

  for (const event of ["open", "resync.required"]) {
    test(`${event} listeners receive post-gap data`, async () => {
      backend({ "/api/projects": () => ({ projects: [project("post-gap")] }) });
      const options = queries.listProjectsQuery();
      client.setQueryData(options.queryKey, [project("before-gap")]);
      await render(<QueryEvents />, workspace);
      let listenerRead: Promise<Project[]> | undefined;
      const off = workspace.events.onChatEvent((chatEvent) => {
        if (chatEvent.type === "reconnected") listenerRead = client.fetchQuery({ ...options, staleTime: 0 });
      });
      // The app listens for the stream opening through `onopen`, which the mock stream never calls itself.
      const source = streams[0] as unknown as EventSource;
      await act(() => {
        if (event === "open") {
          source.onopen?.call(source, new Event("open"));
          source.onopen?.call(source, new Event("open"));
        } else {
          source.dispatchEvent(new MessageEvent(event, { data: "{}" }));
        }
      });
      assert.equal((await listenerRead)?.[0].id, "post-gap");
      off();
    });
  }

  test("a reconnect seed waits for a new transcript without cancelling a pending cold read", async () => {
    const requests: ReturnType<typeof deferred<ReturnType<typeof transcript>>>[] = [];
    backend({ "/api/chat/sessions/parent/messages": () => { const request = deferred<ReturnType<typeof transcript>>(); requests.push(request); return request.promise; } });
    const snapshot = (completedAt: number | null) => transcript([message("agent", { completedAt })]);
    const pending = client.fetchQuery(queries.getChatMessagesQuery("parent"));
    const seed = queries.refreshChatMessages("parent");
    await settle();
    assert.equal(requests.length, 1);
    requests[0].resolve(snapshot(null));
    assert.equal((await pending).messages[0].completedAt, null);
    await settle();
    assert.equal(requests.length, 2);
    requests[1].resolve(snapshot(2));
    assert.equal((await seed).messages[0].completedAt, 2);
  });

  test("the latest reconnect seed survives a second repair replacing its joined read", async () => {
    const requests: ReturnType<typeof deferred<ReturnType<typeof transcript>>>[] = [];
    backend({ "/api/chat/sessions/parent/messages": () => { const request = deferred<ReturnType<typeof transcript>>(); requests.push(request); return request.promise; } });
    const snapshot = (completedAt: number | null) => transcript([message("agent", { completedAt })]);
    const options = queries.getChatMessagesQuery("parent");
    client.setQueryData(options.queryKey, snapshot(null));
    const observer = new QueryObserver(client, { ...options, refetchOnMount: false });
    const off = observer.subscribe(() => {});
    const repair = invalidation.repairLiveQueries();
    const first = queries.refreshChatMessages("parent");
    void invalidation.repairLiveQueries();
    const second = queries.refreshChatMessages("parent");
    const result = Promise.allSettled([first, second]);
    requests[0].resolve(snapshot(null));
    await settle();
    assert.equal(requests.length, 3);
    requests[2].resolve(snapshot(2));
    await repair;
    const [, latest] = await result;
    assert.equal(latest.status, "fulfilled");
    assert.equal(latest.status === "fulfilled" ? latest.value.messages[0].completedAt : undefined, 2);
    off();
  });
});
