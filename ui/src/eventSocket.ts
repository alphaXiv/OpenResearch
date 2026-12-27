import type { ClientFrame, ServerFrame, UiEventMap } from "./api.gen";

const REOPEN_AFTER_MS = 3_000;
const HELLO_WITHIN_MS = 10_000;
const PROBE_AFTER_MS = 30_000;

export interface EventFeed {
  machine: string;
  url: (path: string) => string;
  onOpen: (coveredFirstReads?: boolean) => void;
  onError: () => void;
  handlers: { [K in keyof UiEventMap]: (data: UiEventMap[K]) => void };
}

type Outcome = Response | "down" | "closed" | "aborted";

export interface SocketUpload {
  file: File;
  onProgress?: (loaded: number, total: number) => void;
}

interface Answer {
  head?: Extract<ServerFrame, { type: "response" }>;
  onReady?: () => void;
  onProgress?: (loaded: number) => void;
  settle: (outcome: Outcome) => void;
}

const feeds = new Map<EventFeed, () => void>();
const subscriptions = new Map<number, EventFeed>();
const prefixes = new Map<number, { session: string; message: string; part: string; text: string; bytes: number }[]>();
const answers = new Map<number, Answer>();
let lastId = 0;
let socket: WebSocket | null = null;
let settleAttempt: (takes: boolean) => void;
let takesRequests = nextAttempt();
let usesSources = false;
let retryTimer: number | undefined;
let countedFailures = 0;
let streamCheck: { source: EventSource; works?: boolean } | null = null;
let startup: { id: number; state: "waiting" | "ready" | "covered" | "down" } | undefined;

export function prepareLocalFeed() {
  if (socket || location.pathname === "/remote-launch") return;
  startup = { id: ++lastId, state: "waiting" };
  connect();
  return () => {
    if (startup?.state === "ready") startup.state = "covered";
  };
}

export function openEventFeed(feed: EventFeed): () => void {
  feeds.set(feed, usesSources ? openSource(feed) : () => {});
  if (!usesSources && socket?.readyState === WebSocket.OPEN) subscribe(feed);
  if (feeds.size === 1) connect();
  return () => {
    feeds.get(feed)?.();
    feeds.delete(feed);
  };
}

export async function requestOverSocket(target: string, init: { signal: AbortSignal; body?: string | null } & RequestInit, { keep, upload }: { keep?: boolean; upload?: SocketUpload } = {}): Promise<Response | null> {
  if (retryTimer === undefined) connect();
  if (!(await takesRequests)) return null;

  const { method, url, headers } = new Request(target, init);
  const request = { method, path: url.slice(location.origin.length), headers: Object.fromEntries(headers), body: init.body, keep, upload: upload && crypto.randomUUID() };
  const read = method === "GET" || method === "HEAD";
  const response = (await ask(request, init.signal, upload)) ?? (read ? await ask(request, init.signal) : null);
  if (!response) throw new TypeError("The answer broke off");
  return response;
}

async function ask(request: Omit<Extract<ClientFrame, { type: "request" }>, "type" | "id">, signal: AbortSignal, upload?: SocketUpload): Promise<Response | null> {
  signal.throwIfAborted();
  const id = ++lastId;
  const answer: Answer = { settle: () => {} };
  const settled = new Promise<Outcome>((resolve) => { answer.settle = resolve; });
  const cancel = () => answer.settle("aborted");
  const handover = new AbortController();
  if (upload) {
    const { file, onProgress } = upload;
    answer.onReady = () => {
      fetch(`/api/uploads/${request.upload}`, { method: "POST", body: file, redirect: "error", signal: handover.signal })
        .then(async (received) => {
          if (received.status === 204) return;
          if (received.ok) throw new TypeError("A page answered the upload");
          const refusal = new Response(await received.text(), received);
          send({ type: "unsubscribe", id });
          answer.settle(refusal);
        })
        .catch(cancel);
    };
    answer.onProgress = (loaded) => onProgress?.(loaded, file.size);
  }
  answers.set(id, answer);
  signal.addEventListener("abort", cancel);
  send({ type: "request", id, ...request });

  const outcome = await settled;
  handover.abort();
  answers.delete(id);
  signal.removeEventListener("abort", cancel);
  if (outcome === "aborted") {
    send({ type: "unsubscribe", id });
    signal.throwIfAborted();
  }
  if (outcome === "closed") throw new TypeError("The socket closed");
  return outcome instanceof Response ? outcome : null;
}

function nextAttempt() {
  return new Promise<boolean>((resolve) => { settleAttempt = resolve; });
}

