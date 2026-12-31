import type { Api } from "@/api/api";
import type { WorkspaceClient } from "@/api/client";
import type { Requests } from "@/api/requests";
import type { Workspace } from "@/hooks/useWorkspace";
import { artifactFamilies, isCommit } from "./invalidation";
import type { LiveEventHandlers } from "@/api/events";
import { queryOptions } from "@tanstack/react-query";
import type * as api from "@/api/api";

export function createFileQueries(client: WorkspaceClient, api: Api, call: Requests["call"]) {
  const { workspaceKey } = client;

  const getRunDiffQuery = (runId: string) => queryOptions({
    queryKey: workspaceKey("getRunDiff", runId),
    queryFn: ({ signal }) => call("runs.diff", { id: runId }, null, signal),
    staleTime: 30_000,
  });

  const getExperimentDiffQuery = (experimentId: string) => queryOptions({
    queryKey: workspaceKey("getExperimentDiff", experimentId),
    queryFn: ({ signal }) => call("experiments.diff", { id: experimentId }, null, signal),
    staleTime: 30_000,
  });

  const getProjectFileQuery = (projectId: string, path: string, opts: api.CheckoutRef = {}) => queryOptions({
    queryKey: workspaceKey("getProjectFile", projectId, path, { ...opts }),
    queryFn: ({ signal }) => api.getProjectFile(projectId, path, opts, signal),
    staleTime: opts.ref ? (isCommit(opts.ref) ? Infinity : 30_000) : Infinity,
    refetchOnMount: opts.ref ? true : "always",
    refetchOnWindowFocus: opts.ref ? true : "always",
  });

  const getCodeTreeQuery = (projectId: string, opts: api.CheckoutRef = {}) => queryOptions({
    queryKey: workspaceKey("getCodeTree", projectId, { ...opts }),
    queryFn: ({ signal }) => call("projects.codeTree", { id: projectId }, { sessionId: opts.sessionId || null, ref: opts.ref || null }, signal),
    staleTime: opts.ref && isCommit(opts.ref) ? Infinity : 30_000,
  });

  const getSessionWorktreeQuery = (sessionId: string) => queryOptions({
    queryKey: workspaceKey("getSessionWorktree", sessionId),
    queryFn: ({ signal }) => call("chats.worktree", { id: sessionId }, null, signal),
    staleTime: 30_000,
  });

  const getArtifactsQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("getArtifacts", projectId),
    queryFn: ({ signal }) => call("artifacts.list", { id: projectId }, null, signal),
    staleTime: 30_000,
  });

  const getArtifactFileTextQuery = (projectId: string, path: string) => queryOptions({
    queryKey: workspaceKey("getArtifactFileText", projectId, path),
    queryFn: ({ signal }) => api.getArtifactFileText(projectId, path, signal),
    staleTime: Infinity,
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
  });

  const getArtifactFileMetadataQuery = (projectId: string, path: string) => queryOptions({
    queryKey: workspaceKey("getArtifactFileMetadata", projectId, path),
    queryFn: ({ signal }) => api.getArtifactFileMetadata(projectId, path, signal),
    staleTime: 2_000,
  });

  const getLatexEngineQuery = () => queryOptions({
    queryKey: workspaceKey("getLatexEngine"),
    queryFn: ({ signal }) => call("latex.engine", null, null, signal),
    staleTime: 300_000,
  });

  const getOverleafSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getOverleafSettings"),
    queryFn: ({ signal }) => call("overleaf.settings", null, null, signal),
    staleTime: 300_000,
  });

  const getOverleafStateQuery = (projectId: string, path: string, opts: { sessionId?: string } = {}) => queryOptions({
    queryKey: workspaceKey("getOverleafState", projectId, path, { ...opts }),
    queryFn: ({ signal }) => call("overleaf.link", { id: projectId }, { path, sessionId: opts.sessionId || null }, signal),
    staleTime: 300_000,
  });

  const getOverleafStatusQuery = (projectId: string, path: string, opts: { sessionId?: string } = {}) => queryOptions({
    queryKey: workspaceKey("getOverleafStatus", projectId, path, { ...opts }),
    queryFn: ({ signal }) => call("overleaf.status", { id: projectId }, { path, sessionId: opts.sessionId || null }, signal),
    initialData: { remoteChanged: false },
    staleTime: "static",
  });

  const getAbsoluteFileQuery = (path: string) => queryOptions({
    queryKey: workspaceKey("getAbsoluteFile", path),
    queryFn: ({ signal }) => call("files.absolute", null, { path }, signal),
    staleTime: Infinity,
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
  });

  return {
    getRunDiffQuery,
    getExperimentDiffQuery,
    getProjectFileQuery,
    getCodeTreeQuery,
    getSessionWorktreeQuery,
    getArtifactsQuery,
    getArtifactFileTextQuery,
    getArtifactFileMetadataQuery,
    getLatexEngineQuery,
    getOverleafSettingsQuery,
    getOverleafStateQuery,
    getOverleafStatusQuery,
    getAbsoluteFileQuery,
  };
}

export function fileLiveUpdates(ws: Workspace): LiveEventHandlers {
  return {
    "files.updated": ({ projectId }) =>
      ws.invalidation.invalidateFamilies(artifactFamilies, ws.workspaceScope(), (query) => query.queryKey[3] === projectId),
  };
}
