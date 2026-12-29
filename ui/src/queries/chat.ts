import type { WorkspaceEvents } from "@/hooks/useWorkspace";
import type { AgentSelection, Api, ChatSession, ChatSessionPatch, HarnessId, NativeChat, SidebarCard, SidebarChatPage, TurnOptions } from "@/api/api";
import type { SidebarTotals, RespondReq } from "@/api/api.gen";
import type { LiveEventHandlers, LiveEvents } from "@/api/events";
import type { WorkspaceClient } from "@/api/client";

import { promptsChanged, LOCAL_PREFIX, outlastsNewMessage } from "./chatState";
import { streamsSidebarRows } from "./invalidation";
import { coalesce, readLiveSnapshot, mergeLiveList, markLiveUpdate, upsertNewer } from "./live";
import { mutations } from "./mutations";
import type { Workspace } from "@/hooks/useWorkspace";
import { CancelledError, InfiniteQueryObserver, QueryObserver, infiniteQueryOptions, noop, notifyManager, queryOptions, useQueryClient, type InfiniteData, type InfiniteQueryObserverResult, type QueryClient, type QueryKey } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";
import type * as api from "@/api/api";
import type { ShownRun } from "@/api/runMonitorTypes";

export function createChatQueries(
  client: WorkspaceClient,
  api: Api,
  events: WorkspaceEvents,
) {
  const { workspaceKey, deletedSessionIds } = client;

  const listChatSessionsQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("listChatSessions", projectId),
    queryFn: ({ signal, client, queryKey }) => readLiveSnapshot(client, queryKey, async (): Promise<api.ChatSession[]> => {
      const rows = await api.listChatSessions(projectId, signal);
      const previous = client.getQueryData<api.ChatSession[]>(queryKey);
      return rows.filter((row) => !deletedSessionIds.has(row.id)).map((row) => ({
        ...row, contextUsage: row.contextUsage ?? previous?.find((old) => old.id === row.id)?.contextUsage,
      }));
    }, (incoming, current, changed) => {
      const summaries = new Map(incoming.map((row) => [row.id, row.awaitingInput]));
      return mergeLiveList(incoming, current, changed).map((row) => ({ ...row, awaitingInput: summaries.get(row.id) ?? row.awaitingInput }));
    }),
    staleTime: 30_000,
  });

  const getSessionExperimentsQuery = (sessionId: string) => queryOptions({
    queryKey: workspaceKey("getSessionExperiments", sessionId),
    queryFn: ({ signal }) => api.getSessionExperiments(sessionId, signal),
    staleTime: 0,
  });

  const listNativeChatsQuery = () => queryOptions({
    queryKey: workspaceKey("listNativeChats"),
    queryFn: ({ signal }) => api.listNativeChats(signal),
    staleTime: 0,
  });

  const listAllChatSessionsQuery = () => queryOptions({
    queryKey: workspaceKey("listAllChatSessions"),
    queryFn: async ({ signal }) =>
      (await api.listAllChatSessions(signal)).filter((row) => !deletedSessionIds.has(row.id)),
    staleTime: 0,
  });

  const chatSearchQuery = (params: api.ChatSearchParams) => {
    const queryKey = workspaceKey("chatSearch", params.scope, params.sessionId ?? null, params.projectId ?? null, params.q);
    return infiniteQueryOptions({
      queryKey,
      initialPageParam: null as string | null,
      queryFn: ({ pageParam, signal }) => api.searchChatMessages(params, pageParam, signal),
      getNextPageParam: (last) => last.cursor,
      enabled: params.q.length > 0,
      staleTime: 0,
      refetchOnWindowFocus: false,
      placeholderData: (previous, query) => {
        return params.q && query?.queryKey.slice(0, -1).every((part, index) => part === queryKey[index]) ? previous : undefined;
      },
    });
  };

  const getChatMessagesQuery = (sessionId: string) =>
    queryOptions({
      queryKey: workspaceKey("getChatMessages", sessionId),
      queryFn: async ({ signal, client, queryKey }) => {
        const before = client.getQueryData<Awaited<ReturnType<typeof api.getChatMessages>>>(queryKey);
        const data = await readLiveSnapshot(client, queryKey, () => api.getChatMessages(sessionId, signal), (incoming, current, changed) => {
          if (!current) return incoming;
          const messageIds = new Set([...changed].filter((id) => id.startsWith("message:")).map((id) => id.slice(8)));
          return {
            messages: mergeLiveList(incoming.messages, current.messages, messageIds, false),
            queued: changed.has("queued") ? current.queued : incoming.queued,
            activeLeafId: changed.has("branch") || messageIds.size ? current.activeLeafId : incoming.activeLeafId,
          };
        });
        signal.throwIfAborted();
        const current = client.getQueryData<Awaited<ReturnType<typeof api.getChatMessages>>>(queryKey);
        const newUser = before !== undefined && data.messages.some((message) => message.role === "user" && !before.messages.some((old) => old.id === message.id));
        const optimistic = current?.messages.filter((message) =>
          message.id.startsWith(LOCAL_PREFIX) && (!newUser || outlastsNewMessage(message))) ?? [];
        const localLeaf = optimistic.some((message) => message.id === current?.activeLeafId);
        return {
          ...data,
          messages: [...data.messages, ...optimistic.filter((message) => !data.messages.some((row) => row.id === message.id))],
          activeLeafId: current && (localLeaf || (!current.activeLeafId?.startsWith("local-") && current.activeLeafId !== before?.activeLeafId)) ? current.activeLeafId : data.activeLeafId,
        };
      },
      staleTime: Infinity,
      refetchOnMount: (query) => (Date.now() - query.state.dataUpdatedAt > 2_000 ? "always" : false),
      refetchOnWindowFocus: "always",
    });

  function loadChatMessages(sessionId: string) {
    const query = getChatMessagesQuery(sessionId);
    return new Promise<void>((resolve, reject) => {
      const observer = new QueryObserver(client.queryClient, { ...query, enabled: false });
      const settle = ({ fetchStatus, data, error }: ReturnType<typeof observer.getCurrentResult>) => {
        if (fetchStatus === "fetching") return;
        release();
        if (data) resolve();
        else reject(error ?? new CancelledError());
      };
      const release = observer.subscribe(settle);
      void client.queryClient.query(query).catch(noop);
      settle(observer.getCurrentResult());
    });
  }

  async function refreshChatMessages(sessionId: string) {
    const options = { ...getChatMessagesQuery(sessionId), staleTime: 0 };
    if (client.queryClient.isFetching({ queryKey: options.queryKey, exact: true })) {
      await client.queryClient.query(options).catch(() => {});
    }
    return client.queryClient.query(options).catch((error: unknown) => {
      if (error instanceof CancelledError && error.silent) return client.queryClient.query(options);
      throw error;
    });
  }

  const cardsDuringFetch = new Set<string>();

  async function readSidebarChatPage(filter: SidebarFilter, before: api.SidebarChatCursor | null, signal: AbortSignal) {
    const queryKey = workspaceKey("listSidebarChatSessions", filter);
    const query = client.queryClient.getQueryCache().find({ queryKey, exact: true });
    if (query && !cardsDuringFetch.has(query.queryHash)) {
      cardsDuringFetch.add(query.queryHash);
      const cards = new Map<string, SidebarCard>();
      let totals: SidebarTotals | undefined;
      const offCards = events.listen({
        "chat.sidebar"(event) {
          for (const card of event.cards) cards.set(card.sessionId, card);
          totals = event.totals;
        },
      });
      const offFetch = client.queryClient.getQueryCache().subscribe((event) => {
        if (event.query !== query || event.type !== "updated" || query.state.fetchStatus !== "idle") return;
        offCards();
        offFetch();
        cardsDuringFetch.delete(query.queryHash);
        if (event.action.type === "success") replaySidebarCards(client.queryClient, queryKey, filter, [...cards.values()], totals);
      });
    }

    const indicators = new Map<string, Partial<Pick<api.ChatSession, "busy" | "contextUsage">>>();
    const off = events.listen({
      "chat.busy": ({ sessionId, busy }) => { indicators.set(sessionId, { ...indicators.get(sessionId), busy }); },
      "chat.usage": ({ sessionId, usage }) => { indicators.set(sessionId, { ...indicators.get(sessionId), contextUsage: usage ?? undefined }); },
    });
    try {
      const page = await api.listSidebarChatSessions(filter, before, signal);
      signal.throwIfAborted();
      return { ...page, sessions: page.sessions.map((session) => ({ ...session, ...indicators.get(session.id) })) };
    } finally { off(); }
  }

  const listSidebarChatSessionsQuery = (filter: SidebarFilter) => infiniteQueryOptions({
    queryKey: workspaceKey("listSidebarChatSessions", filter),
    queryFn: ({ pageParam, signal }) => readSidebarChatPage(filter, pageParam, signal),
    initialPageParam: null as api.SidebarChatCursor | null,
    getNextPageParam: (page) => page.next ?? undefined,
  });

  const citedMessageQuery = (cited: string) => queryOptions({
    queryKey: workspaceKey("citedMessage", cited),
    queryFn: () => api.citedMessage(cited),
    staleTime: Infinity,
    retry: false,
  });

  const listChatShownRunsQuery = () => queryOptions({
    queryKey: workspaceKey("listChatShownRuns"),
    queryFn: async ({ signal, client, queryKey }) => {
      const read = await readLiveSnapshot(client, queryKey, async (): Promise<ShownRuns> => {
        const shown = await api.listChatShownRuns(signal);
        return shown ? { source: "shown", ...shown } : { source: "active", runs: await api.listChatActiveRuns(signal) };
      }, (incoming) => incoming);
      const cached = new Map(client.getQueryData<ShownRuns>(queryKey)?.runs.map((item) => [item.run.id, item.run]));
      return {
        ...read,
        runs: read.runs.map((item) => {
          const kept = cached.get(item.run.id);
          return kept && kept.updatedAt > item.run.updatedAt ? { ...item, run: kept } : item;
        }),
      };
    },
    staleTime: Infinity,
  });

  const getSessionSwarmQuery = (sessionId: string) => queryOptions({
    queryKey: workspaceKey("getSessionSwarm", sessionId),
    queryFn: ({ signal }) => api.getSessionSwarm(sessionId, signal),
    staleTime: 5_000,
    refetchInterval: (query) => query.state.data?.spend.computeRunning ? 15_000 : false,
  });

  const getSwarmQuery = (swarmId: string) => queryOptions({
    queryKey: workspaceKey("getSwarm", swarmId),
    queryFn: ({ signal }) => api.getSwarm(swarmId, signal),
    staleTime: 5_000,
    refetchInterval: (query) => query.state.data?.spend.computeRunning ? 15_000 : false,
  });

  const listProjectSwarmsQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("listProjectSwarms", projectId),
    queryFn: ({ signal }) => api.listProjectSwarms(projectId, signal),
    staleTime: 10_000,
  });

  return {
    citedMessageQuery,
    listChatSessionsQuery,
    getSessionExperimentsQuery,
    listNativeChatsQuery,
    listAllChatSessionsQuery,
    chatSearchQuery,
    getChatMessagesQuery,
    loadChatMessages,
    refreshChatMessages,
    readSidebarChatPage,
    listSidebarChatSessionsQuery,
    listChatShownRunsQuery,
    getSessionSwarmQuery,
    getSwarmQuery,
    listProjectSwarmsQuery,
  };
}

