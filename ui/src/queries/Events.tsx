import { useWorkspace } from "../workspace";
import type { ChatSession } from "../api";
import type { RunMonitor, RunMonitorEvent } from "../runMonitor/types";
import { markLiveUpdate } from "./live";

import { inputSummaryChanged } from "./chatState";
import { useEffect, useMemo } from "react";
import type { Query, QueryKey } from "@tanstack/react-query";

import { artifactFamilies, streamsSidebarRows } from "./invalidation";
import { applySidebarCards, editSidebarLists } from "./chat";

export function applyMonitorEvent(cached: RunMonitor, event: RunMonitorEvent): RunMonitor | null {
  if (event.reset || event.generation !== cached.generation) return null;
  if (event.rev <= cached.rev) return cached;
  const { appendFrom, append, appendRows, dropRows, ...body } = event;
  const appends = Object.entries(append);
  const rowAppends = Object.entries(appendRows);
  const rowDrops = Object.entries(dropRows);
  const grew = appends.length > 0 || rowAppends.length > 0 || rowDrops.length > 0;
  if ((grew ? appendFrom : body.seriesRev) !== cached.seriesRev) return null;
  const series = { ...cached.series };
  for (const [name, points] of appends) series[name] = [...(series[name] ?? []), ...points];
  const rows = { ...cached.rows };
  for (const [name, left] of rowDrops) {
    const table = rows[name] as RunMonitor["rows"][string] | undefined;
    if (table) rows[name] = table.slice(left);
  }
  for (const [name, added] of rowAppends) rows[name] = [...(rows[name] ?? []), ...added];
  return { ...body, view: cached.view, parent: cached.parent, series, rows };
}

function upsert<T extends { id: string; updatedAt: number }>(rows: T[] | undefined, next: T) {
  if (!rows) return undefined;
  const old = rows.find((row) => row.id === next.id);
  if (old && old.updatedAt > next.updatedAt) return rows;
  return old ? rows.map((row) => row.id === next.id ? next : row) : [...rows, next];
}

