import { routePath } from "./apiPath";
import type { RemoteInstallPathsInfo, RestartReq } from "./api.gen";
import type { RemoteStopPreview } from "./api";
import type { WorkspaceClient } from "./client";
import type { Requests } from "./requests";
import type { WorkspaceInvalidation } from "@/queries/invalidation";

export function createRemoteApi({ request: fetch }: WorkspaceClient, { read, json, writeJson, call }: Requests, { invalidateRemote }: WorkspaceInvalidation) {
  const listRemoteHosts = (signal?: AbortSignal) =>
    call("remote.hosts", null, null, signal).then((r) => r.hosts);

  const addRemoteHost = (command: string, keepMatched: boolean) =>
    call("remote.addHost", null, { command, keepMatched }).then((r) => r.host);

  const updateRemoteHost = (host: string, command: string) => call("remote.updateHost", { host }, { command });

  const removeRemoteHost = (host: string) => call("remote.removeHost", { host }, null);

  const getRuntime = (signal?: AbortSignal) => fetch(routePath("_orx.runtime", null), { signal }).then((r) => json(r, "_orx.runtime"));

  const listRemoteSessions = (signal?: AbortSignal) =>
    call("remote.sessions", null, null, signal).then((r) => r.sessions);

  const createRemoteSession = (
    host: string,
    uiPreferences: { theme: string | null; locale: string | null },
  ) => call("remote.createSession", null, { host, uiPreferences });

  const reconnectRemoteSession = (id: string) => call("remote.reconnect", { id }, null);

  const disconnectRemoteSession = (id: string) => call("remote.disconnect", { id }, null);

  const changeRemote = <K extends "_orx.install" | "_orx.reconnect" | "_orx.update" | "_orx.disconnect" | "_orx.start-host">(route: K, body?: unknown) =>
    writeJson("POST", routePath(route, null), body, invalidateRemote).then((r) => json(r, route));

  const installRemoteSession = (paths: RemoteInstallPathsInfo) => changeRemote("_orx.install", paths);

  const reconnectCurrentRemote = () => changeRemote("_orx.reconnect");

  const updateCurrentRemote = (stop: RestartReq) => changeRemote("_orx.update", stop);

  const disconnectCurrentRemote = () => changeRemote("_orx.disconnect");

  const startCurrentRemoteHost = () => changeRemote("_orx.start-host");

  const getRemoteStopPreview = () => fetch(routePath("_orx.stop-host", null)).then((r) => json(r, "_orx.stop-host"));

  const stopCurrentRemoteHost = (preview: RemoteStopPreview) =>
    writeJson("POST", routePath("_orx.stop-host", null), {
      expectedInstanceId: preview.instanceId,
      expectedPreview: {
        activeTurnCount: preview.activeTurnCount,
        queuedMessageCount: preview.queuedMessageCount,
        pendingPermissionCount: preview.pendingPermissionCount,
        activeRunCount: preview.activeRunCount,
        attachmentCount: preview.attachmentCount,
      },
    }, invalidateRemote).then(read);

  return {
    listRemoteHosts,
    addRemoteHost,
    updateRemoteHost,
    removeRemoteHost,
    getRuntime,
    listRemoteSessions,
    createRemoteSession,
    reconnectRemoteSession,
    disconnectRemoteSession,
    installRemoteSession,
    reconnectCurrentRemote,
    updateCurrentRemote,
    disconnectCurrentRemote,
    startCurrentRemoteHost,
    getRemoteStopPreview,
    stopCurrentRemoteHost,
  };
}