type ShownRuns = { source: "shown" | "active"; runs: ShownRun[]; failedSessions?: string[] };

type ChatTurn = ReturnType<Workspace["chat"]["reserve"]>;
const heldTurns = new Map<string, ChatTurn[]>();

/**
 * Takes a write's place among the chat's writes and sends when it is made, from `optimistic`. The library runs one
 * definition's calls for a key one after another, so joining `chat.serialize` from `mutate` would let a send made
 * while an earlier write was pending go first.
 */
function holdChatTurn(id: string, ws: Workspace, sessionId: string, onRestore: (restore: () => void) => void) {
  const key = `${id}\0${ws.identity}\0${sessionId}`;
  const turn = ws.chat.reserve();
  heldTurns.set(key, [...heldTurns.get(key) ?? [], turn]);
  onRestore(() => {
    const rest = heldTurns.get(key)?.filter((held) => held !== turn) ?? [];
    if (rest.length) heldTurns.set(key, rest);
    else heldTurns.delete(key);
    turn.release();
  });
}

function inChatTurn<T>(id: string, ws: Workspace, sessionId: string, write: () => Promise<T>) {
  const key = `${id}\0${ws.identity}\0${sessionId}`;
  const [turn, ...rest] = heldTurns.get(key) ?? [];
  if (rest.length) heldTurns.set(key, rest);
  else heldTurns.delete(key);
  return turn.run(write);
}

