import type { ClientFrame, ServerFrame, UiEventMap } from "./api.gen";

const REOPEN_AFTER_MS = 3_000;
const HELLO_WITHIN_MS = 10_000;
const PROBE_AFTER_MS = 30_000;

export interface EventFeed {
  machine: string;
  url: (path: string) => string;
  onOpen: () => void;
  onError: () => void;
  handlers: { [K in keyof UiEventMap]: (data: UiEventMap[K]) => void };
}

const feeds = new Map<EventFeed, () => void>();
const subscriptions = new Map<number, EventFeed>();
let lastId = 0;
let socket: WebSocket | null = null;
let usesSources = false;
let retryTimer: number | undefined;
let countedFailures = 0;
let streamCheck: { source: EventSource; works?: boolean } | null = null;

export function openEventFeed(feed: EventFeed): () => void {
  feeds.set(feed, usesSources ? openSource(feed) : () => {});
  if (!usesSources && socket?.readyState === WebSocket.OPEN) subscribe(feed);
  if (feeds.size === 1) connect();
  return () => {
    feeds.get(feed)?.();
    feeds.delete(feed);
  };
}

function connect() {
  if (socket || feeds.size === 0) return;
  window.clearTimeout(retryTimer);
  const attempt = new WebSocket(`${location.origin.replace("http", "ws")}/api/events/ws`);
  socket = attempt;
  let opened = false;

  const end = () => {
    if (socket !== attempt) return;
    window.clearTimeout(deadline);
    socket = null;
    subscriptions.clear();
    attempt.close();
    if (!usesSources) {
      for (const feed of feeds.keys()) feed.onError();
      if (!opened) countFailure();
    }
    retryTimer = window.setTimeout(connect, usesSources ? PROBE_AFTER_MS : REOPEN_AFTER_MS);
  };
  const deadline = window.setTimeout(end, HELLO_WITHIN_MS);
  attempt.onclose = end;

  attempt.onopen = () => {
    send({ type: "hello" });
    if (!usesSources) for (const feed of feeds.keys()) subscribe(feed);
  };

  attempt.onmessage = ({ data }: MessageEvent<string>) => {
    if (socket !== attempt) return;
    const frame = parse<ServerFrame>(data);
    if (!frame) return;

    if (frame.type === "hello") {
      opened = true;
      window.clearTimeout(deadline);
      countedFailures = 0;
      streamCheck?.source.close();
      streamCheck = null;
      if (usesSources) leaveSources();
      return;
    }

    const feed = subscriptions.get(frame.id);
    if (!feed) return;
    switch (frame.type) {
      case "ready":
        feed.onOpen();
        break;
      case "down":
        feed.onError();
        break;
      case "event":
        deliver(feed, frame.event, frame.data);
        break;
    }
  };
}

function send(frame: ClientFrame) {
  socket?.send(JSON.stringify(frame));
}

function subscribe(feed: EventFeed) {
  const id = ++lastId;
  subscriptions.set(id, feed);
  feeds.set(feed, () => {
    if (subscriptions.delete(id)) send({ type: "unsubscribe", id });
  });
  send({ type: "subscribe", id, machine: feed.machine });
}

function countFailure() {
  if (streamCheck && streamCheck.works === undefined) return;
  countedFailures = streamCheck?.works ? countedFailures + 1 : 0;
  if (countedFailures < 2) {
    checkStream();
    return;
  }

  usesSources = true;
  for (const feed of feeds.keys()) feeds.set(feed, openSource(feed));
}

function checkStream() {
  const source = new EventSource("/api/events");
  const check: NonNullable<typeof streamCheck> = { source };
  streamCheck = check;

  const settle = (works: boolean) => {
    check.works = works;
    source.close();
  };
  source.onopen = () => settle(true);
  source.onerror = () => settle(false);
}

function openSource(feed: EventFeed): () => void {
  let source: EventSource;
  let reopenTimer: number | undefined;
  let failed = false;

  const open = () => {
    const es = new EventSource(feed.url("/api/events"));
    source = es;
    es.onerror = () => {
      failed = true;
      feed.onError();
      // CLOSED is the browser giving up for good, which it does for any
      // non-SSE response — including the 500 the dev proxy returns while the
      // backend restarts. Nothing reopens the stream after that but us.
      if (es.readyState === EventSource.CLOSED) reopenTimer = window.setTimeout(open, REOPEN_AFTER_MS);
    };
    es.onopen = () => {
      feed.onOpen();
      if (failed && feed.machine === "local") connect();
      failed = false;
    };
    for (const name of Object.keys(feed.handlers)) {
      es.addEventListener(name, ({ data }: MessageEvent<string>) => deliver(feed, name, parse(data)));
    }
  };
  open();

  return () => {
    window.clearTimeout(reopenTimer);
    source.close();
  };
}

function leaveSources() {
  usesSources = false;
  for (const close of feeds.values()) close();
  for (const feed of feeds.keys()) subscribe(feed);
}

function deliver(feed: EventFeed, name: string, data: unknown) {
  const handle = feed.handlers[name as keyof UiEventMap] as ((data: unknown) => void) | undefined;
  if (data !== undefined) handle?.(data);
}

function parse<T>(text: string): T | undefined {
  try {
    return JSON.parse(text) as T;
  } catch (error) {
    console.error("Ignored an unreadable event", error);
  }
}

window.addEventListener("online", connect);
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) connect();
});
