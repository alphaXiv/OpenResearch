import type { WorkspaceClient } from "./queries/client";
import { useEffect, useRef } from "react";

import type {
  ChatMessage,
  ChatReport,
  ChatSession,
  ContextUsage,
  HarnessId,
  QueuedMessage,
  Run,
  SidebarCard,
  SidebarChatTotals,
} from "./api";
import type { UiEvent } from "./api.gen";
import type { RunMonitorEvent } from "./runMonitor/types";
import type { SettingsSection } from "./workspaceState";

type EventName = UiEvent["event"];
type Data<E extends EventName> = Extract<UiEvent, { event: E }>["data"];

export type RunLogEvent = Data<"run.log">;

type LogListener = (ev: RunLogEvent) => void;

type HostListener = (host: Data<"host.updated">) => void;
export type ChatEvent =
  | { type: "runsChanged" }
  | { type: "session"; session: ChatSession }
  | ({ type: "sessionDeleted" } & Data<"chat.session.deleted">)
  | { type: "sidebar"; cards: SidebarCard[]; totals: SidebarChatTotals }
  | { type: "message"; sessionId: string; message: ChatMessage }
  | ({ type: "busy" } & Data<"chat.busy">)
  | ({ type: "background" } & Data<"chat.background">)
  | { type: "usage"; sessionId: string; usage: ContextUsage | null }
  | { type: "queued"; sessionId: string; items: QueuedMessage[] }
  | ({ type: "branch" } & Data<"chat.branch">)
  | { type: "report"; sessionId: string; report: ChatReport | null }
  | ({ type: "swarmUpdated" } & Data<"swarm.updated">)
  | { type: "reconnected" };

type ChatListener = (ev: ChatEvent) => void;

export interface HarnessAuthEvent {
  harness: HarnessId | "*";
  authState: Data<"harness.auth">["authState"];
}

type HarnessAuthListener = (ev: HarnessAuthEvent) => void;

type HarnessCatalogListener = () => void;

export type DataDirMoveEvent =
  | ({ type: "progress" } & Data<"datadir.move.progress">)
  | ({ type: "done" } & Data<"datadir.move.done">)
  | ({ type: "error" } & Data<"datadir.move.error">);

type DataDirMoveListener = (ev: DataDirMoveEvent) => void;

export type OverleafEvent =
  | ({ type: "live" } & Data<"overleaf.live">)
  | ({ type: "pulled" } & Data<"overleaf.pulled">);

type OverleafListener = (ev: OverleafEvent) => void;

type UpdateStatusListener = (status: Data<"update.status">) => void;
type ConnectionListener = () => void;

export interface OrxEventHandlers {
  onRun: (run: Run) => void;
  onRunLog?: (event: RunLogEvent) => void;
  onRunMonitor?: (event: RunMonitorEvent) => void;
  onExperiment?: (experiment: Data<"experiment.updated">["experiment"]) => void;
  onProject?: (project: Data<"project.updated">["project"]) => void;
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

  function emitUpdateStatus(status: Data<"update.status">) {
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
        const on = <E extends EventName>(name: E, fn: (data: Data<E>) => void) => {
          es.addEventListener(name, (e) => {
            let data: Data<E>;
            try {
              data = JSON.parse(e.data as string) as Data<E>;
            } catch {
              return;
            }
            fn(data);
          });
        };
        on("resync.required", () => {
          ref.current.onReconnect?.();
          emitChat({ type: "reconnected" });
          emitProjectActivityEvent();
        });
        on("run.updated", (d) => {
          emitProjectActivityEvent();
          ref.current.onRun(d.run as Run);
        });
        on("run.monitor", (d) => {
          const event = d as RunMonitorEvent;
          if (event.runId) ref.current.onRunMonitor?.(event);
        });
        on("experiment.updated", (d) => {
          emitProjectActivityEvent();
          ref.current.onExperiment?.(d.experiment);
        });
        on("project.updated", (d) => {
          emitProjectActivityEvent();
          ref.current.onProject?.(d.project);
        });
        on("files.updated", (d) => ref.current.onArtifacts?.(d.projectId));
        on("run.log", (d) => {
          emitRunLog(d);
          emitEntity.onRunLog(d);
        });
        on("host.updated", (host) => hostListeners.forEach((fn) => fn(host)));
        on("chat.runs", () => emitChat({ type: "runsChanged" }));
        on("chat.session", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "session", session: d.session as ChatSession });
        });
        on("chat.sidebar", (d) => {
          const batch = d as { cards: SidebarCard[]; totals: SidebarChatTotals };
          emitChat({ type: "sidebar", cards: batch.cards, totals: batch.totals });
        });
        on("chat.session.deleted", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "sessionDeleted", ...d });
        });
        on("chat.message", (d) => {
          const { sessionId, message } = d as { sessionId: string; message: ChatMessage };
          emitProjectActivityEvent();
          emitChat({ type: "message", sessionId, message });
        });
        on("chat.busy", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "busy", ...d });
        });
        on("chat.background", (d) => emitChat({ type: "background", ...d }));
        on("chat.usage", (d) => emitChat({ type: "usage", sessionId: d.sessionId, usage: d.usage as ContextUsage | null }));
        on("chat.queued", (d) => {
          const { sessionId, items } = d as { sessionId: string; items: QueuedMessage[] };
          emitChat({ type: "queued", sessionId, items });
        });
        on("chat.branch", (d) => emitChat({ type: "branch", ...d }));
        on("chat.report", (d) => emitChat({ type: "report", sessionId: d.sessionId, report: d.report as ChatReport | null }));
        on("swarm.updated", (d) => {
          emitProjectActivityEvent();
          emitChat({ type: "swarmUpdated", ...d });
        });
        on("harness.auth", (d) => emitHarnessAuth(d));
        on("harness.catalog", () => emitHarnessCatalog());
        on("usage.changed", () => ref.current.onUsageChanged?.());
        on("datadir.move.progress", (d) => emitDataDirMove({ type: "progress", ...d }));
        on("datadir.move.done", (d) => emitDataDirMove({ type: "done", ...d }));
        on("datadir.move.error", (d) => emitDataDirMove({ type: "error", ...d }));
        on("update.status", emitUpdateStatus);
        on("overleaf.live", (d) => emitOverleaf({ type: "live", ...d }));
        on("overleaf.pulled", (d) => emitOverleaf({ type: "pulled", ...d }));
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