const SIDEBAR_FILTERS = ["active", "archived", "all"] as const;
type SidebarFilter = (typeof SIDEBAR_FILTERS)[number];
type SidebarList = InfiniteData<SidebarChatPage>;

export function useSidebarLists(lists: { workspace: Workspace; enabled: boolean }[], filter: SidebarFilter) {
  const queryClient = useQueryClient();
  const options = lists.map(({ workspace, enabled }) => ({ ...workspace.queries.listSidebarChatSessionsQuery(filter), enabled }));
  const identities = lists.map(({ workspace }) => workspace.identity).join("\0");
  const createObservers = () => options.map((option) => new InfiniteQueryObserver(queryClient, option));
  const created = useRef<{ queryClient: QueryClient; identities: string; observers: ReturnType<typeof createObservers> } | null>(null);
  if (created.current?.queryClient !== queryClient || created.current.identities !== identities) {
    created.current = { queryClient, identities, observers: createObservers() };
  }
  const { observers } = created.current;
  useEffect(() => observers.forEach((observer, index) => observer.setOptions(options[index])));

  const snapshot = useRef<InfiniteQueryObserverResult<SidebarList>[]>([]);
  const read = () => {
    const next = observers.map((observer) => observer.getCurrentResult());
    const same = next.length === snapshot.current.length && next.every((result, index) => result === snapshot.current[index]);
    if (!same) snapshot.current = next;
    return snapshot.current;
  };
  const subscribe = useCallback((onChange: () => void) => {
    const offs = observers.map((observer) => observer.subscribe(notifyManager.batchCalls(onChange)));
    return () => offs.forEach((off) => off());
  }, [observers]);
  return useSyncExternalStore(subscribe, read, read);
}
type PendingWrite = { fields: Partial<ChatSession>; moving: boolean };

const pendingWrites = new Map<unknown, Map<string, PendingWrite[]>>();
const pendingIn = (identity: unknown) => pendingWrites.get(identity) ?? new Map<string, PendingWrite[]>();

function putSidebarRow(data: SidebarList, filter: SidebarFilter, id: string, row: ChatSession | null, atWork = false): SidebarList {
  const belongs = row !== null && (filter === "all" || row.archived === (filter === "archived"));
  const listed = data.pages.some((page) => page.sessions.some((session) => session.id === id));
  if (listed) {
    return {
      ...data,
      pages: data.pages.map((page) => ({
        ...page,
        sessions: page.sessions.flatMap((session) => session.id !== id ? [session] : belongs ? [row] : []),
      })),
    };
  }
  if (row === null || !belongs) return data;

  let placed = false;
  const pages = data.pages.map((page, index) => {
    if (placed) return page;
    const last = index === data.pages.length - 1;
    if (page.next && sortsAfter(row, page.next) && !(last && atWork)) return page;
    placed = true;
    const at = page.sessions.findIndex((session) => sortsAfter(session, row));
    const end = at < 0 ? page.sessions.length : at;
    return { ...page, sessions: [...page.sessions.slice(0, end), row, ...page.sessions.slice(end)] };
  });
  return { ...data, pages };
}

