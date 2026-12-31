import type { Workspace } from "@/hooks/useWorkspace";
import { mutations } from "./client";
import type * as api from "@/api/api";
import { isRecord } from "@/utils/workspaceState";
import type { ArtifactEntry } from "@/api/api.gen";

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
  mutate: (ws: Workspace, projectId: string, path: string) => ws.call("artifacts.delete", { id: projectId }, { path }),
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
  mutate: (ws: Workspace, projectId: string, path: string, action: api.FileAction) => ws.call("artifacts.manage", { id: projectId }, { path, ...action }),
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
    ws.call("files.manage", { id: projectId }, { path, ...action, sessionId }),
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
    ws.call("files.write", { id: projectId }, { path, content, sessionId, expectedVersion }),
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
    ws.call("artifacts.write", { id: projectId }, { path, content, expectedVersion }),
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
