import type { Api } from "@/api/api";
import { applyMonitorEvent, monitorBehind } from "./runMonitorRevision";
import type { LiveEventHandlers } from "@/api/events";
import type { WorkspaceClient } from "@/api/client";
import type { Requests } from "@/api/requests";
import type { Workspace } from "@/hooks/useWorkspace";
import { coalesce, readLiveSnapshot, mergeLiveList, markLiveUpdate, upsertNewer } from "./live";
import { emptyProjectWorkspace } from "@/utils/workspaceState";
import { queryOptions, skipToken } from "@tanstack/react-query";
import type * as api from "@/api/api";

export function createProjectQueries(client: WorkspaceClient, api: Api, call: Requests["call"]) {
  const { workspaceKey } = client;

  const listProjectsQuery = () => queryOptions({
    queryKey: workspaceKey("listProjects"),
    queryFn: ({ signal, client, queryKey }) => readLiveSnapshot(client, queryKey, () => api.listProjects(signal), mergeLiveList),
    staleTime: 30_000,
  });

  const listProjectActivityQuery = () => queryOptions({
    queryKey: workspaceKey("listProjectActivity"),
    queryFn: ({ signal }) => call("projects.activity", null, null, signal).then((r) => r.activity),
    staleTime: 30_000,
  });

  const getUiStateQuery = () => queryOptions({
    queryKey: workspaceKey("getUiState"),
    queryFn: ({ signal }) => call("settings.uiState.get", null, null, signal),
    staleTime: 300_000,
  });

  const getProjectUiStateQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("getProjectUiState", projectId),
    queryFn: async ({ signal }) => (await api.getProjectUiState(projectId, signal)) ?? emptyProjectWorkspace(),
    staleTime: "static",
    gcTime: Infinity,
  });

  const getProjectPathStatusQuery = (path = "") => queryOptions({
    queryKey: workspaceKey("getProjectPathStatus", path),
    queryFn: ({ signal }) => call("projectPath.status", null, { path: path || null }, signal),
    staleTime: 30_000,
  });

  const searchPapersQuery = (q: string) => queryOptions({
    queryKey: workspaceKey("searchPapers", q),
    queryFn: ({ signal }) => call("papers.search", null, { q }, signal).then((r) => r.papers),
    staleTime: 300_000,
  });

  const githubAccountQuery = () => queryOptions({
    queryKey: workspaceKey("githubAccount"),
    queryFn: ({ signal }) => call("github.account", null, null, signal),
    staleTime: 300_000,
  });

  const githubOrganizationsQuery = () => queryOptions({
    queryKey: workspaceKey("githubOrganizations"),
    queryFn: ({ signal }) => call("github.organizations", null, null, signal),
    staleTime: 300_000,
  });

  const githubProjectRepoPreviewQuery = (name: string) => queryOptions({
    queryKey: workspaceKey("githubProjectRepoPreview", name),
    queryFn: ({ signal }) => call("github.projectRepoPreview", null, { name }, signal),
    staleTime: 30_000,
  });

  const repoAccessQuery = (owner: string, repo: string) => queryOptions({
    queryKey: workspaceKey("repoAccess", owner, repo),
    queryFn: ({ signal }) => call("github.repoAccess", null, { owner, repo }, signal),
    staleTime: 30_000,
  });

  const resolvePaperQuery = (id: string) => queryOptions({
    queryKey: workspaceKey("resolvePaper", id),
    queryFn: ({ signal }) => call("papers.resolve", null, { id }, signal).then((r) => r.paper),
    staleTime: 3_600_000,
  });

  const getProjectStarterPromptsQuery = (projectId: string, harness: api.HarnessId, model: string | null, locale: string, profile: string | null) => queryOptions({
    queryKey: workspaceKey("getProjectStarterPrompts", projectId, harness, model, locale, profile),
    queryFn: ({ signal }) => call("projects.starterPrompts", { id: projectId }, { harness, model: model || null, profile: profile || null, locale }, signal),
    staleTime: 300_000,
    refetchOnWindowFocus: false,
    retryOnMount: false,
  });

  const getProjectLinkQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("getProjectLink", projectId),
    queryFn: ({ signal }) => call("projects.link", { id: projectId }, null, signal),
  });

  const listExperimentsQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("listExperiments", projectId),
    queryFn: ({ signal, client, queryKey }) => readLiveSnapshot(client, queryKey, () => call("experiments.list", { id: projectId }, null, signal).then((r) => r.experiments), mergeLiveList),
    staleTime: 30_000,
  });

  const listRunsQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("listRuns", projectId),
    queryFn: ({ signal, client, queryKey }) => readLiveSnapshot(client, queryKey, () => api.listRuns(projectId, signal), mergeLiveList),
    staleTime: 30_000,
  });

  const getRunMonitorQuery = (runId: string) => queryOptions({
    queryKey: workspaceKey("getRunMonitor", runId),
    queryFn: ({ signal, client, queryKey }) => readLiveSnapshot(client, queryKey, () => api.getRunMonitor(runId, client.getQueryData(queryKey), signal),
      (incoming, current) => current && monitorBehind(current, incoming) ? current : incoming),
    staleTime: Infinity,
  });

  const flagChoiceQuery = (runId: string, flagId: string) => queryOptions<FlagChoice>({
    queryKey: workspaceKey("flagChoice", runId, flagId),
    queryFn: skipToken,
  });

  return {
    getRunMonitorQuery,
    flagChoiceQuery,
    listProjectsQuery,
    listProjectActivityQuery,
    getUiStateQuery,
    getProjectUiStateQuery,
    getProjectPathStatusQuery,
    searchPapersQuery,
    githubAccountQuery,
    githubOrganizationsQuery,
    githubProjectRepoPreviewQuery,
    repoAccessQuery,
    resolvePaperQuery,
    getProjectStarterPromptsQuery,
    getProjectLinkQuery,
    listExperimentsQuery,
    listRunsQuery,
  };
}

