import * as React from "react";
import * as ReactDOM from "react-dom";
import * as jsxRuntime from "react/jsx-runtime";
import { useSyncExternalStore } from "react";
import { Dialog as BaseUiDialog } from "@base-ui/react/dialog";
import { Menu as BaseUiMenu } from "@base-ui/react/menu";
import { VALID_LINK_PROTOCOLS } from "@blocknote/core/extensions";
import { zh as blockNoteZh } from "@blocknote/core/locales";
import { createReactBlockSpec, useBlockNoteContext, useCreateBlockNote } from "@blocknote/react";
import { BlockNoteView } from "@blocknote/shadcn";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import katex from "katex";
import {
  Archive, ArchiveRestore, ArrowDown, ArrowDownToLine, ArrowUp, Blocks, BookOpen, Bookmark,
  BookmarkPlus, Bug, Check, ChevronDown, ChevronLeft, ChevronRight, Code2, Columns3, Compass,
  Copy, Download, Ellipsis, Expand, ExternalLink, Eye, FileText, Film, Filter, Flag, Folder,
  FolderClock, FolderOpen, GitBranch, GitBranchPlus, Globe, Grid2X2, GripVertical, History,
  Image, ImageOff, ImagePlus, Info, Layers, LayoutGrid, Library, Link2, List, ListFilter,
  ListTree, Loader2, LocateFixed, Maximize2, MessagesSquare, Minimize2, Minus, MoreHorizontal,
  NotebookPen, NotebookText, PanelRight, Pencil, PictureInPicture2, Pin, PinOff, Play, Plus,
  Presentation, Puzzle, Redo2, RefreshCw, RotateCcw, Search, Server, Settings, Sigma,
  SlidersHorizontal, Sparkles, Star, Tag, Target, Terminal, Trash2, Undo2, Upload, Wand2, X, Zap,
} from "lucide-react";
import {
  buildBlockDeepLink, buildComponentLink, parseComponentLink, releaseNoteCardSelection,
} from "./blockActionHelpers";
import { appendCopyAiPrompt } from "./copyAiPrompt";
import {
  Button, createChatSession, Dialog, DialogContent, EscapeScope, IconButton, IconButtonLink,
  ImageModal, isBackendApiPath, m, Md, MenuItem, openSideChat, showAlert, taskLocation, Tooltip,
  useWorkspace, WorkspaceDomContext,
} from "./host";
import { notesLabels } from "./labels";
import { NoteCardFrame, ToggleTriangle, useCapsulePinActions } from "./NoteCardFrame";
import { NoteEditorBoundary, useEditorTables } from "./NoteEditorBoundary";
import { NotesHostContext } from "./NotesContext";
import { NotesLinkToolbar } from "./NotesLinkToolbar";
import {
  BlockFullscreenOverlay, CapsuleIconButton, ConfirmDeleteButton, handleMarkdownTextareaShortcut,
  InlineRenameInput, NotesModal, NotesSegmentedTabs, OpenBlockTabButton,
} from "./NotesUiPrimitives";
import { SandboxedWidgetFrame } from "./NotesWidgetBlock";
import { BlockMenuActionsContext } from "./NotionDragHandleMenu";
import { copyToClipboard } from "./notesClipboard";
import {
  collectMediaAssetToNotes, detectSocialPlatform, MEDIA_ASSET_NOTE_ID, parseSocialShareInput,
  recoverMissingNoteBlock, uploadNoteMediaFile,
} from "./notesStore";
import {
  notifyNotePluginsChanged, registerNotePlugin, unregisterNotePlugin,
} from "./pluginRegistry";
import type { NotePlugin } from "./pluginTypes";
import { loadChatAppearance, resolveChatAppearance, saveChatAppearance } from "./plugins/chat/chatAppearance";
import { buildSideChatTree } from "./plugins/chat/chatEmbedHelpers";
import { CORE_BUILTIN_PLUGIN_IDS, OFFICIAL_EXTENSION_CATALOG } from "./plugins/index";
import { centeredResizableWidthStyle, startSymmetricalResize } from "./resizeHelpers";
import { deleteNoteComponent, saveNoteComponent, useNoteComponents } from "./widgetStore";
import { isValidComponentId } from "./widgetTypes";

