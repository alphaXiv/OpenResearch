import type { WorkspaceClient } from "./queries/client";
import { useEffect, useRef } from "react";

import type {
  ChatMessage,
  ChatReport,
  ChatSession,
  ReplySuggestions,
  ContextUsage,
  Experiment,
  HarnessId,
  OverleafLiveStatus,
  Project,
  EngineHost,
  QueuedMessage,
  Run,
  SidebarCard,
  SidebarChatTotals,
  UpdateStatus,
} from "./api";
import type { RunMonitorEvent } from "./runMonitor/types";
import type { SettingsSection } from "./workspaceState";

export interface RunLogEvent {
  generation?: string;
  runId: string;
  dataBase64: string;
  offset: number;
}

type LogListener = (ev: RunLogEvent) => void;

type HostListener = (host: EngineHost) => void;
export type ChatEvent =
  | { type: "runsChanged" }
  | { type: "session"; session: ChatSession }
  | { type: "sessionDeleted"; sessionId: string }
  | { type: "sidebar"; cards: SidebarCard[]; totals: SidebarChatTotals }
  | { type: "message"; sessionId: string; message: ChatMessage }
  | { type: "busy"; sessionId: string; busy: boolean }
  | { type: "background"; sessionId: string }
  | { type: "usage"; sessionId: string; usage: ContextUsage | null }
  | { type: "queued"; sessionId: string; items: QueuedMessage[] }
  | { type: "branch"; sessionId: string; activeLeafId: string | null }
  | { type: "report"; sessionId: string; report: ChatReport | null }
  | { type: "suggestions"; sessionId: string; suggestions: ReplySuggestions | null }
  | { type: "swarmUpdated"; swarmId: string; sessionId: string; projectId: string; status: string }
  | { type: "reconnected" };

type ChatListener = (ev: ChatEvent) => void;

export interface HarnessAuthEvent {
  harness: HarnessId | "*";
  authState: string;
}

type HarnessAuthListener = (ev: HarnessAuthEvent) => void;

type HarnessCatalogListener = () => void;

export type DataDirMoveEvent =
  | { type: "progress"; phase: string; copiedBytes: number; totalBytes: number }
  | { type: "done"; path: string; oldPathLeft?: string }
  | { type: "error"; error: string };

type DataDirMoveListener = (ev: DataDirMoveEvent) => void;

export type OverleafEvent =
  | { type: "live"; key: string; status: OverleafLiveStatus }
  | { type: "pulled"; key: string; paths: string[] };

type OverleafListener = (ev: OverleafEvent) => void;

type UpdateStatusListener = (status: UpdateStatus) => void;
type ConnectionListener = () => void;

export interface OrxEventHandlers {
  onRun: (run: Run) => void;
  onRunLog?: (event: RunLogEvent) => void;
  onRunMonitor?: (event: RunMonitorEvent) => void;
  onExperiment?: (experiment: Experiment) => void;
  onProject?: (project: Project) => void;
  onReconnect?: () => void;
  onArtifacts?: (projectId: string) => void;
  onUsageChanged?: () => void;
}

type EntityObservers = Pick<OrxEventHandlers, "onRun" | "onRunLog" | "onReconnect">;