export const sortsAfter = (a: { updatedAt: number; id: string }, b: { updatedAt: number; id: string }) =>
  a.updatedAt < b.updatedAt || a.updatedAt === b.updatedAt && a.id < b.id;

function withPendingMoves(identity: unknown, totals: SidebarTotals): SidebarTotals {
  let { active, archived } = totals;
  for (const writes of pendingIn(identity).values()) {
    for (const { fields, moving } of writes) {
      if (!moving) continue;
      const step = fields.archived ? 1 : -1;
      active -= step;
      archived += step;
    }
  }
  return { active, archived };
}

function withCounts(data: SidebarList, filter: SidebarFilter, totals: SidebarTotals): SidebarList {
  const first = data.pages.at(0);
  if (!first) return data;
  const rest = data.pages.slice(1);
  const total = filter === "all" ? totals.active + totals.archived : totals[filter];
  return { ...data, pages: [{ ...first, total, totals }, ...rest] };
}

function shiftCounts(data: SidebarList, filter: SidebarFilter, archived: boolean): SidebarList {
  const first = data.pages.at(0);
  if (!first) return data;
  const rest = data.pages.slice(1);
  const step = archived ? 1 : -1;
  if (first.totals) return withCounts(data, filter, { active: first.totals.active - step, archived: first.totals.archived + step });
  if (first.total === undefined || filter === "all") return data;
  return { ...data, pages: [{ ...first, total: first.total + (filter === "archived" ? step : -step) }, ...rest] };
}

export function editSidebarLists(client: QueryClient, family: QueryKey, edit: (data: SidebarList, filter: SidebarFilter) => SidebarList) {
  for (const query of client.getQueryCache().findAll({ queryKey: family })) {
    const data = client.getQueryData<SidebarList>(query.queryKey);
    const filter = SIDEBAR_FILTERS.find((known) => known === query.queryKey.at(-1));
    if (!data || !filter) continue;
    const invalidated = query.state.isInvalidated;
    client.setQueryData(query.queryKey, edit(data, filter));
    if (invalidated) query.invalidate();
  }
}

export function latestKnownActivity({ queryClient, queries, workspaceScope }: Workspace) {
  const activity = queryClient.getQueryData(queries.listProjectActivityQuery().queryKey);
  if (!activity) return [];
  const scope = workspaceScope();
  const projects = queryClient.getQueryData(queries.listProjectsQuery().queryKey) ?? [];
  const chats = [
    ...queryClient.getQueriesData<SidebarList>({ queryKey: [...scope, "listSidebarChatSessions"] }).flatMap(([, list]) => list?.pages.flatMap((page) => page.sessions) ?? []),
    ...queryClient.getQueriesData<ChatSession[]>({ queryKey: [...scope, "listChatSessions"] }).flatMap(([, sessions]) => sessions ?? []),
  ].filter((chat) => projects.some((project) => project.id === chat.projectId));
  return [
    ...activity.map((row) => ({ projectId: row.projectId, at: row.lastActivityAt })),
    ...projects.map((project) => ({ projectId: project.id, at: project.updatedAt })),
    ...chats.map((chat) => ({ projectId: chat.projectId, at: chat.updatedAt })),
  ];
}

function findSidebarRow(client: QueryClient, family: QueryKey, id: string) {
  return client.getQueriesData<SidebarList>({ queryKey: family })
    .flatMap(([, data]) => data?.pages.flatMap((page) => page.sessions) ?? [])
    .find((row) => row.id === id);
}

function withPending(identity: unknown, row: ChatSession) {
  return (pendingIn(identity).get(row.id) ?? []).reduce<ChatSession>((merged, write) => Object.assign(merged, write.fields), { ...row });
}

function acknowledge(identity: unknown, { sessionId, session }: SidebarCard) {
  for (const write of pendingIn(identity).get(sessionId) ?? []) if (session?.archived === write.fields.archived) write.moving = false;
}

const putCard = (identity: unknown, data: SidebarList, filter: SidebarFilter, card: SidebarCard) =>
  putSidebarRow(data, filter, card.sessionId, card.session ? withPending(identity, card.session) : null, card.atWork);

export function applySidebarCards(client: QueryClient, scope: QueryKey, { cards, totals }: LiveEvents["chat.sidebar"]) {
  const identity = scope[1];
  cards.forEach((card) => acknowledge(identity, card));
  const counts = withPendingMoves(identity, totals);
  editSidebarLists(client, [...scope, "listSidebarChatSessions"], (data, filter) =>
    withCounts(cards.reduce((list, card) => putCard(identity, list, filter, card), data), filter, counts));
}