export const PLUGINS_SSE_EVENT = "orx:notes-plugins-sse";
const SDK_GLOBAL_KEY = ["__", "ORX_NOTE_SDK", "__"].join("");

const SDK_LUCIDE_ICONS = {
  Archive, ArchiveRestore, ArrowDown, ArrowDownToLine, ArrowUp, Blocks, BookOpen, Bookmark,
  BookmarkPlus, Bug, Check, ChevronDown, ChevronLeft, ChevronRight, Code2, Columns3, Compass,
  Copy, Download, Ellipsis, Expand, ExternalLink, Eye, FileText, Film, Filter, Flag, Folder,
  FolderClock, FolderOpen, GitBranch, GitBranchPlus, Globe, Grid2X2, GripVertical, History,
  Image, ImageOff, ImagePlus, Info, Layers, LayoutGrid, Library, Link2, List, ListFilter,
  ListTree, Loader2, LocateFixed, Maximize2, MessagesSquare, Minimize2, Minus, MoreHorizontal,
  NotebookPen, NotebookText, PanelRight, Pencil, PictureInPicture2, Pin, PinOff, Play, Plus,
  Presentation, Puzzle, Redo2, RefreshCw, RotateCcw, Search, Server, Settings, Sigma,
  SlidersHorizontal, Sparkles, Star, Tag, Target, Terminal, Trash2, Undo2, Upload, Wand2, X, Zap,
} as const;

const SDK_BASE_UI = {
  Dialog: BaseUiDialog,
  Menu: BaseUiMenu,
} as const;

const SDK_BLOCKNOTE = {
  VALID_LINK_PROTOCOLS,
  zh: blockNoteZh,
  useBlockNoteContext,
  useCreateBlockNote,
  createReactBlockSpec,
  BlockNoteView,
} as const;

const SDK_REACT_QUERY = {
  useQuery,
  useQueryClient,
} as const;

const SDK_HOST = {
  Button,
  createChatSession,
  Dialog,
  DialogContent,
  EscapeScope,
  IconButton,
  IconButtonLink,
  ImageModal,
  isBackendApiPath,
  m,
  Md,
  MenuItem,
  openSideChat,
  showAlert,
  taskLocation,
  Tooltip,
  useWorkspace,
  WorkspaceDomContext,
} as const;

const SDK_UI = {
  BlockFullscreenOverlay,
  BlockMenuActionsContext,
  CapsuleIconButton,
  ConfirmDeleteButton,
  handleMarkdownTextareaShortcut,
  InlineRenameInput,
  NoteCardFrame,
  NoteEditorBoundary,
  NotesHostContext,
  notesLabels,
  NotesLinkToolbar,
  NotesModal,
  NotesSegmentedTabs,
  OpenBlockTabButton,
  SandboxedWidgetFrame,
  ToggleTriangle,
  useCapsulePinActions,
  useEditorTables,
} as const;

const SDK_UTILS = {
  appendCopyAiPrompt,
  buildBlockDeepLink,
  buildComponentLink,
  centeredResizableWidthStyle,
  copyToClipboard,
  parseComponentLink,
  releaseNoteCardSelection,
  startSymmetricalResize,
} as const;

const SDK_STORE = {
  collectMediaAssetToNotes,
  deleteNoteComponent,
  detectSocialPlatform,
  isValidComponentId,
  MEDIA_ASSET_NOTE_ID,
  parseSocialShareInput,
  recoverMissingNoteBlock,
  saveNoteComponent,
  uploadNoteMediaFile,
  useNoteComponents,
} as const;

const SDK_CHAT = {
  buildSideChatTree,
  loadChatAppearance,
  loadChatEmbed: () => import("./plugins/chat/NotesChatEmbed"),
  loadChatMindMap: () => import("./plugins/chat/NotesChatMindMap"),
  resolveChatAppearance,
  saveChatAppearance,
} as const;

