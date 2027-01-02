import type { BlockNoteEditor } from "@blocknote/core";
import type { NoteBlockLike } from "./notesStore.ts";

export const INTERNAL_NOTE_LINK_PREFIX = "orx-note://";

export interface ParsedInternalNoteLink {
  noteId: string;
  blockId: string | null;
}

function safeDecodeUriPart(part: string): string {
  if (!part.includes("%")) return part;
  try {
    return decodeURIComponent(part);
  } catch {
    return part;
  }
}

function asText(v: unknown): string {
  return typeof v === "string"
    ? v
    : typeof v === "number" || typeof v === "boolean"
      ? String(v)
      : "";
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/**
 * Parses `orx-note://<noteId>` or `orx-note://<noteId>#<blockId>` deep links.
 */
export function parseInternalNoteLink(rawHref: string): ParsedInternalNoteLink | null {
  const trimmed = rawHref.trim();
  if (!trimmed.startsWith(INTERNAL_NOTE_LINK_PREFIX)) return null;
  const rest = trimmed.slice(INTERNAL_NOTE_LINK_PREFIX.length);
  if (!rest || /\s/.test(rest)) return null;
  const hashIdx = rest.indexOf("#");
  if (hashIdx === -1) {
    const noteId = safeDecodeUriPart(rest).trim();
    return noteId && !/[\r\n\t]/.test(noteId) ? { noteId, blockId: null } : null;
  }
  const noteId = safeDecodeUriPart(rest.slice(0, hashIdx)).trim();
  const rawBlock = rest.slice(hashIdx + 1);
  const blockId = rawBlock ? safeDecodeUriPart(rawBlock).trim() : "";
  if (!noteId || /[\r\n\t]/.test(noteId) || (blockId && /[\r\n\t]/.test(blockId))) return null;
  return { noteId, blockId: blockId || null };
}

/** Builds a Notion-style deep block link (`orx-note://<noteId>#<blockId>`). */
export function buildBlockDeepLink(noteId: string, blockId: string): string {
  return `${INTERNAL_NOTE_LINK_PREFIX}${noteId}#${blockId}`;
}

export const COMPONENT_LINK_PREFIX = "orx-notes://components/";

export type ComponentLinkKind = "native" | "widget";

export interface ParsedComponentLink {
  kind: ComponentLinkKind;
  id: string;
}

/** Parses `orx-notes://components/native/<id>` and `.../widget/<id>` warehouse links. */
export function parseComponentLink(rawHref: string): ParsedComponentLink | null {
  const trimmed = rawHref.trim();
  if (!trimmed.startsWith(COMPONENT_LINK_PREFIX)) return null;
  const match = /^(native|widget)\/([a-z0-9][a-z0-9_-]{1,48})$/.exec(
    trimmed.slice(COMPONENT_LINK_PREFIX.length),
  );
  if (!match) return null;
  const rawKind = match[1];
  if (rawKind !== "native" && rawKind !== "widget") return null;
  return { kind: rawKind, id: match[2] };
}

/** Builds the deep link a component warehouse card copies, mirroring page (`orx-note://`) links. */
export function buildComponentLink(kind: ComponentLinkKind, id: string): string {
  return `${COMPONENT_LINK_PREFIX}${kind}/${id}`;
}

function deepCloneRecord(value: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value)) {
    out[k] = deepCloneValue(v);
  }
  return out;
}

function deepCloneValue(value: unknown): unknown {
  if (value === null || typeof value !== "object") return value;
  if (Array.isArray(value)) return value.map(deepCloneValue);
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value)) {
    out[k] = deepCloneValue(v);
  }
  return out;
}

/**
 * Deep-clones a block and all nested children while stripping `id` fields
 * so BlockNote assigns fresh unique IDs cleanly upon insertion.
 */
