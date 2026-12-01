import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach } from "node:test";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { MachineSelectionContext, type MachineSelection } from "../src/machineSelection.tsx";
import { createWorkspace, WorkspaceContext, type Workspace } from "../src/workspace.tsx";

export interface MockEventSource extends EventTarget {
  readonly url: string;
  readyState: number;
  close(): void;
}

export type RouteHandler = (init: RequestInit, path: string) => unknown | Promise<unknown>;

const mounted = new Set<() => Promise<void>>();
const unserved = globalThis.fetch;
const unservedWebSocket = globalThis.WebSocket;

/** Every workspace's query client, including those the app creates for itself; each test starts with none. */
export const clients = new Set<QueryClient>();
const { mount } = QueryClient.prototype;
QueryClient.prototype.mount = function () {
  clients.add(this);
  return mount.call(this);
};

/** The page's event streams, which never connect; a test dispatches the server's events on them. */
export const streams: MockEventSource[] = [];
class TestEventSource extends EventTarget implements MockEventSource {
  static readonly CLOSED = 2;
  readonly url: string;
  readyState = 0;
  constructor(url: string | URL) {
    super();
    this.url = String(url);
    streams.push(this);
  }
  close() { this.readyState = 2; }
}
globalThis.EventSource = TestEventSource as unknown as typeof EventSource;

// happy-dom does not deliver intersection entries. Run cards are in view unless a test clips them.
const NativeIntersectionObserver = globalThis.IntersectionObserver;
class TestIntersectionObserver extends NativeIntersectionObserver {
  private readonly onIntersect: IntersectionObserverCallback;
  constructor(callback: IntersectionObserverCallback, options?: IntersectionObserverInit) {
    super(callback, options);
    this.onIntersect = callback;
  }
  override observe(target: Element) {
    if (target.hasAttribute("data-run")) {
      this.onIntersect([{ target, isIntersecting: true } as IntersectionObserverEntry], this);
    }
  }
}
globalThis.IntersectionObserver = TestIntersectionObserver as typeof IntersectionObserver;

afterEach(async () => {
  for (const unmount of mounted) await unmount();
  for (const client of clients) client.clear();
  clients.clear();
  globalThis.fetch = unserved;
  globalThis.WebSocket = unservedWebSocket;
  streams.length = 0;
  history.replaceState(null, "", "/");
});

async function mountRoot(element: ReactNode) {
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const show = (next: ReactNode) => act(async () => { root.render(next); });
  const unmount = async () => {
    mounted.delete(unmount);
    await act(async () => { root.unmount(); });
    container.remove();
  };
  mounted.add(unmount);
  await show(element);
  return { container, show, unmount };
}

/** Mounts `element` on a local page showing `workspace` and its dialogs; every mount ends with its test. */
export async function render(element: ReactNode, workspace: Workspace = createWorkspace("test")) {
  const machines: MachineSelection = {
    owner: workspace,
    activeId: "local",
    sessions: [],
    hosts: [],
    hostsError: null,
    canSwitch: false,
    machines: [{ id: "local", workspace, session: null }],
    selectLocal() {},
    async connect() {},
    async open() {},
  };
  const wrap = (next: ReactNode) => createElement(
    MachineSelectionContext,
    { value: machines },
    createElement(
      WorkspaceContext,
      { value: workspace },
      createElement(QueryClientProvider, { client: workspace.queryClient }, next, createElement(workspace.dialogs.DialogManager)),
    ),
  );
  const { container, show, unmount } = await mountRoot(wrap(element));
  return { container, workspace, rerender: (next: ReactNode) => show(wrap(next)), unmount };
}

// Captured before any test mocks timers, so settling still advances under t.mock.timers.
const { setTimeout: realSetTimeout } = globalThis;
const tick = () => act(() => new Promise<void>((resolve) => { realSetTimeout(resolve); }));