export interface OrxNoteSdk {
  readonly version: "1.0.0";
  readonly React: typeof React;
  readonly ReactDOM: typeof ReactDOM;
  readonly jsxRuntime: typeof jsxRuntime;
  readonly LucideIcons: typeof SDK_LUCIDE_ICONS;
  readonly BaseUi: typeof SDK_BASE_UI;
  readonly BlockNote: typeof SDK_BLOCKNOTE;
  readonly ReactQuery: typeof SDK_REACT_QUERY;
  readonly katex: typeof katex;
  readonly host: typeof SDK_HOST;
  readonly ui: typeof SDK_UI;
  readonly utils: typeof SDK_UTILS;
  readonly store: typeof SDK_STORE;
  readonly chat: typeof SDK_CHAT;
  readonly NoteCardFrame: typeof NoteCardFrame;
  readonly ToggleTriangle: typeof ToggleTriangle;
  readonly useCapsulePinActions: typeof useCapsulePinActions;
  readonly NotesHostContext: typeof NotesHostContext;
  readonly CapsuleIconButton: typeof CapsuleIconButton;
  readonly OpenBlockTabButton: typeof OpenBlockTabButton;
  readonly NotesModalShell: typeof NotesModal;
  readonly NotesModal: typeof NotesModal;
  readonly registerNotePlugin: typeof registerNotePlugin;
  readonly unregisterNotePlugin: typeof unregisterNotePlugin;
  readonly notifyNotePluginsChanged: typeof notifyNotePluginsChanged;
  readonly showAlert: typeof showAlert;
}

export interface ExtensionManifest {
  id: string;
  name: string;
  version: string;
  description?: string;
  icon?: string;
  author?: string;
  slashCommands?: string[];
  widgets?: string[];
  blocks?: string[];
}

export interface InstalledExtensionRecord {
  manifest: ExtensionManifest;
  enabled: boolean;
  updatedAt: number;
  entryUrl: string;
  styleUrl: string | null;
}

export interface CatalogExtensionRecord {
  manifest: ExtensionManifest;
  fileName?: string;
  installed: boolean;
  enabled: boolean;
  source: "disk" | "official";
}

export interface ExtensionHostSnapshot {
  loaded: boolean;
  loading: boolean;
  pluginsDir: string;
  catalogDir: string | null;
  installed: readonly InstalledExtensionRecord[];
  catalog: readonly CatalogExtensionRecord[];
  runtimeErrors: Readonly<Record<string, string>>;
  loadError: string | null;
}

function isObj(v: unknown): v is Record<string, unknown> {
  return Boolean(v && typeof v === "object" && !Array.isArray(v));
}

function readStringArray(v: unknown): string[] | undefined {
  if (!Array.isArray(v)) return undefined;
  const out: string[] = [];
  for (const item of v) {
    if (typeof item === "string" && item.trim().length > 0) out.push(item);
  }
  return out;
}

function parseManifest(raw: unknown): ExtensionManifest | null {
  if (!isObj(raw) || typeof raw.id !== "string" || !raw.id.trim()) return null;
  return {
    id: raw.id.trim(),
    name: typeof raw.name === "string" && raw.name.trim() ? raw.name.trim() : raw.id.trim(),
    version: typeof raw.version === "string" && raw.version.trim() ? raw.version.trim() : "1.0.0",
    description: typeof raw.description === "string" ? raw.description : undefined,
    icon: typeof raw.icon === "string" ? raw.icon : undefined,
    author: typeof raw.author === "string" ? raw.author : undefined,
    slashCommands: readStringArray(raw.slashCommands),
    widgets: readStringArray(raw.widgets),
    blocks: readStringArray(raw.blocks),
  };
}

function parseInstalledRecord(raw: unknown): InstalledExtensionRecord | null {
  if (!isObj(raw)) return null;
  const manifest = parseManifest(raw.manifest);
  if (!manifest || typeof raw.entryUrl !== "string") return null;
  return {
    manifest,
    enabled: raw.enabled !== false,
    updatedAt: typeof raw.updatedAt === "number" ? raw.updatedAt : 0,
    entryUrl: raw.entryUrl,
    styleUrl: typeof raw.styleUrl === "string" && raw.styleUrl ? raw.styleUrl : null,
  };
}

function parseDiskCatalogRecord(raw: unknown): CatalogExtensionRecord | null {
  if (!isObj(raw)) return null;
  const manifest = parseManifest(raw.manifest);
  if (!manifest) return null;
  return {
    manifest,
    fileName: typeof raw.fileName === "string" ? raw.fileName : undefined,
    installed: Boolean(raw.installed),
    enabled: Boolean(raw.enabled),
    source: "disk",
  };
}

