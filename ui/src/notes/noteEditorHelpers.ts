import { useEffect, useState } from "react";
import { VALID_LINK_PROTOCOLS } from "@blocknote/core/extensions";
import { parseComponentLink } from "./blockActionHelpers";
import type { notesSchema } from "./notesBlocks";
import { loadNotesSurfaceTheme, NOTE_COVER_THEMES, type NoteBlockLike, type NoteCoverTheme, type NoteFontStyle, type NotesSurfaceTheme } from "./notesStore";
import type { NotePluginEditorBridge } from "./pluginTypes";

export const INTERNAL_NOTE_URL_PREFIX = "orx-note://";

export function isValidNotesLink(href: string): boolean {
  if (/^orx-note:\/\/[\w-]+(?:#[\w-]+)?$/.test(href)) return true;
  if (parseComponentLink(href)) return true;
  try {
    return VALID_LINK_PROTOCOLS.includes(new URL(href, window.location.href).protocol.slice(0, -1));
  } catch {
    return false;
  }
}

export const NOTES_CARD_ISLAND_SELECTOR = [
  ".orx-chat-embed", ".orx-paper-card", ".orx-web-clip", ".orx-widget-block",
  ".orx-media-asset", ".orx-math-block", ".orx-inline-math", ".orx-callout-block",
].join(",");

export function titleMatchScore(title: string, queryLower: string): number {
  if (!queryLower) return 1;
  const t = title.toLowerCase();
  if (t === queryLower) return 100;
  if (t.startsWith(queryLower)) return 80;
  if (t.includes(queryLower)) return 60;
  return 0;
}

export const TIPTAP_EDITOR_KEY = "_tiptapEditor" as const;
export const INLINE_LEAF_SENTINEL = "\uE000";

export function asText(v: unknown): string {
  return typeof v === "string" ? v : "";
}

export function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

export function isNoteBlockLike(v: unknown): v is NoteBlockLike {
  return isRecord(v);
}

export function toNoteBlocks(blocks: readonly unknown[]): NoteBlockLike[] {
  return blocks.filter(isNoteBlockLike);
}

export function toNoteBlock(value: unknown): NoteBlockLike {
  return isNoteBlockLike(value) ? value : {};
}

export function isNotesPartialBlock(v: unknown): v is typeof notesSchema.PartialBlock {
  return isRecord(v);
}

export function toInitialContent(blocks: readonly unknown[]): (typeof notesSchema.PartialBlock)[] | undefined {
  const valid = blocks.filter(isNotesPartialBlock);
  return valid.length > 0 ? valid : undefined;
}

export function cloneBlocks(blocks: readonly NoteBlockLike[]): NoteBlockLike[] {
  const parsed: unknown = JSON.parse(JSON.stringify(blocks));
  return Array.isArray(parsed) ? parsed.filter(isNoteBlockLike) : [];
}

export function isNoteCoverTheme(key: string): key is NoteCoverTheme {
  return Object.prototype.hasOwnProperty.call(NOTE_COVER_THEMES, key);
}

export function isCardIslandEventTarget(target: EventTarget | null): boolean {
  return target instanceof Element && Boolean(target.closest(NOTES_CARD_ISLAND_SELECTOR));
}

export function closestAnchor(target: EventTarget | null, selector: string): HTMLAnchorElement | null {
  return target instanceof Element ? target.closest<HTMLAnchorElement>(selector) : null;
}

export interface LooseBlockEditor {
  document: unknown[];
  replaceBlocks(toRemove: unknown[], replacements: unknown[]): unknown;
  insertBlocks(blocksToInsert: unknown[], referenceBlock: unknown, placement?: "before" | "after"): { id: string }[];
  updateBlock(blockToUpdate: unknown, update: unknown): unknown;
  removeBlocks(blocksToRemove: unknown[]): unknown;
  insertInlineContent(content: unknown): unknown;
}

export function replaceEditorBlocks(editor: LooseBlockEditor, nextBlocks: readonly NoteBlockLike[]): void {
  editor.replaceBlocks(editor.document, [...nextBlocks]);
}

export function insertEditorBlocks(editor: LooseBlockEditor, blocks: readonly (NoteBlockLike | Record<string, unknown>)[], anchor: unknown, placement: "before" | "after" = "after"): { id: string }[] {
  return editor.insertBlocks([...blocks], anchor, placement);
}

export function updateEditorBlock(editor: LooseBlockEditor, target: unknown, update: Record<string, unknown>): void {
  editor.updateBlock(target, update);
}

export function removeEditorBlocks(editor: LooseBlockEditor, targets: readonly unknown[]): void {
  editor.removeBlocks([...targets]);
}

export function insertEditorInlineContent(editor: LooseBlockEditor, content: readonly unknown[]): void {
  editor.insertInlineContent([...content]);
}

export function makeEditorBridge(
  editor: LooseBlockEditor & {
    isEditable: boolean;
    getBlock?: (id: string) => unknown;
    getTextCursorPosition: () => { block: { id: string; type: string; props: Record<string, unknown> } };
  },
): NotePluginEditorBridge {
  return {
    get document() { return toNoteBlocks(editor.document); },
    get isEditable() { return editor.isEditable; },
    getBlock: (id) => {
      const found = editor.getBlock?.(id);
      if (isRecord(found) && typeof found.id === "string" && typeof found.type === "string" && isRecord(found.props)) {
        return { id: found.id, type: found.type, props: found.props };
      }
      return undefined;
    },
    updateBlock: (block, patch) => { updateEditorBlock(editor, block, patch); },
    insertBlocks: (blocks, referenceBlock, placement) => { insertEditorBlocks(editor, blocks, referenceBlock, placement); },
    removeBlocks: (blocks) => { removeEditorBlocks(editor, blocks); },
    insertInlineContent: (content) => { insertEditorInlineContent(editor, content); },
    getTextCursorPosition: () => editor.getTextCursorPosition(),
  };
}

export function useDocumentDarkMode(): boolean {
  const [dark, setDark] = useState(() =>
    typeof document !== "undefined" &&
    (document.documentElement.classList.contains("dark") || document.documentElement.getAttribute("data-theme") === "dark"),
  );
  useEffect(() => {
    if (typeof document === "undefined") return undefined;
    const sync = () => setDark(document.documentElement.classList.contains("dark") || document.documentElement.getAttribute("data-theme") === "dark");
    const obs = new MutationObserver(sync);
    obs.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "data-theme"] });
    return () => obs.disconnect();
  }, []);
  return dark;
}

export function formatSavedTime(ts: number): string {
  const diff = Math.max(0, Date.now() - ts);
  if (diff < 15_000) return "刚刚保存";
  if (diff < 60_000) return `${Math.floor(diff / 1000)} 秒前`;
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
  const d = new Date(ts);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

export function isNotesActiveInDom(el: HTMLElement | null): boolean {
  if (!el) return false;
  const dock = el.closest("[data-noted-dock]");
  return !dock || !dock.classList.contains("hidden");
}

export function loadInitialNotesSurfaceTheme(): NotesSurfaceTheme {
  return loadNotesSurfaceTheme();
}

export function fontClassFor(style?: NoteFontStyle): string {
  const s = style ?? "latex";
  if (s === "latex") return "orx-notes-font-latex";
  if (s === "serif") return "orx-notes-font-serif";
  return "";
}
