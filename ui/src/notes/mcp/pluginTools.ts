/// <reference types="node" />
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import {
  isPlainObject, parseJsonObject, STATE_DIR, toText, type McpPluginPack, type ToolResult,
} from "./shared.ts";

export const PLUGINS_DIR = process.env.ORX_NOTES_PLUGINS_DIR || join(STATE_DIR, "notes-plugins");
const PLUGIN_ID_RE = /^[a-z0-9][a-z0-9-]{1,48}$/;
const CORE_BUILTIN_IDS = new Set(["chat", "paper"]);

const OFFICIAL_SPECS: readonly {
  id: string;
  name: string;
  version: string;
  icon: string;
  description: string;
  slashCommands: readonly string[];
  widgets: readonly string[];
  blocks: readonly string[];
}[] = [
  { id: "task-ledger", name: "任务与 Bug 清单", version: "1.0.0", icon: "🐞", description: "三栏任务 / Bug 追踪清单与思维导图视图", slashCommands: ["/task-list"], widgets: ["bug-ledger"], blocks: [] },
  { id: "web-clip", name: "网页摘录与素材画廊", version: "1.0.0", icon: "🔖", description: "小红书 / B站 / 公众号 / 网页折叠摘录卡与素材画廊", slashCommands: ["/clip"], widgets: [], blocks: ["webClip"] },
  { id: "slidev", name: "Slidev 幻灯片", version: "1.0.0", icon: "📽️", description: "Markdown 科研演示文稿与分页幻灯片", slashCommands: ["/slides"], widgets: ["slidev"], blocks: [] },
  { id: "custom-widget", name: "自定义组件仓库", version: "1.0.0", icon: "🧩", description: "预览、管理并插入本地与 MCP 自定义沙箱组件", slashCommands: [], widgets: [], blocks: [] },
];

function validPluginId(id: string): boolean {
  return PLUGIN_ID_RE.test(id);
}

function checkPluginId(id: string): string {
  const clean = id.trim();
  if (CORE_BUILTIN_IDS.has(clean)) throw new Error(`Core built-in plugin cannot be modified: ${clean}`);
  if (!validPluginId(clean)) throw new Error(`Invalid plugin id: ${clean}`);
  return clean;
}

function resolveCatalogDir(): string | null {
  const envDir = process.env.ORX_NOTES_CATALOG_DIR?.trim();
  if (envDir && existsSync(envDir) && statSync(envDir).isDirectory()) return envDir;
  for (const rel of ["note-extensions/dist", "note-extensions"]) {
    const candidate = resolve(process.cwd(), rel);
    if (existsSync(candidate) && statSync(candidate).isDirectory()) return candidate;
  }
  return null;
}

function readDisabledSet(): Set<string> {
  const regPath = join(PLUGINS_DIR, "registry.json");
  if (!existsSync(regPath)) return new Set();
  const obj = parseJsonObject(readFileSync(regPath, "utf8"));
  const list: readonly unknown[] = obj && Array.isArray(obj.disabled) ? obj.disabled : [];
  const out = new Set<string>();
  for (const item of list) {
    if (typeof item === "string" && validPluginId(item)) out.add(item);
  }
  return out;
}

function writeDisabledSet(disabled: Set<string>): void {
  mkdirSync(PLUGINS_DIR, { recursive: true });
  writeFileSync(
    join(PLUGINS_DIR, "registry.json"),
    JSON.stringify({ disabled: [...disabled].sort((a, b) => a.localeCompare(b)) }, null, 2),
    "utf8",
  );
}

export function listPluginsData(): ToolResult {
  mkdirSync(PLUGINS_DIR, { recursive: true });
  const disabled = readDisabledSet();
  const installed: Array<{ manifest: Record<string, unknown>; enabled: boolean }> = [];
  const installedIds = new Set<string>();
  for (const entry of readdirSync(PLUGINS_DIR, { withFileTypes: true })) {
    if (!entry.isDirectory() || !validPluginId(entry.name)) continue;
    const mPath = join(PLUGINS_DIR, entry.name, "manifest.json");
    const ePath = join(PLUGINS_DIR, entry.name, "index.js");
    if (!existsSync(mPath) || !existsSync(ePath)) continue;
    const manifest = parseJsonObject(readFileSync(mPath, "utf8"));
    if (!manifest) continue;
    manifest.id = entry.name;
    installedIds.add(entry.name);
    installed.push({ manifest, enabled: !disabled.has(entry.name) });
  }
  installed.sort((a, b) => toText(a.manifest.id).localeCompare(toText(b.manifest.id)));

  const catalogDir = resolveCatalogDir();
  const catalogById = new Map<string, Record<string, unknown>>();
  if (catalogDir) {
    for (const fname of readdirSync(catalogDir)) {
      if (!fname.endsWith(".orxplugin")) continue;
      const pkg = parseJsonObject(readFileSync(join(catalogDir, fname), "utf8"));
      const manifest = pkg && isPlainObject(pkg.manifest) ? pkg.manifest : null;
      const id = manifest ? toText(manifest.id).trim() : "";
      if (!id || !validPluginId(id) || CORE_BUILTIN_IDS.has(id)) continue;
      catalogById.set(id, {
        manifest: { ...manifest, id },
        fileName: fname,
        source: "disk",
        installed: installedIds.has(id),
        enabled: installedIds.has(id) && !disabled.has(id),
      });
    }
  }
  for (const spec of OFFICIAL_SPECS) {
    if (catalogById.has(spec.id)) continue;
    catalogById.set(spec.id, {
      manifest: { ...spec, author: "OpenResearch" },
      source: "official",
      installed: installedIds.has(spec.id),
      enabled: installedIds.has(spec.id) && !disabled.has(spec.id),
    });
  }

  return {
    pluginsDir: PLUGINS_DIR,
    catalogDir,
    builtins: [
      { id: "chat", name: "嵌入对话 · 思维导图", version: "1.0.0", origin: "builtin" },
      { id: "paper", name: "文献精读与引用系统", version: "1.0.0", origin: "builtin" },
    ],
    installed,
    catalog: [...catalogById.values()],
  };
}

