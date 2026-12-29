import { QueryClient, type QueryFilters, type QueryKey, type DataTag } from "@tanstack/react-query";

import { apiPrefix, type RuntimeInfo } from "./api.gen";
import { requestOverSocket, type SocketUpload } from "./eventSocket";
import { m } from "@/paraglide/messages.js";

export class ConnectionLostError extends Error {}

export const isUnreachable = ({ status }: { status: number }) => [502, 504].includes(status);

export const createQueryClient = () =>
  new QueryClient({
    defaultOptions: {
      queries: {
        staleTime: 30_000,
        gcTime: 3_600_000,
        retry: false,
        networkMode: "always",
        refetchOnReconnect: true,
      },
      mutations: { retry: false, networkMode: "always" },
    },
  });

export function createWorkspaceClient(queryClient: QueryClient, identity: string, basePath = "") {
  const scope = ["workspace", identity] as const;
  const lifetime = new AbortController();
  const listeners = new Set<() => void>();
  const deletedSessionIds = new Set<string>();
  const workspaceScope = () => scope;
  const workspaceKey = (family: string, ...args: readonly unknown[]) =>
    [...scope, family, ...args] as const;
  const isCurrentScope = (key: readonly unknown[]) =>
    !lifetime.signal.aborted && key[1] === identity;

  function url(path: string): string {
    if (/^(https?:)?\/\//i.test(path)) {
      const target = new URL(path, location.href);
      if (target.origin !== location.origin) return path;
      path = target.pathname + target.search + target.hash;
    }
    if (path.startsWith("/_orx/workspaces/")) {
      if (basePath && path.startsWith(`${basePath}/`)) return path;
      throw new Error("Resource belongs to another workspace");
    }
    return path.startsWith(apiPrefix) || path.startsWith("/_orx/")
      ? `${basePath}${path}`
      : path;
  }

  async function connected<T>(asked: AbortSignal | null | undefined, send: (signal: AbortSignal) => Promise<T>) {
    lifetime.signal.throwIfAborted();
    const signal = asked ? AbortSignal.any([asked, lifetime.signal]) : lifetime.signal;
    try {
      return await send(signal);
    } catch (error) {
      // Browsers report a dropped connection as a bare TypeError ("Load failed", "Failed to fetch").
      if (error instanceof TypeError && !signal.aborted) throw new ConnectionLostError(m.request_connection_lost(), { cause: error });
      throw error;
    }
  }

  const request = (path: string, init: RequestInit = {}) => connected(init.signal, async (signal) => {
    const target = url(path);
    const { body = null, keepalive } = init;
    if (isSentToMachine(target) && !keepalive && (body === null || typeof body === "string")) {
      const response = await requestOverSocket(target, { ...init, body, signal });
      if (response) return response;
    }
    return fetch(target, { ...init, signal });
  });

  const download = <T>(path: string, init: RequestInit, read: (response: Response) => Promise<T>) =>
    connected(init.signal, async (signal) => read(await fetch(url(path), { ...init, signal })));

  const uploadToMachine = (path: string, init: RequestInit, upload: SocketUpload) => connected(init.signal, async (signal) => {
    const target = url(path);
    return isOnMachine(target) ? requestOverSocket(target, { ...init, body: null, signal }, { upload }) : null;
  });

  const isOnMachine = (target: string) => basePath !== "" && target.startsWith(`${basePath}/`);

  const isMachinePage = () => queryClient.getQueryData<RuntimeInfo>(workspaceKey("getRuntime"))?.kind === "ssh";

  const isSentToMachine = (target: string) => isOnMachine(target) || (target.startsWith(apiPrefix) && isMachinePage());

  async function pictureAddress(src: string, signal: AbortSignal) {
    const response = await requestOverSocket(src, { signal: AbortSignal.any([signal, lifetime.signal]) }, { keep: true });
    if (!response) return src;
    const answer = await response.text();
    if (isUnreachable(response)) throw new ConnectionLostError(answer);
    return response.ok ? answer + new URL(src, location.href).hash : null;
  }

  function socketUrl(path: string) {
    const target = new URL(url(path), location.href);
    target.protocol = target.protocol === "https:" ? "wss:" : "ws:";
    return target;
  }

  async function cancelAndRemove(filters: QueryFilters) {
    await queryClient.cancelQueries(filters, { revert: false });
    queryClient.removeQueries(filters);
  }

  function setScopedQueryData<T>(key: DataTag<QueryKey, T, unknown>, updater: T | undefined | ((previous: T | undefined) => T | undefined)) {
    return isCurrentScope(key) ? queryClient.setQueryData<T, typeof key, T>(key, updater) : undefined;
  }

  function replaceWorkspace() {
    lifetime.abort();
    void cancelAndRemove({ queryKey: scope });
    deletedSessionIds.clear();
    listeners.forEach((listener) => listener());
  }

  const subscribeReplacement = (listener: () => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };

  return {
    identity,
    basePath,
    storageScope: url(apiPrefix),
    queryClient,
    workspaceScope,
    workspaceKey,
    isCurrentScope,
    deletedSessionIds,
    url,
    request,
    download,
    uploadToMachine,
    isOnMachine,
    pictureAddress,
    socketUrl,
    cancelAndRemove,
    setScopedQueryData,
    replaceWorkspace,
    subscribeReplacement,
  };
}

export type WorkspaceClient = ReturnType<typeof createWorkspaceClient>;
