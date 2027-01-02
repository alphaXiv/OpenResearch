import { useSyncExternalStore, type ReactNode } from "react";
import type { KnowledgeNote, NoteBlockLike } from "./notesStore.ts";
import type {
  NoteBlockPluginRenderer,
  NoteBlockPluginRenderProps,
  NoteInlinePluginRenderer,
  NoteInlinePluginRenderProps,
  NoteMentionPluginContext,
  NotePastePluginContext,
  NotePlugin,
  NotePluginCanvasOverlayContext,
  NotePluginCanvasOverlayDef,
  NotePluginModalDef,
  NotePluginSidebarViewDef,
  NoteSlashItemDef,
  NoteSlashPluginContext,
  NoteWidgetPluginRenderer,
  NoteWidgetPluginRenderProps,
} from "./pluginTypes.ts";
import type { CoreNativeComponentMeta, NoteComponentEntry } from "./widgetTypes.ts";

const registeredPlugins = new Map<string, NotePlugin>();
const listeners = new Set<() => void>();
let cachedPlugins: readonly NotePlugin[] = [];

function emitChange(): void {
  cachedPlugins = [...registeredPlugins.values()].sort((a, b) => a.layer - b.layer);
  for (const listener of listeners) listener();
}

export function registerNotePlugin(plugin: NotePlugin): () => void {
  registeredPlugins.set(plugin.id, plugin);
  emitChange();
  return () => {
    if (registeredPlugins.get(plugin.id) === plugin) {
      registeredPlugins.delete(plugin.id);
      emitChange();
    }
  };
}

export function registerNotePlugins(plugins: readonly NotePlugin[]): () => void {
  for (const plugin of plugins) registeredPlugins.set(plugin.id, plugin);
  emitChange();
  return () => {
    for (const plugin of plugins) {
      if (registeredPlugins.get(plugin.id) === plugin) registeredPlugins.delete(plugin.id);
    }
    emitChange();
  };
}

export function unregisterNotePlugin(id: string): boolean {
  const deleted = registeredPlugins.delete(id);
  if (deleted) emitChange();
  return deleted;
}

export function clearNotePlugins(): void {
  if (registeredPlugins.size === 0) return;
  registeredPlugins.clear();
  emitChange();
}