function isNotePluginLike(v: unknown): v is NotePlugin {
  return (
    isObj(v) &&
    typeof v.id === "string" &&
    typeof v.name === "string" &&
    (v.layer === 1 || v.layer === 2 || v.layer === 3)
  );
}

function readErrorMsg(body: unknown, fallback: string): string {
  if (isObj(body) && typeof body.error === "string" && body.error) return body.error;
  return fallback;
}

const sdkInstance: OrxNoteSdk = {
  version: "1.0.0",
  React,
  ReactDOM,
  jsxRuntime,
  LucideIcons: SDK_LUCIDE_ICONS,
  BaseUi: SDK_BASE_UI,
  BlockNote: SDK_BLOCKNOTE,
  ReactQuery: SDK_REACT_QUERY,
  katex,
  host: SDK_HOST,
  ui: SDK_UI,
  utils: SDK_UTILS,
  store: SDK_STORE,
  chat: SDK_CHAT,
  NoteCardFrame,
  ToggleTriangle,
  useCapsulePinActions,
  NotesHostContext,
  CapsuleIconButton,
  OpenBlockTabButton,
  NotesModalShell: NotesModal,
  NotesModal,
  registerNotePlugin,
  unregisterNotePlugin,
  notifyNotePluginsChanged,
  showAlert,
};

export function installOrxNoteSdkGlobal(): OrxNoteSdk {
  if (typeof window !== "undefined") {
    Object.defineProperty(window, SDK_GLOBAL_KEY, {
      value: sdkInstance,
      configurable: true,
      writable: true,
    });
  }
  return sdkInstance;
}

export function getOrxNoteSdk(): OrxNoteSdk {
  return installOrxNoteSdkGlobal();
}

function mergeCatalog(
  diskCatalog: readonly CatalogExtensionRecord[],
  installed: readonly InstalledExtensionRecord[],
): CatalogExtensionRecord[] {
  const installedMap = new Map(installed.map((item) => [item.manifest.id, item]));
  const byId = new Map<string, CatalogExtensionRecord>();
  for (const item of diskCatalog) {
    const inst = installedMap.get(item.manifest.id);
    byId.set(item.manifest.id, {
      ...item,
      installed: Boolean(inst),
      enabled: Boolean(inst?.enabled),
    });
  }
  for (const spec of OFFICIAL_EXTENSION_CATALOG) {
    if (byId.has(spec.id)) continue;
    const inst = installedMap.get(spec.id);
    byId.set(spec.id, {
      manifest: {
        id: spec.id,
        name: spec.name,
        version: spec.version,
        icon: spec.icon,
        author: spec.author,
        description: spec.description,
        slashCommands: [...spec.slashCommands],
        widgets: [...spec.widgets],
        blocks: [...spec.blocks],
      },
      installed: Boolean(inst),
      enabled: Boolean(inst?.enabled),
      source: "official",
    });
  }
  return [...byId.values()];
}

const loadedEntryById = new Map<string, string>();
const reloadSeqById = new Map<string, number>();
const listeners = new Set<() => void>();
let started = false;
let syncInFlight: Promise<ExtensionHostSnapshot> | null = null;
let syncPending = false;

let snapshot: ExtensionHostSnapshot = {
  loaded: false,
  loading: false,
  pluginsDir: "~/.local/share/openresearch/notes-plugins",
  catalogDir: null,
  installed: [],
  catalog: mergeCatalog([], []),
  runtimeErrors: {},
  loadError: null,
};

function emit(): void {
  for (const listener of listeners) listener();
}

function syncExtensionStyle(id: string, styleUrl: string | null): Promise<void> {
  if (typeof document === "undefined") return Promise.resolve();
  const selector = `link[data-orx-ext-style="${CSS.escape(id)}"]`;
  const existing = document.head.querySelector<HTMLLinkElement>(selector);
  if (!styleUrl) {
    existing?.remove();
    return Promise.resolve();
  }
  if (existing?.getAttribute("href") === styleUrl) {
    return Promise.resolve();
  }
  return new Promise((resolve) => {
    const link = existing ?? document.createElement("link");
    let settled = false;
    const done = () => {
      if (settled) return;
      settled = true;
      resolve();
    };
    const timer = window.setTimeout(done, 1200);
    link.onload = () => {
      window.clearTimeout(timer);
      done();
    };
    link.onerror = () => {
      window.clearTimeout(timer);
      done();
    };
    link.rel = "stylesheet";
    link.href = styleUrl;
    link.setAttribute("data-orx-ext-style", id);
    if (!existing) document.head.appendChild(link);
  });
}