export function QueryEvents() {
  const { workspaceScope, isCurrentScope, queryClient, deletedSessionIds, unread, persistence, projects } = useWorkspace();
  const { invalidateFamilies, repairLiveQueries, removeSession } = useWorkspace().invalidation;
  const {
    useOrxEventStream,
    emitEntity,
    onProjectActivityEvent,
    onDataDirMove,
    onChatEvent,
    onHarnessAuth,
    onHarnessCatalog,
    onUpdateStatus,
  } = useWorkspace().events;
  const {
    listRunsQuery,
    listExperimentsQuery,
    listProjectsQuery,
    listChatSessionsQuery,
    listChatShownRunsQuery,
    getRunMonitorQuery,
    refreshHarnesses,
    refreshHarness,
    getHarnessesQuery,
    getUpdateStatusQuery,
  } = useWorkspace().queries;
  const { dispatchChat } = useWorkspace().chat;

  const scope = workspaceScope();
  const sessionExperiments = useMemo(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    return {
      invalidate() {
        timer ??= setTimeout(() => {
          timer = undefined;
          invalidateFamilies(["getSessionExperiments"], scope);
        }, 200);
      },
      dispose() { clearTimeout(timer); timer = undefined; },
    };
  }, [invalidateFamilies, scope]);
  useEffect(() => () => sessionExperiments.dispose(), [sessionExperiments]);
  useEffect(() => {
    const busyByList = new Map<string, Set<string>>();
    return queryClient.getQueryCache().subscribe((event) => {
      const key = event.query.queryKey as QueryKey;
      if (event.type !== "updated" || !isCurrentScope(key) || key[2] !== "listSidebarChatSessions") return;
      const data = event.query.state.data as { pages: { sessions: ChatSession[] }[] } | undefined;
      const sessions = data?.pages.flatMap((page) => page.sessions) ?? [];
      const wasBusy = busyByList.get(event.query.queryHash);
      for (const session of sessions) if (!session.busy && wasBusy?.has(session.id)) unread.finished(session.id);
      busyByList.set(event.query.queryHash, new Set(sessions.filter((session) => session.busy).map((session) => session.id)));
    });
  }, [isCurrentScope, queryClient, unread]);
  useOrxEventStream({
    onRun(run) {
      if (!isCurrentScope(scope)) return;
      sessionExperiments.invalidate();
      const old = queryClient.getQueryData(listRunsQuery(run.projectId).queryKey)?.find((row) => row.id === run.id);
      markLiveUpdate(queryClient, listRunsQuery(run.projectId).queryKey, run.id);
      queryClient.setQueryData(listRunsQuery(run.projectId).queryKey, (rows) => upsert(rows, run));
      markLiveUpdate(queryClient, listChatShownRunsQuery().queryKey, run.id);
      queryClient.setQueryData(listChatShownRunsQuery().queryKey, (shown) => shown && {
        ...shown,
        runs: shown.runs.map((item) => item.run.id === run.id && item.run.updatedAt <= run.updatedAt ? { ...item, run } : item),
      });
      if (old?.commitSha !== run.commitSha) {
        invalidateFamilies(["getRunDiff"], scope, (query) => query.queryKey[3] === run.id);
        invalidateFamilies(["getExperimentDiff"], scope, (query) => query.queryKey[3] === run.experimentId);
      }
      emitEntity.onRun(run);
    },
    onRunMonitor(event) {
      if (!isCurrentScope(scope)) return;
      const looked = event.watch?.looks.filter((look) => look.said !== "error" && look.said !== "interrupted").at(-1)?.id;
      const shown = queryClient.getQueryData(listChatShownRunsQuery().queryKey)?.runs.find((item) => item.run.id === event.runId);
      if (looked !== undefined && shown && Number(looked) > Number(shown.watch?.lookId ?? 0)) {
        invalidateFamilies(["listChatShownRuns"], scope);
      }
      const { queryKey } = getRunMonitorQuery(event.runId);
      markLiveUpdate(queryClient, queryKey);
      const cached = queryClient.getQueryData(queryKey);
      if (!cached) return;
      const next = applyMonitorEvent(cached, event);
      if (next) queryClient.setQueryData(queryKey, next);
      else invalidateFamilies(["getRunMonitor"], scope, (query) => query.queryKey[3] === event.runId);
    },
    onExperiment(experiment) {
      if (!isCurrentScope(scope)) return;
      sessionExperiments.invalidate();
      markLiveUpdate(queryClient, listExperimentsQuery(experiment.projectId).queryKey, experiment.id);
      queryClient.setQueryData(listExperimentsQuery(experiment.projectId).queryKey, (rows) => upsert(rows, experiment));
      invalidateFamilies(["getProjectStarterPrompts"], scope, (query) => query.queryKey[3] === experiment.projectId);
      invalidateFamilies(["getExperimentDiff"], scope, (query) => query.queryKey[3] === experiment.id);
      invalidateFamilies(["getRunDiff"], scope, (query) => queryClient.getQueryData(listRunsQuery(experiment.projectId).queryKey)?.some((run) => run.experimentId === experiment.id && run.id === query.queryKey[3]) ?? false);
    },
    onProject(project) {
      if (!isCurrentScope(scope)) return;
      markLiveUpdate(queryClient, listProjectsQuery().queryKey, project.id);
      queryClient.setQueryData(listProjectsQuery().queryKey, (rows) => upsert(rows, project));
    },
    onArtifacts(projectId) {
      if (!isCurrentScope(scope)) return;
      invalidateFamilies(artifactFamilies, scope, (query) => query.queryKey[3] === projectId);
      invalidateFamilies(["resolvedFile"], scope, (query) => query.queryKey[3] === projectId && query.queryKey[5] === "artifacts");
      const projectRuns = queryClient.getQueryData(listRunsQuery(projectId).queryKey) ?? [];
      const shownRuns = queryClient.getQueryData(listChatShownRunsQuery().queryKey)?.runs ?? [];
      const runIds = new Set(projectRuns.map((run) => run.id));
      for (const { run } of shownRuns) if (run.projectId === projectId) runIds.add(run.id);
      for (const id of runIds) {
        const { queryKey } = getRunMonitorQuery(id);
        const state = queryClient.getQueryState(queryKey);
        const media = state?.data?.media ?? {};
        if (state?.fetchStatus !== "fetching" && !Object.values(media).some((gallery) => gallery.error?.kind !== "unsupported")) continue;
        markLiveUpdate(queryClient, queryKey);
        invalidateFamilies(["getRunMonitor"], scope, (query) => query.queryKey[3] === id);
      }
    },
    onUsageChanged() {
      if (!isCurrentScope(scope)) return;
      invalidateFamilies(["getUsage", "getSessionSwarm", "getSwarm"], scope);
    },
    onReconnect() {
      if (!isCurrentScope(scope)) return;
      void repairLiveQueries();
      void persistence.globalWorkspaceWriter.resume();
      projects.resumeSaves();
      emitEntity.onReconnect();
    },
  });
  useEffect(() => {
    let activityTimer: ReturnType<typeof setTimeout> | undefined;
    let sidebarTimer: ReturnType<typeof setTimeout> | undefined;
    const promptStates = new Map<string, string>();
    const chatLists = () => streamsSidebarRows(queryClient, scope) ? ["listChatSessions"] : ["listSidebarChatSessions", "listChatSessions"];
    const touchedLists = new Set<string>();
    const touchLists = (family: "listChatSessions" | "listProjectSwarms", id: string, projectId?: string) => {
      for (const query of queryClient.getQueryCache().findAll({ queryKey: [...scope, family] })) {
        const rows = query.state.data as { id: string }[] | undefined;
        if (!rows || query.state.fetchStatus === "fetching" || query.queryKey[3] === projectId || rows.some((row) => row.id === id)) touchedLists.add(query.queryHash);
      }
    };
    const takeTouched = (query: Query) => touchedLists.delete(query.queryHash);
    const refreshSidebar = () => {
      sidebarTimer ??= setTimeout(() => {
        sidebarTimer = undefined;
        invalidateFamilies(chatLists(), scope, (query) => query.queryKey[2] === "listSidebarChatSessions" || takeTouched(query));
      }, 100);
    };
    const refreshActivity = () => {
      activityTimer ??= setTimeout(() => {
        activityTimer = undefined;
        invalidateFamilies(["listProjectActivity"], scope);
      }, 100);
    };
    const offActivity = onProjectActivityEvent(refreshActivity);
    const offMove = onDataDirMove((event) => { if (event.type === "done") invalidateFamilies(["getDataDir"], scope); });
    let swarmTimer: ReturnType<typeof setTimeout> | undefined;
    const refreshSwarm = () => {
      swarmTimer ??= setTimeout(() => {
        swarmTimer = undefined;
        invalidateFamilies(["getSessionSwarm", "getSwarm", "listProjectSwarms"], scope,
          (query) => query.queryKey[2] !== "listProjectSwarms" || takeTouched(query));
      }, 250);
    };
    const offChat = onChatEvent((event) => {
      if (!isCurrentScope(scope)) return;
      if (event.type === "sidebar") applySidebarCards(queryClient, scope, event);
      if (event.type === "busy" && !event.busy) unread.finished(event.sessionId);
      if (inputSummaryChanged(event, promptStates) || event.type === "background") {
        if (event.type === "session") touchLists("listChatSessions", event.session.id, event.session.projectId);
        else if ("sessionId" in event) touchLists("listChatSessions", event.sessionId);
        refreshSidebar();
      }
      else if (event.type === "busy" && !streamsSidebarRows(queryClient, scope)) invalidateFamilies(["listSidebarChatSessions"], scope);
      if (event.type === "runsChanged") invalidateFamilies(["listChatShownRuns"], scope);
      if (event.type === "branch" || event.type === "sessionDeleted" || event.type === "busy" && !event.busy) invalidateFamilies(["chatSearch"], scope);
      if (event.type === "session") markLiveUpdate(queryClient, listChatSessionsQuery(event.session.projectId).queryKey, event.session.id);
      else if (event.type === "busy" || event.type === "usage") markLiveUpdate(queryClient, [...scope, "listChatSessions"], event.sessionId);
      if (event.type === "message" || event.type === "queued" || event.type === "branch") {
        dispatchChat("", event.type === "message"
          ? { type: "upsertMessage", sessionId: event.sessionId, message: event.message }
          : event.type === "queued" ? { type: "setQueued", sessionId: event.sessionId, items: event.items }
            : { type: "activeLeaf", sessionId: event.sessionId, leafId: event.activeLeafId }, true);
      }
      if (event.type === "swarmUpdated") {
        touchLists("listProjectSwarms", event.swarmId, event.projectId);
        refreshSwarm();
      }
      if (event.type === "busy" || event.type === "runsChanged") {
        refreshSwarm();
      }
      if (event.type === "session" && !deletedSessionIds.has(event.session.id)) {
        for (const [key, rows] of queryClient.getQueriesData<ChatSession[]>({ queryKey: [...scope, "listChatSessions"] })) {
          if (key[3] !== event.session.projectId && rows?.some((row) => row.id === event.session.id)) {
            queryClient.setQueryData(key, rows.filter((row) => row.id !== event.session.id));
          }
        }
        queryClient.setQueryData(listChatSessionsQuery(event.session.projectId).queryKey, (rows) => {
          if (!rows) return undefined;
          const old = rows.find((row) => row.id === event.session.id);
          if (!old) return [event.session, ...rows];
          return upsert(rows, { ...event.session, contextUsage: event.session.contextUsage ?? old.contextUsage, awaitingInput: event.session.awaitingInput ?? old.awaitingInput });
        });
      } else if (event.type === "sessionDeleted") {
        removeSession(event.sessionId);
        unread.forget(event.sessionId);
      } else if (event.type === "busy" || event.type === "usage") {
        const update = (row: ChatSession) => row.id !== event.sessionId ? row : event.type === "busy" ? { ...row, busy: event.busy } : { ...row, contextUsage: event.usage ?? undefined };
        queryClient.setQueriesData<ChatSession[]>({ queryKey: [...scope, "listChatSessions"] }, (rows) => rows?.map(update));
        editSidebarLists(queryClient, [...scope, "listSidebarChatSessions"], (data) => ({
          ...data, pages: data.pages.map((page) => ({ ...page, sessions: page.sessions.map(update) })),
        }));
      }
    });
    const offAuth = onHarnessAuth(({ harness }) => {
      if (!isCurrentScope(scope)) return;
      void (harness === "*" ? refreshHarnesses(true) : refreshHarness(harness)).catch(() => {});
    });
    // The catalog fill already ran server-side; a plain read serves the
    // updated cache — forcing a refresh here would spawn a second sweep. The
    // query's 5-minute staleTime would swallow a bare fetchQuery, so bypass it.
    const offCatalog = onHarnessCatalog(() => { if (isCurrentScope(scope)) void queryClient.fetchQuery({ ...getHarnessesQuery(), staleTime: 0 }).catch(() => {}); });
    const offUpdate = onUpdateStatus((status) => {
      if (!isCurrentScope(scope)) return;
      markLiveUpdate(queryClient, getUpdateStatusQuery().queryKey);
      queryClient.setQueryData(getUpdateStatusQuery().queryKey, status);
    });
    return () => { clearTimeout(activityTimer); clearTimeout(sidebarTimer); clearTimeout(swarmTimer); offActivity(); offMove(); offChat(); offAuth(); offCatalog(); offUpdate(); };
  }, [scope, listChatSessionsQuery, refreshHarnesses, onProjectActivityEvent, getHarnessesQuery, refreshHarness, getUpdateStatusQuery, invalidateFamilies, deletedSessionIds, dispatchChat, unread, removeSession, isCurrentScope, queryClient, onHarnessAuth, onDataDirMove, onUpdateStatus, onHarnessCatalog, listChatShownRunsQuery, onChatEvent]);
  return null;
}