function connect() {
  if (socket) return;
  window.clearTimeout(retryTimer);
  const attempt = new WebSocket(`${location.origin.replace("http", "ws")}/api/events/ws`);
  attempt.binaryType = "arraybuffer";
  socket = attempt;
  let opened = false;

  const end = () => {
    if (socket !== attempt) return;
    window.clearTimeout(deadline);
    socket = null;
    startup = undefined;
    if (opened) takesRequests = nextAttempt();
    else settleAttempt(false);
    subscriptions.clear();
    prefixes.clear();
    for (const answer of answers.values()) answer.settle("closed");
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
    if (startup) send({ type: "subscribe", id: startup.id, machine: "local", prefixes: true });
    if (!usesSources) for (const feed of feeds.keys()) subscribe(feed);
  };

  attempt.onmessage = ({ data }: MessageEvent<string | ArrayBuffer>) => {
    if (socket !== attempt) return;
    if (data instanceof ArrayBuffer) {
      const answer = answers.get(Number(new DataView(data).getBigUint64(0)));
      answer?.settle(new Response(data.byteLength > 8 ? new Uint8Array(data, 8) : null, answer.head));
      return;
    }
    const frame = parse<ServerFrame>(data);
    if (!frame) return;

    if (frame.type === "hello") {
      opened = true;
      window.clearTimeout(deadline);
      settleAttempt(frame.requests ?? false);
      takesRequests = Promise.resolve(frame.requests ?? false);
      countedFailures = 0;
      streamCheck?.source.close();
      streamCheck = null;
      if (usesSources) leaveSources();
      return;
    }

    if (frame.type === "event" && (startup?.id === frame.id || subscriptions.get(frame.id)?.machine === "local")) {
      if (frame.event === "resync.required") prefixes.delete(frame.id);
      if (frame.event === "chat.message" || frame.event === "chat.message.append") {
        if (!restoreMessage(frame)) {
          console.error("Chat update lost its preceding text. Reconnecting.");
          end();
          return;
        }
      }
    }

    if (startup && frame.id === startup.id) {
      if (frame.type === "ready" || frame.type === "down") startup.state = frame.type;
      else if (startup.state === "covered") startup.state = "ready";
      return;
    }

    const answer = answers.get(frame.id);
    if (answer) {
      if (frame.type === "response") answer.head = frame;
      if (frame.type === "down") answer.settle("down");
      if (frame.type === "ready") answer.onReady?.();
      if (frame.type === "progress") answer.onProgress?.(frame.loaded);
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

function restoreMessage(frame: Extract<ServerFrame, { type: "event" }>) {
  const { message, sessionId } = frame.data as UiEventMap["chat.message"];
  const recent = prefixes.get(frame.id) ?? [];
  const index = recent.findIndex((p) => p.session === sessionId);
  const previous = index < 0 ? undefined : recent.splice(index, 1)[0];
  const part = message.parts.at(0);
  const append = frame.event === "chat.message.append";
  if (message.role !== "assistant" || message.parts.length !== 1 || part?.type !== "text" || part.text == null) return !append;
  const incoming = part.text;
  let priorBytes = 0;
  if (append) {
    if (!previous || previous.message !== message.id || previous.part !== part.id) return false;
    priorBytes = previous.bytes;
    part.text = previous.text + incoming;
    frame.event = "chat.message";
  }
  if (message.completedAt == null && incoming.length <= 1024 * 1024) {
    const bytes = priorBytes + new TextEncoder().encode(incoming).byteLength;
    if (bytes > 1024 * 1024) return true;
    recent.push({ session: sessionId, message: message.id, part: part.id, text: part.text, bytes });
    while (recent.length > 8 || recent.reduce((sum, p) => sum + p.bytes, 0) > 1024 * 1024) recent.shift();
    prefixes.set(frame.id, recent);
  }
  return true;
}

function subscribe(feed: EventFeed) {
  const pending = feed.machine === "local" ? startup : undefined;
  const id = pending?.id ?? ++lastId;
  subscriptions.set(id, feed);
  feeds.set(feed, () => {
    prefixes.delete(id);
    if (subscriptions.delete(id)) send({ type: "unsubscribe", id });
  });
  if (!pending) {
    send({ type: "subscribe", id, machine: feed.machine, prefixes: feed.machine === "local" });
    return;
  }
  startup = undefined;
  if (pending.state === "waiting") return;
  queueMicrotask(() => {
    if (!subscriptions.has(id)) return;
    if (pending.state === "down") feed.onError();
    else feed.onOpen(pending.state === "covered");
  });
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
