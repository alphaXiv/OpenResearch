import type { WorkspaceClient } from "./client";
import type { InfiniteData, Query, QueryClient, QueryFilters, QueryKey } from "@tanstack/react-query";
import type { ChatSession, Run, SidebarChatPage } from "../api";
import { commands, type Commands, type LocalExperiment } from "../api.gen";

import { markLiveUpdate } from "./live";

export function streamsSidebarRows(client: QueryClient, scope: QueryKey) {
  return client.getQueriesData<InfiniteData<SidebarChatPage>>({ queryKey: [...scope, "listSidebarChatSessions"] })
    .some(([, data]) => data?.pages[0]?.totals !== undefined);
}

export const isCommit = (ref: unknown) => typeof ref === "string" && /^[0-9a-f]{40}$/i.test(ref);

export function isImmutableQuery(query: Query) {
  const family = query.queryKey[2];
  if (family === "resolvedFile") return isCommit(query.queryKey[7]);
  const options = family === "getProjectFile" ? query.queryKey[5] : family === "getCodeTree" ? query.queryKey[4] : null;
  return (
    typeof options === "object" &&
    options !== null &&
    "ref" in options &&
    isCommit(options.ref)
  );
}

const fileBodies = ["resolvedFile", "getProjectFile", "getArtifactFileText", "getArtifactFileMetadata"];

export const artifactFamilies = ["getArtifacts", "getArtifactFileText", "getArtifactFileMetadata"];
export const liveFamilies = ["getSessionExperiments", "getSubagentTranscript", "listChatShownRuns", "getRunMonitor", "listProjects", "listProjectActivity", "listSidebarChatSessions", "listExperiments", "listRuns", "listChatSessions", "getChatMessages", "getHarnesses", "getUpdateStatus", "getUsage", "getSessionSwarm", "getSwarm", "listProjectSwarms", ...artifactFamilies, ...fileBodies, "getAbsoluteFile", "fileVersion", "getCodeTree", "getSessionWorktree", "getRunDiff", "getExperimentDiff", "listEngineHosts"];

type WriteCommand = { [K in keyof typeof commands]: (typeof commands)[K]["method"] extends "GET" ? never : K }[keyof typeof commands];
type Params = Record<string, unknown> | null;