export function cloneBlockForDuplicate(block: NoteBlockLike): NoteBlockLike {
  const cloned: NoteBlockLike = {
    type: block.type,
  };
  if (block.props && typeof block.props === "object") {
    cloned.props = deepCloneRecord(block.props);
  }
  if (block.content !== undefined) {
    cloned.content = deepCloneValue(block.content);
  }
  if (Array.isArray(block.children) && block.children.length > 0) {
    cloned.children = block.children.map(cloneBlockForDuplicate);
  } else {
    cloned.children = [];
  }
  return cloned;
}

export function emptyTableContent() {
  return {
    type: "tableContent" as const,
    rows: [{ cells: ["", "", ""] }, { cells: ["", "", ""] }],
  };
}

// Older compact saves omitted tableContent. Only supply missing rows in the editor's copy.
export function prepareEditorTables(blocks: NoteBlockLike[]): NoteBlockLike[] {
  let result = blocks;
  for (const [index, block] of blocks.entries()) {
    const children = block.children?.length ? prepareEditorTables(block.children) : block.children;
    const missing = block.type === "table" && (block.content == null || block.content === "" ||
      (Array.isArray(block.content) && block.content.length === 0));
    if (!missing && children === block.children) continue;
    if (result === blocks) result = blocks.slice();
    result[index] = {
      ...block,
      ...(missing ? { content: emptyTableContent() } : {}),
      ...(children !== block.children ? { children } : {}),
    };
  }
  return result;
}

const CONVERTIBLE_BLOCK_TYPES = new Set([
  "paragraph",
  "heading",
  "toggleListItem",
  "bulletListItem",
  "numberedListItem",
  "checkListItem",
  "quote",
  "callout",
  "codeBlock",
]);

export function isTextConvertibleBlockType(type: string | undefined): boolean {
  return typeof type === "string" && CONVERTIBLE_BLOCK_TYPES.has(type);
}

/** Returns a concise Chinese label for the block type (shown in the Notion block menu header). */
export function getBlockTypeLabel(block: NoteBlockLike | null | undefined): string {
  if (!block?.type) return "区块";
  switch (block.type) {
    case "paragraph":
      return "正文";
    case "heading": {
      const level = Number(block.props?.level ?? 1) || 1;
      const toggleable = Boolean(block.props?.isToggleable);
      return toggleable ? `折叠标题 ${level}` : `标题 ${level}`;
    }
    case "toggleListItem":
      return "折叠列表";
    case "bulletListItem":
      return "无序列表";
    case "numberedListItem":
      return "有序列表";
    case "checkListItem":
      return "待办清单";
    case "quote":
      return "引用";
    case "codeBlock":
      return "代码块";
    case "table":
      return "表格";
    case "callout":
      return "提示框";
    case "math":
      return "公式块";
    case "paperCard":
      return "文献卡";
    case "chatEmbed":
      return "嵌入对话";
    case "mediaAsset":
      return asText(block.props?.kind) === "video" ? "视频素材" : "图片素材";
    case "webClip":
      return "网页收集";
    case "widget":
      return "交互组件";
    default:
      return block.type;
  }
}

function extractInlineText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  const items: readonly unknown[] = content;
  const parts: string[] = [];
  for (const item of items) {
    if (!isRecord(item)) continue;
    if (item.type === "text" && typeof item.text === "string") {
      parts.push(item.text);
    } else if (item.type === "link") {
      const label = extractInlineText(item.content);
      parts.push(label || (typeof item.href === "string" ? item.href : ""));
    } else if (item.type === "inlineMath" && isRecord(item.props)) {
      const latex = asText(item.props.latex);
      if (latex) parts.push(`$${latex}$`);
    } else if (item.type === "paperCitation" && isRecord(item.props)) {
      const p = item.props;
      parts.push(asText(p.label ?? p.title ?? p.paperId));
    } else if (item.type === "noteLink" && isRecord(item.props)) {
      const p = item.props;
      const label = asText(p.display || p.raw || p.alias || p.title || p.noteId);
      const anchorText = asText(p.anchor);
      const anchor = anchorText ? `#${anchorText}` : "";
      if (label) parts.push(`[[${label}${anchor}]]`);
    } else if (typeof item.text === "string") {
      parts.push(item.text);
    } else if (Array.isArray(item.content)) {
      parts.push(extractInlineText(item.content));
    }
  }
  return parts.join("");
}