const emptyBackend: [RegExp, (init: RequestInit) => unknown][] = [
  [/^GET \/_orx\/runtime$/, () => ({ kind: "local", version: "test", buildChannel: "development" })],
  [/^GET \/api\/projects$/, () => ({ projects: [] })],
  [/^GET \/api\/settings\/ui-state$/, () => ({ onboardingCompleted: true })],
  [/^GET \/api\/update$/, () => null],
  [/^GET \/api\/announcement$/, () => ({ announcement: null })],
  [/^GET \/api\/remote\/sessions$/, () => ({ sessions: [] })],
  [/^POST \/api\/telemetry\/(locale|event)$/, (init) => JSON.parse(String(init.body))],
  [/^GET \/api\/chat\/sessions$/, () => ({ sessions: [] })],
  [/^GET \/api\/chat\/sessions\/[^/]+\/report$/, () => null],
  [/^GET \/api\/projects\/[^/]+\/ui-state$/, () => null],
  [/^POST \/api\/(settings|projects\/[^/]+)\/ui-state$/, (init) => JSON.parse(String(init.body))],
  [/^GET \/api\/projects\/[^/]+\/experiments$/, () => ({ experiments: [] })],
  [/^GET \/api\/projects\/[^/]+\/runs$/, () => ({ runs: [] })],
];

/** Serves a local backend with no work in it; `routes` ("GET /api/path": reply) answer first. */
export function serveApp(routes: Record<string, RouteHandler> = {}) {
  serve((path, init) => {
    const request = `${init.method ?? "GET"} ${path.split("?")[0]}`;
    if (routes[request]) return routes[request](init, path);
    return emptyBackend.find(([pattern]) => pattern.test(request))?.[1](init);
  });
}

/** Renders the whole app at `path`, as the browser loads it. */
export async function renderApp(path: string) {
  const { AppRoot } = await import("../src/AppRoot.tsx");
  history.replaceState(null, "", path);
  const view = await mountRoot(createElement(AppRoot));
  await settle();
  return view;
}

/** Moves the browser to `path`, as its back and forward buttons do. */
export async function navigate(path: string) {
  await act(async () => {
    history.pushState(null, "", path);
    window.dispatchEvent(new PopStateEvent("popstate"));
  });
  await settle();
}

/** Lets the app's requests, and the renders they cause, finish; gives up on a request the test holds open. */
export async function settle() {
  const busy = () => [...clients].some((client) => client.isFetching() || client.isMutating());
  for (let ticks = 0; ticks < 10 && busy(); ticks++) await tick();
  await tick();
  await tick();
}

/** Answers the app's API requests with `handler(path, init)`: a Response, a JSON body, or undefined to fail the request. */
export function serve(handler: (path: string, init: RequestInit) => unknown | Promise<unknown>) {
  globalThis.fetch = async (input, init = {}) => {
    const url = new URL(String(input), location.href);
    const body = await handler(url.pathname + url.search, init);
    if (body === undefined) throw new Error(`unexpected fetch: ${String(input)}`);
    return body instanceof Response ? body : Response.json(body);
  };
}

/** The first `selector` match in the page whose text includes `text`; dialogs and menus portal out of a render's container. */
export function find<T extends HTMLElement = HTMLElement>(selector: string, text = ""): T | null {
  return ([...document.body.querySelectorAll<T>(selector)].find((element) => element.textContent?.includes(text)) ?? null);
}

/** Clicks `element` inside `act` and lets resulting requests and renders settle. */
export async function click(element: HTMLElement | null) {
  if (!element) throw new Error("click target is null");
  await act(async () => { element.click(); });
  await settle();
}

/** Types `value` into a field the way keystrokes reach React: through the native setter, then an input event. */
export async function type(field: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const descriptor = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value");
  await act(async () => {
    descriptor?.set?.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

/** Presses `key`, with `modifiers`, on the focused element or on `target`. */
export async function press(key: string, target: EventTarget = document.activeElement ?? document.body, modifiers: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...modifiers });
  await act(async () => { target.dispatchEvent(event); });
  return event;
}

/** Strips Unicode bidi isolate marks inserted around interpolated values. */
export const plain = (text: string | null | undefined): string => (text ?? "").replace(/[\u2066-\u2069]/g, "");

/** Replaces `globalThis.WebSocket` for the duration of `run` and always restores it. */
export async function withFakeWebSocket<T>(FakeWebSocket: unknown, run: () => Promise<T> | T): Promise<T> {
  const previous = globalThis.WebSocket;
  globalThis.WebSocket = FakeWebSocket as typeof WebSocket;
  try {
    return await run();
  } finally {
    globalThis.WebSocket = previous;
  }
}
