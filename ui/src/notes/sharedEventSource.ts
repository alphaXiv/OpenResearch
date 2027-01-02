import { recordSseDisconnect } from "./debugTelemetry";
export interface SharedEventSourceOptions {
  url: string;
  eventNames: readonly string[];
  replayEvents?: readonly string[];
  reopenAfterMs?: number;
  onOpen?: () => void;
  onError?: () => void;
  onEvent: (type: string, data: string) => void;
}

export interface SharedEventSourceHandle {
  close: () => void;
}

type ChannelMessage =
  | { kind: "event"; type: string; data: string }
  | { kind: "open" }
  | { kind: "error" }
  | { kind: "status-req" }
  | { kind: "status"; connected: boolean; replay: Array<{ type: string; data: string }> };

export function createSharedEventSource(
  options: SharedEventSourceOptions,
): SharedEventSourceHandle {
  const {
    url,
    eventNames,
    replayEvents = [],
    reopenAfterMs = 3_000,
    onOpen,
    onError,
    onEvent,
  } = options;

  let stopped = false;
  let source: EventSource | null = null;
  let reopenTimer: number | undefined;
  let isLeader = false;
  let leaderConnected = false;
  let releaseLock: (() => void) | null = null;
  const replaySet = new Set(replayEvents);
  const replayCache = new Map<string, string>();

  const locks: Partial<LockManager> | undefined =
    typeof navigator !== "undefined" ? navigator.locks : undefined;
  const canShare =
    typeof window !== "undefined" &&
    typeof BroadcastChannel === "function" &&
    Boolean(locks && typeof locks.request === "function");

  const channel = canShare ? new BroadcastChannel(`orx:sse:v1:${url}`) : null;
  const lockAbort = canShare ? new AbortController() : null;

  const post = (msg: ChannelMessage) => {
    if (!channel || stopped) return;
    try {
      channel.postMessage(msg);
    } catch {
    }
  };

  const openNative = () => {
    if (stopped || typeof EventSource === "undefined") return;
    source?.close();
    const es = new EventSource(url);
    source = es;

    es.onopen = () => {
      if (stopped || source !== es) return;
      leaderConnected = true;
      onOpen?.();
      post({ kind: "open" });
    };

    es.onerror = () => {
      if (stopped || source !== es) return;
      leaderConnected = false;
      recordSseDisconnect(url, es.readyState === EventSource.CLOSED ? "closed" : "reconnecting");
      onError?.();
      post({ kind: "error" });
      if (es.readyState === EventSource.CLOSED && reopenTimer === undefined) {
        reopenTimer = window.setTimeout(() => {
          reopenTimer = undefined;
          openNative();
        }, reopenAfterMs);
      }
    };

    for (const eventName of eventNames) {
      es.addEventListener(eventName, (ev) => {
        if (stopped || source !== es) return;
        const data = typeof (ev).data === "string" ? (ev).data : "";
        if (replaySet.has(eventName)) {
          replayCache.set(eventName, data);
        }
        onEvent(eventName, data);
        post({ kind: "event", type: eventName, data });
      });
    }
  };

  const close = () => {
    if (stopped) return;
    stopped = true;
    if (typeof window !== "undefined") {
      window.removeEventListener("pagehide", close);
      if (reopenTimer !== undefined) {
        window.clearTimeout(reopenTimer);
        reopenTimer = undefined;
      }
    }
    if (source) {
      source.close();
      source = null;
    }
    leaderConnected = false;
    isLeader = false;
    try {
      lockAbort?.abort();
    } catch {
    }
    if (releaseLock) {
      const fn = releaseLock;
      releaseLock = null;
      fn();
    }
    try {
      channel?.close();
    } catch {
    }
  };

  if (typeof window !== "undefined") {
    window.addEventListener("pagehide", close);
  }

  if (channel && lockAbort && locks && typeof locks.request === "function") {
    channel.onmessage = (ev: MessageEvent<ChannelMessage | null | undefined>) => {
      if (stopped) return;
      const msg = ev.data;
      if (!msg || typeof msg !== "object") return;
      if (msg.kind === "status-req") {
        if (isLeader) {
          post({
            kind: "status",
            connected: leaderConnected,
            replay: Array.from(replayCache.entries()).map(([type, data]) => ({ type, data })),
          });
        }
        return;
      }
      if (isLeader) return;
      switch (msg.kind) {
        case "event":
          onEvent(msg.type, msg.data);
          break;
        case "open":
          onOpen?.();
          break;
        case "error":
          onError?.();
          break;
        case "status":
          if (msg.connected) onOpen?.();
          for (const item of msg.replay) {
            onEvent(item.type, item.data);
          }
          break;
      }
    };

    post({ kind: "status-req" });

    void locks
      .request(
        `orx:sse:lock:v1:${url}`,
        { mode: "exclusive", signal: lockAbort.signal },
        () =>
          new Promise<void>((resolve) => {
            if (stopped) {
              resolve();
              return;
            }
            isLeader = true;
            releaseLock = resolve;
            openNative();
          }),
      )
      .catch(() => {
      });
  } else {
    isLeader = true;
    openNative();
  }

  return { close };
}