export function subscribeNotePlugins(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function notifyNotePluginsChanged(): void {
  emitChange();
}

export function getRegisteredNotePlugins(): readonly NotePlugin[] {
  return cachedPlugins;
}

export function useNotePlugins(): readonly NotePlugin[] {
  return useSyncExternalStore(
    subscribeNotePlugins,
    getRegisteredNotePlugins,
    getRegisteredNotePlugins,
  );
}

export function getNotePlugin(id: string): NotePlugin | undefined {
  return registeredPlugins.get(id);
}

export function getPluginStarterComponents(): readonly NoteComponentEntry[] {
  const out: NoteComponentEntry[] = [];
  for (const plugin of cachedPlugins) {
    if (plugin.starterComponents) out.push(...plugin.starterComponents);
  }
  return out;
}

export function getPluginNativeComponents(): readonly CoreNativeComponentMeta[] {
  const out: CoreNativeComponentMeta[] = [];
  for (const plugin of cachedPlugins) {
    if (plugin.nativeComponents) out.push(...plugin.nativeComponents);
  }
  return out;
}

export function buildPluginCoreBlock(
  componentId: string,
  overrideProps?: Record<string, unknown>,
): { type: string; props: Record<string, string | number | boolean> } | null {
  for (const plugin of cachedPlugins) {
    const built = plugin.buildCoreBlock?.(componentId, overrideProps);
    if (built) return built;
  }
  return null;
}

export function getPluginWidgetRenderer(componentId: string): NoteWidgetPluginRenderer | null {
  for (const plugin of cachedPlugins) {
    const direct = plugin.widgets?.[componentId];
    if (direct) return direct;
  }
  return null;
}

export function renderPluginWidget(ctx: NoteWidgetPluginRenderProps): ReactNode | null {
  const direct = getPluginWidgetRenderer(ctx.componentId);
  if (direct) return direct(ctx);
  for (const plugin of cachedPlugins) {
    const rendered = plugin.renderWidget?.(ctx);
    if (rendered !== null && rendered !== undefined) return rendered;
  }
  return null;
}

export function getPluginBlockRenderer(blockType: string): NoteBlockPluginRenderer | null {
  for (const plugin of cachedPlugins) {
    const renderer = plugin.blocks?.[blockType];
    if (renderer) return renderer;
  }
  return null;
}

export function renderPluginBlock(
  blockType: string,
  props: NoteBlockPluginRenderProps,
): ReactNode | null {
  const renderer = getPluginBlockRenderer(blockType);
  return renderer ? renderer(props) : null;
}

export function getPluginInlineRenderer(inlineType: string): NoteInlinePluginRenderer | null {
  for (const plugin of cachedPlugins) {
    const renderer = plugin.inlineContent?.[inlineType];
    if (renderer) return renderer;
  }
  return null;
}

export function renderPluginInline(
  inlineType: string,
  props: NoteInlinePluginRenderProps,
): ReactNode | null {
  const renderer = getPluginInlineRenderer(inlineType);
  return renderer ? renderer(props) : null;
}

export function getPluginSlashItems(ctx: NoteSlashPluginContext): NoteSlashItemDef[] {
  const out: NoteSlashItemDef[] = [];
  for (const plugin of cachedPlugins) {
    if (plugin.slashItems) out.push(...plugin.slashItems(ctx));
  }
  return out;
}

export async function getPluginMentionItems(
  ctx: NoteMentionPluginContext,
): Promise<NoteSlashItemDef[]> {
  const out: NoteSlashItemDef[] = [];
  for (const plugin of cachedPlugins) {
    if (!plugin.mentionItems) continue;
    const items = await plugin.mentionItems(ctx);
    if (ctx.signal.aborted) return out;
    out.push(...items);
  }
  return out;
}

export function dispatchPluginPaste(ctx: NotePastePluginContext): boolean {
  for (const plugin of cachedPlugins) {
    if (plugin.onPaste?.(ctx)) return true;
  }
  return false;
}

export function findPluginSidebarView(note: KnowledgeNote): NotePluginSidebarViewDef | null {
  for (const plugin of cachedPlugins) {
    const match = plugin.sidebarViews?.find((view) => view.matchesNote(note));
    if (match) return match;
  }
  return null;
}

export function getPluginModals(): NotePluginModalDef[] {
  const out: NotePluginModalDef[] = [];
  for (const plugin of cachedPlugins) {
    if (plugin.modals) out.push(...plugin.modals);
  }
  return out;
}

export function getPluginCanvasOverlays(): NotePluginCanvasOverlayDef[] {
  const out: NotePluginCanvasOverlayDef[] = [];
  for (const plugin of cachedPlugins) {
    if (plugin.canvasOverlays) out.push(...plugin.canvasOverlays);
  }
  return out;
}

export function wrapCanvasWithPluginOverlays(ctx: NotePluginCanvasOverlayContext): ReactNode {
  const overlays = getPluginCanvasOverlays();
  let node = ctx.children;
  for (let i = overlays.length - 1; i >= 0; i -= 1) {
    node = overlays[i].wrapCanvas({ ...ctx, children: node });
  }
  return node;
}

export function preservePluginPendingBlocks(
  baseBlocks: readonly NoteBlockLike[],
  draftBlocks: readonly NoteBlockLike[],
  remoteBlocks: readonly NoteBlockLike[],
): NoteBlockLike[] {
  let current: NoteBlockLike[] = [...remoteBlocks];
  for (const plugin of cachedPlugins) {
    if (plugin.preservePendingBlocks) {
      current = plugin.preservePendingBlocks(baseBlocks, draftBlocks, current);
    }
  }
  return current;
}
