import {
  buildPluginCoreBlock,
  getPluginNativeComponents,
  getPluginStarterComponents,
} from "./pluginRegistry.ts";

export interface NoteComponentPropField {
  type: "string" | "number" | "boolean" | "json";
  label: string;
  description?: string;
}

export interface NoteComponentManifest {
  id: string;
  name: string;
  icon: string;
  description: string;
  slashCommand?: string;
  version: string;
  author?: string;
  defaultHeight?: number;
  propsSchema?: Record<string, NoteComponentPropField>;
  defaultProps: Record<string, unknown>;
  updatedAt: number;
}

export interface NoteComponentEntry {
  manifest: NoteComponentManifest;
  code: string;
}

export const COMPONENT_ID_RE = /^[a-z0-9][a-z0-9_-]{1,48}$/;

export function isValidComponentId(id: string): boolean {
  return typeof id === "string" && COMPONENT_ID_RE.test(id);
}

const RESERVED_CORE_COMPONENT_IDS = new Set([
  "chat-embed",
  "paper-reader",
  "chatembed",
  "papercard",
]);

export function isReservedCoreComponentId(id: string): boolean {
  return typeof id === "string" && RESERVED_CORE_COMPONENT_IDS.has(id.trim().toLowerCase());
}

export interface CoreNativeComponentMeta {
  id: string;
  blockType: string;
  name: string;
  icon: string;
  slashCommand: string;
  badge: string;
  description: string;
  keywords: readonly string[];
  defaultBlockProps: Record<string, string | number | boolean>;
}

/** Layer-0 native block titles; domain plugins extend dynamically via `getPluginNativeComponents()`. */
export const NATIVE_COMPONENT_TITLES: Readonly<Record<string, string>> = {
  "math-block": "LaTeX 块级公式",
  "media-asset": "图片 / 视频科研素材",
  "chat-embed": "嵌入对话 · 思维导图",
  "paper-card": "文献阅读与精读卡",
  "web-clip": "网页摘录卡",
};

export function getCoreNativeComponents(): readonly CoreNativeComponentMeta[] {
  return getPluginNativeComponents();
}

export function getStarterComponents(): readonly NoteComponentEntry[] {
  return getPluginStarterComponents();
}

/** Kept as an empty Layer-0 baseline; plugins contribute starter components dynamically. */
export const STARTER_COMPONENTS: readonly NoteComponentEntry[] = [];

export function buildCoreNativeBlock(
  componentId: string,
  overrideProps?: Record<string, unknown>,
): { type: string; props: Record<string, string | number | boolean> } | null {
  const fromPlugin = buildPluginCoreBlock(componentId, overrideProps);
  if (fromPlugin) return fromPlugin;
  const spec = getPluginNativeComponents().find(
    (c) => c.id === componentId || c.blockType === componentId,
  );
  if (!spec) return null;
  const merged: Record<string, string | number | boolean> = { ...spec.defaultBlockProps };
  if (overrideProps && typeof overrideProps === "object" && !Array.isArray(overrideProps)) {
    for (const [key, val] of Object.entries(overrideProps)) {
      if (
        key in merged &&
        (typeof val === "string" || typeof val === "number" || typeof val === "boolean")
      ) {
        merged[key] = val;
      }
    }
  }
  return { type: spec.blockType, props: merged };
}

