import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach } from "node:test";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { createDialogs } from "../src/components/ui/dialogs.tsx";
import { MachineSelectionContext } from "../src/hooks/useMachines.tsx";
import { createWorkspace, WorkspaceContext } from "../src/hooks/useWorkspace.tsx";

/** @type {Set<() => Promise<void>>} */
const mounted = new Set();
const unserved = globalThis.fetch;

/** @type {Set<QueryClient>} */
export const clients = new Set();
/** @type {unknown} */
const origMount = Reflect.get(QueryClient.prototype, "mount");
if (typeof origMount === "function") {
  QueryClient.prototype.mount = function trackedMount() {
    clients.add(this);
    Reflect.apply(origMount, this, []);
  };
}

/** @typedef {EventTarget & { url: string; readyState: number; close(): void }} FakeEventSource */
/** @type {FakeEventSource[]} */
export const streams = [];

class TestEventSource extends EventTarget {
  static CLOSED = 2;
  readyState = 0;
  /** @param {string | URL} url */
  constructor(url) {
    super();
    this.url = String(url);
    streams.push(this);
  }
  close() {
    this.readyState = 2;
  }
}
Reflect.set(globalThis, "EventSource", TestEventSource);

class TestIntersectionObserver extends IntersectionObserver {
  /** @type {IntersectionObserverCallback} */
  cb;
  /**
   * @param {IntersectionObserverCallback} callback
   * @param {IntersectionObserverInit} [options]
   */
  constructor(callback, options) {
    super(callback, options);
    this.cb = callback;
  }
  /** @param {Element} target */
  observe(target) {
    if (target.hasAttribute("data-run")) {
      const rect = target.getBoundingClientRect();
      /** @type {IntersectionObserverEntry} */
      const entry = {
        boundingClientRect: rect,
        intersectionRatio: 1,
        intersectionRect: rect,
        isIntersecting: true,
        rootBounds: null,
        target,
        time: 0,
      };
      this.cb([entry], this);
    }
  }
}
Reflect.set(globalThis, "IntersectionObserver", TestIntersectionObserver);

afterEach(async () => {
  for (const unmount of mounted) await unmount();
  for (const client of clients) client.clear();
  clients.clear();
  streams.length = 0;
  globalThis.fetch = unserved;
  localStorage.clear();
  history.replaceState(null, "", "/");
});

/** @param {import("react").ReactNode} element */
async function mountRoot(element) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  /** @param {import("react").ReactNode} next */
  const show = (next) =>
    act(async () => {
      root.render(next);
      await Promise.resolve();
    });
  const unmount = async () => {
    mounted.delete(unmount);
    await act(async () => {
      root.unmount();
      await Promise.resolve();
    });
    container.remove();
  };
  mounted.add(unmount);
  await show(element);
  return { container, show, unmount };
}

/**
 * @param {import("react").ReactNode} element
 * @param {ReturnType<typeof createWorkspace>} [workspace]
 */
export async function render(element, workspace = createWorkspace(createDialogs(), "test")) {
  const machines = {
    owner: workspace,
    activeId: "local",
    sessions: [],
    hosts: [],
    hostsError: null,
    canSwitch: false,
    selectLocal() {},
    connect() {
      return Promise.resolve();
    },
  };
  /** @param {import("react").ReactNode} next */
  const wrap = (next) =>
    createElement(
      MachineSelectionContext,
      { value: machines },
      createElement(
        WorkspaceContext,
        { value: workspace },
        createElement(
          QueryClientProvider,
          { client: workspace.queryClient },
          next,
          createElement(workspace.dialogs.DialogManager),
        ),
      ),
    );
  const { container, show, unmount } = await mountRoot(wrap(element));
  return {
    container,
    workspace,
    /** @param {import("react").ReactNode} next */
    rerender: (next) => show(wrap(next)),
    unmount,
  };
}

const { setTimeout: realSetTimeout } = globalThis;
const tick = () => act(() => new Promise((resolve) => realSetTimeout(resolve)));

/** @param {RequestInit} init */
function parseJsonBody(init) {
  return typeof init.body === "string" ? /** @type {unknown} */ (JSON.parse(init.body)) : {};
}

