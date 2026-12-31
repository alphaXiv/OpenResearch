import { mutations } from "./client";
import type { Workspace } from "@/hooks/useWorkspace";
import type { GlobalWorkspace } from "@/utils/workspaceState";
import type * as api from "@/api/api";
import type { EnvSettings, EnvVarView, LitSourcesSettings, ProjectGit, ReleaseChannel, UserSkillView, RemoteInstallPathsInfo, RunBannerLevel, SetCompactionSettingsReq, SetEnvVarReq, SetK8sSettingsReq, SetRaySettingsReq, SetSlurmSettingsReq, SetVercelReq, UploadSkillReq } from "@/api/api.gen";

export async function moveDataDir(ws: Workspace, path: string, totalBytes: number) {
  const { queryKey } = ws.queries.dataDirMoveQuery();
  ws.setScopedQueryData(queryKey, { kind: "moving", phase: "preparing", copied: 0, total: totalBytes });
  try {
    await ws.call("settings.dataDir.move", null, { path });
  } catch (error) {
    ws.setScopedQueryData(queryKey, { kind: "idle" });
    throw error;
  }
}

type UiStatePatch = {
  workspace?: GlobalWorkspace;
  tourCompleted?: boolean;
  preferredAgent?: api.AgentSelection;
  nestedDelegation?: boolean;
  opencodeFreeModels?: boolean;
  opencodeReviewModel?: string;
  favoriteModels?: string[];
  hiddenModels?: string[];
  hiddenAgents?: string[];
  modelSectionOrder?: string[];
  collapsedModelSections?: string[];
  runBanner?: RunBannerLevel;
  runWatching?: boolean;
  keepResearching?: boolean;
  seenNudges?: string[];
  machineIcon?: api.AgentIcon | null;
  machineNames?: Record<string, string>;
};

const pick = (source: Record<string, unknown>, fields: string[]) => Object.fromEntries(fields.map((field) => [field, source[field]]));