/** Extracts a clean single-line preview for block comments, block links, and Copy-Block-to-AI. */
export function extractBlockShortPreview(block: NoteBlockLike | null | undefined, maxLen = 64): string {
  if (!block) return "";
  let raw = extractInlineText(block.content).replace(/\s+/g, " ").trim();
  if (!raw && block.props) {
    const p = block.props;
    if (block.type === "math") raw = asText(p.latex).replace(/\s+/g, " ").trim();
    else if (block.type === "paperCard") raw = asText(p.title || p.paperId).trim();
    else if (block.type === "chatEmbed") raw = asText(p.title || p.sessionId).trim();
    else if (block.type === "mediaAsset") raw = asText(p.caption || p.src).trim();
    else if (block.type === "webClip") raw = asText(p.title || p.url).trim();
    else if (block.type === "widget") raw = asText(p.title || p.componentId).trim();
    else if (block.type === "table") raw = "表格";
  }
  if (!raw) return getBlockTypeLabel(block);
  return raw.length > maxLen ? `${raw.slice(0, Math.max(1, maxLen - 1))}…` : raw;
}

/** Counts characters and approximate words recursively inside a block and its children. */
export function countBlockWordsAndChars(block: NoteBlockLike | null | undefined): {
  words: number;
  chars: number;
} {
  if (!block) return { words: 0, chars: 0 };
  const chunks: string[] = [];
  const walk = (b: NoteBlockLike) => {
    const t = extractInlineText(b.content).trim();
    if (t) chunks.push(t);
    else if (b.props && typeof b.props.title === "string" && b.props.title.trim()) {
      chunks.push(b.props.title.trim());
    }
    if (Array.isArray(b.children)) {
      for (const child of b.children) walk(child);
    }
  };
  walk(block);
  const joined = chunks.join(" ").trim();
  if (!joined) return { words: 0, chars: 0 };
  const chars = joined.replace(/\s+/g, "").length;
  const cjkCount = (joined.match(/[\u4e00-\u9fff]/g) ?? []).length;
  const latinWords = joined
    .replace(/[\u4e00-\u9fff]+/g, " ")
    .split(/\s+/)
    .filter(Boolean).length;
  return { words: cjkCount + latinWords, chars };
}

/** Finds a block by ID inside a NoteBlockLike tree. */
export function findBlockInTree(
  blocks: readonly NoteBlockLike[],
  blockId: string,
): NoteBlockLike | null {
  for (const b of blocks) {
    if (b.id === blockId) return b;
    if (Array.isArray(b.children) && b.children.length > 0) {
      const hit = findBlockInTree(b.children, blockId);
      if (hit) return hit;
    }
  }
  return null;
}

const DEFAULT_BLOCK_PROPS: Record<string, unknown> = {
  backgroundColor: "default",
  textColor: "default",
  textAlignment: "left",
  linkUrl: "",
  platform: "",
  summary: "",
  caption: "",
  widthPx: 0,
  heightPx: 0,
};

interface CachedPrunedBlock {
  id: string | undefined;
  type: string | undefined;
  propsRef: Record<string, unknown> | undefined;
  propsEntries: Array<[string, unknown]> | null;
  contentRef: unknown;
  contentItems: Array<{ ref: unknown; text: unknown; styles: unknown; href: unknown; props: unknown }> | null;
  prunedChildren: NoteBlockLike[] | undefined;
  pruned: NoteBlockLike;
  json: string | undefined;
}

const prunedBlockCache = new WeakMap<NoteBlockLike, CachedPrunedBlock>();

function snapshotPrimitiveProps(props: Record<string, unknown> | undefined): Array<[string, unknown]> | null {
  if (!props || typeof props !== "object") return [];
  const entries = Object.entries(props);
  for (const [, v] of entries) {
    if (v !== null && typeof v === "object") return null;
  }
  return entries;
}

