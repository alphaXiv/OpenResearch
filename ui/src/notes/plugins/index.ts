import { getNotePlugin, registerNotePlugin } from "../pluginRegistry.ts";
import type { NotePlugin } from "../pluginTypes.ts";
import { chatPlugin } from "./chatPlugin.tsx";
import { paperPlugin } from "./paperPlugin.tsx";

export interface OfficialExtensionSpec {
  readonly id: string;
  readonly name: string;
  readonly version: string;
  readonly icon: string;
  readonly author: string;
  readonly description: string;
  readonly slashCommands: readonly string[];
  readonly widgets: readonly string[];
  readonly blocks: readonly string[];
}

/**
 * Core built-in OpenResearch Note plugins (strictly mature research bridges):
 * - chat (@openresearch/plugin-chat)
 * - paper (@openresearch/plugin-paper)
 * All other extensions (task-ledger, web-clip, slidev, custom-widget, third-party .orxplugin)
 * are standalone user-installable runtime `.orxplugin` packages managed via `/__notes/plugins`.
 */
export const CORE_BUILTIN_PLUGIN_IDS: ReadonlySet<string> = new Set(["chat", "paper"]);

export const BUILTIN_NOTE_PLUGINS: readonly NotePlugin[] = [
  { ...chatPlugin, version: chatPlugin.version ?? "1.0.0", icon: chatPlugin.icon ?? "💬", origin: "builtin" },
  { ...paperPlugin, version: paperPlugin.version ?? "1.0.0", icon: paperPlugin.icon ?? "📚", origin: "builtin" },
];

export const OFFICIAL_EXTENSION_CATALOG: readonly OfficialExtensionSpec[] = [
  {
    id: "task-ledger",
    name: "task 列表",
    version: "2.0.0",
    icon: "🐞",
    author: "OpenResearch",
    description: "三栏任务 / Bug 追踪清单与思维导图视图，支持类别筛选与内联笔记",
    slashCommands: ["/task-list"],
    widgets: ["bug-ledger"],
    blocks: [],
  },
  {
    id: "slidev",
    name: "Slidev 幻灯片",
    version: "2.0.0",
    icon: "📽️",
    author: "OpenResearch",
    description: "Markdown 科研演示文稿与分页幻灯片卡片（分屏编辑 + Diff 预览）",
    slashCommands: ["/slides"],
    widgets: ["slidev"],
    blocks: [],
  },
  {
    id: "web-clip",
    name: "网页摘录与素材画廊",
    version: "2.0.0",
    icon: "🔖",
    author: "OpenResearch",
    description: "小红书 / B站 / 公众号 / 网页折叠摘录卡与素材库画廊视图",
    slashCommands: ["/clip"],
    widgets: [],
    blocks: ["webClip"],
  },
  {
    id: "custom-widget",
    name: "自定义组件仓库",
    version: "2.0.0",
    icon: "🧩",
    author: "OpenResearch",
    description: "预览、编辑并插入本地与 MCP 自定义沙箱 HTML/JS 组件",
    slashCommands: [],
    widgets: [],
    blocks: [],
  },
];

export function getOfficialExtensionSpec(id: string): OfficialExtensionSpec | undefined {
  return OFFICIAL_EXTENSION_CATALOG.find((item) => item.id === id);
}

export function ensureBuiltinNotePluginsRegistered(): void {
  for (const plugin of BUILTIN_NOTE_PLUGINS) {
    if (!getNotePlugin(plugin.id)) {
      registerNotePlugin(plugin);
    }
  }
}