/** @type {Array<[RegExp, (init: RequestInit) => unknown]>} */
const emptyBackend = [
  [/^GET \/_orx\/runtime$/, () => ({ kind: "local", version: "test", buildChannel: "stable" })],
  [/^GET \/api\/projects$/, () => ({ projects: [] })],
  [/^GET \/api\/settings\/ui-state$/, () => ({ onboardingCompleted: true })],
  [/^GET \/api\/update$/, () => null],
  [/^GET \/api\/remote\/sessions$/, () => ({ sessions: [] })],
  [/^POST \/api\/telemetry\/(locale|event)$/, (init) => parseJsonBody(init)],
  [/^GET \/api\/chat\/sessions$/, () => ({ sessions: [] })],
  [/^GET \/api\/projects\/[^/]+\/ui-state$/, () => null],
  [/^POST \/api\/(settings|projects\/[^/]+)\/ui-state$/, (init) => parseJsonBody(init)],
  [/^GET \/api\/projects\/[^/]+\/experiments$/, () => ({ experiments: [] })],
  [/^GET \/api\/projects\/[^/]+\/runs$/, () => ({ runs: [] })],
  [/^GET \/api\/plugins$/, () => ({ plugins: [] })],
];

/** @param {Record<string, ((init: RequestInit, path: string) => unknown) | undefined>} [routes] */
export function serveApp(routes = {}) {
  serve((path, init) => {
    const request = `${init.method ?? "GET"} ${path.split("?")[0] ?? path}`;
    const matched = routes[request];
    if (matched) return matched(init, path);
    return emptyBackend.find(([pattern]) => pattern.test(request))?.[1](init);
  });
}

/** @param {string} path */
export async function renderApp(path) {
  const { AppRoot } = await import("../src/components/layout/AppRoot.tsx");
  history.replaceState(null, "", path);
  const view = await mountRoot(createElement(AppRoot));
  await settle();
  return view;
}

/** @param {string} path */
export async function navigate(path) {
  await act(async () => {
    history.pushState(null, "", path);
    window.dispatchEvent(new PopStateEvent("popstate"));
    await Promise.resolve();
  });
  await settle();
}

export async function settle() {
  const busy = () => [...clients].some((client) => client.isFetching() || client.isMutating());
  for (let ticks = 0; ticks < 10 && busy(); ticks++) await tick();
  await tick();
  await tick();
}

/** @param {(path: string, init: RequestInit) => unknown} handler */
export function serve(handler) {
  globalThis.fetch = async (input, init = {}) => {
    const raw = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const url = new URL(raw, location.href);
    const body = await handler(url.pathname + url.search, init);
    if (body === undefined) throw new Error(`unexpected fetch: ${raw}`);
    return body instanceof Response ? body : Response.json(body);
  };
}

/**
 * @param {string} selector
 * @param {string} [text]
 * @returns {Element | null}
 */
export function find(selector, text = "") {
  return [...document.body.querySelectorAll(selector)].find((element) => element.textContent.includes(text)) ?? null;
}

/**
 * @param {HTMLInputElement | HTMLTextAreaElement} field
 * @param {string} value
 */
export async function type(field, value) {
  /** @type {unknown} */
  const proto = Object.getPrototypeOf(field);
  const desc = proto && typeof proto === "object" ? Object.getOwnPropertyDescriptor(proto, "value") : undefined;
  /** @type {unknown} */
  const setter = desc ? Reflect.get(desc, "set") : undefined;
  await act(async () => {
    if (typeof setter === "function") Reflect.apply(setter, field, [value]);
    field.dispatchEvent(new Event("input", { bubbles: true }));
    await Promise.resolve();
  });
}

/**
 * @param {string} key
 * @param {EventTarget} [target]
 * @param {KeyboardEventInit} [modifiers]
 */
export async function press(key, target = document.activeElement ?? document.body, modifiers = {}) {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...modifiers });
  await act(async () => {
    target.dispatchEvent(event);
    await Promise.resolve();
  });
  return event;
}
