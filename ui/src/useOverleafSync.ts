import { useWorkspace } from "./workspace";

import { useQuery } from "@tanstack/react-query";

import { useCallback, useMemo, useEffect, useRef, useState } from "react";
import type { OverleafResolution } from "./api";
import type { OverleafLinkView, OverleafLiveStatus, OverleafSynced } from "./api.gen";
import { mutImportOverleafSession, mutLinkOverleaf, mutSaveOverleafSession, mutSaveOverleafToken, mutSyncOverleaf, mutUnlinkOverleaf } from "./queries/overleaf";

const POLL_MS = 30_000;

const LIVE_HEARTBEAT_MS = 30_000;

const LIVE_FILE_SYNC_MS = 5 * 60_000;

export interface OverleafSync {
  hasToken: boolean;
  hasSession: boolean;
  live: OverleafLiveStatus | null;
  retryLive: () => void;
  link: OverleafLinkView | null;
  loaded: boolean;
  syncing: boolean;
  last: OverleafSynced | null;
  error: string | null;
  blocked: boolean;
  staleOnDisk: boolean;
  reloaded: () => void;
  uploadUrl: string;
  saveToken: (token: string) => Promise<void>;
  saveSession: (session: string) => Promise<void>;
  importSession: () => Promise<string>;
  linkProject: (project: string) => Promise<void>;
  unlink: () => Promise<void>;
  sync: (resolve?: Record<string, OverleafResolution>) => void;
}

