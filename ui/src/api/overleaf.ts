import { routePath } from "./apiPath";
import type { OverleafResolution } from "./api";
import type { WorkspaceClient } from "./client";
import type { Requests } from "./requests";
import { checkoutQuery } from "./files";

export function createOverleafApi({ url }: WorkspaceClient, { call }: Requests) {
  const overleafUploadUrl = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    url(
      `${routePath("projects.file.overleaf.upload", { id: projectId })}?${checkoutQuery(opts, new URLSearchParams({ path }))}`,
    );

  const getOverleafSettings = (signal?: AbortSignal) =>
    call("overleaf.settings", null, null, signal);

  const saveOverleafToken = (token: string) =>
    call("overleaf.setToken", null, { token });

  const deleteOverleafToken = () =>
    call("overleaf.deleteToken", null, null);

  const saveOverleafSession = (session: string, opts: { host?: string } = {}) =>
    call("overleaf.setSession", null, { session, host: opts.host });

  const deleteOverleafSession = () =>
    call("overleaf.deleteSession", null, null);

  const importOverleafSession = (opts: { host?: string } = {}) =>
    call("overleaf.importSession", null, { host: opts.host });

  const startOverleafLive = (
    projectId: string,
    path: string,
    opts: { sessionId?: string; retry?: boolean } = {},
  ) =>
    call("overleaf.startLive", { id: projectId }, { path, sessionId: opts.sessionId, retry: opts.retry });

  const stopOverleafLive = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
  ) =>
    call("overleaf.stopLive", { id: projectId }, { path, sessionId: opts.sessionId || null });

  const getOverleafState = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
    signal?: AbortSignal,
  ) => call("overleaf.link", { id: projectId }, { path, sessionId: opts.sessionId || null }, signal);

  const linkOverleaf = (
    projectId: string,
    path: string,
    opts: { project: string; sessionId?: string },
  ) =>
    call("overleaf.linkProject", { id: projectId }, { path, project: opts.project, sessionId: opts.sessionId });

  const unlinkOverleaf = (projectId: string, path: string, opts: { sessionId?: string } = {}) =>
    call("overleaf.unlink", { id: projectId }, { path, sessionId: opts.sessionId || null });

  const syncOverleaf = (
    projectId: string,
    path: string,
    opts: { sessionId?: string; resolve?: Record<string, OverleafResolution> } = {},
  ) =>
    call("overleaf.sync", { id: projectId }, { path, sessionId: opts.sessionId, resolve: opts.resolve });

  const getOverleafStatus = (
    projectId: string,
    path: string,
    opts: { sessionId?: string } = {},
    signal?: AbortSignal,
  ) =>
    call("overleaf.status", { id: projectId }, { path, sessionId: opts.sessionId || null }, signal);

  return {
    overleafUploadUrl,
    getOverleafSettings,
    saveOverleafToken,
    deleteOverleafToken,
    saveOverleafSession,
    deleteOverleafSession,
    importOverleafSession,
    startOverleafLive,
    stopOverleafLive,
    getOverleafState,
    linkOverleaf,
    unlinkOverleaf,
    syncOverleaf,
    getOverleafStatus,
  };
}