function samePrimitiveProps(
  prevRef: Record<string, unknown> | undefined,
  prevEntries: Array<[string, unknown]> | null,
  nextProps: Record<string, unknown> | undefined,
): boolean {
  if (!prevRef && !nextProps) return true;
  if (prevRef !== nextProps || !prevEntries || !nextProps) return false;
  const keys = Object.keys(nextProps);
  if (keys.length !== prevEntries.length) return false;
  for (let i = 0; i < prevEntries.length; i += 1) {
    const [k, v] = prevEntries[i];
    if (!Object.is(nextProps[k], v)) return false;
  }
  return true;
}

function snapshotInlineContent(
  content: unknown,
): Array<{ ref: unknown; text: unknown; styles: unknown; href: unknown; props: unknown }> | null {
  if (!Array.isArray(content)) return null;
  const items: readonly unknown[] = content;
  const snap: Array<{ ref: unknown; text: unknown; styles: unknown; href: unknown; props: unknown }> = [];
  for (const item of items) {
    if (!isRecord(item)) {
      snap.push({ ref: item, text: undefined, styles: undefined, href: undefined, props: undefined });
      continue;
    }
    if ("content" in item && item.content !== undefined) return null;
    snap.push({ ref: item, text: item.text, styles: item.styles, href: item.href, props: item.props });
  }
  return snap;
}

function sameInlineContent(cached: CachedPrunedBlock, nextContent: unknown): boolean {
  if (typeof nextContent !== "object" || nextContent === null) {
    return Object.is(cached.contentRef, nextContent);
  }
  if (cached.contentRef !== nextContent || !Array.isArray(nextContent) || !cached.contentItems) return false;
  const nextItems: readonly unknown[] = nextContent;
  if (nextItems.length !== cached.contentItems.length) return false;
  for (let i = 0; i < nextItems.length; i += 1) {
    const item = nextItems[i];
    const prev = cached.contentItems[i];
    if (item !== prev.ref) return false;
    if (isRecord(item)) {
      if (item.text !== prev.text || item.styles !== prev.styles || item.href !== prev.href || item.props !== prev.props) {
        return false;
      }
      if (item.props && typeof item.props === "object") return false;
    }
  }
  return true;
}

function sameBlockRefs(a: NoteBlockLike[] | undefined, b: NoteBlockLike[] | undefined): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function getOrComputePrunedEntry(block: NoteBlockLike): CachedPrunedBlock {
  const prunedChildren =
    Array.isArray(block.children) && block.children.length > 0
      ? block.children.map(pruneBlockDefaults)
      : undefined;

  const hit = prunedBlockCache.get(block);
  if (
    hit &&
    hit.id === block.id &&
    hit.type === block.type &&
    sameBlockRefs(hit.prunedChildren, prunedChildren) &&
    samePrimitiveProps(hit.propsRef, hit.propsEntries, block.props) &&
    sameInlineContent(hit, block.content)
  ) {
    return hit;
  }

  const out: NoteBlockLike = {};
  if (block.id) out.id = block.id;
  if (block.type) out.type = block.type;
  if (block.props && typeof block.props === "object") {
    const cleanProps: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(block.props)) {
      if (k in DEFAULT_BLOCK_PROPS && v === DEFAULT_BLOCK_PROPS[k]) continue;
      cleanProps[k] = v;
    }
    if (Object.keys(cleanProps).length > 0) out.props = cleanProps;
  }
  if (Array.isArray(block.content)) {
    const contentItems: readonly unknown[] = block.content;
    const cleanContent = contentItems.map((item): unknown => {
      if (!isRecord(item)) return item;
      const rec: Record<string, unknown> = { ...item };
      if (isRecord(rec.styles) && Object.keys(rec.styles).length === 0) {
        delete rec.styles;
      }
      return rec;
    });
    if (cleanContent.length > 0) out.content = cleanContent;
  } else if (block.content != null && block.content !== "") {
    out.content = block.content;
  }
  if (prunedChildren && prunedChildren.length > 0) {
    out.children = prunedChildren;
  }

  const entry: CachedPrunedBlock = {
    id: block.id,
    type: block.type,
    propsRef: block.props,
    propsEntries: snapshotPrimitiveProps(block.props),
    contentRef: block.content,
    contentItems: snapshotInlineContent(block.content),
    prunedChildren,
    pruned: out,
    json: undefined,
  };
  prunedBlockCache.set(block, entry);
  prunedBlockCache.set(out, {
    ...entry,
    propsRef: out.props,
    propsEntries: snapshotPrimitiveProps(out.props),
    contentRef: out.content,
    contentItems: snapshotInlineContent(out.content),
  });
  return entry;
}

