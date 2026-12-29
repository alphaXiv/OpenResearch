import type { Api } from "@/api/api";
import type { WorkspaceClient } from "@/api/client";
import type { Workspace } from "@/hooks/useWorkspace";
import { artifactFamilies, isCommit } from "./invalidation";
import type { LiveEventHandlers } from "@/api/events";
import { queryOptions } from "@tanstack/react-query";
import type * as api from "@/api/api";

export function createFileQueries(client: WorkspaceClient, api: Api) {
  const { workspaceKey } = client;

  const getRunDiffQuery = (runId: string) => queryOptions({
    queryKey: workspaceKey("getRunDiff", runId),
    queryFn: ({ signal }) => api.getRunDiff(runId, signal),
    staleTime: 30_000,
  });

  const getExperimentDiffQuery = (experimentId: string) => queryOptions({
    queryKey: workspaceKey("getExperimentDiff", experimentId),
    queryFn: ({ signal }) => api.getExperimentDiff(experimentId, signal),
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
    queryFn: ({ signal }) => api.getCodeTree(projectId, opts, signal),
    staleTime: opts.ref && isCommit(opts.ref) ? Infinity : 30_000,
  });

  const getSessionWorktreeQuery = (sessionId: string) => queryOptions({
    queryKey: workspaceKey("getSessionWorktree", sessionId),
    queryFn: ({ signal }) => api.getSessionWorktree(sessionId, signal),
    staleTime: 30_000,
  });

  const getArtifactsQuery = (projectId: string) => queryOptions({
    queryKey: workspaceKey("getArtifacts", projectId),
    queryFn: ({ signal }) => api.getArtifacts(projectId, signal),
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
    queryFn: ({ signal }) => api.getLatexEngine(signal),
    staleTime: 300_000,
  });

  const getOverleafSettingsQuery = () => queryOptions({
    queryKey: workspaceKey("getOverleafSettings"),
    queryFn: ({ signal }) => api.getOverleafSettings(signal),
    staleTime: 300_000,
  });

  const getOverleafStateQuery = (projectId: string, path: string, opts: { sessionId?: string } = {}) => queryOptions({
    queryKey: workspaceKey("getOverleafState", projectId, path, { ...opts }),
    queryFn: ({ signal }) => api.getOverleafState(projectId, path, opts, signal),
    staleTime: 300_000,
  });

  const getOverleafStatusQuery = (projectId: string, path: string, opts: { sessionId?: string } = {}) => queryOptions({
    queryKey: workspaceKey("getOverleafStatus", projectId, path, { ...opts }),
    queryFn: ({ signal }) => api.getOverleafStatus(projectId, path, opts, signal),
    initialData: { remoteChanged: false },
    staleTime: "static",
  });

  const getAbsoluteFileQuery = (path: string) => queryOptions({
    queryKey: workspaceKey("getAbsoluteFile", path),
    queryFn: ({ signal }) => api.getAbsoluteFile(path, signal),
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