function replaySidebarCards(client: QueryClient, queryKey: QueryKey, filter: SidebarFilter, cards: SidebarCard[], cardTotals: SidebarTotals | undefined) {
  const identity = queryKey[1];
  cards.forEach((card) => acknowledge(identity, card));
  client.setQueryData<SidebarList>(queryKey, (data) => {
    if (!data) return data;
    let next = cards.reduce((list, card) => putCard(identity, list, filter, card), data);
    for (const id of pendingIn(identity).keys()) {
      const row = next.pages.flatMap((page) => page.sessions).find((session) => session.id === id);
      if (row) next = putSidebarRow(next, filter, id, withPending(identity, row));
    }
    const totals = cardTotals ?? next.pages[0]?.totals;
    return totals ? withCounts(next, filter, withPendingMoves(identity, totals)) : next;
  });
}

export function markFinishedChatsUnread({ queryClient, isCurrentScope, unread }: Workspace) {
  const busyByList = new Map<string, Set<string>>();
  return queryClient.getQueryCache().subscribe((event) => {
    const key: unknown = event.query.queryKey;
    if (event.type !== "updated" || !Array.isArray(key) || !isCurrentScope(key) || key[2] !== "listSidebarChatSessions") return;
    const data = queryClient.getQueryData<SidebarList>(key);
    const sessions = data?.pages.flatMap((page) => page.sessions) ?? [];
    const wasBusy = busyByList.get(event.query.queryHash);
    for (const session of sessions) if (!session.busy && wasBusy?.has(session.id)) unread.finished(session.id);
    busyByList.set(event.query.queryHash, new Set(sessions.filter((session) => session.busy).map((session) => session.id)));
  });
}

export async function syncChatSessions({ queryClient, isCurrentScope, events, queries }: Workspace, projectId: string, force = false) {
  const options = queries.listChatSessionsQuery(projectId);
  // Snapshot BEFORE the fetch: a session created while the request is in
  // flight is absent from the response but also absent here, so it can
  // never be mistaken for deleted.
  const before = queryClient.getQueryData(options.queryKey) ?? [];
  try {
    const rows = await queryClient.query({ ...options, ...(force ? { staleTime: 0 } : {}) });
    if (!isCurrentScope(options.queryKey) || !queryClient.getQueryCache().find(options)?.isActive()) return;
    const ids = new Set(rows.map((row) => row.id));
    for (const { id } of before) if (!ids.has(id)) events.emit("chat.session.deleted", { sessionId: id });
  } catch {}
}

export function chatLiveUpdates(ws: Workspace): LiveEventHandlers {
  const { queryClient, deletedSessionIds, unread } = ws;
  const { invalidateFamilies, removeSession } = ws.invalidation;
  const { listChatSessionsQuery, listChatShownRunsQuery } = ws.queries;
  const { dispatchChat } = ws.chat;
  const scope = ws.workspaceScope();
  const sessionLists = [...scope, "listChatSessions"];

  const promptStates = new Map<string, string>();
  const refreshSessionExperiments = coalesce(() => invalidateFamilies(["getSessionExperiments"], scope), 200);
  const refreshChatLists = () =>
    invalidateFamilies(streamsSidebarRows(queryClient, scope) ? ["listChatSessions"] : ["listSidebarChatSessions", "listChatSessions"], scope);
  const refreshChatListsSoon = coalesce(refreshChatLists, 100);

  let swarmListChanged = false;
  const refreshSwarmsSoon = coalesce(() => {
    invalidateFamilies(["getSessionSwarm", "getSwarm", ...(swarmListChanged ? ["listProjectSwarms"] : [])], scope);
    swarmListChanged = false;
  }, 250);

  function showSession(session: ChatSession) {
    for (const [key, rows] of queryClient.getQueriesData<ChatSession[]>({ queryKey: sessionLists })) {
      if (key[3] !== session.projectId && rows?.some((row) => row.id === session.id)) {
        queryClient.setQueryData(key, rows.filter((row) => row.id !== session.id));
      }
    }
    queryClient.setQueryData(listChatSessionsQuery(session.projectId).queryKey, (rows) => {
      if (!rows) return undefined;
      const old = rows.find((row) => row.id === session.id);
      if (!old) return [session, ...rows];
      return upsertNewer(rows, { ...session, contextUsage: session.contextUsage ?? old.contextUsage, awaitingInput: session.awaitingInput ?? old.awaitingInput });
    });
  }

  function editSession(sessionId: string, fields: Partial<ChatSession>) {
    const update = (row: ChatSession) => row.id === sessionId ? { ...row, ...fields } : row;
    queryClient.setQueriesData<ChatSession[]>({ queryKey: sessionLists }, (rows) => rows?.map(update));
    editSidebarLists(queryClient, [...scope, "listSidebarChatSessions"], (data) => ({
      ...data, pages: data.pages.map((page) => ({ ...page, sessions: page.sessions.map(update) })),
    }));
  }

  return {
    resync({ cause }) {
      if (cause === "opened") return;
      for (const { queryKey } of queryClient.getQueryCache().findAll({ queryKey: sessionLists, type: "active" })) void syncChatSessions(ws, String(queryKey[3]), true);
    },
    "experiment.updated": refreshSessionExperiments,
    "run.updated"({ run }) {
      refreshSessionExperiments();
      const { queryKey } = listChatShownRunsQuery();
      markLiveUpdate(queryClient, queryKey, run.id);
      queryClient.setQueryData(queryKey, (shown) => shown && {
        ...shown,
        runs: shown.runs.map((item) => item.run.id === run.id && item.run.updatedAt <= run.updatedAt ? { ...item, run } : item),
      });
    },
    "run.monitor"(event) {
      const looked = event.watch?.looks.filter((look) => look.said !== "error" && look.said !== "interrupted").at(-1)?.id;
      const shown = queryClient.getQueryData(listChatShownRunsQuery().queryKey)?.runs.find((item) => item.run.id === event.runId);
      if (looked !== undefined && shown && Number(looked) > Number(shown.watch?.lookId ?? 0)) {
        invalidateFamilies(["listChatShownRuns"], scope);
      }
    },
    "usage.changed": () => invalidateFamilies(["getSessionSwarm", "getSwarm"], scope),
    "swarm.updated"() {
      swarmListChanged = true;
      refreshSwarmsSoon();
    },
    "chat.runs"() {
      invalidateFamilies(["listChatShownRuns"], scope);
      refreshSwarmsSoon();
    },
    "chat.sidebar": (event) => applySidebarCards(queryClient, scope, event),
    "chat.background": refreshChatLists,
    "chat.session"({ session }) {
      refreshChatListsSoon();
      markLiveUpdate(queryClient, listChatSessionsQuery(session.projectId).queryKey, session.id);
      if (!deletedSessionIds.has(session.id)) showSession(session);
    },
    "chat.session.deleted"({ sessionId }) {
      refreshChatListsSoon();
      invalidateFamilies(["chatSearch"], scope);
      removeSession(sessionId);
      unread.forget(sessionId);
    },
    "chat.busy"({ sessionId, busy }) {
      if (!streamsSidebarRows(queryClient, scope)) invalidateFamilies(["listSidebarChatSessions"], scope);
      markLiveUpdate(queryClient, sessionLists, sessionId);
      if (!busy) {
        unread.finished(sessionId);
        invalidateFamilies(["chatSearch"], scope);
      }
      refreshSwarmsSoon();
      editSession(sessionId, { busy });
    },
    "chat.usage"({ sessionId, usage }) {
      markLiveUpdate(queryClient, sessionLists, sessionId);
      editSession(sessionId, { contextUsage: usage ?? undefined });
    },
    "chat.message"({ sessionId, message }) {
      if (promptsChanged(message, promptStates)) refreshChatListsSoon();
      dispatchChat("", { type: "upsertMessage", sessionId, message }, true);
    },
    "chat.queued": ({ sessionId, items }) => dispatchChat("", { type: "setQueued", sessionId, items }, true),
    "chat.branch"({ sessionId, activeLeafId }) {
      refreshChatListsSoon();
      invalidateFamilies(["chatSearch"], scope);
      dispatchChat("", { type: "activeLeaf", sessionId, leafId: activeLeafId ?? null }, true);
    },
  };
}