function isPluginFactory(v: unknown): v is (sdk: OrxNoteSdk) => unknown {
  return typeof v === "function";
}

async function resolveModulePlugin(
  mod: unknown,
  sdk: OrxNoteSdk,
): Promise<NotePlugin | null> {
  if (!isObj(mod)) return null;
  const def = mod.default;
  if (isPluginFactory(def)) {
    const out: unknown = await def(sdk);
    return isNotePluginLike(out) ? out : null;
  }
  if (isNotePluginLike(def)) return def;
  const { createPlugin } = mod;
  if (isPluginFactory(createPlugin)) {
    const out: unknown = await createPlugin(sdk);
    return isNotePluginLike(out) ? out : null;
  }
  if (isNotePluginLike(mod.plugin)) return mod.plugin;
  return null;
}

async function loadDynamicExtension(rec: InstalledExtensionRecord): Promise<void> {
  const sdk = installOrxNoteSdkGlobal();
  await syncExtensionStyle(rec.manifest.id, rec.styleUrl);
  const reloadSeq = reloadSeqById.get(rec.manifest.id) ?? 0;
  const sep = rec.entryUrl.includes("?") ? "&" : "?";
  const importUrl = reloadSeq > 0 ? `${rec.entryUrl}${sep}r=${String(reloadSeq)}` : rec.entryUrl;
  const mod: unknown = await import(importUrl);
  const resolved = await resolveModulePlugin(mod, sdk);
  if (resolved) {
    registerNotePlugin({
      ...resolved,
      id: rec.manifest.id,
      version: rec.manifest.version,
      icon: resolved.icon ?? rec.manifest.icon,
      origin: "extension",
    });
  } else {
    notifyNotePluginsChanged();
  }
  loadedEntryById.set(rec.manifest.id, rec.entryUrl);
}

function unloadDynamicExtension(id: string): void {
  if (CORE_BUILTIN_PLUGIN_IDS.has(id)) return;
  if (loadedEntryById.delete(id)) {
    reloadSeqById.set(id, (reloadSeqById.get(id) ?? 0) + 1);
  }
  void syncExtensionStyle(id, null);
  unregisterNotePlugin(id);
}

export async function syncInstalledExtensions(): Promise<ExtensionHostSnapshot> {
  if (syncInFlight) {
    syncPending = true;
    return syncInFlight;
  }
  installOrxNoteSdkGlobal();
  snapshot = { ...snapshot, loading: true };
  emit();

  syncInFlight = (async () => {
    try {
      const res = await fetch("/__notes/plugins", { cache: "no-store" });
      if (!res.ok || !(res.headers.get("content-type") ?? "").includes("application/json")) {
        const errBody: unknown = await res.json().catch(() => null);
        const loadError = readErrorMsg(errBody, `加载插件列表失败 (HTTP ${res.status})`);
        snapshot = { ...snapshot, loaded: true, loading: false, loadError };
        emit();
        return snapshot;
      }
      const data: unknown = await res.json();
      const installed =
        isObj(data) && Array.isArray(data.installed)
          ? data.installed.map(parseInstalledRecord).filter((x): x is InstalledExtensionRecord => x !== null)
          : [];
      const diskCatalog =
        isObj(data) && Array.isArray(data.catalog)
          ? data.catalog.map(parseDiskCatalogRecord).filter((x): x is CatalogExtensionRecord => x !== null)
          : [];
      const pluginsDir =
        isObj(data) && typeof data.pluginsDir === "string" && data.pluginsDir
          ? data.pluginsDir
          : snapshot.pluginsDir;
      const catalogDir =
        isObj(data) && typeof data.catalogDir === "string" ? data.catalogDir : null;

      const enabledIds = new Set(installed.filter((item) => item.enabled).map((item) => item.manifest.id));
      for (const loadedId of [...loadedEntryById.keys()]) {
        if (!enabledIds.has(loadedId)) unloadDynamicExtension(loadedId);
      }

      const nextErrors: Record<string, string> = {};
      for (const rec of installed) {
        const { id } = rec.manifest;
        if (CORE_BUILTIN_PLUGIN_IDS.has(id)) continue;
        if (!rec.enabled) {
          unloadDynamicExtension(id);
          continue;
        }
        if (loadedEntryById.get(id) === rec.entryUrl) {
          await syncExtensionStyle(id, rec.styleUrl);
          continue;
        }
        try {
          await loadDynamicExtension(rec);
        } catch (err) {
          nextErrors[id] = err instanceof Error ? err.message : String(err);
        }
      }

      snapshot = {
        loaded: true,
        loading: false,
        pluginsDir,
        catalogDir,
        installed,
        catalog: mergeCatalog(diskCatalog, installed),
        runtimeErrors: nextErrors,
        loadError: null,
      };
      emit();
      return snapshot;
    } catch (err) {
      const loadError = err instanceof Error ? err.message : String(err);
      snapshot = { ...snapshot, loaded: true, loading: false, loadError };
      emit();
      return snapshot;
    } finally {
      syncInFlight = null;
      if (syncPending) {
        syncPending = false;
        void syncInstalledExtensions();
      }
    }
  })();

  return syncInFlight;
}