/**
 * Losslessly prunes BlockNote default boilerplate (`backgroundColor: "default"`, empty `styles: {}`,
 * empty `children: []`, empty optional media/card props) — shrinks block JSON by ~65–75% without data loss.
 */
export function pruneBlockDefaults(block: NoteBlockLike): NoteBlockLike {
  return getOrComputePrunedEntry(block).pruned;
}

/** Cached JSON serialization of `pruneBlockDefaults(block)` so untouched 200KB+ widget blocks serialize in O(1). */
export function serializePrunedBlock(block: NoteBlockLike): string {
  const entry = getOrComputePrunedEntry(block);
  if (entry.json === undefined) {
    entry.json = JSON.stringify(entry.pruned);
    const prunedSelf = prunedBlockCache.get(entry.pruned);
    if (prunedSelf) prunedSelf.json = entry.json;
  }
  return entry.json;
}

/** Resolves `/__notes/assets/<file>` to an absolute disk path when `notesStateFile` is known. */
export function resolveNoteAssetAbsPath(src: string, notesStateFile?: string): string {
  const raw = src.trim();
  if (!raw.startsWith("/__notes/assets/")) return raw;
  const filename = raw.slice("/__notes/assets/".length);
  if (!filename) return raw;
  const statePath = notesStateFile?.trim();
  if (statePath) {
    const dir = statePath.replace(/[/\\][^/\\]+$/, "");
    return `${dir}/notes-assets/${filename}`;
  }
  return `~/.local/share/openresearch/notes-assets/${filename}`;
}

function shortBlockTag(block: NoteBlockLike): string {
  switch (block.type) {
    case "paragraph":
      return "p";
    case "heading": {
      const lvl = Number(block.props?.level ?? 2) || 2;
      return block.props?.isToggleable ? `th${lvl}` : `h${lvl}`;
    }
    case "toggleListItem":
      return "toggle";
    case "bulletListItem":
      return "li";
    case "numberedListItem":
      return "ol";
    case "checkListItem":
      return block.props?.checked ? "todo:x" : "todo";
    case "quote":
      return "quote";
    case "callout":
      return "callout";
    case "codeBlock":
      return "code";
    case "math":
      return "math";
    case "mediaAsset":
      return asText(block.props?.kind) === "video" ? "video" : "img";
    case "paperCard":
      return "paper";
    case "chatEmbed":
      return "chat";
    case "webClip":
      return "clip";
    case "widget":
      return `widget:${asText(block.props?.componentId) || "custom"}`;
    default:
      return block.type || "blk";
  }
}

/**
 * Renders a block and all nested children as a token-minimal indented outline,
 * resolving attached `/__notes/assets/*` images/videos directly to absolute disk paths.
 */