export function useOverleafSync({
  projectId,
  filePath,
  sessionId,
  enabled,
  autoRun = true,
  onManualAction,
  savedSource,
  dirty,
  onPulled,
}: {
  projectId: string;
  filePath: string;
  sessionId?: string;
  enabled: boolean;
  autoRun?: boolean;
  onManualAction?: () => void;
  savedSource: string;
  dirty: boolean;
  onPulled: (paths: string[]) => void;
}): OverleafSync {
  const workspace = useWorkspace();
  const { getOverleafStateQuery, getOverleafStatusQuery } = workspace.queries;
  const { queryClient } = workspace;
  const { startOverleafLive, stopOverleafLive, overleafUploadUrl } = workspace.api;
  const { onOverleafEvent } = workspace.events;

  const options = useMemo(() => getOverleafStateQuery(projectId, filePath, { sessionId }), [getOverleafStateQuery, projectId, filePath, sessionId]);
  const stateQuery = useQuery({ ...options, enabled, subscribed: enabled });
  const hasToken = stateQuery.data?.hasToken ?? false;
  const hasSession = stateQuery.data?.hasSession ?? false;
  const link = stateQuery.data?.link ?? null;
  const loaded = !stateQuery.isPending;
  const [live, setLive] = useState<OverleafLiveStatus | null>(null);
  const [liveAttempt, setLiveAttempt] = useState(0);
  const [syncing, setSyncing] = useState(false);
  const [last, setLast] = useState<OverleafSynced | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [staleOnDisk, setStaleOnDisk] = useState(false);

  useEffect(() => {
    setLast(null);
    setLiveAttempt(0);
    agreed.current = false;
    setError(null);
    setStaleOnDisk(false);
    failedRef.current = false;
  }, [enabled, projectId, filePath, sessionId]);

  useEffect(() => {
    setStaleOnDisk(false);
  }, [savedSource]);

  // Same StrictMode reasoning as useLatexCompile's compilingRef: a guard held
  // in state would let two syncs clone and commit over each other.
  const syncingRef = useRef(false);
  const pulledRef = useRef(onPulled);
  pulledRef.current = onPulled;
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  // A sync that fails leaves Overleaf's head unrecorded, so the poll would see
  // "changed" forever and clone every thirty seconds. Wait for the user.
  const failedRef = useRef(false);

  const sync = useCallback(
    (resolve?: Record<string, OverleafResolution>) => {
      if (!hasToken || !link || syncingRef.current || dirtyRef.current) return false;
      syncingRef.current = true;
      setSyncing(true);
      setError(null);
      mutSyncOverleaf.runAsHeadlessPromise(workspace, projectId, filePath, sessionId ?? null, resolve ?? null, {})
        .then((result) => {
          failedRef.current = false;
          setLast(result);
          if (!result.pulled.includes(filePath)) return;
          if (dirtyRef.current) setStaleOnDisk(true);
          else pulledRef.current(result.pulled);
        })
        .catch((e: unknown) => {
          failedRef.current = true;
          setLast(null);
          setError(e instanceof Error ? e.message : String(e));
        })
        .finally(() => {
          syncingRef.current = false;
          setSyncing(false);
        });
      return true;
    },
    [workspace, projectId, filePath, sessionId, hasToken, link],
  );

  const syncedMarker = useRef<string | null>(null);
  // While the live channel is up, saves travel over it and a clone per save
  // would only ask the git bridge to rate-limit us; the sync stays manual,
  // and stays so through a reconnect — a clone per network blip is the same
  // waste. Only a channel that is down hands the git sync back its polling.
  const liveActive = live?.state === "live";
  useEffect(() => {
    if (!enabled || !autoRun || !loaded || !hasToken || !link || dirty || liveActive) return;
    const marker = `${filePath}:${link.projectId}:${savedSource}`;
    if (syncedMarker.current === marker) return;
    if (sync()) syncedMarker.current = marker;
  }, [enabled, autoRun, loaded, hasToken, link, filePath, savedSource, dirty, syncing, sync, liveActive]);

  const agreed = useRef(false);
  if (!syncing && !!last && last.conflicts.length === 0 && !error) agreed.current = true;
  const liveReady = enabled && loaded && !!link && hasToken && hasSession && agreed.current;
  const liveKey = useRef<string | null>(null);
  // A start and the stop of the session before it share a key, so each waits
  // for the other: a stop landing second would kill the session it did not
  // mean, a start landing second would open one nothing stops.
  const settling = useRef<Promise<unknown>>(Promise.resolve());
  // A channel Overleaf refused is not asked for again until the user says so —
  // each heartbeat would otherwise be a new handshake with a bad cookie. The
  // say-so is spent on the one ask it triggers.
  const refusedRef = useRef(false);
  refusedRef.current = live?.state === "stopped" && live.error != null;
  const retryRef = useRef(false);
  useEffect(() => {
    if (!liveReady) return undefined;
    let cancelled = false;
    const ask = () => {
      const retry = retryRef.current;
      retryRef.current = false;
      if (!retry && refusedRef.current) return;
      settling.current = settling.current.then(() => {
        if (cancelled) return undefined;
        return startOverleafLive(projectId, filePath, { sessionId, retry })
          .then((result) => {
            if (cancelled) return;
            if (liveKey.current === null || result.status?.state === "stopped") {
              setLive(result.status ?? null);
            }
            liveKey.current = result.key;
          })
          .catch((e: unknown) => {
            if (cancelled) return;
            setLive({
              state: "stopped",
              error: e instanceof Error ? e.message : String(e),
              needsSession: false,
              note: null,
            });
          });
      });
    };
    ask();
    const timer = setInterval(ask, LIVE_HEARTBEAT_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
      liveKey.current = null;
      setLive(null);
      settling.current = settling.current
        .then(() => stopOverleafLive(projectId, filePath, { sessionId }))
        .catch(() => undefined);
    };
  }, [liveReady, liveAttempt, projectId, filePath, sessionId, startOverleafLive, stopOverleafLive]);

  useEffect(() => {
    return onOverleafEvent((ev) => {
      if (ev.key !== liveKey.current) return;
      if (ev.type === "live") {
        setLive(ev.status);
        return;
      }
      if (!ev.paths.includes(filePath)) return;
      if (dirtyRef.current) setStaleOnDisk(true);
      else pulledRef.current(ev.paths);
    });
  }, [filePath, onOverleafEvent]);

  useEffect(() => {
    if (!enabled || !autoRun || !loaded || !hasToken || !link || dirty || liveActive) return undefined;
    const timer = setInterval(() => {
      if (syncingRef.current || failedRef.current) return;
      queryClient.query({ ...getOverleafStatusQuery(projectId, filePath, { sessionId }), staleTime: 0 })
        .then((status) => {
          if (status.remoteChanged) sync();
        })
        .catch((e: unknown) => {
          failedRef.current = true;
          setError(e instanceof Error ? e.message : String(e));
        });
    }, POLL_MS);
    return () => clearInterval(timer);
  }, [enabled, autoRun, loaded, hasToken, link, dirty, projectId, filePath, sessionId, sync, liveActive, queryClient, getOverleafStatusQuery]);

  useEffect(() => {
    if (!enabled || !autoRun || !loaded || !hasToken || !link || !liveActive) return undefined;
    const timer = setInterval(sync, LIVE_FILE_SYNC_MS);
    return () => clearInterval(timer);
  }, [enabled, autoRun, loaded, hasToken, link, liveActive, sync]);

  return {
    hasToken,
    hasSession,
    live,
    retryLive: () => {
      retryRef.current = true;
      setLiveAttempt((n) => n + 1);
    },
    link,
    loaded,
    syncing,
    last,
    error: error ?? stateQuery.error?.message ?? null,
    blocked: dirty,
    staleOnDisk,
    reloaded: () => setStaleOnDisk(false),
    uploadUrl: overleafUploadUrl(projectId, filePath, { sessionId }),
    saveToken: async (token: string) => {
      await mutSaveOverleafToken.runAsHeadlessPromise(workspace, token, {});
      syncedMarker.current = null;
      failedRef.current = false;
      setError(null);
    },
    saveSession: async (session: string) => {
      await mutSaveOverleafSession.runAsHeadlessPromise(workspace, session, link?.host ?? null, {});
      retryRef.current = true;
      setLiveAttempt((n) => n + 1);
    },
    importSession: async () => {
      const result = await mutImportOverleafSession.runAsHeadlessPromise(workspace, link?.host ?? null, {});
      retryRef.current = true;
      setLiveAttempt((n) => n + 1);
      return result.source;
    },
    linkProject: async (project: string) => {
      setLast(null);
      setLive(null);
      agreed.current = false;
      syncedMarker.current = null;
      await mutLinkOverleaf.runAsHeadlessPromise(workspace, projectId, filePath, project, sessionId ?? null, {});
      onManualAction?.();
    },
    unlink: async () => {
      await mutUnlinkOverleaf.runAsHeadlessPromise(workspace, projectId, filePath, sessionId ?? null, {});
      syncedMarker.current = null;
      failedRef.current = false;
      setLast(null);
      setError(null);
    },
    sync: (resolve?: Record<string, OverleafResolution>) => {
      failedRef.current = false;
      if (sync(resolve)) {
        syncedMarker.current = `${filePath}:${link?.projectId}:${savedSource}`;
        onManualAction?.();
      }
    },
  };
}