/** Build a themed, auto-resizing, sandboxed HTML document for rendering a custom widget inside BlockNote. */
export function buildWidgetSrcDoc(opts: {
  code: string;
  dark: boolean;
  themeVars: Record<string, string>;
  initialProps: Record<string, unknown>;
  editable: boolean;
  visible?: boolean;
  instanceId: string;
}): string {
  const safeJson = (v: unknown) =>
    JSON.stringify(v ?? null)
      .replace(/<\/script>/gi, "<\\/script>")
      .replace(/<!--/g, "<\\!--")
      .replace(/\u2028/g, "\\u2028")
      .replace(/\u2029/g, "\\u2029");
  const cssVarDecls = Object.entries(opts.themeVars)
    .filter(([k]) => /^--[a-zA-Z0-9_-]+$/.test(k))
    .map(([k, v]) => `${k}: ${v.replace(/[;{}<>]/g, "")};`)
    .join(" ");
  const scheme = opts.dark ? "dark" : "light";
  return `<!DOCTYPE html>
<html data-theme="${scheme}"><head><meta charset="utf-8" /><style>
:root { ${cssVarDecls} color-scheme: ${scheme}; }
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; background: transparent; color: var(--text); font-family: ui-sans-serif, system-ui, -apple-system, sans-serif; overflow: hidden; }
#orx-widget-root { padding: 2px; }
.orx-widget-err { border: 1px solid var(--accent-red, crimson); background: var(--surface); color: var(--accent-red, crimson); border-radius: 8px; padding: 8px 10px; font-size: 12px; font-family: ui-monospace, monospace; }
</style><script>
(function () {
  const INSTANCE_ID = ${safeJson(opts.instanceId)};
  const HOST = window.parent;
  let currentProps = ${safeJson(opts.initialProps)};
  let currentTheme = ${safeJson(scheme)};
  let currentEditable = ${opts.editable ? "true" : "false"};
  let currentVisible = ${opts.visible === false ? "false" : "true"};
  let localRev = 0;
  const propListeners = [], themeListeners = [], visibleListeners = [];
  const post = (msg) => { msg.instanceId = INSTANCE_ID; HOST.postMessage(msg, "*"); };
  const emitProps = () => propListeners.forEach((fn) => { try { fn(currentProps); } catch {} });
  window.orxWidget = {
    getProps: () => currentProps,
    getTheme: () => currentTheme,
    isEditable: () => currentEditable,
    isVisible: () => currentVisible,
    onPropsChange(fn) { if (typeof fn === "function") { propListeners.push(fn); fn(currentProps); } },
    onThemeChange(fn) { if (typeof fn === "function") { themeListeners.push(fn); fn(currentTheme); } },
    onVisibilityChange(fn) { if (typeof fn === "function") { visibleListeners.push(fn); fn(currentVisible); } },
    setProps(patch) {
      if (!currentEditable || !patch || typeof patch !== "object") return;
      currentProps = Object.assign({}, currentProps, patch);
      emitProps();
      post({ type: "orx-widget-set-props", patch, rev: ++localRev });
    },
    toast(message, kind) { post({ type: "orx-widget-toast", message: String(message), kind: kind || "info" }); },
    openUrl(url) { if (typeof url === "string" && /^https?:\\/\\//i.test(url)) post({ type: "orx-widget-open-url", url }); },
  };
  window.addEventListener("message", (ev) => {
    if (ev.source !== HOST || !ev.data || ev.data.instanceId !== INSTANCE_ID) return;
    const msg = ev.data;
    if (msg.type === "orx-widget-props" && msg.props && typeof msg.props === "object") {
      const rev = typeof msg.rev === "number" ? msg.rev : localRev;
      if (rev < localRev) return;
      currentProps = msg.props; emitProps();
    } else if (msg.type === "orx-widget-editable") {
      currentEditable = !!msg.editable; emitProps();
    } else if (msg.type === "orx-widget-visible") {
      currentVisible = !!msg.visible;
      visibleListeners.forEach((fn) => { try { fn(currentVisible); } catch {} });
    } else if (msg.type === "orx-widget-theme" && msg.vars) {
      currentTheme = msg.dark ? "dark" : "light";
      document.documentElement.setAttribute("data-theme", currentTheme);
      for (const [k, v] of Object.entries(msg.vars)) {
        if (/^--[a-zA-Z0-9_-]+$/.test(k)) document.documentElement.style.setProperty(k, String(v).replace(/[;{}<>]/g, ""));
      }
      themeListeners.forEach((fn) => { try { fn(currentTheme); } catch {} });
    }
  });
  window.onerror = (msg) => {
    const root = document.getElementById("orx-widget-root");
    if (root) { const d = document.createElement("div"); d.className = "orx-widget-err"; d.textContent = "组件运行报错: " + msg; root.appendChild(d); }
  };
  const reportHeight = () => {
    const root = document.getElementById("orx-widget-root");
    post({ type: "orx-widget-resize", height: Math.ceil((root ? root.scrollHeight : document.body.scrollHeight) + 2) });
  };
  window.addEventListener("DOMContentLoaded", () => {
    reportHeight();
    if (typeof ResizeObserver !== "undefined") new ResizeObserver(reportHeight).observe(document.getElementById("orx-widget-root") || document.body);
    setTimeout(reportHeight, 120);
  });
})();
</script></head><body><div id="orx-widget-root">${opts.code}</div></body></html>`;
}