export function createInvalidation(client: WorkspaceClient) {
  const {
    queryClient,
    workspaceScope,
    isCurrentScope,
    deletedSessionIds,
    cancelAndRemove,
  } = client;

  let repairing: Promise<void> | undefined;
  let repairAgain = false;
  function repairLiveQueries() {
    invalidateFamilies(["picture"], workspaceScope(), undefined, true);
    repairAgain = true;
    repairing ??= (async () => {
      const scope = workspaceScope();
      while (repairAgain && isCurrentScope(scope)) {
        repairAgain = false;
        const filters = familyFilters(liveFamilies, scope);
        const straddling = queryClient.getQueryCache().findAll(filters).filter((query) =>
          query.state.fetchStatus === "fetching" && (query.state.data === undefined || !query.isActive()));
        await Promise.all([
          queryClient.invalidateQueries(filters),
          ...straddling.map((query) => rereadAfter(query, scope, "all")),
        ]);
      }
    })().finally(() => { repairing = undefined; });
    return repairing;
  }

  const familyFilters = (families: readonly string[], scope = workspaceScope(), predicate?: QueryFilters["predicate"]) => ({
    queryKey: scope,
    predicate: (query: Query) => families.includes(String(query.queryKey[2])) && !isImmutableQuery(query) && (!predicate || predicate(query)),
  });

  async function rereadAfter(query: Query, scope: QueryKey, refetchType: "active" | "all" = "active") {
    await query.promise?.catch(() => {});
    if (isCurrentScope(scope)) await queryClient.invalidateQueries({ queryKey: query.queryKey, exact: true, refetchType }, { cancelRefetch: false });
  }

  function invalidateFamilies(families: readonly string[], scope = workspaceScope(), predicate?: QueryFilters["predicate"], cancelReads = false) {
    if (!isCurrentScope(scope)) return;
    const filters = familyFilters(families, scope, predicate);
    if (cancelReads) {
      void queryClient.cancelQueries(filters).then(() => {
        if (isCurrentScope(scope)) void queryClient.invalidateQueries(filters, { cancelRefetch: false });
      });
      return;
    }

    for (const query of queryClient.getQueryCache().findAll(filters)) {
      if (query.state.fetchStatus === "fetching") void rereadAfter(query, scope);
      else void queryClient.invalidateQueries({ queryKey: query.queryKey, exact: true }, { cancelRefetch: false });
    }
  }

  function invalidateProjectFiles(
    projectId: string,
    scope = workspaceScope(),
    cancelReads = false,
  ) {
    const sessions = queryClient.getQueryData<ChatSession[]>([...scope, "listChatSessions", projectId]) ?? [];
    const runs = queryClient.getQueryData<Run[]>([...scope, "listRuns", projectId]) ?? [];
    const experiments = queryClient.getQueryData<LocalExperiment[]>([...scope, "listExperiments", projectId]) ?? [];
    invalidateFamilies(
      [
        ...fileBodies,
        ...artifactFamilies,
        "getRunDiff",
        "getExperimentDiff",
        "getCodeTree",
        "getSessionWorktree",
        "fileVersion",
        "getProjectGitStatus",
        "getOverleafState",
        "getOverleafStatus",
      ],
      scope,
      (query) => {
        const family = query.queryKey[2];
        if (family === "getRunDiff") return runs.some((run) => run.id === query.queryKey[3]);
        if (family === "getExperimentDiff") return experiments.some((experiment) => experiment.id === query.queryKey[3]);
        if (family === "getSessionWorktree") return sessions.some((session) => session.id === query.queryKey[3]);
        return query.queryKey[3] === projectId;
      },
      cancelReads,
    );
  }

  function removeSession(sessionId: string) {
    const scope = workspaceScope();
    deletedSessionIds.add(sessionId);
    markLiveUpdate(queryClient, [...scope, "listChatSessions"], sessionId);
    queryClient.setQueriesData<ChatSession[]>({ queryKey: [...scope, "listChatSessions"] }, (rows) => rows?.filter((row) => row.id !== sessionId));
    for (const family of ["getChatMessages", "getSessionWorktree", "getSessionExperiments"]) void cancelAndRemove({ queryKey: [...scope, family, sessionId] });
  }

  function removeProject(projectId: string) {
    const scope = workspaceScope();
    const sessions = queryClient.getQueryData<ChatSession[]>([...scope, "listChatSessions", projectId]);
    for (const session of sessions ?? []) removeSession(session.id);
    void cancelAndRemove({ queryKey: scope, predicate: (query) => query.queryKey.slice(3).includes(projectId) });
  }

  type Scope = ReturnType<typeof workspaceScope>;
  type Effect = (params: Params, scope: Scope) => void;
  const invalidate = (families: readonly string[], scope: Scope, predicate?: QueryFilters["predicate"]) => invalidateFamilies(families, scope, predicate, true);
  const families = (...names: string[]): Effect => (_, scope) => invalidate(names, scope);
  const both = (...effects: Effect[]): Effect => (params, scope) => effects.forEach((effect) => effect(params, scope));
  const none: Effect = () => {};
  const chat = (...extra: string[]): Effect => (_, scope) => {
    if (!streamsSidebarRows(queryClient, scope)) invalidate(["listSidebarChatSessions"], scope);
    invalidate(extra, scope);
  };
  const projects = families("listProjects", "listProjectActivity", "listSidebarChatSessions");
  const project: Effect = (params, scope) => {
    projects(params, scope);
    invalidate(["getProjectGitStatus", "getCodeTree", "getProjectStarterPrompts"], scope, (query) => query.queryKey[3] === params?.id);
  };
  const projectFiles: Effect = (params, scope) => {
    if (typeof params?.id === "string") invalidateProjectFiles(params.id, scope, true);
  };
  const runs = families("getSessionExperiments");
  const hostEnv = ["getEnvVars", "getComputeSettings"];
  const settings = {
    hf: families("getHfSettings", "getComputeSettings", "getEnvVars", "getTrackioRuns"),
    tinker: families("getTinkerSettings", ...hostEnv),
    k8s: families("getK8sSettings", "getComputeSettings"),
    modal: families("getModalSettings", ...hostEnv),
    vercel: families("getVercelSettings", ...hostEnv),
    slurm: families("getSlurmSettings", "getComputeSettings"),
    ray: families("getRaySettings", "getComputeSettings"),
    env: families("getEnvVars", "getHfSettings", "getTinkerSettings", "getModalSettings", "getVercelSettings", "getSlurmSettings", "getRaySettings", "getK8sSettings", "getOpenResearchSettings", "getComputeSettings", "getTrackioRuns"),
    dataDir: families("getDataDir"),
    ssh: families("getSshSettings", "getSshConfig", "getSshMasterStatus", "getComputeSettings"),
    openresearch: families("getOpenResearchSettings", "getOpenResearchAccount", "getComputeSettings", "getProjectLink"),
  };
  const remote = families("listRemoteSessions", "getRuntime");
  const swarms = families("getSessionSwarm", "getSwarm", "listProjectSwarms");
  const update = families("getUpdateStatus", "getLocalMachine");
  const userSkills = families("listUserSkills", "getSkills", "getSkillContent");
  const localModels = families("getLocalModels", "getHarnesses");
  const openCodeProviders = families("getOpenCodeProviders", "getHarnesses");
  const overleafToken = families("getOverleafSettings", "getOverleafState", "getOverleafStatus");

  const writes: Record<WriteCommand, Effect> = {
    "account.openresearch.logout": settings.openresearch,
    "agentProfiles.create": families("getHarnesses"),
    "agentProfiles.delete": families("getHarnesses"),
    "agentProfiles.setKey": families("getHarnesses"),
    "agentProfiles.setKeyFromEnv": families("getHarnesses"),
    "agents.edit": families("getHarnesses", "getOpenCodeProviders", "getLocalModels"),
    "announcement.dismiss": none,
    "appWindow.quit": none,
    "artifacts.delete": projectFiles,
    "artifacts.manage": projectFiles,
    "artifacts.reveal": none,
    "artifacts.write": projectFiles,
    "chats.cancelProjectMove": chat(),
    "chats.compact": chat(),
    "chats.configure": chat(),
    "chats.create": chat("getProjectStarterPrompts", "listProjectActivity"),
    "chats.delete": chat(),
    "chats.dismissShownRun": chat(),
    "chats.endResearch": chat(),
    "chats.fork": chat(),
    "chats.interrupt": chat(),
    "chats.litSources.set": chat(),
    "chats.moveToProject": chat(),
    "chats.native.import": chat(),
    "chats.openSide": chat(),
    "chats.queue.cancel": chat(),
    "chats.queue.edit": chat(),
    "chats.queue.retry": chat(),
    "chats.queue.steer": chat(),
    "chats.recoverTurn": chat(),
    "chats.respond": chat("getEnvVars"),
    "chats.resume": chat(),
    "chats.selectBranch": chat(),
    "chats.send": chat(),
    "chats.setLimitTimer": chat(),
    "chats.shell": chat(),
    "chats.startResearch": chat(),
    "chats.stopAndArchive": chat(),
    "chats.stopBackground": chat(),
    "chats.stopResearch": chat(),
    "chats.takeOver": chat(),
    "chats.update": chat(),
    "compute.check": none,
    "compute.configure": none,
    "compute.retryHost": none,
    "experiments.archive": runs,
    "experiments.create": project,
    "experiments.delete": runs,
    "experiments.estimate": runs,
    "experiments.update": runs,
    "experiments.wake": runs,
    "files.manage": projectFiles,
    "files.open": none,
    "files.reveal": none,
    "files.write": projectFiles,
    "git.install": none,
    "harnesses.acp.create": none,
    "harnesses.acp.delete": none,
    "harnesses.acp.saveKey": none,
    "harnesses.acp.test": none,
    "harnesses.acp.update": none,
    "harnesses.claude.allowRootFullAccess": none,
    "harnesses.install.remove": none,
    "headless.stopIfIdle": none,
    "latex.compile": projectFiles,
    "latexTemplates.delete": families("listLatexTemplates"),
    "latexTemplates.upload": families("listLatexTemplates"),
    "localModels.check": none,
    "localModels.connect": localModels,
    "localModels.discover": none,
    "localModels.remove": localModels,
    "onboarding.complete": families("listProjects", "listProjectActivity", "getUiState"),
    "opencode.foundProviders.remove": none,
    "opencode.providers.add": openCodeProviders,
    "opencode.providers.addFromEnv": openCodeProviders,
    "opencode.providers.remove": openCodeProviders,
    "opencode.providers.replaceKey": openCodeProviders,
    "opencode.signIn.cancel": none,
    "opencode.signIn.code": none,
    "opencode.signIn.start": none,
    "overleaf.deleteSession": none,
    "overleaf.deleteToken": overleafToken,
    "overleaf.importSession": none,
    "overleaf.linkProject": projectFiles,
    "overleaf.setSession": none,
    "overleaf.setToken": overleafToken,
    "overleaf.startLive": projectFiles,
    "overleaf.stopLive": projectFiles,
    "overleaf.sync": projectFiles,
    "overleaf.unlink": projectFiles,
    "projectPath.pick": none,
    "projects.create": families("listProjects", "listProjectActivity", "getUiState"),
    "projects.createScratch": projects,
    "projects.delete": both(runs, project),
    "projects.github.disable": project,
    "projects.github.enable": project,
    "projects.github.push": project,
    "projects.initGit": project,
    "projects.open": none,
    "projects.prewarmStarterPrompts": none,
    "projects.terminals.close": none,
    "projects.uiState.set": none,
    "projects.update": both(runs, project),
    "projects.updateSettings": (params, scope) => invalidate(["getProjectSettings", "getComputeSettings"], scope, (query) => query.queryKey[3] === params?.id),
    "remote.addHost": remote,
    "remote.createSession": remote,
    "remote.disconnect": remote,
    "remote.reconnect": remote,
    "remote.removeHost": remote,
    "remote.updateHost": remote,
    "runs.abandon": runs,
    "runs.cancel": runs,
    "runs.cleanup": runs,
    "runs.create": none,
    "runs.flag": runs,
    "runs.look": runs,
    "runs.readLog": runs,
    "runs.revise": runs,
    "settings.addOpenresearchSshKey": settings.openresearch,
    "settings.addSshHost": settings.ssh,
    "settings.bugReports.set": none,
    "settings.dataDir.move": settings.dataDir,
    "settings.dataDir.set": settings.dataDir,
    "settings.dataDir.validate": none,
    "settings.env.delete": settings.env,
    "settings.env.set": settings.env,
    "settings.git.set": families("githubAccount", "repoAccess", "getProjectGitStatus"),
    "settings.instructions.save": none,
    "settings.litSources.set": families("getLitSources"),
    "settings.profile.set": none,
    "settings.projects.set": families("getProjectDefaults", "getProjectGitStatus"),
    "settings.rayPreflight": none,
    "settings.removeSshHost": settings.ssh,
    "settings.saveSsh": settings.ssh,
    "settings.saveSshConfig": settings.ssh,
    "settings.setComputeDefault": families("getComputeSettings"),
    "settings.setHf": settings.hf,
    "settings.setHfNamespace": settings.hf,
    "settings.setK8s": settings.k8s,
    "settings.setModal": settings.modal,
    "settings.setRay": settings.ray,
    "settings.setRunEngine": none,
    "settings.setSlurm": settings.slurm,
    "settings.setTinker": settings.tinker,
    "settings.setVercel": settings.vercel,
    "settings.slurmPreflight": none,
    "settings.sshDefault": settings.ssh,
    "settings.sshPreflight": none,
    "settings.telemetry.set": families("getTelemetry"),
    "settings.uiState.set": none,
    "settings.vercelScopes": none,
    "swarms.answerQuestion": swarms,
    "swarms.checkin": swarms,
    "swarms.control": swarms,
    "swarms.create": project,
    "swarms.markRead": swarms,
    "swarms.post": swarms,
    "swarms.switchMemberAgent": swarms,
    "telemetry.event": none,
    "telemetry.locale": none,
    "trackio.metrics": none,
    "trackio.preflight": none,
    "update.apply": update,
    "update.auto": update,
    "update.channel": update,
    "update.installCli": update,
    "update.restart": update,
    "usage.antigravityInvocation": none,
    "usage.limit.clear": none,
    "usage.refresh": none,
    "usage.reset": none,
    "userSkills.delete": userSkills,
    "userSkills.update": userSkills,
    "userSkills.upload": userSkills,
  };

  const isWrite = (name: keyof Commands): name is WriteCommand => commands[name].method !== "GET";

  function invalidateWrite(name: keyof Commands, params: Params, scope: Scope) {
    if (isCurrentScope(scope) && isWrite(name)) writes[name](params, scope);
  }

  return {
    repairLiveQueries,
    invalidateFamilies,
    invalidateProjectFiles,
    removeSession,
    removeProject,
    invalidateWrite,
    invalidateProject: (projectId: string, scope: Scope) => project({ id: projectId }, scope),
    invalidateProjects: (scope: Scope) => projects(null, scope),
    invalidateRemote: (scope: Scope) => remote(null, scope),
    invalidateDataDir: (scope: Scope) => settings.dataDir(null, scope),
  };
}

export type WorkspaceInvalidation = ReturnType<typeof createInvalidation>;
