import type { ChatMessage, Project, Run } from "./api";
import type { UiEventMap } from "./api.gen";
import { openEventFeed } from "./eventSocket";
import type { WorkspaceClient } from "./queries/client";
import type { RunMonitorEvent } from "./runMonitor/types";
import { toMessage, toProject, toRun, toRunMonitorEvent } from "./wire";

interface NarrowedEvents {
  "run.updated": { run: Run };
  "run.monitor": RunMonitorEvent;
  "project.updated": { project: Project };
  "chat.message": { sessionId: string; message: ChatMessage };
}

export type LiveEvents = Omit<UiEventMap, keyof NarrowedEvents | "resync.required"> & NarrowedEvents & {
  resync: { cause: "opened" | "interrupted" | "lagged" };
};

export type LiveEventHandlers = { [K in keyof LiveEvents]?: (event: LiveEvents[K]) => void };

const OFFLINE_AFTER_MS = 8_000;

export function createEvents({ url, isCurrentScope, workspaceScope }: WorkspaceClient, machine: string) {
  const registeredHandlers = new Set<LiveEventHandlers>();

  function listen(handlers: LiveEventHandlers): () => void {
    registeredHandlers.add(handlers);
    return () => {
      registeredHandlers.delete(handlers);
    };
  }

  function emit<K extends keyof LiveEvents>(name: K, event: LiveEvents[K]) {
    if (!isCurrentScope(workspaceScope())) return;
    for (const handlers of registeredHandlers) handlers[name]?.(event);
  }

  let connected = true;
  const connectionListeners = new Set<() => void>();

  function onConnectionChange(fn: () => void): () => void {
    connectionListeners.add(fn);
    return () => {
      connectionListeners.delete(fn);
    };
  }

  function setConnected(next: boolean) {
    if (next === connected) return;
    connected = next;
    connectionListeners.forEach((fn) => fn());
  }

  function connect(): () => void {
    let offlineTimer: number | undefined;
    let cause: LiveEvents["resync"]["cause"] = "opened";

    const close = openEventFeed({
      machine,
      url,
      onError() {
        cause = "interrupted";
        offlineTimer ??= window.setTimeout(() => setConnected(false), OFFLINE_AFTER_MS);
      },
      onOpen() {
        window.clearTimeout(offlineTimer);
        offlineTimer = undefined;
        setConnected(true);
        emit("resync", { cause });
        cause = "interrupted";
      },
      onEvent({ name, data }) {
        switch (name) {
          case "resync.required":
            emit("resync", { cause: "lagged" });
            break;
          case "run.updated":
            emit(name, { run: toRun(data.run) });
            break;
          case "run.monitor": {
            const event = toRunMonitorEvent(data);
            if (event?.runId) emit(name, event);
            break;
          }
          case "project.updated":
            emit(name, { project: toProject(data.project) });
            break;
          case "chat.message":
            emit(name, { ...data, message: toMessage(data.message) });
            break;
          default:
            emit(name, data);
        }
      },
    });
    return () => {
      window.clearTimeout(offlineTimer);
      close();
    };
  }

  return { listen, emit, connect, onConnectionChange, isConnected: () => connected };
}
