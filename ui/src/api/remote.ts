import { routePath } from "./apiPath";
import type { RemoteInstallPathsInfo, RestartReq } from "./api.gen";
import type { RemoteStopPreview } from "./api";
import type { WorkspaceClient } from "./client";
import type { Requests } from "./requests";
import type { WorkspaceInvalidation } from "@/queries/invalidation";

export function createRemoteApi({ request: fetch }: WorkspaceClient, { read, json, writeJson }: Requests, { invalidateRemote }: WorkspaceInvalidation) {

  const getRuntime = (signal?: AbortSignal) => fetch(routePath("_orx.runtime", null), { signal }).then((r) => json(r, "_orx.runtime"));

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
    getRuntime,
    installRemoteSession,
    reconnectCurrentRemote,
    updateCurrentRemote,
    disconnectCurrentRemote,
    startCurrentRemoteHost,
    getRemoteStopPreview,
    stopCurrentRemoteHost,
  };
}
