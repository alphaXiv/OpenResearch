import type { LiveEventHandlers } from "@/api/events";
import { upsertEngineHost } from "./engineHosts";
import type { Api } from "@/api/api";
import type { WorkspaceClient } from "@/api/client";
import type { Requests } from "@/api/requests";
import { markLiveUpdate, readLiveSnapshot } from "./live";
import type { Workspace } from "@/hooks/useWorkspace";
import { queryOptions, skipToken, useQuery } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import type * as api from "@/api/api";
import type { HostView } from "@/api/api.gen";

export type DataDirMove =
  | { kind: "idle" }
  | { kind: "moving"; phase: string; copied: number; total: number }
  | { kind: "done"; oldPathLeft?: string | null }
  | { kind: "error"; message: string };

export function createSettingsQueries(client: WorkspaceClient, api: Api, call: Requests["call"]) {
  const { workspaceKey, queryClient, isCurrentScope, setScopedQueryData } = client;

  const getFileManagerQuery = (locale: string) => queryOptions({
      queryKey: workspaceKey("getFileManager", locale),
      queryFn: ({ signal }) => call("fileManager", null, { locale }, signal),
      staleTime: 300_000,
  });

  const getHfSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getHfSettings"),
    queryFn: ({ signal }) => call("settings.hf", null, null, signal),
    staleTime: 300_000,
  });

  const getTinkerSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getTinkerSettings"),
    queryFn: ({ signal }) => call("settings.tinker", null, null, signal),
    staleTime: 300_000,
  });

  const getK8sSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getK8sSettings"),
    queryFn: ({ signal }) => call("settings.k8s", null, null, signal),
    staleTime: 30_000,
  });

  const getModalSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getModalSettings"),
    queryFn: ({ signal }) => call("settings.modal", null, null, signal),
    staleTime: 300_000,
  });

  const getVercelSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getVercelSettings"),
    queryFn: ({ signal }) => call("settings.vercel", null, null, signal),
    staleTime: 30_000,
  });

  const getSlurmSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getSlurmSettings"),
    queryFn: ({ signal }) => call("settings.slurm", null, null, signal),
    staleTime: 300_000,
  });

  const getRaySettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getRaySettings"),
    queryFn: ({ signal }) => call("settings.ray", null, null, signal),
    staleTime: 300_000,
  });

  const getComputeSettingsQuery = (projectId?: string) => queryOptions({
    queryKey: workspaceKey("getComputeSettings", projectId ?? null),
    queryFn: ({ signal }) => call("settings.compute", null, { projectId }, signal),
    staleTime: 30_000,
  });

  const getPublicNetworkQuery = () => queryOptions({
    queryKey: workspaceKey("getPublicNetwork"),
    queryFn: ({ signal }) => call("settings.network", null, null, signal),
    staleTime: 300_000,
  });

  const getLocalMachineQuery = () => queryOptions({
    queryKey: workspaceKey("getLocalMachine"),
    queryFn: ({ signal }) => call("settings.local", null, null, signal),
    staleTime: 300_000,
  });

  const getOpenResearchSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getOpenResearchSettings"),
    queryFn: ({ signal }) => call("settings.openresearch", null, null, signal),
    staleTime: 30_000,
  });

  const getOpenResearchAccountQuery = () => queryOptions({
    queryKey: workspaceKey("getOpenResearchAccount"),
    queryFn: ({ signal }) => api.getOpenResearchAccount(signal),
  });

  const useOpenResearchAccount = () => useQuery(getOpenResearchAccountQuery(), queryClient);

  const useAlphaXivFolders = () => {
    const account = useOpenResearchAccount();
    return useQuery({
      queryKey: workspaceKey("alphaXivFolders", account.data?.user?.id ?? null),
      queryFn: ({ signal }) => api.getAlphaXivFolders(signal),
      enabled: !!account.data?.loggedIn,
    }, queryClient);
  };

  const useAlphaXivMe = () => {
    const account = useOpenResearchAccount();
    return useQuery({
      queryKey: workspaceKey("alphaXivMe", account.data?.user?.id ?? null),
      queryFn: ({ signal }) => api.getAlphaXivMe(signal),
      enabled: !!account.data?.user,
      staleTime: Infinity,
      retryOnMount: false,
      retry: false,
    }, queryClient);
  };

  const getEnvVarsQuery = (projectId?: string) => queryOptions({
    queryKey: workspaceKey("getEnvVars", projectId ?? null),
    queryFn: ({ signal }) => call("settings.env.get", null, { projectId }, signal),
    staleTime: 300_000,
  });

  const getTrackioRunsQuery = (projectId: string, live: boolean) => queryOptions({
    queryKey: workspaceKey("getTrackioRuns", projectId),
    queryFn: ({ signal }) => call("trackio.projectRuns", { id: projectId }, null, signal),
    staleTime: 15_000,
    refetchInterval: live ? 15_000 : false,
  });

  const getTrackioRunMetricsQuery = (projectId: string, runId: string, live: boolean) => queryOptions({
    queryKey: workspaceKey("getTrackioRunMetrics", projectId, runId, live),
    queryFn: ({ signal }) => call("trackio.runMetrics", { id: projectId, run: runId }, null, signal),
    staleTime: live ? 15_000 : 300_000,
    refetchInterval: live ? 30_000 : false,
  });

  function useTrackioRuns(projectId: string, live: boolean) {
    const query = useQuery(getTrackioRunsQuery(projectId, live));
    const wasLive = useRef(live);
    const { refetch } = query;
    useEffect(() => {
      if (wasLive.current && !live) void refetch({ cancelRefetch: false });
      wasLive.current = live;
    }, [live, refetch]);
    return query;
  }

  const getDataDirQuery = () => queryOptions({
    queryKey: workspaceKey("getDataDir"),
    queryFn: ({ signal }) => call("settings.dataDir.get", null, null, signal),
    staleTime: 300_000,
  });

  const dataDirMoveQuery = () => queryOptions<DataDirMove>({
    queryKey: workspaceKey("dataDirMove"),
    queryFn: skipToken,
  });

  const getSshSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getSshSettings"),
    queryFn: ({ signal }) => call("settings.ssh", null, null, signal),
    staleTime: 30_000,
  });

  const getEngineHostsQuery = () => queryOptions({
    queryKey: workspaceKey("listEngineHosts"),
    queryFn: ({ signal }) => call("compute.hosts", null, null, signal),
    staleTime: 30_000,
  });

  function setEngineHost(host: HostView) {
    setScopedQueryData(getEngineHostsQuery().queryKey, (hosts) => hosts && upsertEngineHost(hosts, host));
  }

  function useEngineHosts() {
    return useQuery(getEngineHostsQuery()).data;
  }

  const getSshConfigQuery = () => queryOptions({
    queryKey: workspaceKey("getSshConfig"),
    queryFn: ({ signal }) => call("settings.sshConfig", null, null, signal),
    staleTime: 300_000,
  });

  const getSshMasterStatusQuery = (host: string) => queryOptions({
    queryKey: workspaceKey("getSshMasterStatus", host),
    queryFn: ({ signal }) => call("settings.sshMaster", null, { host }, signal),
    staleTime: 5_000,
  });

  const getRuntimeQuery = () => queryOptions({
    queryKey: workspaceKey("getRuntime"),
    queryFn: ({ signal }) => api.getRuntime(signal),
    staleTime: 2_000,
  });

  const listRemoteHostsQuery = () => queryOptions({
    queryKey: workspaceKey("listRemoteHosts"),
    queryFn: ({ signal }) => call("remote.hosts", null, null, signal).then((r) => r.hosts),
    staleTime: 30_000,
  });

  const listRemoteSessionsQuery = () => queryOptions({
    queryKey: workspaceKey("listRemoteSessions"),
    queryFn: ({ signal }) => call("remote.sessions", null, null, signal).then((r) => r.sessions),
    staleTime: 30_000,
  });

  const getUpdateStatusQuery = () => queryOptions({
    queryKey: workspaceKey("getUpdateStatus"),
    queryFn: ({ signal, client, queryKey }) => readLiveSnapshot(client, queryKey, () => call("update.status", null, null, signal)),
    staleTime: 30_000,
  });

  const getUsageQuery = (chat: string | null = null) => queryOptions({
    queryKey: workspaceKey("getUsage", chat),
    queryFn: ({ signal }) => api.getUsage(chat, signal),
    staleTime: 60_000,
    refetchInterval: 5 * 60_000,
  });

  const getRemoteStopPreviewQuery = () => queryOptions({
    queryKey: workspaceKey("getRemoteStopPreview"),
    queryFn: () => api.getRemoteStopPreview(),
    retry: false,
    gcTime: 0,
  });

  const getPendingWorkQuery = () => queryOptions({
    queryKey: workspaceKey("getPendingWork"),
    queryFn: ({ signal }) => call("pendingWork.get", null, null, signal),
    refetchInterval: 1_000,
  });

  const getBuildNotesQuery = () => queryOptions({
    queryKey: workspaceKey("getBuildNotes"),
    queryFn: ({ signal }) => call("update.notes", null, null, signal),
    staleTime: 300_000,
  });

  const getChatLitSourcesQuery = (sessionId: string) => queryOptions({
    queryKey: workspaceKey("getChatLitSources", sessionId),
    queryFn: ({ signal }) => call("chats.litSources.get", { id: sessionId }, null, signal),
    staleTime: 300_000,
  });

  const getProjectSettingsQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("getProjectSettings", projectId),
    queryFn: ({ signal }) => call("projects.settings", { id: projectId }, null, signal),
    staleTime: 300_000,
  });

  const getLitSourcesQuery = () => queryOptions({
    queryKey: workspaceKey("getLitSources"),
    queryFn: ({ signal }) => call("settings.litSources.get", null, null, signal),
    staleTime: 300_000,
  });

  const getProjectDefaultsQuery = () => queryOptions({
    queryKey: workspaceKey("getProjectDefaults"),
    queryFn: ({ signal }) => call("settings.projects.get", null, null, signal),
    staleTime: 300_000,
  });

  const getProjectGitStatusQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("getProjectGitStatus", projectId),
    queryFn: ({ signal }) => call("projects.git", { id: projectId }, null, signal),
    staleTime: 30_000,
  });

  const getTelemetryQuery = () => queryOptions({
    queryKey: workspaceKey("getTelemetry"),
    queryFn: ({ signal }) => call("settings.telemetry.get", null, null, signal),
    staleTime: 300_000,
  });

  const getBugReportsQuery = () => queryOptions({
    queryKey: workspaceKey("getBugReports"),
    queryFn: ({ signal }) => call("settings.bugReports.get", null, null, signal),
  });

  const getHarnessSetupCommandsQuery = () => queryOptions({
    queryKey: workspaceKey("getHarnessSetupCommands"),
    queryFn: ({ signal }) => call("harnesses.setup.commands", null, null, signal),
    staleTime: Infinity,
  });

  const getHarnessesQuery = () => queryOptions({
    queryKey: workspaceKey("getHarnesses"),
    queryFn: ({ signal }) => api.getHarnesses(false, false, signal),
    staleTime: 300_000,
    // Poll while anything is unresolved: `harness.catalog` is edge-triggered, so
    // a fill that lands before the EventSource connects would otherwise strand a
    // provisional payload until the 5-minute staleTime expires.
    refetchInterval: (query) => query.state.data?.some((h) => h.accountLoading || h.catalogPending) ? 1_000 : false,
  });

  const getSkillsQuery = (harness?: string, projectId?: string) => queryOptions({
    queryKey: workspaceKey("getSkills", harness ?? null, projectId ?? null),
    queryFn: ({ signal }) => call("skills.list", null, { harness: harness || null, project: projectId || null }, signal),
    select: (data) => data.skills,
    refetchInterval: 30_000,
    staleTime: 300_000,
  });

  const getSkillContentQuery = (name: string, projectId?: string, harness?: string | null) => queryOptions({
    queryKey: workspaceKey("getSkillContent", name, projectId ?? null, harness ?? null),
    queryFn: ({ signal }) => call("skills.get", { name }, { project: projectId || null, harness: harness || null }, signal).then((r) => r.content),
    staleTime: 300_000,
  });

  const listAcpHarnessesQuery = () => queryOptions({
    queryKey: workspaceKey("getAcpHarnesses"),
    queryFn: () => call("harnesses.acp.list", null, null),
  });

  const listAcpPresetsQuery = () => queryOptions({
    queryKey: workspaceKey("getAcpPresets"),
    queryFn: () => call("harnesses.acp.presets", null, null),
  });

  const listLatexTemplatesQuery = () => queryOptions({
    queryKey: workspaceKey("listLatexTemplates"),
    queryFn: ({ signal }) => call("latexTemplates.list", null, null, signal).then((r) => r.templates),
    refetchInterval: 30_000,
    staleTime: 300_000,
  });

  const getInstructionsQuery = () => queryOptions({
    queryKey: workspaceKey("getInstructions"),
    queryFn: ({ signal }) => call("settings.instructions.get", null, null, signal),
    refetchInterval: 30_000,
  });

  const listUserSkillsQuery = () => queryOptions({
    queryKey: workspaceKey("listUserSkills"),
    queryFn: ({ signal }) => call("userSkills.list", null, null, signal),
    refetchInterval: 30_000,
    staleTime: 300_000,
  });

  async function refreshHarnesses(refresh = false, retryRejected = false) {
    if (!refresh && !retryRejected) return queryClient.query(getHarnessesQuery());
    return fetchHarnesses(refresh, retryRejected);
  }

  const refreshHarness = (harness: api.HarnessId) => fetchHarnesses(true, false, harness);

  const readHarnesses = () => fetchHarnesses(false, false);

  async function fetchHarnesses(refresh: boolean, retryRejected: boolean, harness?: api.HarnessId) {
    const options = getHarnessesQuery();
    await queryClient.cancelQueries(options);
    const data = await api.getHarnesses(refresh, retryRejected, undefined, harness);
    if (isCurrentScope(options.queryKey)) queryClient.setQueryData(options.queryKey, data);
    return data;
  }

  const getLocalModelsQuery = () => queryOptions({
    queryKey: workspaceKey("getLocalModels"),
    queryFn: ({ signal }) => call("localModels.list", null, null, signal),
    staleTime: 30_000,
  });

  const getOpenCodeProvidersQuery = () => queryOptions({
    queryKey: workspaceKey("getOpenCodeProviders"),
    queryFn: ({ signal }) => call("opencode.providers.list", null, null, signal),
    staleTime: 30_000,
  });

  const getModelFeedQuery = () => queryOptions({
    queryKey: workspaceKey("getModelFeed"),
    queryFn: ({ signal }) => call("modelFeed", null, null, signal),
    staleTime: 300_000,
    refetchInterval: 300_000,
  });

  const getAnnouncementQuery = () => queryOptions({
    queryKey: workspaceKey("getAnnouncement"),
    queryFn: ({ signal }) => call("announcement.get", null, null, signal).then(({ announcement }) => announcement ?? null),
    staleTime: 300_000,
    refetchInterval: 600_000,
  });

  return {
    getFileManagerQuery,
    getHfSettingsQuery,
    getTinkerSettingsQuery,
    getK8sSettingsQuery,
    getModalSettingsQuery,
    getVercelSettingsQuery,
    getSlurmSettingsQuery,
    getRaySettingsQuery,
    getComputeSettingsQuery,
    getLocalMachineQuery,
    getPublicNetworkQuery,
    getOpenResearchSettingsQuery,
    getOpenResearchAccountQuery,
    useOpenResearchAccount,
    useAlphaXivFolders,
    useAlphaXivMe,
    getEnvVarsQuery,
    getTrackioRunsQuery,
    useTrackioRuns,
    getTrackioRunMetricsQuery,
    getDataDirQuery,
    dataDirMoveQuery,
    getSshSettingsQuery,
    getEngineHostsQuery,
    setEngineHost,
    useEngineHosts,
    getSshConfigQuery,
    getSshMasterStatusQuery,
    getRuntimeQuery,
    listRemoteHostsQuery,
    listRemoteSessionsQuery,
    getUpdateStatusQuery,
    getUsageQuery,
    getRemoteStopPreviewQuery,
    getPendingWorkQuery,
    getBuildNotesQuery,
    getLitSourcesQuery,
    getProjectSettingsQuery,
    getChatLitSourcesQuery,
    getProjectDefaultsQuery,
    getProjectGitStatusQuery,
    getTelemetryQuery,
    getBugReportsQuery,
    getHarnessSetupCommandsQuery,
    getHarnessesQuery,
    getSkillsQuery,
    getSkillContentQuery,
    listAcpHarnessesQuery,
    listAcpPresetsQuery,
    listLatexTemplatesQuery,
    listUserSkillsQuery,
    getInstructionsQuery,
    refreshHarnesses,
    refreshHarness,
    readHarnesses,
    getLocalModelsQuery,
    getOpenCodeProvidersQuery,
    getModelFeedQuery,
    getAnnouncementQuery,
  };
}