export function installPluginData(fileOrId: string): ToolResult {
  const target = fileOrId.trim();
  if (!target) throw new Error("Usage: plugin install <file.orxplugin | catalog-id>");
  let pkg: Record<string, unknown> | null = null;
  if (existsSync(target) && statSync(target).isFile()) {
    pkg = parseJsonObject(readFileSync(target, "utf8"));
    if (!pkg) throw new Error(`Invalid .orxplugin JSON file: ${target}`);
  } else {
    const cid = checkPluginId(target);
    const cdir = resolveCatalogDir();
    const diskPkg = cdir ? join(cdir, `${cid}.orxplugin`) : null;
    if (diskPkg && existsSync(diskPkg) && statSync(diskPkg).isFile()) {
      pkg = parseJsonObject(readFileSync(diskPkg, "utf8"));
    } else {
      throw new Error(
        `Catalog package ${cid}.orxplugin not found (set ORX_NOTES_CATALOG_DIR or pass a .orxplugin file path).`,
      );
    }
  }
  if (!pkg) throw new Error(`Failed to parse plugin package: ${target}`);
  const fmt = toText(pkg.format).trim();
  if (fmt && fmt !== "orxplugin/v1") throw new Error(`Unsupported plugin format: ${fmt}`);
  const manifest = isPlainObject(pkg.manifest) ? { ...pkg.manifest } : null;
  if (!manifest) throw new Error("Missing manifest object in .orxplugin package.");
  const id = checkPluginId(toText(manifest.id));
  const entryJs = typeof pkg.entryJs === "string" ? pkg.entryJs : "";
  if (!entryJs.trim()) throw new Error("Missing non-empty entryJs in .orxplugin package.");
  manifest.id = id;
  if (!toText(manifest.name).trim()) manifest.name = id;
  if (!toText(manifest.version).trim()) manifest.version = "1.0.0";

  const dir = join(PLUGINS_DIR, id);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "index.js"), entryJs, "utf8");
  const stylePath = join(dir, "style.css");
  if (typeof pkg.styleCss === "string" && pkg.styleCss.trim()) {
    writeFileSync(stylePath, pkg.styleCss, "utf8");
  } else if (existsSync(stylePath)) {
    rmSync(stylePath, { force: true });
  }
  writeFileSync(join(dir, "manifest.json"), JSON.stringify(manifest, null, 2), "utf8");
  const disabled = readDisabledSet();
  if (disabled.delete(id)) writeDisabledSet(disabled);
  return { ok: true, id, enabled: true, manifest, pluginsDir: PLUGINS_DIR };
}

export function setPluginEnabledData(rawId: string, enabled: boolean): ToolResult {
  const id = checkPluginId(rawId);
  if (!existsSync(join(PLUGINS_DIR, id, "manifest.json"))) {
    throw new Error(`Plugin not installed: ${id}`);
  }
  const disabled = readDisabledSet();
  if (enabled) disabled.delete(id);
  else disabled.add(id);
  writeDisabledSet(disabled);
  return { ok: true, id, enabled };
}

export function removePluginData(rawId: string): ToolResult {
  const id = checkPluginId(rawId);
  rmSync(join(PLUGINS_DIR, id), { recursive: true, force: true });
  const disabled = readDisabledSet();
  if (disabled.delete(id)) writeDisabledSet(disabled);
  return { ok: true, id, removed: true };
}

export const extensionPluginMcp: McpPluginPack = {
  id: "extensions",
  name: "User-Installable .orxplugin Extensions",
  tools: [
    {
      name: "list_plugins",
      description: "List built-in core plugins, installed .orxplugin extensions, and available catalog packages.",
      inputSchema: { type: "object", properties: {} },
      run: () => listPluginsData(),
    },
    {
      name: "install_plugin",
      description: "Install a .orxplugin package from a local file path or catalog id (e.g. task-ledger, web-clip, slidev, custom-widget).",
      inputSchema: { type: "object", properties: { target: { type: "string" } }, required: ["target"] },
      run: (args) => installPluginData(toText(args.target)),
    },
    {
      name: "set_plugin_enabled",
      description: "Enable or disable an installed user extension plugin by id.",
      inputSchema: { type: "object", properties: { id: { type: "string" }, enabled: { type: "boolean" } }, required: ["id", "enabled"] },
      run: (args) => setPluginEnabledData(toText(args.id), Boolean(args.enabled)),
    },
    {
      name: "remove_plugin",
      description: "Uninstall a user-installed .orxplugin extension by id.",
      inputSchema: { type: "object", properties: { id: { type: "string" } }, required: ["id"] },
      run: (args) => removePluginData(toText(args.id)),
    },
  ],
};
