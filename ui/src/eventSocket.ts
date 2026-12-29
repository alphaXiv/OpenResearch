import type { ClientFrame, ServerFrame, UiEventMap } from "./api.gen";
import { routePath } from "./apiPath";
import { isRecord } from "./workspaceState";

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
const answers = new Map<number, Answer>();
let lastId = 0;
let socket: WebSocket | null = null;
let settleAttempt: (takes: boolean) => void;
let takesRequests = nextAttempt();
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
  const { upload: token } = request;
  if (upload && token) {
    const { file, onProgress } = upload;
    answer.onReady = () => {
      fetch(routePath("uploads.token", { token }), { method: "POST", body: file, redirect: "error", signal: handover.signal })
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
  const attempt = new WebSocket(`${location.origin.replace("http", "ws")}${routePath("events.ws", null)}`);
  attempt.binaryType = "arraybuffer";
  socket = attempt;
  let opened = false;

  const end = () => {
    if (socket !== attempt) return;
    window.clearTimeout(deadline);
    socket = null;
    if (opened) takesRequests = nextAttempt();
    else settleAttempt(false);
    subscriptions.clear();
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
    if (!usesSources) for (const feed of feeds.keys()) subscribe(feed);
  };

  attempt.onmessage = ({ data }: MessageEvent<string | ArrayBuffer>) => {
    if (socket !== attempt) return;
    if (data instanceof ArrayBuffer) {
      const answer = answers.get(Number(new DataView(data).getBigUint64(0)));
      answer?.settle(new Response(data.byteLength > 8 ? new Uint8Array(data, 8) : null, answer.head));
      return;
    }
    const frame = parse(data);
    if (!isServerFrame(frame)) return;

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
  const source = new EventSource(routePath("events", null));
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
    const es = new EventSource(feed.url(routePath("events", null)));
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

const isServerFrame = (frame: unknown): frame is ServerFrame =>
  isRecord(frame) && typeof frame.type === "string" && (frame.type === "hello" || typeof frame.id === "number");

const isHandled = (feed: EventFeed, name: string): name is keyof UiEventMap => Object.hasOwn(feed.handlers, name);

function payload<K extends keyof UiEventMap>(name: K, data: unknown): UiEventMap[K];
function payload(_name: string, data: unknown): unknown {
  return data;
}

function handle<K extends keyof UiEventMap>(handlers: Pick<EventFeed["handlers"], K>, name: K, data: unknown) {
  handlers[name](payload(name, data));
}

function deliver(feed: EventFeed, name: string, data: unknown) {
  if (data !== undefined && isHandled(feed, name)) handle(feed.handlers, name, data);
}

function parse(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch (error) {
    console.error("Ignored an unreadable event", error);
    return undefined;
  }
}

window.addEventListener("online", connect);
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) connect();
});
