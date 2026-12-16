import type { WorkspaceClient } from "./queries/client";
import { useEffect, useRef } from "react";

import type {
  ChatMessage,
  ChatReport,
  ChatSession,
  HarnessId,
  Project,
  QueuedMessage,
  Run,
  SidebarCard,
} from "./api";
import type { UiEventMap, OverleafLiveStatus, SidebarTotals, UpdateStatus, LocalExperiment, HostView, ContextUsage } from "./api.gen";
import type { RunMonitorEvent } from "./runMonitor/types";
import type { SettingsSection } from "./workspaceState";

export interface RunLogEvent {
  generation?: string;
  runId: string;
  dataBase64: string;
  offset: number;
}

type LogListener = (ev: RunLogEvent) => void;

type HostListener = (host: HostView) => void;
export type ChatEvent =
  | { type: "runsChanged" }
  | { type: "session"; session: ChatSession }
  | { type: "sessionDeleted"; sessionId: string }
  | { type: "sidebar"; cards: SidebarCard[]; totals: SidebarTotals }
  | { type: "message"; sessionId: string; message: ChatMessage }
  | { type: "busy"; sessionId: string; busy: boolean }
  | { type: "background"; sessionId: string }
  | { type: "usage"; sessionId: string; usage: ContextUsage | null }
  | { type: "queued"; sessionId: string; items: QueuedMessage[] }
  | { type: "branch"; sessionId: string; activeLeafId: string | null }
  | { type: "report"; sessionId: string; report: ChatReport | null }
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
  onExperiment?: (experiment: LocalExperiment) => void;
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

  let newChatPending: { projectId: string; newProject: boolean } | null = null;
  const newChatListeners = new Set<() => void>();

  function requestNewChat(projectId: string, newProject = false) {
    newChatPending = { projectId, newProject };
    newChatListeners.forEach((fn) => fn());
  }

  function takeNewChat(projectId: string): { newProject: boolean } | null {
    if (newChatPending?.projectId !== projectId) return null;
    const { newProject } = newChatPending;
    newChatPending = null;
    return { newProject };
  }

  function onNewChatRequest(fn: () => void): () => void {
    newChatListeners.add(fn);
    return () => {
      newChatListeners.delete(fn);
    };
  }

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
        const listen = <K extends keyof UiEventMap>(name: K, handle: (data: UiEventMap[K]) => void) => {
          es.addEventListener(name, (e) => {
            let data: UiEventMap[K];
            try {
              data = JSON.parse(e.data as string) as UiEventMap[K];
            } catch {
              return;
            }
            handle(data);
          });
        };
        listen("resync.required", () => {
          ref.current.onReconnect?.();
          emitChat({ type: "reconnected" });
          emitProjectActivityEvent();
        });
        listen("run.updated", (d) => {
          emitProjectActivityEvent();
          ref.current.onRun(d.run as Run);
        });
        listen("run.monitor", (d) => {
          const event = d as RunMonitorEvent;
          if (event.runId) ref.current.onRunMonitor?.(event);
        });
        listen("experiment.updated", (d) => {
          emitProjectActivityEvent();
          ref.current.onExperiment?.(d.experiment);
        });
        listen("project.updated", (d) => {
          emitProjectActivityEvent();
          ref.current.onProject?.(d.project as Project);
        });
        listen("files.updated", (d) => ref.current.onArtifacts?.(d.projectId));
        listen("run.log", (d) => {
          const event: RunLogEvent = { ...d, generation: d.generation ?? undefined };
          emitRunLog(event);
          emitEntity.onRunLog(event);
        });
        listen("host.updated", (host) => {
          if (host.alias) hostListeners.forEach((fn) => fn(host));
        });
        listen("chat.runs", () => emitChat({ type: "runsChanged" }));
        listen("chat.session", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "session", session: d.session as ChatSession });
        });
        listen("chat.sidebar", (d) => emitChat({ type: "sidebar", cards: d.cards as SidebarCard[], totals: d.totals }));
        listen("chat.session.deleted", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "sessionDeleted", sessionId: d.sessionId });
        });
        listen("chat.message", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "message", sessionId: d.sessionId, message: d.message as ChatMessage });
        });
        listen("chat.busy", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "busy", sessionId: d.sessionId, busy: d.busy });
        });
        listen("chat.background", (d) => emitChat({ type: "background", sessionId: d.sessionId }));
        listen("chat.usage", (d) => emitChat({ type: "usage", sessionId: d.sessionId, usage: d.usage as ContextUsage | null }));
        listen("chat.queued", (d) => emitChat({ type: "queued", sessionId: d.sessionId, items: d.items }));
        listen("chat.branch", (d) => emitChat({ type: "branch", sessionId: d.sessionId, activeLeafId: d.activeLeafId ?? null }));
        listen("chat.report", (d) => emitChat({ type: "report", sessionId: d.sessionId, report: d.report as ChatReport | null }));
        listen("swarm.updated", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "swarmUpdated", ...d });
        });
        listen("harness.auth", (d) => emitHarnessAuth({ harness: d.harness as HarnessId, authState: d.authState }));
        listen("harness.catalog", () => emitHarnessCatalog());
        listen("usage.changed", () => ref.current.onUsageChanged?.());
        listen("datadir.move.progress", (d) => emitDataDirMove({ type: "progress", ...d }));
        listen("datadir.move.done", (d) => emitDataDirMove({ type: "done", path: d.path, oldPathLeft: d.oldPathLeft ?? undefined }));
        listen("datadir.move.error", (d) => emitDataDirMove({ type: "error", error: d.error }));
        listen("update.status", emitUpdateStatus);
        listen("overleaf.live", (d) => emitOverleaf({ type: "live", key: d.key, status: d.status }));
        listen("overleaf.pulled", (d) => emitOverleaf({ type: "pulled", key: d.key, paths: d.paths }));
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
    requestNewChat,
    takeNewChat,
    onNewChatRequest,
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