export const mutUpdateUiState = mutations.define({
  id: "settings/ui-state",
  mutate: (ws: Workspace, changes: UiStatePatch) => ws.call("settings.uiState.set", null, changes),
  optimistic({ helpers, args: [ws, changes], onRestore, onSuccess }) {
    const options = ws.queries.getUiStateQuery();
    const before = ws.queryClient.getQueryData(options.queryKey);
    if (!before) return;
    const fields = Object.keys(changes);
    ws.setScopedQueryData(options.queryKey, (state) => state && { ...state, ...changes });
    void ws.queryClient.cancelQueries({ queryKey: options.queryKey, exact: true });
    helpers(ws.queryClient).refetchOnSettled(options);
    const shown = ws.queryClient.getQueryData(options.queryKey);
    onRestore(() => ws.setScopedQueryData(options.queryKey, (state) => state && {
      ...state, ...pick({ ...before }, fields),
    }));
    onSuccess((saved) => ws.setScopedQueryData(options.queryKey, (state) => {
      const [now, expected]: Record<string, unknown>[] = [{ ...state }, { ...shown }];
      if (!state || fields.some((field) => now[field] !== expected[field])) return state;
      return { ...state, ...pick({ ...saved }, fields) };
    }));
  },
  key: ({ args: [ws] }) => [ws.identity, "ui-state"],
  describe: "save your preferences",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveK8sSettings = mutations.define({
  id: "settings/k8s",
  mutate: (ws: Workspace, settings: SetK8sSettingsReq) => ws.call("settings.setK8s", null, settings),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.getK8sSettingsQuery().queryKey, saved));
  },
  describe: "save the Kubernetes settings",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveModalToken = mutations.define({
  id: "settings/modal",
  mutate: (ws: Workspace, tokenId: string, tokenSecret: string) => ws.call("settings.setModal", null, { tokenId, tokenSecret }),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.getModalSettingsQuery().queryKey, saved));
  },
  describe: "save the Modal token",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveVercelSetup = mutations.define({
  id: "settings/vercel",
  mutate: (ws: Workspace, setup: SetVercelReq) => ws.call("settings.setVercel", null, setup),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.getVercelSettingsQuery().queryKey, saved));
  },
  describe: "save the Vercel settings",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveSlurmSettings = mutations.define({
  id: "settings/slurm",
  mutate: (ws: Workspace, settings: SetSlurmSettingsReq) => ws.call("settings.setSlurm", null, settings),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.getSlurmSettingsQuery().queryKey, saved));
  },
  describe: "save the Slurm settings",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveRaySettings = mutations.define({
  id: "settings/ray",
  mutate: (ws: Workspace, settings: SetRaySettingsReq) => ws.call("settings.setRay", null, settings),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.getRaySettingsQuery().queryKey, saved));
  },
  describe: "save the Ray settings",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveTinkerKey = mutations.define({
  id: "settings/tinker",
  mutate: (ws: Workspace, key: string) => ws.call("settings.setTinker", null, { key }),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.getTinkerSettingsQuery().queryKey, saved));
  },
  describe: "save the Tinker key",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveHfToken = mutations.define({
  id: "settings/hf",
  mutate: (ws: Workspace, token: string) => ws.call("settings.setHf", null, { token }),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.getHfSettingsQuery().queryKey, saved));
  },
  describe: "save the Hugging Face token",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveHfNamespace = mutations.define({
  id: "settings/hf/namespace",
  mutate: (ws: Workspace, namespace: string | null) => ws.call("settings.setHfNamespace", null, { namespace }),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.getHfSettingsQuery().queryKey, saved));
  },
  describe: "save where Hugging Face Jobs launch",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSetComputeDefault = mutations.define({
  id: "settings/compute-default",
  mutate: (ws: Workspace, choice: { backend: api.ComputeTargetId | null; flavor?: string | null }) => ws.call("settings.setComputeDefault", null, choice),
  optimistic({ helpers, args: [ws, { backend, flavor = null }], onSuccess }) {
    const family = ws.queries.getComputeSettingsQuery().queryKey.slice(0, -1);
    const cached = ws.queryClient.getQueriesData<api.ComputeSettings>({ queryKey: family });
    for (const [queryKey] of cached) {
      helpers(ws.queryClient).updateExisting<api.ComputeSettings>({ queryKey }, (settings) => ({
        ...settings,
        configuredDefaultBackend: backend,
        configuredDefaultFlavor: flavor,
        defaultFlavor: flavor,
      }));
    }
    onSuccess((saved) => {
      for (const [queryKey] of cached) {
        if (!ws.isCurrentScope(queryKey)) continue;
        ws.queryClient.setQueryData<api.ComputeSettings>(queryKey, (shown) => ({ ...saved, projectDefault: shown?.projectDefault }));
      }
    });
  },
  key: ({ args: [ws] }) => [ws.identity, "compute-default"],
  describe: "change where new runs go",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutUpdateProjectSettings = mutations.define({
  id: "settings/project",
  mutate: (ws: Workspace, projectId: string, edit: api.ProjectSettingsEdit) => ws.call("projects.updateSettings", { id: projectId }, edit),
  optimistic({ helpers, args: [ws, projectId, edit], onSuccess }) {
    const options = ws.queries.getProjectSettingsQuery(projectId);
    const cache = helpers(ws.queryClient);
    cache.updateExisting(options, (settings) => {
      const { compute, agent, disabledLitSources, slurm, k8sNamespace } = { ...settings, ...edit };
      return {
        ...settings,
        compute: compute ?? undefined,
        agent: agent ?? undefined,
        disabledLitSources: disabledLitSources ?? undefined,
        slurm: slurm && Object.keys(slurm).length > 0 ? slurm : undefined,
        k8sNamespace: k8sNamespace ?? undefined,
      } satisfies Record<keyof api.ProjectSettings, unknown>;
    });
    if (edit.compute !== undefined) {
      cache.updateExisting(ws.queries.getComputeSettingsQuery(projectId), (settings) => ({ ...settings, projectDefault: edit.compute }));
    }
    onSuccess((saved) => ws.setScopedQueryData(options.queryKey, saved));
  },
  key: ({ args: [ws, projectId, edit] }) => [ws.identity, "project-settings", projectId, Object.keys(edit).sort().join()],
  describe: "change the project's settings",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSetLitSources = mutations.define({
  id: "settings/lit-sources",
  mutate: (ws: Workspace, sources: LitSourcesSettings) => ws.call("settings.litSources.set", null, sources),
  optimistic({ helpers, args: [ws, sources], onSuccess }) {
    const options = ws.queries.getLitSourcesQuery();
    helpers(ws.queryClient).set(options, sources);
    onSuccess((saved) => ws.setScopedQueryData(options.queryKey, saved));
  },
  key: ({ args: [ws] }) => [ws.identity, "lit-sources"],
  describe: "change literature sources",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSetChatLitSources = mutations.define({
  id: "chat/lit-sources",
  mutate: (ws: Workspace, sessionId: string, disabled: string[] | null) => ws.call("chats.litSources.set", { id: sessionId }, { disabledLitSources: disabled }),
  optimistic({ helpers, args: [ws, sessionId, disabled], onSuccess }) {
    const options = ws.queries.getChatLitSourcesQuery(sessionId);
    helpers(ws.queryClient).set(options, { disabledLitSources: disabled });
    onSuccess((saved) => ws.setScopedQueryData(options.queryKey, saved));
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, "chat-lit-sources", sessionId],
  describe: "change this chat's literature sources",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutRefreshUsage = mutations.define({
  id: "usage/refresh",
  mutate: (ws: Workspace) => ws.call("usage.refresh", null, {}),
  optimistic: () => {},
  describe: "refresh usage",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutClearUsageLimit = mutations.define({
  id: "usage/limit/clear",
  mutate: (ws: Workspace, { harness, profile, model }: api.UsageLimit) =>
    ws.call("usage.limit.clear", null, { harness, profile, model }),
  optimistic: () => {},
  key: ({ args: [ws, { harness, profile, model }] }) => [ws.identity, harness, profile ?? "", model ?? ""],
  describe: "clear the usage limit",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutRetryEngineHost = mutations.define({
  id: "settings/engine-host-retry",
  mutate: (ws: Workspace, alias: string) => ws.call("compute.retryHost", { alias }, null),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess(ws.queries.setEngineHost);
  },
  describe: "retry the host",
  describeResult: null,
  refetchOnSuccess: false,
});

function envViews(ws: Workspace) {
  const family = ws.queries.getEnvVarsQuery().queryKey.slice(0, -1);
  return ws.queryClient.getQueryCache().findAll({ queryKey: family })
    .map(({ queryKey }) => {
      const projectId = queryKey.at(-1);
      return { key: queryKey, projectId: typeof projectId === "string" ? projectId : null };
    });
}

function showEnvSettings(ws: Workspace, projectId: string | undefined, saved: EnvSettings) {
  for (const view of envViews(ws)) {
    ws.queryClient.setQueryData<EnvSettings>(view.key, (shown) => shown && {
      vars: saved.vars,
      projectVars: view.projectId === projectId && saved.projectVars ? saved.projectVars : shown.projectVars,
    });
  }
}

export const mutSetEnvVar = mutations.define({
  id: "settings/env-set",
  mutate: (ws: Workspace, change: SetEnvVarReq) => ws.call("settings.env.set", null, change),
  optimistic({ args: [ws, change], onSuccess }) {
    onSuccess((saved) => showEnvSettings(ws, change.projectId ?? undefined, saved));
  },
  key: ({ args: [ws] }) => [ws.identity, "env"],
  describe: "save the variable",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutDeleteEnvVar = mutations.define({
  id: "settings/env-delete",
  mutate: (ws: Workspace, key: string, projectId?: string) => ws.call("settings.env.delete", { key }, { projectId }),
  optimistic({ args: [ws, key, projectId], onRestore, onSuccess }) {
    const views = envViews(ws);
    const before = views.map((view) => [view.key, ws.queryClient.getQueryData<EnvSettings>(view.key)] as const);
    const drop = (vars: EnvVarView[] | null | undefined) => vars?.filter((entry) => entry.key !== key);
    for (const view of views) {
      ws.queryClient.setQueryData<EnvSettings>(view.key, (shown) => shown && (projectId
        ? view.projectId === projectId ? { ...shown, projectVars: drop(shown.projectVars) } : shown
        : { ...shown, vars: drop(shown.vars) ?? [] }));
    }
    onRestore(() => { for (const [key, shown] of before) ws.queryClient.setQueryData(key, shown); });
    onSuccess((saved) => showEnvSettings(ws, projectId, saved));
  },
  key: ({ args: [ws] }) => [ws.identity, "env"],
  describe: "delete the variable",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutApplyUpdate = mutations.define({
  id: "update/apply",
  mutate: (ws: Workspace) => ws.call("update.apply", null, null),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((status) => ws.setScopedQueryData(ws.queries.getUpdateStatusQuery().queryKey, status));
  },
  key: ({ args: [ws] }) => [ws.identity, "update"],
  describe: "check for updates",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSetAutoUpdate = mutations.define({
  id: "update/auto",
  mutate: (ws: Workspace, enabled: boolean) => ws.call("update.auto", null, { enabled }),
  optimistic({ helpers, args: [ws, enabled], onSuccess }) {
    const options = ws.queries.getUpdateStatusQuery();
    helpers(ws.queryClient).objSet(options, ["autoUpdate"], enabled);
    onSuccess((status) => ws.setScopedQueryData(options.queryKey, status));
  },
  key: ({ args: [ws] }) => [ws.identity, "update"],
  describe: "change automatic updates",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSetReleaseChannel = mutations.define({
  id: "update/channel",
  mutate: (ws: Workspace, channel: ReleaseChannel) => ws.call("update.channel", null, { channel }),
  optimistic({ helpers, args: [ws, channel], onSuccess }) {
    const options = ws.queries.getUpdateStatusQuery();
    helpers(ws.queryClient).objSet(options, ["releaseChannel"], channel);
    onSuccess((status) => ws.setScopedQueryData(options.queryKey, status));
  },
  key: ({ args: [ws] }) => [ws.identity, "update"],
  describe: "change the update channel",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutRestartApp = mutations.define({
  id: "update/restart",
  mutate: (ws: Workspace, stop: api.RestartReq) => ws.call("update.restart", null, stop),
  optimistic: () => {},
  describe: "restart OpenResearch",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutInstallCli = mutations.define({
  id: "update/install-cli",
  mutate: (ws: Workspace, force: boolean) => ws.call("update.installCli", null, { force }),
  optimistic: () => {},
  describe: "install the command-line tool",
  describeResult: null,
});

export const mutSetCompactionSettings = mutations.define({
  id: "settings/compaction",
  mutate: (ws: Workspace, body: SetCompactionSettingsReq) => ws.call("settings.compaction.set", null, body),
  optimistic({ args: [ws], onSuccess }) {
    const options = ws.queries.getCompactionSettingsQuery();
    onSuccess((saved) => ws.setScopedQueryData(options.queryKey, saved));
  },
  key: ({ args: [ws] }) => [ws.identity, "compaction"],
  describe: "change compaction timeouts",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSetTelemetry = mutations.define({
  id: "settings/telemetry",
  mutate: (ws: Workspace, enabled: boolean) => ws.call("settings.telemetry.set", null, { enabled }),
  optimistic({ helpers, args: [ws, enabled], onSuccess }) {
    const options = ws.queries.getTelemetryQuery();
    helpers(ws.queryClient).updateExisting(options, (settings) => ({ ...settings, enabled, preferenceEnabled: enabled }));
    onSuccess((saved) => ws.setScopedQueryData(options.queryKey, saved));
  },
  key: ({ args: [ws] }) => [ws.identity, "telemetry"],
  describe: "change usage analytics",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSetBugReports = mutations.define({
  id: "settings/bug-reports",
  mutate: (ws: Workspace, linear: boolean) => ws.call("settings.bugReports.set", null, { linear }),
  optimistic({ helpers, args: [ws, linear], onSuccess }) {
    const options = ws.queries.getBugReportsQuery();
    helpers(ws.queryClient).updateExisting(options, () => ({ linear }));
    onSuccess((saved) => ws.setScopedQueryData(options.queryKey, saved));
  },
  key: ({ args: [ws] }) => [ws.identity, "bug-reports"],
  describe: "change where bug reports go",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSetGithubForNewProjects = mutations.define({
  id: "settings/projects-github",
  mutate: (ws: Workspace, enabled: boolean) => ws.call("settings.projects.set", null, { githubForNewProjects: enabled, githubDefaultPromptSeen: true }),
  optimistic({ helpers, args: [ws, enabled], onSuccess }) {
    const options = ws.queries.getProjectDefaultsQuery();
    helpers(ws.queryClient).updateExisting(options, (settings) => ({ ...settings, githubForNewProjects: enabled, githubDefaultPromptSeen: true }));
    onSuccess((saved) => ws.setScopedQueryData(options.queryKey, saved));
  },
  key: ({ args: [ws] }) => [ws.identity, "project-defaults"],
  describe: "change GitHub syncing for new projects",
  describeResult: null,
  refetchOnSuccess: false,
});

function showGitResult(ws: Workspace, projectId: string, result: { project: api.Project; git: ProjectGit }) {
  ws.setScopedQueryData(ws.queries.getProjectGitStatusQuery(projectId).queryKey, result.git);
  ws.setScopedQueryData(ws.queries.listProjectsQuery().queryKey, (projects) =>
    projects?.map((project) => project.id === result.project.id ? result.project : project));
}

export const mutInitializeProjectGit = mutations.define({
  id: "project/git-init",
  mutate: (ws: Workspace, projectId: string) => ws.call("projects.initGit", { id: projectId }, null),
  optimistic({ args: [ws, projectId], onSuccess }) {
    onSuccess((git) => ws.setScopedQueryData(ws.queries.getProjectGitStatusQuery(projectId).queryKey, git));
  },
  describe: "initialize Git",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutEnableProjectGithub = mutations.define({
  id: "project/github-enable",
  mutate: (ws: Workspace, projectId: string, organization?: string) => ws.api.enableProjectGithub(projectId, organization),
  optimistic({ args: [ws, projectId], onSuccess }) {
    onSuccess((result) => showGitResult(ws, projectId, result));
  },
  key: ({ args: [ws, projectId] }) => [ws.identity, "github", projectId],
  describe: "turn on GitHub syncing",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutDisableProjectGithub = mutations.define({
  id: "project/github-disable",
  mutate: (ws: Workspace, projectId: string) => ws.api.disableProjectGithub(projectId),
  optimistic({ args: [ws, projectId], onSuccess }) {
    onSuccess((result) => showGitResult(ws, projectId, result));
  },
  key: ({ args: [ws, projectId] }) => [ws.identity, "github", projectId],
  describe: "turn off GitHub syncing",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveSshDefault = mutations.define({
  id: "settings/ssh-default",
  mutate: (ws: Workspace, host: string | null) => ws.call("settings.sshDefault", null, { host }),
  optimistic({ helpers, args: [ws, host] }) {
    helpers(ws.queryClient).objSet(ws.queries.getSshSettingsQuery(), ["defaultHost"], host);
  },
  key: ({ args: [ws] }) => [ws.identity, "ssh-default"],
  describe: "change the default SSH host",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveSshHost = mutations.define({
  id: "settings/ssh-host",
  mutate: (ws: Workspace, host: string, container: string | null) => ws.call("settings.saveSsh", null, { host, container }),
  optimistic({ helpers, args: [ws, host, container] }) {
    helpers(ws.queryClient).objArrayUpdate(ws.queries.getSshSettingsQuery(), ["hosts"], {
      filter: (entry) => entry.host === host,
      update: (entry) => ({ ...entry, container }),
    });
  },
  key: ({ args: [ws, host] }) => [ws.identity, "ssh-host", host],
  describe: "save the host's settings",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutAddComputeHost = mutations.define({
  id: "settings/ssh-host-add",
  async mutate(ws: Workspace, command: string) {
    const { host } = await ws.call("settings.addSshHost", null, { command });
    await Promise.all([
      ws.queryClient.invalidateQueries(ws.queries.getSshSettingsQuery()),
      ws.queryClient.invalidateQueries({ queryKey: ws.queries.getComputeSettingsQuery().queryKey.slice(0, -1) }),
    ]);
    return host;
  },
  optimistic: () => {},
  describe: "add the host",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutRemoveComputeHost = mutations.define({
  id: "settings/ssh-host-remove",
  async mutate(ws: Workspace, host: string) {
    await ws.call("settings.removeSshHost", { host }, null);
    await Promise.all([
      ws.queryClient.invalidateQueries(ws.queries.getSshSettingsQuery()),
      ws.queryClient.invalidateQueries({ queryKey: ws.queries.getComputeSettingsQuery().queryKey.slice(0, -1) }),
    ]);
  },
  optimistic: () => {},
  key: ({ args: [ws, host] }) => [ws.identity, "ssh-host", host],
  describe: "remove the host",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutAddRemoteHost = mutations.define({
  id: "remote/host-add",
  async mutate(ws: Workspace, { command, keepMatched }: { command: string; keepMatched: boolean }) {
    const { host } = await ws.call("remote.addHost", null, { command, keepMatched });
    await ws.queryClient.invalidateQueries(ws.queries.listRemoteHostsQuery());
    return host;
  },
  optimistic: () => {},
  describe: "add the remote",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutUpdateRemoteHost = mutations.define({
  id: "remote/host-update",
  async mutate(ws: Workspace, host: string, command: string) {
    const result = await ws.call("remote.updateHost", { host }, { command });
    await Promise.all([
      ws.queryClient.invalidateQueries(ws.queries.listRemoteHostsQuery()),
      result.changed ? ws.queryClient.invalidateQueries(ws.queries.listRemoteSessionsQuery()) : Promise.resolve(),
    ]);
    return result;
  },
  optimistic: () => {},
  key: ({ args: [ws, host] }) => [ws.identity, "remote-host", host],
  describe: "update the remote",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutRemoveRemoteHost = mutations.define({
  id: "remote/host-remove",
  async mutate(ws: Workspace, host: string) {
    await ws.call("remote.removeHost", { host }, null);
    await ws.queryClient.invalidateQueries(ws.queries.listRemoteSessionsQuery());
  },
  optimistic({ helpers, args: [ws, host] }) {
    helpers(ws.queryClient).arrayRemove(ws.queries.listRemoteHostsQuery(), (entry) => entry.host === host);
  },
  key: ({ args: [ws, host] }) => [ws.identity, "remote-host", host],
  describe: "forget the machine",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveSshConfig = mutations.define({
  id: "settings/ssh-config",
  mutate: (ws: Workspace, content: string, previousContent: string) => ws.call("settings.saveSshConfig", null, { content, previousContent }),
  optimistic({ args: [ws, content], onSuccess }) {
    onSuccess(() => ws.setScopedQueryData(ws.queries.getSshConfigQuery().queryKey, (file) => file && { ...file, content }));
  },
  describe: "save the SSH config",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveAcpHarness = mutations.define({
  id: "settings/acp-save",
  mutate: (ws: Workspace, launch: Omit<api.AcpDefinition, "id">, id?: api.AcpDefinition["id"]) => id
    ? ws.call("harnesses.acp.update", { id }, launch)
    : ws.call("harnesses.acp.create", null, launch),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => ws.setScopedQueryData(ws.queries.listAcpHarnessesQuery().queryKey, (definitions) =>
      definitions && [...definitions.filter((definition) => definition.id !== saved.id), saved]));
  },
  describe: "save the agent",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutRemoveAcpHarness = mutations.define({
  id: "settings/acp-remove",
  mutate: (ws: Workspace, id: api.AcpDefinition["id"]) => ws.call("harnesses.acp.delete", { id }, null),
  optimistic({ helpers, args: [ws, id] }) {
    helpers(ws.queryClient).arrayFilter(ws.queries.listAcpHarnessesQuery(), (definition) => definition.id !== id);
    helpers(ws.queryClient).arrayFilter(ws.queries.getHarnessesQuery(), (harness) => harness.id !== id);
  },
  describe: "remove the agent",
  describeResult: null,
});

export const mutRemoveLocalModel = mutations.define({
  id: "settings/local-model-remove",
  mutate: (ws: Workspace, id: string) => ws.call("localModels.remove", { id }, {}),
  optimistic({ helpers, args: [ws, id] }) {
    helpers(ws.queryClient).arrayRemove(ws.queries.getLocalModelsQuery(), (connection) => connection.id === id);
  },
  describe: "disconnect the model",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutUploadUserSkill = mutations.define({
  id: "skills/upload",
  mutate: (ws: Workspace, file: UploadSkillReq) => ws.call("userSkills.upload", null, file).then((r) => r.skill),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((skill) => showUserSkill(ws, skill));
  },
  describe: "upload the skill",
  describeResult: null,
});

export const mutUpdateUserSkill = mutations.define({
  id: "skills/update",
  mutate: (ws: Workspace, name: string, content: string) => ws.call("userSkills.update", { name }, { content }).then((r) => r.skill),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((skill) => showUserSkill(ws, skill));
  },
  key: ({ args: [ws, name] }) => [ws.identity, "skill", name],
  describe: "save the skill",
  describeResult: null,
});

function showUserSkill(ws: Workspace, skill: UserSkillView) {
  ws.setScopedQueryData(ws.queries.listUserSkillsQuery().queryKey, (list) =>
    list && { ...list, skills: [...list.skills.filter((item) => item.name !== skill.name), skill].sort((a, b) => a.name.localeCompare(b.name)) });
}

export const mutDeleteUserSkill = mutations.define({
  id: "skills/delete",
  mutate: (ws: Workspace, name: string) => ws.call("userSkills.delete", null, { name }),
  optimistic({ helpers, args: [ws, name] }) {
    helpers(ws.queryClient).objArrayFilter(ws.queries.listUserSkillsQuery(), ["skills"], (skill) => skill.name !== name);
  },
  key: ({ args: [ws, name] }) => [ws.identity, "skill", name],
  describe: "delete the skill",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutUploadLatexTemplate = mutations.define({
  id: "templates/upload",
  mutate: (ws: Workspace, file: UploadSkillReq) => ws.call("latexTemplates.upload", null, file).then((r) => r.template),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((template) => ws.setScopedQueryData(ws.queries.listLatexTemplatesQuery().queryKey, (templates) =>
      templates && [...templates.filter((item) => item.name !== template.name), template].sort((a, b) => a.name.localeCompare(b.name))));
  },
  describe: "upload the template",
  describeResult: null,
});

export const mutDeleteLatexTemplate = mutations.define({
  id: "templates/delete",
  mutate: (ws: Workspace, name: string) => ws.call("latexTemplates.delete", null, { name }),
  optimistic({ helpers, args: [ws, name] }) {
    helpers(ws.queryClient).arrayRemove(ws.queries.listLatexTemplatesQuery(), (template) => template.name === name);
  },
  describe: "delete the template",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSignOutOpenResearch = mutations.define({
  id: "openresearch/sign-out",
  async mutate(ws: Workspace) {
    await ws.call("account.openresearch.logout", null, null);
  },
  optimistic({ helpers, args: [ws], onSuccess }) {
    helpers(ws.queryClient).set(ws.queries.getOpenResearchAccountQuery(), { loggedIn: false, apiUrl: null, user: null });
    onSuccess(() => {
      for (const family of ["alphaXivFolders", "alphaXivMe", "alphaXivPapers"]) ws.queryClient.removeQueries({ queryKey: [...ws.workspaceScope(), family] });
    });
  },
  describe: "sign out",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutAddOpenResearchSshKey = mutations.define({
  id: "openresearch/ssh-key",
  async mutate(ws: Workspace) {
    await ws.call("settings.addOpenresearchSshKey", null, null);
    await ws.queryClient.invalidateQueries(ws.queries.getOpenResearchSettingsQuery());
  },
  optimistic: () => {},
  describe: "add the SSH key",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutCompleteOnboarding = mutations.define({
  id: "onboarding/complete",
  mutate: (ws: Workspace, selection: api.OnboardingSelection) => ws.api.completeOnboarding(selection),
  optimistic: () => {},
  describe: "finish setup",
  describeResult: null,
});

export const mutInstallGit = mutations.define({
  id: "onboarding/install-git",
  mutate: (ws: Workspace) => ws.call("git.install", null, null),
  optimistic: () => {},
  describe: "install Git",
  describeResult: null,
});

export const mutCreateRemoteSession = mutations.define({
  id: "remote/create",
  mutate: (ws: Workspace, host: string, uiPreferences: { theme: string | null; locale: string | null }) => ws.call("remote.createSession", null, { host, uiPreferences }),
  optimistic: () => {},
  describe: "connect to the machine",
  describeResult: null,
});

export const mutInstallRemote = mutations.define({
  id: "remote/install",
  mutate: (ws: Workspace, paths: RemoteInstallPathsInfo) => ws.api.installRemoteSession(paths),
  optimistic: () => {},
  describe: "install OpenResearch on the machine",
  describeResult: null,
});

export const mutUpdateRemote = mutations.define({
  id: "remote/update",
  mutate: (ws: Workspace, stop: api.RestartReq) => ws.api.updateCurrentRemote(stop),
  optimistic: () => {},
  describe: "update OpenResearch on the machine",
  describeResult: null,
});

export const mutReconnectRemote = mutations.define({
  id: "remote/reconnect",
  mutate: (ws: Workspace) => ws.api.reconnectCurrentRemote(),
  optimistic({ helpers, args: [ws] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getRuntimeQuery(), (runtime): api.RuntimeInfo => runtime.kind === "ssh"
      ? { ...runtime, session: { ...runtime.session, status: "connecting", error: null, repairCommand: null, needsUser: null } }
      : runtime);
  },
  describe: "reconnect",
  describeResult: null,
});

export const mutDisconnectRemote = mutations.define({
  id: "remote/disconnect",
  mutate: (ws: Workspace) => ws.api.disconnectCurrentRemote(),
  optimistic: () => {},
  describe: "disconnect",
  describeResult: null,
});

export const mutStartRemoteHost = mutations.define({
  id: "remote/start-host",
  mutate: (ws: Workspace) => ws.api.startCurrentRemoteHost(),
  optimistic: () => {},
  describe: "start the remote host",
  describeResult: null,
});

export const mutStopRemoteHost = mutations.define({
  id: "remote/stop-host",
  async mutate(ws: Workspace, preview: api.RemoteStopPreview) {
    await ws.api.stopCurrentRemoteHost(preview);
  },
  optimistic: () => {},
  describe: "stop the remote host",
  describeResult: null,
});

export async function reportLocale(ws: Workspace, locale: string, signal: AbortSignal) {
  for (let retries = 3; ; retries--) {
    try {
      await ws.call("telemetry.locale", null, { locale }, signal);
      return;
    } catch (error) {
      if (signal.aborted) return;
      if (retries === 0) {
        console.error("Could not report the language", error);
        return;
      }
    }
    await new Promise((resolve) => setTimeout(resolve, 1_000));
  }
}
