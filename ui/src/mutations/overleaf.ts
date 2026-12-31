import type { OverleafResolution } from "@/api/api";
import type { OverleafSettings, OverleafState } from "@/api/api.gen";
import type { Workspace } from "@/hooks/useWorkspace";
import { mutations } from "./client";

function showCredentials(ws: Workspace, credentials: Partial<OverleafSettings>) {
  ws.setScopedQueryData(ws.queries.getOverleafSettingsQuery().queryKey, (settings) => settings && { ...settings, ...credentials });
  ws.queryClient.setQueriesData<OverleafState>(
    { queryKey: [...ws.workspaceScope(), "getOverleafState"] },
    (state) => state && { ...state, ...credentials },
  );
}

export const mutSaveOverleafToken = mutations.define({
  id: "overleaf/token-save",
  mutate: (ws: Workspace, token: string) => ws.call("overleaf.setToken", null, { token }),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => {
      showCredentials(ws, saved);
      void ws.queryClient.resetQueries({ queryKey: [...ws.workspaceScope(), "getOverleafStatus"] });
    });
  },
  describe: "save the Overleaf token",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutDeleteOverleafToken = mutations.define({
  id: "overleaf/token-delete",
  mutate: (ws: Workspace) => ws.call("overleaf.deleteToken", null, null),
  optimistic({ helpers, args: [ws], onSuccess }) {
    helpers(ws.queryClient).objSet(ws.queries.getOverleafSettingsQuery(), ["hasToken"], false);
    onSuccess((saved) => showCredentials(ws, saved));
  },
  describe: "remove the Overleaf token",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSaveOverleafSession = mutations.define({
  id: "overleaf/session-save",
  mutate: (ws: Workspace, session: string, host: string | null) => ws.call("overleaf.setSession", null, { session, host: host ?? undefined }),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => showCredentials(ws, saved));
  },
  describe: "save the Overleaf session",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutImportOverleafSession = mutations.define({
  id: "overleaf/session-import",
  mutate: (ws: Workspace, host: string | null) => ws.call("overleaf.importSession", null, { host: host ?? undefined }),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess(({ hasSession }) => showCredentials(ws, { hasSession }));
  },
  describe: "read the Overleaf session from a browser",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutDeleteOverleafSession = mutations.define({
  id: "overleaf/session-delete",
  mutate: (ws: Workspace) => ws.call("overleaf.deleteSession", null, null),
  optimistic({ helpers, args: [ws], onSuccess }) {
    helpers(ws.queryClient).objSet(ws.queries.getOverleafSettingsQuery(), ["hasSession"], false);
    onSuccess((saved) => showCredentials(ws, saved));
  },
  describe: "remove the Overleaf session",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutLinkOverleaf = mutations.define({
  id: "overleaf/link",
  mutate: (ws: Workspace, projectId: string, path: string, project: string, sessionId: string | null) =>
    ws.call("overleaf.linkProject", { id: projectId }, { path, project, sessionId: sessionId ?? undefined }),
  optimistic({ args: [ws, projectId, path, , sessionId], onSuccess }) {
    const options = ws.queries.getOverleafStateQuery(projectId, path, { sessionId: sessionId ?? undefined });
    onSuccess((state) => ws.setScopedQueryData(options.queryKey, state));
  },
  key: ({ args: [ws, projectId, path] }) => [ws.identity, "overleaf", projectId, path],
  describe: "link the Overleaf project",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutUnlinkOverleaf = mutations.define({
  id: "overleaf/unlink",
  mutate: (ws: Workspace, projectId: string, path: string, sessionId: string | null) =>
    ws.call("overleaf.unlink", { id: projectId }, { path, sessionId: sessionId || null }),
  optimistic({ helpers, args: [ws, projectId, path, sessionId], onSuccess }) {
    const options = ws.queries.getOverleafStateQuery(projectId, path, { sessionId: sessionId ?? undefined });
    helpers(ws.queryClient).objSet(options, ["link"], null);
    onSuccess((state) => ws.setScopedQueryData(options.queryKey, state));
  },
  key: ({ args: [ws, projectId, path] }) => [ws.identity, "overleaf", projectId, path],
  describe: "unlink the Overleaf project",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutSyncOverleaf = mutations.define({
  id: "overleaf/sync",
  mutate: (ws: Workspace, projectId: string, path: string, sessionId: string | null, resolve: Record<string, OverleafResolution> | null) =>
    ws.call("overleaf.sync", { id: projectId }, { path, sessionId: sessionId ?? undefined, resolve: resolve ?? undefined }),
  optimistic({ args: [ws, projectId, path, sessionId], onSuccess }) {
    const options = ws.queries.getOverleafStatusQuery(projectId, path, { sessionId: sessionId ?? undefined });
    onSuccess(() => ws.setScopedQueryData(options.queryKey, { remoteChanged: false }));
  },
  key: ({ args: [ws, projectId, path] }) => [ws.identity, "overleaf", projectId, path],
  describe: "sync with Overleaf",
  describeResult: null,
  refetchOnSuccess: false,
});