export function createEvents(client: WorkspaceClient) {
  const { url } = client;

  let pending: string | null = null;
  const listeners = new Set<() => void>();

  function requestHostConnect(host: string) {
    pending = host;
    listeners.forEach((fn) => fn());
  }

  const pendingHostConnect = () => pending;

  function takeHostConnect(): string | null {
    const host = pending;
    pending = null;
    return host;
  }

  function onHostConnectRequest(fn: () => void): () => void {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  }

  let settingsViewPending: SettingsSection | null = null;
  const settingsViewListeners = new Set<() => void>();

  function requestSettingsView(section: SettingsSection) {
    settingsViewPending = section;
    settingsViewListeners.forEach((fn) => fn());
  }

  function takeSettingsView(): SettingsSection | null {
    const pending = settingsViewPending;
    settingsViewPending = null;
    return pending;
  }

  function onSettingsViewRequest(fn: () => void): () => void {
    settingsViewListeners.add(fn);
    return () => {
      settingsViewListeners.delete(fn);
    };
  }

  const requestComputeView = () => requestSettingsView("compute");

  const hostListeners = new Set<HostListener>();

  function onEngineHost(fn: HostListener): () => void {
    hostListeners.add(fn);
    return () => { hostListeners.delete(fn); };
  }

  const logListeners = new Map<string, Set<LogListener>>();

  function onRunLog(runId: string, fn: LogListener): () => void {
    let set = logListeners.get(runId);
    if (!set) {
      set = new Set();
      logListeners.set(runId, set);
    }
    set.add(fn);
    return () => {
      set.delete(fn);
      if (set.size === 0) logListeners.delete(runId);
    };
  }

  function emitRunLog(ev: RunLogEvent) {
    logListeners.get(ev.runId)?.forEach((fn) => fn(ev));
  }
  const chatListeners = new Set<ChatListener>();

  function onChatEvent(fn: ChatListener): () => void {
    chatListeners.add(fn);
    return () => {
      chatListeners.delete(fn);
    };
  }

  function emitChat(ev: ChatEvent) {
    chatListeners.forEach((fn) => fn(ev));
  }

  const projectActivityListeners = new Set<() => void>();

  function onProjectActivityEvent(fn: () => void): () => void {
    projectActivityListeners.add(fn);
    return () => {
      projectActivityListeners.delete(fn);
    };
  }

  function emitProjectActivityEvent() {
    projectActivityListeners.forEach((fn) => fn());
  }
  const harnessAuthListeners = new Set<HarnessAuthListener>();

  function onHarnessAuth(fn: HarnessAuthListener): () => void {
    harnessAuthListeners.add(fn);
    return () => {
      harnessAuthListeners.delete(fn);
    };
  }
  const harnessCatalogListeners = new Set<HarnessCatalogListener>();

  function onHarnessCatalog(fn: HarnessCatalogListener): () => void {
    harnessCatalogListeners.add(fn);
    return () => {
      harnessCatalogListeners.delete(fn);
    };
  }

  function emitHarnessCatalog() {
    harnessCatalogListeners.forEach((fn) => fn());
  }

  function emitHarnessAuth(ev: HarnessAuthEvent) {
    harnessAuthListeners.forEach((fn) => fn(ev));
  }
  const dataDirMoveListeners = new Set<DataDirMoveListener>();

  function onDataDirMove(fn: DataDirMoveListener): () => void {
    dataDirMoveListeners.add(fn);
    return () => {
      dataDirMoveListeners.delete(fn);
    };
  }

  function emitDataDirMove(ev: DataDirMoveEvent) {
    dataDirMoveListeners.forEach((fn) => fn(ev));
  }
  const overleafListeners = new Set<OverleafListener>();

  function onOverleafEvent(fn: OverleafListener): () => void {
    overleafListeners.add(fn);
    return () => {
      overleafListeners.delete(fn);
    };
  }

  function emitOverleaf(ev: OverleafEvent) {
    overleafListeners.forEach((fn) => fn(ev));
  }
  const updateStatusListeners = new Set<UpdateStatusListener>();

  function onUpdateStatus(fn: UpdateStatusListener): () => void {
    updateStatusListeners.add(fn);
    return () => {
      updateStatusListeners.delete(fn);
    };
  }

  function emitUpdateStatus(status: UpdateStatus) {
    updateStatusListeners.forEach((fn) => fn(status));
  }

  let connected = true;
  const connectionListeners = new Set<ConnectionListener>();

  function onConnectionChange(fn: ConnectionListener): () => void {
    connectionListeners.add(fn);
    return () => {
      connectionListeners.delete(fn);
    };
  }

  function isConnected(): boolean {
    return connected;
  }

  function setConnected(next: boolean) {
    if (next === connected) return;
    connected = next;
    connectionListeners.forEach((fn) => fn());
  }

  // Chrome and Safari re-try a dropped stream after ~3s, so an outage is only
  // distinguishable from a blip once a couple of those attempts have failed; the
  // manual reopen below keeps to that same cadence.
  const OFFLINE_AFTER_MS = 8_000;
  const REOPEN_AFTER_MS = 3_000;

  function useOrxEventStream(handlers: OrxEventHandlers) {
    const ref = useRef(handlers);
    ref.current = handlers;
    const hasOpened = useRef(false);
    useEffect(() => {
      let source: EventSource | null = null;
      let stopped = false;
      let offlineTimer: number | undefined;
      let reopenTimer: number | undefined;
      let needsRepair = false;

      const connect = () => {
        source?.close();
        const es = new EventSource(url("/api/events"));
        source = es;
        es.onerror = () => {
          if (stopped) return;
          needsRepair = true;
          offlineTimer ??= window.setTimeout(() => setConnected(false), OFFLINE_AFTER_MS);
          // CLOSED is the browser giving up for good, which it does for any
          // non-SSE response — including the 500 the dev proxy returns while the
          // backend restarts. Nothing reopens the stream after that but us.
          if (es.readyState === EventSource.CLOSED && reopenTimer === undefined) {
            reopenTimer = window.setTimeout(() => {
              reopenTimer = undefined;
              connect();
            }, REOPEN_AFTER_MS);
          }
        };
        es.onopen = () => {
          if (stopped) return;
          window.clearTimeout(offlineTimer);
          offlineTimer = undefined;
          setConnected(true);
          if (needsRepair || hasOpened.current) {
            ref.current.onReconnect?.();
            emitChat({ type: "reconnected" });
            emitProjectActivityEvent();
            if (needsRepair) emitHarnessAuth({ harness: "*", authState: "unknown" });
          } else {
            ref.current.onReconnect?.();
          }
          hasOpened.current = true;
          needsRepair = true;
        };
        const parse = <T>(e: MessageEvent): T | null => {
          try {
            return JSON.parse(e.data as string) as T;
          } catch {
            return null;
          }
        };
        es.addEventListener("resync.required", () => {
          ref.current.onReconnect?.();
          emitChat({ type: "reconnected" });
          emitProjectActivityEvent();
        });
        es.addEventListener("run.updated", (e) => {
          const d = parse<{ run: Run }>(e);
          if (d?.run) {
            emitProjectActivityEvent();
            ref.current.onRun(d.run);
          }
        });
        es.addEventListener("run.monitor", (e) => {
          const d = parse<RunMonitorEvent>(e);
          if (d?.runId) ref.current.onRunMonitor?.(d);
        });
        es.addEventListener("experiment.updated", (e) => {
          const d = parse<{ experiment: Experiment }>(e);
          if (d?.experiment) {
            emitProjectActivityEvent();
            ref.current.onExperiment?.(d.experiment);
          }
        });
        es.addEventListener("project.updated", (e) => {
          const d = parse<{ project: Project }>(e);
          if (d?.project) {
            emitProjectActivityEvent();
            ref.current.onProject?.(d.project);
          }
        });
        es.addEventListener("files.updated", (e) => {
          const d = parse<{ projectId: string }>(e);
          if (d?.projectId) ref.current.onArtifacts?.(d.projectId);
        });
        es.addEventListener("run.log", (e) => {
          const d = parse<RunLogEvent>(e);
          if (d?.runId) {
            emitRunLog(d);
            emitEntity.onRunLog(d);
          }
        });
        es.addEventListener("host.updated", (e) => {
          const host = parse<EngineHost>(e);
          if (host?.alias) hostListeners.forEach((fn) => fn(host));
        });
        es.addEventListener("chat.runs", () => emitChat({ type: "runsChanged" }));
        es.addEventListener("chat.session", (e) => {
          const d = parse<{ session: ChatSession }>(e);
          if (d?.session) {
            emitProjectActivityEvent();
            emitChat({ type: "session", session: d.session });
          }
        });
        es.addEventListener("chat.sidebar", (e) => {
          const d = parse<{ cards: SidebarCard[]; totals?: SidebarChatTotals }>(e);
          if (Array.isArray(d?.cards) && d.totals) emitChat({ type: "sidebar", cards: d.cards, totals: d.totals });
        });
        es.addEventListener("chat.session.deleted", (e) => {
          const d = parse<{ sessionId: string }>(e);
          if (d?.sessionId) {
            emitProjectActivityEvent();
            emitChat({ type: "sessionDeleted", sessionId: d.sessionId });
          }
        });
        es.addEventListener("chat.message", (e) => {
          const d = parse<{ sessionId: string; message: ChatMessage }>(e);
          if (d?.message) {
            emitProjectActivityEvent();
            emitChat({ type: "message", sessionId: d.sessionId, message: d.message });
          }
        });
        es.addEventListener("chat.busy", (e) => {
          const d = parse<{ sessionId: string; busy: boolean }>(e);
          if (d?.sessionId) {
            emitProjectActivityEvent();
            emitChat({ type: "busy", sessionId: d.sessionId, busy: d.busy });
          }
        });
        es.addEventListener("chat.background", (e) => {
          const d = parse<{ sessionId: string }>(e);
          if (d?.sessionId) emitChat({ type: "background", sessionId: d.sessionId });
        });
        es.addEventListener("chat.usage", (e) => {
          const d = parse<{ sessionId: string; usage?: ContextUsage | null }>(e);
          if (d?.sessionId && d.usage !== undefined) emitChat({ type: "usage", sessionId: d.sessionId, usage: d.usage });
        });
        es.addEventListener("chat.queued", (e) => {
          const d = parse<{ sessionId: string; items?: QueuedMessage[] }>(e);
          if (d?.sessionId) emitChat({ type: "queued", sessionId: d.sessionId, items: d.items ?? [] });
        });
        es.addEventListener("chat.branch", (e) => {
          const d = parse<{ sessionId: string; activeLeafId: string | null }>(e);
          if (d?.sessionId)
            emitChat({ type: "branch", sessionId: d.sessionId, activeLeafId: d.activeLeafId ?? null });
        });
        es.addEventListener("chat.suggestions", (e) => {
          const d = parse<{ sessionId: string; suggestions?: ReplySuggestions | null }>(e);
          if (d?.sessionId && d.suggestions !== undefined) emitChat({ type: "suggestions", sessionId: d.sessionId, suggestions: d.suggestions });
        });
        es.addEventListener("chat.report", (e) => {
          const d = parse<{ sessionId: string; report?: ChatReport | null }>(e);
          if (d?.sessionId && d.report !== undefined) emitChat({ type: "report", sessionId: d.sessionId, report: d.report });
        });
        es.addEventListener("swarm.updated", (e) => {
          const d = parse<{ swarmId: string; sessionId: string; projectId: string; status: string }>(e);
          if (d?.swarmId) {
            emitProjectActivityEvent();
            emitChat({ type: "swarmUpdated", ...d });
          }
        });
        es.addEventListener("harness.auth", (e) => {
          const d = parse<HarnessAuthEvent>(e);
          if (d?.harness && d.authState) emitHarnessAuth(d);
        });
        es.addEventListener("harness.catalog", () => emitHarnessCatalog());
        es.addEventListener("usage.changed", () => ref.current.onUsageChanged?.());
        es.addEventListener("datadir.move.progress", (e) => {
          const d = parse<{ phase: string; copiedBytes: number; totalBytes: number }>(
            e,
          );
          if (d) emitDataDirMove({ type: "progress", ...d });
        });
        es.addEventListener("datadir.move.done", (e) => {
          const d = parse<{ path: string; oldPathLeft?: string }>(e);
          if (d) emitDataDirMove({ type: "done", path: d.path, oldPathLeft: d.oldPathLeft });
        });
        es.addEventListener("datadir.move.error", (e) => {
          const d = parse<{ error: string }>(e);
          if (d) emitDataDirMove({ type: "error", error: d.error });
        });
        es.addEventListener("update.status", (e) => {
          const d = parse<UpdateStatus>(e);
          if (d) emitUpdateStatus(d);
        });
        es.addEventListener("overleaf.live", (e) => {
          const d = parse<{ key: string; status?: OverleafLiveStatus }>(e);
          if (d?.key && d.status) emitOverleaf({ type: "live", key: d.key, status: d.status });
        });
        es.addEventListener("overleaf.pulled", (e) => {
          const d = parse<{ key: string; paths: string[] }>(e);
          if (d?.key && Array.isArray(d.paths)) emitOverleaf({ type: "pulled", key: d.key, paths: d.paths });
        });
      };
      connect();
      return () => {
        stopped = true;
        window.clearTimeout(offlineTimer);
        window.clearTimeout(reopenTimer);
        source?.close();
      };
    }, []);
  }
  const entityListeners = new Set<EntityObservers>();
  function useOrxEvents(handlers: EntityObservers) {
    const ref = useRef(handlers);
    ref.current = handlers;
    useEffect(() => {
      const listener: EntityObservers = {
        onRun: (run) => ref.current.onRun(run),
        onRunLog: (event) => ref.current.onRunLog?.(event),
        onReconnect: () => ref.current.onReconnect?.(),
      };
      entityListeners.add(listener);
      return () => { entityListeners.delete(listener); };
    }, []);
  }
  const emitEntity = {
    onRun: (run: Run) => entityListeners.forEach((h) => h.onRun(run)),
    onRunLog: (event: RunLogEvent) => entityListeners.forEach((h) => h.onRunLog?.(event)),
    onReconnect: () => entityListeners.forEach((h) => h.onReconnect?.()),
  };

  return {
    requestHostConnect,
    pendingHostConnect,
    takeHostConnect,
    onHostConnectRequest,
    requestComputeView,
    requestSettingsView,
    takeSettingsView,
    onSettingsViewRequest,
    onEngineHost,
    onRunLog,
    onChatEvent,
    onProjectActivityEvent,
    onHarnessAuth,
    onHarnessCatalog,
    onDataDirMove,
    onOverleafEvent,
    onUpdateStatus,
    onConnectionChange,
    isConnected,
    useOrxEventStream,
    useOrxEvents,
    emitEntity,
  };
}
