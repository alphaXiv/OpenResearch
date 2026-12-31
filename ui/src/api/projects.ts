import { routePath } from "./apiPath";
import type { Commands, CreateProjectReq, OperationAnswer, OperationResult } from "./api.gen";
import type { CreateProjectResult, OnboardingSelection, OperationProgress, ProjectIcon, ShareChoice, SharedSource } from "./api";
import { ConnectionLostError, type WorkspaceClient } from "./client";
import type { Requests } from "./requests";
import type { WorkspaceInvalidation } from "@/queries/invalidation";
import type { ProjectWorkspace } from "@/utils/workspaceState";
import { toProject, toProjectWorkspace } from "./wire";
import { m } from "@/paraglide/messages.js";

export function createProjectsApi(client: WorkspaceClient, { refuse, json, write, writeJson, request, call }: Requests, { invalidateProject, invalidateProjects }: WorkspaceInvalidation) {
  const { workspaceScope, isCurrentScope } = client;

  const listProjects = (signal?: AbortSignal) =>
    call("projects.list", null, null, signal).then((r) => r.projects.map(toProject));

  const getProjectUiState = (projectId: string, signal?: AbortSignal) =>
    call("projects.uiState.get", { id: projectId }, null, signal).then((saved) => saved && toProjectWorkspace(saved));

  const saveProjectUiState = (projectId: string, state: ProjectWorkspace, keepalive = false) =>
    request("projects.uiState.set", { id: projectId }, state, { keepalive }).then((r) => json(r, "projects.uiState.set")).then(toProjectWorkspace);
  const completeOnboarding = (selection: OnboardingSelection) =>
    call("onboarding.complete", null, selection).then((r) => ({
      project: toProject(r.project),
      selection: {
        ...r.selection,
        model: r.selection.model ?? null,
        permissionMode: r.selection.permissionMode ?? null,
        reasoningLevel: r.selection.reasoningLevel ?? null,
      },
    }));

  const createProject = (body: CreateProjectReq) =>
    call("projects.create", null, body).then((r): CreateProjectResult => ({ ...r, project: toProject(r.project) }));

  const createScratchProject = () =>
    call("projects.createScratch", null, null).then((r) => toProject(r.project));

  const updateProject = (projectId: string, body: { runCommand?: string; name?: string; icon?: ProjectIcon | null }) =>
    call("projects.update", { id: projectId }, body).then((r) => toProject(r.project));

  const enableProjectGithub = (projectId: string, organization?: string) =>
    call("projects.github.enable", { id: projectId }, organization ? { organization } : {}).then((r) => ({ ...r, project: toProject(r.project) }));

  const disableProjectGithub = (projectId: string) =>
    call("projects.github.disable", { id: projectId }, null).then((r) => ({ ...r, project: toProject(r.project) }));

  async function shareProject(projectId: string, options: ShareChoice) {
    const init = {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(options),
    };
    return client.download(routePath("projects.share", { id: projectId }), init, async (res) => {
      if (!res.ok) return refuse(res);
      const header = res.headers.get("x-orx-share");
      const summary: unknown = header ? JSON.parse(decodeURIComponent(header)) : null;
      const skipped = typeof summary === "object" && summary !== null && "skipped" in summary && Array.isArray(summary.skipped)
        ? summary.skipped.filter((path: unknown): path is string => typeof path === "string")
        : [];
      const fileName = decodeURIComponent(/filename="([^"]+)"/.exec(res.headers.get("content-disposition") ?? "")?.[1] ?? "project.orx");
      return { file: await res.blob(), fileName, skipped };
    });
  }

  async function followOperation(started: OperationAnswer, invalidate: (scope: ReturnType<typeof workspaceScope>) => void, onProgress?: (progress: OperationProgress) => void): Promise<OperationResult> {
    if (!("operationId" in started)) return started;
    const scope = workspaceScope();
    let missed = 0;
    for (;;) {
      let status: Commands["operations.get"]["output"];
      try {
        status = await call("operations.get", { id: started.operationId }, null);
        missed = 0;
      } catch (error) {
        if (!(error instanceof ConnectionLostError || error instanceof TypeError)) throw error;
        if (++missed > 3) throw error instanceof TypeError ? new ConnectionLostError(m.request_connection_lost(), { cause: error }) : error;
        await new Promise((resolve) => setTimeout(resolve, 1000 * missed));
        continue;
      }
      if (typeof status.error === "string") throw new Error(status.error);
      if (status.result) {
        if (isCurrentScope(scope)) invalidate(scope);
        return status.result;
      }
      onProgress?.({ ...status, totalBytes: status.totalBytes ?? null });
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }

  const publishProject = async (projectId: string, options: ShareChoice, onProgress?: (progress: OperationProgress) => void) => {
    const invalidate = (scope: ReturnType<typeof workspaceScope>) => invalidateProject(projectId, scope);
    const started = await writeJson("POST", `${routePath("projects.publish", { id: projectId })}?background=true`, options, invalidate)
      .then((r) => json(r, "projects.publish"));
    const result = await followOperation(started, invalidate, onProgress);
    if (!("sharedProject" in result)) throw new Error("The publish operation answered with an opened project");
    return result;
  };

  const importSharedProject = async (path: string, source: SharedSource, onProgress?: (progress: OperationProgress) => void) => {
    const url = `${routePath("projects.import", null)}?path=${encodeURIComponent(path)}&background=true`;
    const start = () => {
      if (typeof source === "string") return writeJson("POST", `${url}&file=${encodeURIComponent(source)}`, undefined, invalidateProjects);
      if (!(source instanceof File)) return writeJson("POST", `${url}&shared=${encodeURIComponent(source.link)}`, undefined, invalidateProjects);
      return write(url, {
        method: "POST",
        headers: { "content-type": "application/octet-stream" },
        body: source,
      }, invalidateProjects);
    };
    const result = await followOperation(await json(await start(), "projects.import"), invalidateProjects, onProgress);
    if (!("missingBranches" in result)) throw new Error("The import operation answered with a published project");
    return { ...result, project: toProject(result.project) };
  };

  return {
    listProjects,
    getProjectUiState,
    saveProjectUiState,
    completeOnboarding,
    createProject,
    updateProject,
    createScratchProject,
    enableProjectGithub,
    disableProjectGithub,
    shareProject,
    publishProject,
    importSharedProject,
  };
}
