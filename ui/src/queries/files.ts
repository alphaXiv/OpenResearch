import type { Api } from "@/api/api";
import type { WorkspaceClient } from "@/api/client";
import type { Workspace } from "@/hooks/useWorkspace";
import { artifactFamilies, isCommit } from "./invalidation";
import type { LiveEventHandlers } from "@/api/events";
import { mutations } from "./mutations";
import { queryOptions } from "@tanstack/react-query";
import type * as api from "@/api/api";
import { isRecord } from "@/utils/workspaceState";
import type { ArtifactEntry } from "@/api/api.gen";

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

function editArtifact(entries: ArtifactEntry[], path: string, edit: (entry: ArtifactEntry) => ArtifactEntry | null): ArtifactEntry[] {
  return entries.flatMap((entry) => {
    if (entry.path === path) return edit(entry) ?? [];
    if (!entry.children || !path.startsWith(`${entry.path}/`)) return [entry];
    return [{ ...entry, children: editArtifact(entry.children, path, edit) }];
  });
}

function movedArtifact(entry: ArtifactEntry, from: string, to: string): ArtifactEntry {
  const path = to + entry.path.slice(from.length);
  const children = entry.children?.map((child) => movedArtifact(child, from, to));
  return { ...entry, path, ...(children && { children }) };
}

const renamedPath = (path: string, newName: string) => {
  const slash = path.lastIndexOf("/");
  return slash < 0 ? newName : `${path.slice(0, slash + 1)}${newName}`;
};

export const mutDeleteArtifact = mutations.define({
  id: "files/artifact-delete",
  mutate: (ws: Workspace, projectId: string, path: string) => ws.api.deleteArtifact(projectId, path),
  optimistic({ helpers, args: [ws, projectId, path] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.getArtifactsQuery(projectId), (artifacts) =>
      ({ ...artifacts, entries: editArtifact(artifacts.entries, path, () => null) }));
  },
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId, "artifacts"],
  describe: "delete the artifact",
  describeResult: null,
  refetchOnSuccess: true,
});

export const mutManageArtifactFile = mutations.define({
  id: "files/artifact-manage",
  mutate: (ws: Workspace, projectId: string, path: string, action: api.FileAction) => ws.api.manageArtifactFile(projectId, path, action),
  optimistic({ helpers, args: [ws, projectId, path, action] }) {
    if (action.action === "duplicate") return;
    const newName = action.action === "rename" ? action.newName : null;
    const edit = (entry: ArtifactEntry) =>
      newName === null ? null : { ...movedArtifact(entry, path, renamedPath(path, newName)), name: newName };
    helpers(ws.queryClient).updateExisting(ws.queries.getArtifactsQuery(projectId), (artifacts) =>
      ({ ...artifacts, entries: editArtifact(artifacts.entries, path, edit) }));
  },
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId, "artifacts"],
  describe: "change the artifact",
  describeResult: null,
  refetchOnSuccess: true,
});

export const mutManageProjectFile = mutations.define({
  id: "files/checkout-manage",
  mutate: (ws: Workspace, projectId: string, sessionId: string | undefined, path: string, action: api.FileAction) =>
    ws.api.manageProjectFile(projectId, path, action, { sessionId }),
  optimistic({ helpers, args: [ws, projectId, sessionId, path, action] }) {
    if (action.action === "duplicate") return;
    const inside = (entry: string) => entry === path || entry.startsWith(`${path}/`);
    const to = action.action === "rename" ? renamedPath(path, action.newName) : null;
    helpers(ws.queryClient).updateExisting(ws.queries.getCodeTreeQuery(projectId, { sessionId }), (tree) => ({
      ...tree,
      entries: to === null
        ? tree.entries.filter((entry) => !inside(entry))
        : tree.entries.map((entry) => inside(entry) ? to + entry.slice(path.length) : entry).sort(),
    }));
  },
  key: ({ args: [ws, projectId, sessionId] }) => [ws.identity, projectId, sessionId ?? ""],
  describe: "change the file",
  describeResult: null,
  refetchOnSuccess: true,
});

export const mutSaveProjectFile = mutations.define({
  id: "files/checkout-save",
  mutate: (ws: Workspace, projectId: string, sessionId: string | undefined, path: string, content: string, expectedVersion: string) =>
    ws.api.saveProjectFile(projectId, path, content, { sessionId, expectedVersion }),
  optimistic({ args: [ws, projectId, sessionId, path, content], onSuccess }) {
    onSuccess(({ version }) => ws.queryClient.setQueriesData<api.ProjectFile>({
      queryKey: ws.workspaceKey("getProjectFile", projectId),
      predicate: ({ queryKey }) => {
        const opts = queryKey[5];
        return isRecord(opts) && opts.sessionId === sessionId && !opts.ref;
      },
    }, (file) => file?.path === path ? { ...file, content, version } : file));
  },
  key: ({ args: [ws, projectId, sessionId, path] }) => [ws.identity, projectId, sessionId ?? "", path],
  describe: "save the file",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveArtifactFile = mutations.define({
  id: "files/artifact-save",
  mutate: (ws: Workspace, projectId: string, path: string, content: string, expectedVersion: string) =>
    ws.api.saveArtifactFile(projectId, path, content, { expectedVersion }),
  optimistic({ args: [ws, projectId, path, content], onSuccess }) {
    onSuccess(({ version }) => {
      ws.queryClient.setQueryData<api.FileTextBody | null>(
        ws.queries.getArtifactFileTextQuery(projectId, path).queryKey,
        (body) => body ? { ...body, content, binary: false, truncated: false, version } : body,
      );
      void ws.queryClient.invalidateQueries({ queryKey: ws.queries.getArtifactsQuery(projectId).queryKey });
    });
  },
  key: ({ args: [ws, projectId, path] }) => [ws.identity, projectId, "artifact", path],
  describe: "save the file",
  describeResult: null,
  refetchOnSuccess: false,
});
