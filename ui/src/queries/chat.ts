import type { WorkspaceEvents } from "@/hooks/useWorkspace";
import type { Api, ChatSession, SidebarCard, SidebarChatPage } from "@/api/api";
import type { SidebarTotals } from "@/api/api.gen";
import type { LiveEventHandlers, LiveEvents } from "@/api/events";
import type { WorkspaceClient } from "@/api/client";
import { promptsChanged, LOCAL_PREFIX, outlastsNewMessage } from "./chatState";
import { streamsSidebarRows } from "./invalidation";
import { coalesce, readLiveSnapshot, mergeLiveList, markLiveUpdate, upsertNewer } from "./live";
import { errorText } from "@/utils/errorText";
import { showAlert } from "@/utils/showAlert";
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

  const getChatSessionQuery = (projectId: string, sessionId: string) => {
    const list = listChatSessionsQuery(projectId);
    return queryOptions({
      queryKey: workspaceKey("getChatSession", sessionId),
      enabled: Boolean(sessionId) && !deletedSessionIds.has(sessionId),
      initialData: () => {
        const state = client.queryClient.getQueryState(list.queryKey);
        if (!sessionId || state?.isInvalidated || deletedSessionIds.has(sessionId)) return undefined;
        return state?.data?.find((row) => row.id === sessionId);
      },
      initialDataUpdatedAt: () => client.queryClient.getQueryState(list.queryKey)?.dataUpdatedAt,
      queryFn: ({ signal, client, queryKey }) => readLiveSnapshot<ChatSession | null>(client, queryKey,
        () => api.getChatSession(sessionId, signal),
        (incoming, current) => current && incoming ? { ...current, background: incoming.background } : current ?? incoming),
      staleTime: 30_000,
    });
  };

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
    getChatSessionQuery,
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
export type PendingWrite = { fields: Partial<ChatSession>; moving: boolean };

export const pendingWrites = new Map<unknown, Map<string, PendingWrite[]>>();
const pendingIn = (identity: unknown) => pendingWrites.get(identity) ?? new Map<string, PendingWrite[]>();

export function putSidebarRow(data: SidebarList, filter: SidebarFilter, id: string, row: ChatSession | null, atWork = false): SidebarList {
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

export function shiftCounts(data: SidebarList, filter: SidebarFilter, archived: boolean): SidebarList {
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

export function findSidebarRow(client: QueryClient, family: QueryKey, id: string) {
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

export async function syncChatSessions({ queryClient, isCurrentScope, events, queries, deletedSessionIds }: Workspace, projectId: string, force = false) {
  const options = queries.listChatSessionsQuery(projectId);
  // Snapshot BEFORE the fetch: a session created while the request is in
  // flight is absent from the response but also absent here, so it can
  // never be mistaken for deleted.
  const before = queryClient.getQueryData(options.queryKey) ?? [];
  const rows = await queryClient.query({ ...options, ...(force ? { staleTime: 0 } : {}) }).catch(() => null);
  if (!rows || !isCurrentScope(options.queryKey) || !queryClient.getQueryCache().find(options)?.isActive()) return;
  const ids = new Set(rows.map((row) => row.id));
  let failure: unknown;
  for (const { id } of before) {
    if (ids.has(id) || deletedSessionIds.has(id)) continue;
    const session = await queryClient.query({ ...queries.getChatSessionQuery(projectId, id), staleTime: 0 }).catch((error: unknown) => {
      if (!(error instanceof CancelledError)) failure ??= error;
    });
    if (!isCurrentScope(options.queryKey)) return;
    if (session === null && !deletedSessionIds.has(id)) events.emit("chat.session.deleted", { sessionId: id });
  }
  if (failure) showAlert(errorText(failure), "error", { id: "chat-deletion-check" });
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
    const key = ws.queries.getChatSessionQuery(session.projectId, session.id).queryKey;
    markLiveUpdate(queryClient, key);
    queryClient.setQueriesData({ queryKey: key }, (old: ChatSession | null | undefined) =>
      old && old.updatedAt > session.updatedAt ? old : { ...keepBackground(session, old), contextUsage: session.contextUsage ?? old?.contextUsage });
    for (const [key, rows] of queryClient.getQueriesData<ChatSession[]>({ queryKey: sessionLists })) {
      if (key[3] !== session.projectId && rows?.some((row) => row.id === session.id)) {
        queryClient.setQueryData(key, rows.filter((row) => row.id !== session.id));
      }
    }
    queryClient.setQueryData(listChatSessionsQuery(session.projectId).queryKey, (rows) => {
      if (!rows) return undefined;
      const old = rows.find((row) => row.id === session.id);
      if (!old) return [session, ...rows];
      return upsertNewer(rows, { ...keepBackground(session, old), contextUsage: session.contextUsage ?? old.contextUsage, awaitingInput: session.awaitingInput ?? old.awaitingInput });
    });
  }

  function editSession(sessionId: string, fields: Partial<ChatSession>) {
    const update = (row: ChatSession) => row.id === sessionId ? { ...row, ...fields } : row;
    const key = [...scope, "getChatSession", sessionId];
    markLiveUpdate(queryClient, key);
    queryClient.setQueriesData<ChatSession | null>({ queryKey: key }, (row) => row && update(row));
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
    "chat.background"() {
      refreshChatLists();
      invalidateFamilies(["getChatSession"], scope);
    },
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

const keepBackground = (session: ChatSession, old: ChatSession | null | undefined): ChatSession =>
  ({ ...session, background: session.background === undefined ? old?.background : session.background });

export function saveChatSession(ws: Workspace, session: ChatSession) {
  if (ws.deletedSessionIds.has(session.id)) return;
  const detail = ws.queries.getChatSessionQuery(session.projectId, session.id).queryKey;
  const list = ws.queries.listChatSessionsQuery(session.projectId).queryKey;
  markLiveUpdate(ws.queryClient, detail);
  markLiveUpdate(ws.queryClient, list, session.id);
  ws.setScopedQueryData(detail, (previous) => previous && previous.updatedAt > session.updatedAt ? previous : keepBackground(session, previous));
  ws.setScopedQueryData(list, (rows) => upsertNewer(rows, keepBackground(session, rows?.find((row) => row.id === session.id))));
}