export function ensureExtensionHostStarted(): void {
  installOrxNoteSdkGlobal();
  if (started || typeof window === "undefined") return;
  started = true;
  window.addEventListener(PLUGINS_SSE_EVENT, () => {
    void syncInstalledExtensions();
  });
  void syncInstalledExtensions();
}

export function getExtensionHostSnapshot(): ExtensionHostSnapshot {
  return snapshot;
}

export function useNoteExtensions(): ExtensionHostSnapshot {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      ensureExtensionHostStarted();
      return () => {
        listeners.delete(cb);
      };
    },
    getExtensionHostSnapshot,
    getExtensionHostSnapshot,
  );
}

export async function installExtensionPackage(pkg: unknown): Promise<InstalledExtensionRecord> {
  const res = await fetch("/__notes/plugins", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(pkg),
  });
  const data: unknown = await res.json().catch(() => ({ error: `HTTP ${res.status}` }));
  if (!res.ok) {
    throw new Error(readErrorMsg(data, `安装插件失败 (${res.status})`));
  }
  await syncInstalledExtensions();
  const rec = isObj(data) ? parseInstalledRecord(data.plugin) : null;
  if (!rec) throw new Error("服务器未返回有效的插件元数据");
  return rec;
}

export async function installExtensionFromCatalog(
  id: string,
  source: "disk" | "official",
): Promise<InstalledExtensionRecord> {
  if (source !== "disk") {
    throw new Error(`未在本地扩展目录找到 ${id}.orxplugin，请拖放或选择本地 .orxplugin 包安装`);
  }
  return installExtensionPackage({ installFromCatalogId: id });
}

export async function installExtensionFromFile(file: File): Promise<InstalledExtensionRecord> {
  const text = await file.text();
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new Error("无效的 .orxplugin JSON 文件");
  }
  return installExtensionPackage(parsed);
}

export async function setExtensionEnabled(id: string, enabled: boolean): Promise<void> {
  const res = await fetch(`/__notes/plugins/${encodeURIComponent(id)}`, {
    method: "PATCH",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ enabled }),
  });
  const data: unknown = await res.json().catch(() => ({ error: `HTTP ${res.status}` }));
  if (!res.ok) {
    throw new Error(readErrorMsg(data, `更新插件状态失败 (${res.status})`));
  }
  if (!enabled) unloadDynamicExtension(id);
  await syncInstalledExtensions();
}

export async function uninstallExtension(id: string): Promise<void> {
  const res = await fetch(`/__notes/plugins/${encodeURIComponent(id)}`, {
    method: "DELETE",
  });
  const data: unknown = await res.json().catch(() => ({ error: `HTTP ${res.status}` }));
  if (!res.ok) {
    throw new Error(readErrorMsg(data, `卸载插件失败 (${res.status})`));
  }
  unloadDynamicExtension(id);
  await syncInstalledExtensions();
}
