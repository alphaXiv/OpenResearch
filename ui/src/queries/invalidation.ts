import type { WorkspaceClient } from "./client";
import type { InfiniteData, Query, QueryClient, QueryFilters, QueryKey } from "@tanstack/react-query";
import type { ChatSession, Experiment, Run, SidebarChatPage } from "../api";

import { markLiveUpdate } from "./live";

/** Whether this workspace's server streams sidebar cards, judged by the `totals` its pages carry. */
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
export const liveFamilies = ["getSessionExperiments", "getSubagentTranscript", "listChatShownRuns", "getChatReport", "getRunMonitor", "listProjects", "listProjectActivity", "listSidebarChatSessions", "listExperiments", "listRuns", "listChatSessions", "getChatMessages", "getHarnesses", "getUpdateStatus", "getUsage", ...artifactFamilies, ...fileBodies, "getAbsoluteFile", "fileVersion", "getCodeTree", "getSessionWorktree", "getRunDiff", "getExperimentDiff", "listEngineHosts"];

const settingsFamilies: Record<string, readonly string[]> = {
  hf: ["getHfSettings", "getComputeSettings", "getEnvVars", "getTrackioRuns"],
  tinker: ["getTinkerSettings", "getComputeSettings", "getEnvVars"],
  k8s: ["getK8sSettings", "getComputeSettings"],
  modal: ["getModalSettings", "getComputeSettings", "getEnvVars"],
  vercel: ["getVercelSettings", "getComputeSettings", "getEnvVars"],
  boxd: ["getBoxdSettings", "getComputeSettings", "getEnvVars"],
  slurm: ["getSlurmSettings", "getComputeSettings"],
  ray: ["getRaySettings", "getComputeSettings"],
  env: ["getEnvVars", "getHfSettings", "getTinkerSettings", "getModalSettings", "getVercelSettings", "getBoxdSettings", "getSlurmSettings", "getRaySettings", "getK8sSettings", "getOpenResearchSettings", "getComputeSettings", "getHarnesses", "getTrackioRuns"],
  "data-dir": ["getDataDir"],
  ssh: ["getSshSettings", "getSshConfig", "getSshMasterStatus", "getComputeSettings"],
  compute: ["getComputeSettings"],
  openresearch: ["getOpenResearchSettings", "getOpenResearchAccount", "getComputeSettings", "getProjectLink"],
  git: ["githubAccount", "repoAccess", "getProjectGitStatus"],
  "lit-sources": ["getLitSources"],
  projects: ["getProjectDefaults", "getProjectGitStatus"],
  telemetry: ["getTelemetry"],
};
export function createInvalidation(client: WorkspaceClient) {
  const {
    queryClient,
    workspaceScope,
    isCurrentScope,
    deletedSessionIds,
    cancelAndRemove,
    url,
  } = client;

  let repairing: Promise<void> | undefined;
  let repairAgain = false;
  function repairLiveQueries() {
    repairAgain = true;
    repairing ??= (async () => {
      const scope = workspaceScope();
      while (repairAgain && isCurrentScope(scope)) {
        // Keep cold-read callers alive, then repair their pre-gap snapshot once it lands.
        repairAgain = queryClient.getQueryCache().findAll({ queryKey: scope, type: "active" }).some((query) =>
          liveFamilies.includes(String(query.queryKey[2])) && !isImmutableQuery(query) && query.state.data === undefined && query.state.fetchStatus === "fetching");
        await queryClient.invalidateQueries(familyFilters(liveFamilies, scope));
      }
    })().finally(() => { repairing = undefined; });
    return repairing;
  }

  const familyFilters = (families: readonly string[], scope = workspaceScope(), predicate?: QueryFilters["predicate"]) => ({
    queryKey: scope,
    predicate: (query: Query) => families.includes(String(query.queryKey[2])) && !isImmutableQuery(query) && (!predicate || predicate(query)),
  });

  // Neither call rejects: a failed refetch lands on its query, where the view that reads it reports it.
  function invalidateFamilies(families: readonly string[], scope = workspaceScope(), predicate?: QueryFilters["predicate"], cancelReads = false) {
    if (!isCurrentScope(scope)) return;
    const filters = familyFilters(families, scope, predicate);
    if (cancelReads) {
      void queryClient.cancelQueries(filters).then(() => {
        if (isCurrentScope(scope)) void queryClient.invalidateQueries(filters);
      });
    } else void queryClient.invalidateQueries(filters);
  }

  function invalidateProjectFiles(
    projectId: string,
    scope = workspaceScope(),
    cancelReads = false,
  ) {
    const sessions = queryClient.getQueryData<ChatSession[]>([...scope, "listChatSessions", projectId]) ?? [];
    const runs = queryClient.getQueryData<Run[]>([...scope, "listRuns", projectId]) ?? [];
    const experiments = queryClient.getQueryData<Experiment[]>([...scope, "listExperiments", projectId]) ?? [];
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
        if (family === "fileVersion")
          return (
            typeof query.queryKey[3] === "string" &&
            query.queryKey[3].startsWith(url(`/api/projects/${projectId}/`))
          );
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
    for (const family of ["getChatMessages", "getChatReport", "getSessionWorktree", "getSessionExperiments"]) void cancelAndRemove({ queryKey: [...scope, family, sessionId] });
  }

  function removeProject(projectId: string) {
    const scope = workspaceScope();
    const sessions = queryClient.getQueryData<ChatSession[]>([...scope, "listChatSessions", projectId]);
    for (const session of sessions ?? []) removeSession(session.id);
    void cancelAndRemove({ queryKey: scope, predicate: (query) => query.queryKey.slice(3).includes(projectId) });
  }

  function invalidateWrite(url: string, scope: ReturnType<typeof workspaceScope>) {
    if (!isCurrentScope(scope)) return;
    const invalidate = (families: readonly string[], target = scope, predicate?: QueryFilters["predicate"]) => invalidateFamilies(families, target, predicate, true);
    const path = url.split("?")[0];
    if (/^\/api\/(experiments|runs)\//.test(path) || /^\/api\/projects\/[^/]+$/.test(path)) invalidate(["getSessionExperiments"], scope);
    if (/\/(ui-state|open|reveal|prewarm|validate|preflight|scopes|share)$/.test(path)) return;
    const setting = /^\/api\/settings\/([^/]+)/.exec(path)?.[1];
    if (setting) { invalidate(settingsFamilies[setting] ?? [], scope); return; }
    if (path.startsWith("/api/local-models") && !/\/(discover|check)$/.test(path)) { invalidate(["getLocalModels", "getHarnesses"], scope); return; }
    if (path.startsWith("/api/opencode/providers")) { invalidate(["getOpenCodeProviders", "getHarnesses"], scope); return; }
    if (path.startsWith("/api/agent-profiles")) { invalidate(["getHarnesses"], scope); return; }
    if (path === "/api/user-skills" || /^\/api\/user-skills\/[^/]+$/.test(path)) { invalidate(["listUserSkills", "getSkills", "getSkillContent"], scope); return; }
    if (path === "/api/latex-templates") { invalidate(["listLatexTemplates"], scope); return; }
    if (path === "/api/overleaf/token") { invalidate(["getOverleafSettings", "getOverleafState", "getOverleafStatus"], scope); return; }
    if (path.startsWith("/api/update/")) { invalidate(["getUpdateStatus", "getLocalMachine"], scope); return; }
    if (path.startsWith("/api/remote/") || path.startsWith("/_orx/")) {
      invalidate(["listRemoteSessions", "getRuntime"], scope);
      return;
    }
    if (/^\/api\/chat\/sessions\/[^/]+\/report\//.test(path)) return;
    if (path.startsWith("/api/chat/")) {
      if (!streamsSidebarRows(queryClient, scope)) invalidate(["listSidebarChatSessions"], scope);
      // An env card's answer saves variables.
      if (path.endsWith("/respond")) invalidate(["getEnvVars"], scope);
      if (path === "/api/chat/sessions") invalidate(["getProjectStarterPrompts", "listProjectActivity"], scope);
      return;
    }
    const project = /^\/api\/projects\/([^/]+)(.*)$/.exec(path);
    if (project) {
      const [, projectId, action] = project;
      if (action.startsWith("/file")) { invalidateProjectFiles(projectId, scope, true); return; }
      if (action === "/settings") {
        invalidate(["getProjectSettings", "getComputeSettings"], scope, (query) => query.queryKey[3] === projectId);
        return;
      }
      invalidate(["listProjects", "listProjectActivity", "listSidebarChatSessions"], scope);
      invalidate(["getProjectGitStatus", "getCodeTree", "getProjectStarterPrompts"], scope, (query) => query.queryKey[3] === projectId);
      return;
    }
    if (path === "/api/projects" || path === "/api/onboarding/complete") invalidate(["listProjects", "listProjectActivity", "getUiState"], scope);
  }

  return {
    repairLiveQueries,
    invalidateFamilies,
    invalidateProjectFiles,
    removeSession,
    removeProject,
    invalidateWrite,
  };
}

export type WorkspaceInvalidation = ReturnType<typeof createInvalidation>;