export function projectLiveUpdates(ws: Workspace): LiveEventHandlers {
  const { queryClient } = ws;
  const { invalidateFamilies } = ws.invalidation;
  const { listProjectsQuery, listExperimentsQuery, listRunsQuery, listChatShownRunsQuery, getRunMonitorQuery } = ws.queries;
  const scope = ws.workspaceScope();
  const refreshActivitySoon = coalesce(() => invalidateFamilies(["listProjectActivity"], scope), 100);

  return {
    resync({ cause }) {
      if (cause !== "opened") refreshActivitySoon();
    },
    "chat.session": refreshActivitySoon,
    "chat.session.deleted": refreshActivitySoon,
    "chat.message": refreshActivitySoon,
    "chat.busy": refreshActivitySoon,
    "swarm.updated": refreshActivitySoon,
    "project.updated"({ project }) {
      refreshActivitySoon();
      const { queryKey } = listProjectsQuery();
      markLiveUpdate(queryClient, queryKey, project.id);
      queryClient.setQueryData(queryKey, (rows) => upsertNewer(rows, project));
    },
    "experiment.updated"({ experiment }) {
      refreshActivitySoon();
      const { queryKey } = listExperimentsQuery(experiment.projectId);
      markLiveUpdate(queryClient, queryKey, experiment.id);
      queryClient.setQueryData(queryKey, (rows) => upsertNewer(rows, experiment));
      invalidateFamilies(["getProjectStarterPrompts"], scope, (query) => query.queryKey[3] === experiment.projectId);
      invalidateFamilies(["getExperimentDiff"], scope, (query) => query.queryKey[3] === experiment.id);
      const runs = queryClient.getQueryData(listRunsQuery(experiment.projectId).queryKey) ?? [];
      invalidateFamilies(["getRunDiff"], scope, (query) => runs.some((run) => run.experimentId === experiment.id && run.id === query.queryKey[3]));
    },
    "run.updated"({ run }) {
      refreshActivitySoon();
      const { queryKey } = listRunsQuery(run.projectId);
      const old = queryClient.getQueryData(queryKey)?.find((row) => row.id === run.id);
      markLiveUpdate(queryClient, queryKey, run.id);
      queryClient.setQueryData(queryKey, (rows) => upsertNewer(rows, run));
      if (old?.commitSha === run.commitSha) return;
      invalidateFamilies(["getRunDiff"], scope, (query) => query.queryKey[3] === run.id);
      invalidateFamilies(["getExperimentDiff"], scope, (query) => query.queryKey[3] === run.experimentId);
    },
    "run.monitor"(event) {
      const { queryKey } = getRunMonitorQuery(event.runId);
      markLiveUpdate(queryClient, queryKey);
      const cached = queryClient.getQueryData(queryKey);
      if (!cached) return;
      const next = applyMonitorEvent(cached, event);
      if (next) queryClient.setQueryData(queryKey, next);
      else invalidateFamilies(["getRunMonitor"], scope, (query) => query.queryKey[3] === event.runId);
    },
    "files.updated"({ projectId }) {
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
  };
}

export type FlagAnswer = "stop" | "keep" | "ask";

export interface FlagChoice {
  sending: FlagAnswer | null;
  requests: Partial<Record<FlagAnswer, { id: string; after?: number }>>;
  error: string | null;
}