export function settingsLiveUpdates(ws: Workspace): LiveEventHandlers {
  const { queryClient } = ws;
  const { invalidateFamilies } = ws.invalidation;
  const { dataDirMoveQuery, getDataDirQuery, getEngineHostsQuery, getHarnessesQuery, getUpdateStatusQuery, refreshHarness, refreshHarnesses } = ws.queries;
  const scope = ws.workspaceScope();
  const { queryKey: moveKey } = dataDirMoveQuery();
  const shownMove = () => queryClient.getQueryData(moveKey);
  const showMove = (move: DataDirMove) => { queryClient.setQueryData(moveKey, move); };
  const showLastMove = async () => {
    const { lastMove } = await queryClient.query({ ...getDataDirQuery(), staleTime: 0 });
    if (shownMove()?.kind !== "moving" || lastMove?.state === "moving") return;
    if (!lastMove) showMove({ kind: "idle" });
    else if (lastMove.state === "done") showMove({ kind: "done", oldPathLeft: lastMove.oldPathLeft });
    else showMove({ kind: "error", message: lastMove.error });
  };

  return {
    resync({ cause }) {
      if (cause === "interrupted") void refreshHarnesses(true).catch(() => {});
      if (shownMove()?.kind === "moving") void showLastMove().catch(() => {});
    },
    "host.updated"(host) {
      const { queryKey } = getEngineHostsQuery();
      const state = queryClient.getQueryState(queryKey);
      if (!host.alias || !state) return;
      const updatedAt = state.isInvalidated ? 0 : state.dataUpdatedAt;
      queryClient.setQueryData(queryKey, (hosts) => hosts && upsertEngineHost(hosts, host), { updatedAt });
    },
    "usage.changed": () => invalidateFamilies(["getUsage"], scope),
    "datadir.move.progress": ({ phase, copiedBytes, totalBytes }) => {
      const move = shownMove();
      showMove({ kind: "moving", phase, copied: copiedBytes, total: totalBytes || (move?.kind === "moving" ? move.total : 0) });
    },
    "datadir.move.done": ({ oldPathLeft }) => {
      showMove({ kind: "done", oldPathLeft });
      invalidateFamilies(["getDataDir"], scope);
    },
    "datadir.move.error": ({ error }) => showMove({ kind: "error", message: error }),
    "harness.auth": ({ harness }) => { void refreshHarness(harness).catch(() => {}); },
    // The catalog fill already ran server-side; a plain read serves the
    // updated cache — forcing a refresh here would spawn a second sweep. The
    // query's 5-minute staleTime would swallow a bare query, so bypass it.
    "harness.catalog": () => { void queryClient.query({ ...getHarnessesQuery(), staleTime: 0 }).catch(() => {}); },
    "update.status": (status) => {
      const { queryKey } = getUpdateStatusQuery();
      markLiveUpdate(queryClient, queryKey);
      queryClient.setQueryData(queryKey, status);
    },
  };
}