export function formatBlockSubtreeCompact(
  block: NoteBlockLike,
  opts?: { notesStateFile?: string; maxChars?: number; includeIds?: boolean },
): string {
  const maxChars = opts?.maxChars ?? 600;
  const includeIds = opts?.includeIds ?? false;
  const lines: string[] = [];
  let charCount = 0;
  let omitted = 0;

  const walk = (b: NoteBlockLike, depth: number) => {
    const indent = "  ".repeat(depth);
    const tag = shortBlockTag(b);
    const idPart = includeIds && b.id ? `#${b.id}` : "";
    let body = extractInlineText(b.content).replace(/\s+/g, " ").trim();
    if (b.type === "mediaAsset" && b.props?.src) {
      const abs = resolveNoteAssetAbsPath(asText(b.props.src), opts?.notesStateFile);
      const cap = asText(b.props.caption).trim();
      body = cap ? `${abs} (${cap})` : abs;
    } else if (!body && b.props) {
      if (b.type === "math") body = asText(b.props.latex).trim();
      else if (b.type === "paperCard") body = `${asText(b.props.paperId)} ${asText(b.props.title)}`.trim();
      else if (b.type === "chatEmbed") body = asText(b.props.title || b.props.sessionId).trim();
      else if (b.type === "webClip") body = `${asText(b.props.title)} ${asText(b.props.url)}`.trim();
      else if (b.type === "widget") body = asText(b.props.caption || b.props.componentId).trim();
    }
    const line = body ? `${indent}[${tag}${idPart}] ${body}` : `${indent}[${tag}${idPart}]`;
    const isEmptyLeaf = !body && (!Array.isArray(b.children) || b.children.length === 0) && depth > 0;
    if (!isEmptyLeaf) {
      if (charCount + line.length + 1 <= maxChars || lines.length === 0) {
        lines.push(line);
        charCount += line.length + 1;
      } else {
        omitted += 1;
        return;
      }
    }
    if (Array.isArray(b.children)) {
      for (const child of b.children) walk(child, depth + 1);
    }
  };

  walk(block, 0);
  if (omitted > 0) {
    lines.push(`… (+${omitted} more blocks)`);
  }
  return lines.join("\n");
}

/**
 * Builds a token-minimal, zero-roundtrip reference for AI editing of a single block:
 * includes deep-link ref, recursive compact subtree outline, absolute image paths, and 1-line CLI command.
 */
export function buildBlockCopy2AiText(input: {
  noteTitle: string;
  noteId: string;
  block: NoteBlockLike;
  notesStateFile?: string;
  mcpServerPath?: string;
}): string {
  const title = input.noteTitle.trim() || "未命名笔记";
  const blockId = input.block.id ?? "";
  const blockType = input.block.type ?? "block";
  const deepRef = blockId ? buildBlockDeepLink(input.noteId, blockId) : `${INTERNAL_NOTE_LINK_PREFIX}${input.noteId}`;
  const subtree = formatBlockSubtreeCompact(input.block, {
    notesStateFile: input.notesStateFile,
    maxChars: 520,
    includeIds: false,
  });
  const lines = [
    `Block: ${title} (noteId=${input.noteId}, blockId=${blockId}, type=${blockType})`,
    `Ref: ${deepRef}`,
    subtree,
    `CLI: orx-note read ${deepRef} | orx-note edit ${deepRef} --text "..."`,
  ];
  return lines.join("\n");
}

const NOTE_CARD_NODE_VIEWS = ".node-widget, .node-chatEmbed, .node-mediaAsset, .node-paperCard, .node-webClip";

interface CardSelectionEditor {
  readonly prosemirrorView: BlockNoteEditor["prosemirrorView"];
  getTextCursorPosition(): {
    nextBlock?: { id: string; type: string };
    prevBlock?: { id: string; type: string };
  };
  setTextCursorPosition(blockId: string, placement: "start" | "end"): void;
}

export function releaseNoteCardSelection(editor: CardSelectionEditor, target: EventTarget) {
  const view = editor.prosemirrorView;
  if (!(target instanceof Node)) return;
  const { selection } = view.state;
  if (!("node" in selection)) return;
  const selectedNode = view.nodeDOM(selection.from);
  if (!(selectedNode instanceof Element) || !selectedNode.matches(NOTE_CARD_NODE_VIEWS) ||
      !selectedNode.contains(target)) return;

  // Move the outer selection without pulling DOM focus out of the card control.
  const { nextBlock, prevBlock } = editor.getTextCursorPosition();
  const { nodes } = view.state.schema;
  if (nextBlock && nodes[nextBlock.type]?.isTextblock) {
    editor.setTextCursorPosition(nextBlock.id, "start");
  } else if (prevBlock && nodes[prevBlock.type]?.isTextblock) {
    editor.setTextCursorPosition(prevBlock.id, "end");
  }
}