export const mutPatchChatSession = mutations.define({
  id: "chat/session",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">, changes: ChatSessionPatch | "stop-and-archive") =>
    inChatTurn("chat/session", ws, session.id, () =>
      changes === "stop-and-archive" ? ws.api.stopAndArchiveChat(session.id) : ws.api.patchChatSession(session.id, changes)),
  optimistic({ helpers, args: [ws, session, changes], onSuccess, onRestore }) {
    holdChatTurn("chat/session", ws, session.id, onRestore);
    const cache = helpers(ws.queryClient);
    const options = ws.queries.listChatSessionsQuery(session.projectId);
    const { agent: _agent, notifyParent, ...fields }: ChatSessionPatch = changes === "stop-and-archive" ? { archived: true } : changes;
    const shown: Partial<ChatSession> = notifyParent === false ? { ...fields, delegate: null } : fields;
    cache.arrayUpdate(options, {
      filter: (row) => row.id === session.id,
      update: (row) => ({ ...row, ...shown }),
    });

    const family = ws.queries.listSidebarChatSessionsQuery("all").queryKey.slice(0, -1);
    const known = findSidebarRow(ws.queryClient, family, session.id);
    const movedTo = known && known.archived !== shown.archived ? shown.archived : undefined;
    const write: PendingWrite = { fields: shown, moving: movedTo !== undefined };
    const pending = pendingWrites.get(ws.identity) ?? new Map<string, PendingWrite[]>();
    pendingWrites.set(ws.identity, pending.set(session.id, [...pending.get(session.id) ?? [], write]));
    const settle = () => {
      const rest = pending.get(session.id)?.filter((other) => other !== write) ?? [];
      if (rest.length) pending.set(session.id, rest);
      else pending.delete(session.id);
    };
    if (known) {
      editSidebarLists(ws.queryClient, family, (data, filter) => {
        const placed = putSidebarRow(data, filter, session.id, { ...known, ...shown });
        return movedTo === undefined ? placed : shiftCounts(placed, filter, movedTo);
      });
      onRestore(() => {
        const unshown = write.moving;
        editSidebarLists(ws.queryClient, family, (data, filter) => {
          const placed = putSidebarRow(data, filter, session.id, known);
          return unshown ? shiftCounts(placed, filter, known.archived) : placed;
        });
        void ws.queryClient.invalidateQueries({ queryKey: family });
      });
    }
    onRestore(settle);

    onSuccess((saved) => {
      settle();
      markLiveUpdate(ws.queryClient, options.queryKey, saved.id);
      ws.setScopedQueryData(options.queryKey, (rows) => rows?.map((row) => row.id === saved.id ? saved : row));
    });
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "update a chat",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutDeleteChatSession = mutations.define({
  id: "chat/session/delete",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">) => ws.api.deleteChatSession(session.id),
  optimistic({ helpers, args: [ws, session], onRestore }) {
    const cache = helpers(ws.queryClient);
    cache.arrayRemove(ws.queries.listChatSessionsQuery(session.projectId), (row) => row.id === session.id);
    const family = ws.queries.listSidebarChatSessionsQuery("all").queryKey.slice(0, -1);
    const known = findSidebarRow(ws.queryClient, family, session.id);
    editSidebarLists(ws.queryClient, family, (data, filter) => putSidebarRow(data, filter, session.id, null));
    onRestore(() => {
      if (known) editSidebarLists(ws.queryClient, family, (data, filter) => putSidebarRow(data, filter, session.id, known));
      void ws.queryClient.invalidateQueries({ queryKey: family });
    });
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "delete the chat",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutCreateChatSession = mutations.define({
  id: "chat/session/create",
  mutate: (ws: Workspace, projectId: string, harness: HarnessId, options: NonNullable<Parameters<Api["createChatSession"]>[2]>) =>
    ws.api.createChatSession(projectId, harness, options),
  optimistic: () => {},
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId],
  describe: "start the chat",
  describeResult: null,
});

export const mutOpenSideChat = mutations.define({
  id: "chat/session/side",
  mutate: (ws: Workspace, parentSessionId: string, agent: AgentSelection) => ws.api.openSideChat(parentSessionId, agent),
  optimistic: () => {},
  key: ({ args: [ws, parentSessionId] }) => [ws.identity, parentSessionId],
  describe: "open a side chat",
  describeResult: null,
});

export const mutImportNativeChat = mutations.define({
  id: "chat/session/import",
  mutate: (ws: Workspace, projectId: string, chat: NativeChat) => ws.api.importNativeChat(projectId, chat),
  optimistic({ helpers, args: [ws, , chat] }) {
    helpers(ws.queryClient).arrayRemove(ws.queries.listNativeChatsQuery(), (row) => row.harness === chat.harness && row.nativeId === chat.nativeId);
  },
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId],
  describe: "import the chat",
  describeResult: null,
});

function withNativeValue(configuration: unknown, optionId: string, value: string): unknown {
  if (typeof configuration !== "object" || configuration === null) return configuration;
  const config: Record<string, unknown> = { ...configuration };
  if (Array.isArray(config.configOptions)) {
    config.configOptions = config.configOptions.map((option: unknown) =>
      typeof option === "object" && option !== null && "id" in option && option.id === optionId ? { ...option, currentValue: value } : option);
    return config;
  }
  const [section, field] = optionId === "model" ? ["models", "currentModelId"] : ["modes", "currentModeId"];
  const current = config[section];
  if (typeof current === "object" && current !== null) config[section] = { ...current, [field]: value };
  return config;
}

export const mutSetChatConfiguration = mutations.define({
  id: "chat/session/configuration",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">, optionId: string, value: string) =>
    inChatTurn("chat/session/configuration", ws, session.id, () => ws.api.setChatConfiguration(session.id, optionId, value)),
  optimistic({ helpers, args: [ws, session, optionId, value], onSuccess, onRestore }) {
    holdChatTurn("chat/session/configuration", ws, session.id, onRestore);
    const options = ws.queries.listChatSessionsQuery(session.projectId);
    helpers(ws.queryClient).arrayUpdate(options, {
      filter: (row) => row.id === session.id,
      update: (row) => ({ ...row, nativeConfiguration: withNativeValue(row.nativeConfiguration, optionId, value) }),
    });
    onSuccess((saved) => {
      markLiveUpdate(ws.queryClient, options.queryKey, saved.id);
      ws.setScopedQueryData(options.queryKey, (rows) => rows?.map((row) => row.id === saved.id ? saved : row));
    });
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "change the agent's setting",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutCompactChatSession = mutations.define({
  id: "chat/session/compact",
  mutate: (ws: Workspace, sessionId: string) => ws.api.compactChatSession(sessionId),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "compact the chat",
  describeResult: null,
});

export const mutRunShellCommand = mutations.define({
  id: "chat/shell",
  mutate: (ws: Workspace, sessionId: string, command: string) => ws.api.runShellCommand(sessionId, command),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "run the command",
  describeResult: null,
});

export const mutInterruptChat = mutations.define({
  id: "chat/interrupt",
  mutate: (ws: Workspace, sessionId: string) => ws.api.interruptChat(sessionId),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "stop the turn",
  describeResult: null,
});

export const mutStopResearch = mutations.define({
  id: "chat/research/stop",
  mutate: (ws: Workspace, sessionId: string) => ws.api.stopResearch(sessionId),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "stop researching",
  describeResult: null,
});

export const mutStopBackgroundTask = mutations.define({
  id: "chat/background/stop",
  mutate: (ws: Workspace, sessionId: string, taskId: string) => ws.api.stopBackgroundTask(sessionId, taskId),
  optimistic: () => {},
  key: ({ args: [ws, sessionId, taskId] }) => [ws.identity, sessionId, taskId],
  describe: "stop the background task",
  describeResult: null,
});

export const mutSetChatLimitTimer = mutations.define({
  id: "chat/limit-timer",
  mutate: (ws: Workspace, sessionId: string, stopped: boolean) => ws.api.setChatLimitTimer(sessionId, stopped),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "change the usage reset timer",
  describeResult: null,
});

export const mutRecoverChatTurn = mutations.define({
  id: "chat/turn/recover",
  mutate: (ws: Workspace, sessionId: string, turnId: string, action: "retry" | "continue", options: TurnOptions) =>
    ws.api.recoverChatTurn(sessionId, turnId, action, options),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "recover the turn",
  describeResult: null,
});

export const mutResumeChat = mutations.define({
  id: "chat/resume",
  mutate: (ws: Workspace, sessionId: string, options: TurnOptions) =>
    ws.api.resumeChat(sessionId, options),
  optimistic: () => {},
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "resume the chat",
  describeResult: null,
});

export const mutForkChatTurn = mutations.define({
  id: "chat/turn/fork",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">, messageId: string, text: string) =>
    inChatTurn("chat/turn/fork", ws, session.id, () => ws.api.forkChatTurn(session.id, messageId, text)),
  optimistic({ helpers, args: [ws, session], onRestore }) {
    holdChatTurn("chat/turn/fork", ws, session.id, onRestore);
    helpers(ws.queryClient).arrayUpdate(ws.queries.listChatSessionsQuery(session.projectId), {
      filter: (row) => row.id === session.id,
      update: (row) => ({ ...row, busy: true }),
    });
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "re-send the message",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSelectChatBranch = mutations.define({
  id: "chat/branch",
  mutate: (ws: Workspace, sessionId: string, leafId: string) =>
    inChatTurn("chat/branch", ws, sessionId, () => ws.api.selectChatBranch(sessionId, leafId)),
  optimistic({ helpers, args: [ws, sessionId, leafId], onRestore }) {
    holdChatTurn("chat/branch", ws, sessionId, onRestore);
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => ({ ...snapshot, activeLeafId: leafId }));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "switch fork",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutCancelQueuedMessage = mutations.define({
  id: "chat/queue/cancel",
  mutate: (ws: Workspace, sessionId: string, itemId: string) => ws.api.cancelQueuedMessage(sessionId, itemId),
  optimistic({ helpers, args: [ws, sessionId, itemId] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => ({
      ...snapshot,
      queued: snapshot.queued.filter((item) => item.id !== itemId),
    }));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "remove the queued message",
  describeResult: null,
});

export const mutRetryQueuedMessage = mutations.define({
  id: "chat/queue/retry",
  mutate: (ws: Workspace, sessionId: string, itemId: string) => ws.api.retryQueuedMessage(sessionId, itemId),
  optimistic({ helpers, args: [ws, sessionId, itemId] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => ({
      ...snapshot,
      queued: snapshot.queued.map((item) => item.id === itemId ? { ...item, dispatchState: "queued" as const, error: null, nextRetryAt: null } : item),
    }));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "retry the queued message",
  describeResult: null,
});

export const mutEditQueuedMessage = mutations.define({
  id: "chat/queue/edit",
  mutate: (ws: Workspace, sessionId: string, itemId: string, text: string) => ws.api.editQueuedMessage(sessionId, itemId, text),
  optimistic({ helpers, args: [ws, sessionId, itemId, text] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => ({
      ...snapshot,
      queued: snapshot.queued.map((item) => item.id === itemId ? { ...item, text } : item),
    }));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "edit the queued message",
  describeResult: null,
});

export const mutSteerQueuedMessage = mutations.define({
  id: "chat/queue/steer",
  mutate: (ws: Workspace, sessionId: string, itemId: string, _steerLive: boolean) => ws.api.steerQueuedMessage(sessionId, itemId),
  optimistic({ helpers, args: [ws, sessionId, itemId, steerLive] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getChatMessagesQuery(sessionId), (snapshot) => {
      const target = snapshot.queued.find((item) => item.id === itemId);
      if (!target) return snapshot;
      const remaining = snapshot.queued.filter((item) => item.id !== itemId);
      return {
        ...snapshot,
        queued: steerLive
          ? [...remaining, { ...target, dispatchState: "steering" as const, canSteer: false }]
          : remaining,
      };
    });
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "send the queued message now",
  describeResult: null,
});

export const mutRespondChat = mutations.define({
  id: "chat/respond",
  mutate: (ws: Workspace, session: Pick<ChatSession, "id" | "projectId">, answer: RespondReq) =>
    inChatTurn("chat/respond", ws, session.id, () => ws.api.respondChat(session.id, answer)),
  optimistic({ helpers, args: [ws, session], onRestore }) {
    holdChatTurn("chat/respond", ws, session.id, onRestore);
    const cache = helpers(ws.queryClient);
    cache.arrayUpdate(ws.queries.listChatSessionsQuery(session.projectId), {
      filter: (row) => row.id === session.id,
      update: (row) => ({ ...row, busy: true }),
    });
    cache.refetchOnSettled(ws.queries.getChatMessagesQuery(session.id));
  },
  key: ({ args: [ws, session] }) => [ws.identity, session.id],
  describe: "send the answer",
  describeResult: null,
});
