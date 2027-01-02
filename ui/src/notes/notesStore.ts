import { pruneBlockDefaults, serializePrunedBlock } from "./blockActionHelpers.ts";
import { evictLocalHistoryMirrors } from "./noteHistoryStore.ts";
import { preservePluginPendingBlocks } from "./pluginRegistry.ts";

export type NoteDatabaseConfig = Record<string, unknown>;

export type NoteFontStyle = "latex" | "sans" | "serif" | "mono";
export type NoteKind = "note" | "database";
export type NoteCoverTheme = "mist" | "slate" | "sand" | "sage" | "dusk" | "ocean";
export type NotesSurfaceTheme = "paper" | "warm" | "auto";

export interface NoteReviewComment {
  id: string;
  author: string;
  text: string;
  createdAt: number;
  resolved?: boolean;
  /** Optional block ID when attached as a Notion-style block-level comment. */
  blockId?: string;
  /** Compact 1-line preview of the commented block for review & navigation. */
  blockPreview?: string;
}

export interface NoteFolder {
  id: string;
  name: string;
  collapsed: boolean;
}

export interface NoteBlockLike {
  id?: string;
  type?: string;
  props?: Record<string, unknown>;
  content?: unknown;
  children?: NoteBlockLike[];
}

export interface KnowledgeNote {
  id: string;
  title: string;
  folderId: string | null;
  parentId?: string | null;
  /** `"note"` (default BlockNote doc) or `"database"` (Row-as-Page structured table/board). */
  kind?: NoteKind;
  /** Parent database note ID when this note is a row inside a database. */
  databaseId?: string | null;
  /** Structured property values for database rows / frontmatter. */
  props?: Record<string, unknown>;
  /** Schema + views when `kind === "database"`. */
  database?: NoteDatabaseConfig | null;
  /** Soft-delete timestamp (non-null means note is currently in Trash). */
  deletedAt?: number | null;
  icon?: string | null;
  cover?: NoteCoverTheme | null;
  pinned?: boolean;
  tags?: string[];
  fullWidth?: boolean;
  smallText?: boolean;
  fontStyle?: NoteFontStyle;
  locked?: boolean;
  comments?: NoteReviewComment[];
  blocks: NoteBlockLike[];
  /** Server-supplied metadata hint when `blocks` are lazy-omitted in index-only boot mode. */
  hasContent?: boolean;
  /** True while this note's `blocks` have not yet been hydrated from the server. */
  blocksOmitted?: boolean;
  updatedAt: number;
}

export interface NotesOutlineItem {
  id: string;
  title: string;
  level: number;
  kind: "heading" | "toggle" | "chat" | "paper";
}

export interface NoteSearchResult {
  note: KnowledgeNote;
  snippet: string | null;
  matchedBlockId?: string | null;
}

export const NOTE_COVER_THEMES: Record<
  NoteCoverTheme,
  { label: string; light: string; dark: string }
> = {
  mist: {
    label: "薄雾灰",
    light: "linear-gradient(120deg, var(--panel) 0%, var(--surface-bright) 55%, var(--border-variant) 100%)",
    dark: "linear-gradient(120deg, var(--surface) 0%, var(--panel) 55%, var(--canvas) 100%)",
  },
  slate: {
    label: "石板夜",
    light: "linear-gradient(120deg, var(--border-strong) 0%, var(--border) 55%, var(--panel) 100%)",
    dark: "linear-gradient(120deg, var(--canvas) 0%, var(--surface-bright) 55%, var(--base) 100%)",
  },
  sand: {
    label: "暖羊皮",
    light: "linear-gradient(120deg, var(--accent-amber-subtle) 0%, var(--surface) 55%, var(--mark-amber) 100%)",
    dark: "linear-gradient(120deg, var(--accent-amber-subtle) 0%, var(--panel) 55%, var(--canvas) 100%)",
  },
  sage: {
    label: "鼠尾草",
    light: "linear-gradient(120deg, var(--accent-green-subtle) 0%, var(--surface) 55%, var(--mark-teal) 100%)",
    dark: "linear-gradient(120deg, var(--accent-green-subtle) 0%, var(--panel) 55%, var(--canvas) 100%)",
  },
  dusk: {
    label: "暮光紫",
    light: "linear-gradient(120deg, var(--accent-purple-subtle) 0%, var(--accent-indigo) 55%, var(--accent-purple) 100%)",
    dark: "linear-gradient(120deg, var(--accent-purple-subtle) 0%, var(--panel) 55%, var(--canvas) 100%)",
  },
  ocean: {
    label: "深海蓝",
    light: "linear-gradient(120deg, var(--accent-blue-subtle) 0%, var(--mark-blue) 55%, var(--accent-blue) 100%)",
    dark: "linear-gradient(120deg, var(--accent-blue-subtle) 0%, var(--panel) 55%, var(--canvas) 100%)",
  },
};

export const NOTE_ICON_PRESETS = [
  "📝", "🧪", "📄", "💡", "🚀", "🤖", "📐", "🔬",
  "🧠", "📊", "⚙️", "📌", "🗂️", "✨", "🔥", "🎯",
];

const NOTES_STORAGE_KEY = "openresearch-knowledge-notes";
const FOLDERS_STORAGE_KEY = "openresearch-knowledge-note-folders";
const ACTIVE_NOTE_KEY = "openresearch-knowledge-active-note";
const SURFACE_THEME_KEY = "openresearch-notes-surface-theme";

export function loadNotesSurfaceTheme(): NotesSurfaceTheme {
  try {
    const v = localStorage.getItem(SURFACE_THEME_KEY);
    if (v === "paper" || v === "warm" || v === "auto") return v;
  } catch {
    // ignore
  }
  return "auto";
}

export function saveNotesSurfaceTheme(theme: NotesSurfaceTheme): void {
  try {
    localStorage.setItem(SURFACE_THEME_KEY, theme);
  } catch {
    // ignore
  }
}

export const DEFAULT_STARTER_BLOCKS: NoteBlockLike[] = [
  {
    type: "callout",
    props: { tone: "note", icon: "§" },
    content: [
      { type: "text", text: "All-in-One 人机共生科研画布 — ", styles: { bold: true } },
      {
        type: "text",
        text: "在同一篇笔记中同时承载「对话分叉导图 · 实验图表与 MCP 组件 · 右侧共读文献 · 人类思考推导」，人与 Agent 实时协同沉淀。",
        styles: {},
      },
    ],
  },
  {
    type: "heading",
    props: { level: 2, isToggleable: true },
    content: [{ type: "text", text: "1. 公式推导与文献互链（LaTeX Live Preview）", styles: {} }],
    children: [
      {
        type: "paragraph",
        content: [
          { type: "text", text: "行内输入 $...$ 实时渲染（如流匹配插值 ", styles: {} },
          { type: "inlineMath", props: { latex: "x_t = (1-t)x_0 + t x_1" } },
          { type: "text", text: "），输入 @ 引用 alphaXiv 论文或站内笔记：", styles: {} },
        ],
      },
      {
        type: "math",
        props: {
          latex: "\\mathcal{L}_{\\text{FM}}(\\theta) = \\mathbb{E}_{t \\sim \\mathcal{U}(0,1)} \\left[ \\left\\| v_\\theta(x_t, t) - (x_1 - x_0) \\right\\|_2^2 \\right]",
        },
      },
    ],
  },
  {
    type: "heading",
    props: { level: 2, isToggleable: true },
    content: [{ type: "text", text: "2. 对话思维导图 · 图表素材 · MCP 组件迭代", styles: {} }],
    children: [
      { type: "checkListItem", content: "输入 /chat 嵌入对话，在右侧展开 2D 思维导图自由拖拽与多级分叉追问" },
      { type: "checkListItem", content: "输入 /metric 或 /matrix 插入交互实验图表，或通过 MCP 让 AI 持续迭代修改组件" },
    ],
  },
];

export function createExperimentTemplateBlocks(): NoteBlockLike[] {
  return [
    {
      type: "callout",
      props: { tone: "important", icon: "🧪" },
      content: [
        { type: "text", text: "实验目标：", styles: { bold: true } },
        { type: "text", text: "一句话写清本次实验验证的核心假设与基线对照。", styles: {} },
      ],
    },
    {
      type: "heading",
      props: { level: 2, isToggleable: true },
      content: "关键配置与公式",
      children: [
        {
          type: "math",
          props: { latex: "\\mathcal{L} = \\mathcal{L}_{\\text{task}} + \\lambda \\mathcal{L}_{\\text{reg}}" },
        },
        {
          type: "codeBlock",
          props: { language: "bash" },
          content: "# 启动命令\npython train.py --seed 42",
        },
      ],
    },
    {
      type: "heading",
      props: { level: 2, isToggleable: true },
      content: "现象、踩坑与结论",
      children: [
        { type: "checkListItem", content: "指标变化与收敛曲线分析" },
        { type: "checkListItem", content: "下一步消融实验计划" },
      ],
    },
  ];
}

function nextId(prefix: string): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `${prefix}_${crypto.randomUUID().slice(0, 8)}`;
  }
  return `${prefix}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isUnknownArray(value: unknown): value is unknown[] {
  return Array.isArray(value);
}

function asStr(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback;
}

function isNoteFontStyle(value: unknown): value is NoteFontStyle {
  return value === "latex" || value === "sans" || value === "serif" || value === "mono";
}

function isNoteCoverTheme(value: unknown): value is NoteCoverTheme {
  return (
    value === "mist" ||
    value === "slate" ||
    value === "sand" ||
    value === "sage" ||
    value === "dusk" ||
    value === "ocean"
  );
}

function isNoteBlockLike(value: unknown): value is NoteBlockLike {
  return isRecord(value);
}

function isNoteDatabaseConfig(value: unknown): value is NoteDatabaseConfig {
  return (
    isRecord(value) &&
    value.version === 1 &&
    Array.isArray(value.properties) &&
    Array.isArray(value.views) &&
    typeof value.defaultViewId === "string"
  );
}

function isNotesStateRevision(value: unknown): value is NotesStateRevision {
  if (!isRecord(value) || typeof value.folders !== "string" || !isRecord(value.notes)) {
    return false;
  }
  return Object.values(value.notes).every((v) => typeof v === "string");
}

export function normalizeKnowledgeNote(entry: unknown): KnowledgeNote | null {
  if (!isRecord(entry)) return null;
  const r = entry;
  if (typeof r.id !== "string" || !r.id) return null;
  const tags = isUnknownArray(r.tags)
    ? Array.from(new Set(r.tags.filter((t): t is string => typeof t === "string" && t.trim().length > 0).map((t) => t.trim())))
    : [];
  const fontStyle: NoteFontStyle = isNoteFontStyle(r.fontStyle) ? r.fontStyle : "latex";
  const cover: NoteCoverTheme | null = isNoteCoverTheme(r.cover) ? r.cover : null;
  const comments: NoteReviewComment[] = isUnknownArray(r.comments)
    ? r.comments
        .filter((c): c is Record<string, unknown> => isRecord(c) && typeof c.text === "string")
        .map((c, idx) => ({
          id: typeof c.id === "string" && c.id ? c.id : `cmt_${idx}`,
          author: typeof c.author === "string" && c.author.trim() ? c.author.trim() : "审阅者",
          text: asStr(c.text).trim(),
          createdAt: typeof c.createdAt === "number" ? c.createdAt : Date.now(),
          resolved: Boolean(c.resolved),
          ...(typeof c.blockId === "string" && c.blockId.trim()
            ? { blockId: c.blockId.trim() }
            : {}),
          ...(typeof c.blockPreview === "string" && c.blockPreview.trim()
            ? { blockPreview: c.blockPreview.trim() }
            : {}),
        }))
    : [];
  return {
    id: r.id,
    title: typeof r.title === "string" ? r.title : "",
    folderId: typeof r.folderId === "string" ? r.folderId : null,
    parentId: typeof r.parentId === "string" && r.parentId && r.parentId !== r.id ? r.parentId : null,
    ...(r.kind === "database" ? { kind: "database" as const } : {}),
    ...(typeof r.databaseId === "string" && r.databaseId ? { databaseId: r.databaseId } : {}),
    ...(isRecord(r.props) ? { props: r.props } : {}),
    ...(isNoteDatabaseConfig(r.database) ? { database: r.database } : {}),
    ...(typeof r.deletedAt === "number" && Number.isFinite(r.deletedAt)
      ? { deletedAt: r.deletedAt }
      : {}),
    icon: typeof r.icon === "string" && r.icon.trim() ? r.icon.trim() : null,
    cover,
    pinned: Boolean(r.pinned),
    tags,
    fullWidth: Boolean(r.fullWidth),
    smallText: Boolean(r.smallText),
    fontStyle,
    locked: Boolean(r.locked),
    comments,
    blocks: isUnknownArray(r.blocks) ? r.blocks.filter(isNoteBlockLike) : [],
    ...(typeof r.hasContent === "boolean" ? { hasContent: r.hasContent } : {}),
    ...(r.blocksOmitted === true ? { blocksOmitted: true } : {}),
    updatedAt: typeof r.updatedAt === "number" ? r.updatedAt : Date.now(),
  };
}

export function normalizeNoteFolder(entry: unknown): NoteFolder | null {
  if (!isRecord(entry)) return null;
  const r = entry;
  if (typeof r.id !== "string" || !r.id) return null;
  return {
    id: r.id,
    name: typeof r.name === "string" ? r.name : "",
    collapsed: Boolean(r.collapsed),
  };
}

export function loadNoteFolders(): NoteFolder[] {
  try {
    const raw = localStorage.getItem(FOLDERS_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.map(normalizeNoteFolder).filter((x): x is NoteFolder => x !== null);
  } catch {
    return [];
  }
}

export function saveNoteFolders(folders: readonly NoteFolder[]): void {
  try {
    localStorage.setItem(FOLDERS_STORAGE_KEY, JSON.stringify(folders));
  } catch {
    // Ignore storage errors.
  }
}

/**
 * Breaks any `parentId` cycle (`A -> A` or `A -> B -> A`) by detaching only the single back-edge
 * closing each cycle to `null`, leaving valid descendants attached. Returns the exact input array
 * reference when no cycle exists.
 */
export function sanitizeNoteParentCycles(notes: KnowledgeNote[]): KnowledgeNote[] {
  const byId = new Map<string, KnowledgeNote>();
  for (const n of notes) byId.set(n.id, n);

  const brokenIds = new Set<string>();
  const verified = new Set<string>();

  for (const n of notes) {
    if (!n.parentId || verified.has(n.id)) continue;
    const trail = new Set<string>([n.id]);
    let prevId = n.id;
    let curId: string | null | undefined = brokenIds.has(n.id) ? null : n.parentId;
    while (curId) {
      if (trail.has(curId)) {
        brokenIds.add(prevId);
        break;
      }
      if (verified.has(curId)) break;
      const parent = byId.get(curId);
      if (!parent) break;
      trail.add(curId);
      prevId = curId;
      curId = brokenIds.has(curId) ? null : parent.parentId;
    }
    for (const id of trail) verified.add(id);
  }

  if (brokenIds.size === 0) return notes;
  return notes.map((n) => (brokenIds.has(n.id) ? { ...n, parentId: null } : n));
}

function wouldCreateNoteParentCycle(
  notes: readonly KnowledgeNote[],
  noteId: string,
  candidateParentId: string | null | undefined,
): boolean {
  if (!candidateParentId) return false;
  if (candidateParentId === noteId) return true;
  const byId = new Map<string, KnowledgeNote>();
  for (const n of notes) byId.set(n.id, n);
  const visited = new Set<string>([noteId]);
  let cur: string | null | undefined = candidateParentId;
  while (cur) {
    if (visited.has(cur)) return cur === noteId || visited.has(cur);
    visited.add(cur);
    cur = byId.get(cur)?.parentId;
  }
  return false;
}

/**
 * Ensures every block and nested child in a single note's block tree has a non-empty, unique `id`.
 * Preserves exact array & object references when all IDs are already present and unique.
 */
function ensureUniqueBlockIds(blocks: NoteBlockLike[]): NoteBlockLike[] {
  const seen = new Set<string>();

  const visitList = (list: NoteBlockLike[]): NoteBlockLike[] => {
    let listChanged = false;
    const out = new Array<NoteBlockLike>(list.length);
    for (let i = 0; i < list.length; i += 1) {
      const b = list[i];
      const rawId = typeof b.id === "string" && b.id.trim() ? b.id.trim() : "";
      const needsNewId = !rawId || seen.has(rawId);
      const id = needsNewId ? nextId("blk") : rawId;
      seen.add(id);

      let nextChildren = b.children;
      if (Array.isArray(b.children) && b.children.length > 0) {
        const visitedKids = visitList(b.children);
        if (visitedKids !== b.children) nextChildren = visitedKids;
      }

      if (needsNewId || id !== b.id || nextChildren !== b.children) {
        listChanged = true;
        out[i] = {
          ...b,
          id,
          ...(nextChildren !== undefined ? { children: nextChildren } : {}),
        };
      } else {
        out[i] = b;
      }
    }
    return listChanged ? out : list;
  };

  return visitList(blocks);
}

function cloneBlocksWithFreshIds(
  blocks: readonly NoteBlockLike[],
  idMap: Map<string, string>,
): NoteBlockLike[] {
  return blocks.map((b) => {
    const freshId = nextId("blk");
    if (typeof b.id === "string" && b.id) {
      idMap.set(b.id, freshId);
    }
    const clonedPropsRaw: unknown = b.props !== undefined ? JSON.parse(JSON.stringify(b.props)) : undefined;
    const clonedProps = isRecord(clonedPropsRaw) ? clonedPropsRaw : undefined;
    const clonedContent: unknown = b.content !== undefined ? JSON.parse(JSON.stringify(b.content)) : undefined;
    const clonedChildren = Array.isArray(b.children) && b.children.length > 0
      ? cloneBlocksWithFreshIds(b.children, idMap)
      : [];
    return {
      ...b,
      id: freshId,
      ...(clonedProps !== undefined ? { props: clonedProps } : {}),
      ...(clonedContent !== undefined ? { content: clonedContent } : {}),
      children: clonedChildren,
    };
  });
}

let inMemoryNotesFallback: KnowledgeNote[] | null = null;
let lastTrackedStorageRef: Storage | undefined;

function safeGetLocalStorage(): Storage | undefined {
  try {
    return typeof localStorage !== "undefined" ? localStorage : undefined;
  } catch {
    return undefined;
  }
}

export function loadKnowledgeNotes(): KnowledgeNote[] {
  const currentStorage = safeGetLocalStorage();
  if (currentStorage !== lastTrackedStorageRef) {
    lastTrackedStorageRef = currentStorage;
    inMemoryNotesFallback = null;
  }
  if (inMemoryNotesFallback) {
    return sanitizeNoteParentCycles(
      inMemoryNotesFallback.map(normalizeKnowledgeNote).filter((x): x is KnowledgeNote => x !== null),
    );
  }
  try {
    const raw = currentStorage?.getItem(NOTES_STORAGE_KEY);
    if (!raw) {
      return [
        {
          id: "note_welcome",
          title: "Living Paper · 学术研究笔记指南",
          folderId: null,
          parentId: null,
          icon: null,
          cover: null,
          pinned: false,
          tags: ["指南"],
          fullWidth: false,
          fontStyle: "latex",
          locked: false,
          comments: [],
          blocks: DEFAULT_STARTER_BLOCKS,
          updatedAt: Date.now(),
        },
      ];
    }
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return sanitizeNoteParentCycles(
      parsed.map(normalizeKnowledgeNote).filter((x): x is KnowledgeNote => x !== null),
    );
  } catch {
    return [];
  }
}

let pendingLocalNotes: readonly KnowledgeNote[] | null = null;
let localSaveTimer: ReturnType<typeof setTimeout> | null = null;

function stripBlockDerivedCaches(block: NoteBlockLike): NoteBlockLike {
  let nextProps = block.props;
  if (block.type === "paperCard" && block.props) {
    const hasFull = typeof block.props.fullTextCache === "string" && block.props.fullTextCache.length > 0;
    const aiCache = typeof block.props.aiOverviewCache === "string" ? block.props.aiOverviewCache : null;
    const longAi = aiCache !== null && aiCache.length > 4000;
    if (hasFull || longAi) {
      nextProps = {
        ...block.props,
        ...(hasFull ? { fullTextCache: "" } : {}),
        ...(longAi ? { aiOverviewCache: aiCache.slice(0, 4000) } : {}),
      };
    }
  } else if (block.type === "webClip" && block.props) {
    const clipCache = typeof block.props.contentCache === "string" ? block.props.contentCache : null;
    if (clipCache !== null && clipCache.length > 4000) {
      nextProps = {
        ...block.props,
        contentCache: clipCache.slice(0, 4000),
      };
    }
  }
  let nextChildren = block.children;
  if (Array.isArray(block.children) && block.children.length > 0) {
    let kidsChanged = false;
    const mapped: NoteBlockLike[] = [];
    for (const child of block.children) {
      const stripped = stripBlockDerivedCaches(child);
      if (stripped !== child) kidsChanged = true;
      mapped.push(stripped);
    }
    if (kidsChanged) nextChildren = mapped;
  }
  if (nextProps !== block.props || nextChildren !== block.children) {
    return {
      ...block,
      ...(nextProps !== undefined ? { props: nextProps } : {}),
      ...(nextChildren !== undefined ? { children: nextChildren } : {}),
    };
  }
  return block;
}

export function stripNoteDerivedCaches(note: KnowledgeNote): KnowledgeNote {
  if (!Array.isArray(note.blocks) || note.blocks.length === 0) return note;
  let changed = false;
  const blocks: NoteBlockLike[] = [];
  for (const b of note.blocks) {
    const stripped = stripBlockDerivedCaches(b);
    if (stripped !== b) changed = true;
    blocks.push(stripped);
  }
  return changed ? { ...note, blocks } : note;
}

function stripDerivedCachesForQuota(notes: readonly KnowledgeNote[]): KnowledgeNote[] {
  return notes.map(stripNoteDerivedCaches);
}

interface CachedCompactNote {
  entries: Array<[string, unknown]>;
  prunedBlocks: NoteBlockLike[];
  compact: KnowledgeNote;
  json: string | undefined;
}

const compactNoteCache = new WeakMap<KnowledgeNote, CachedCompactNote>();

function sameNoteShallowFields(note: KnowledgeNote, prevEntries: Array<[string, unknown]>): boolean {
  const rec: Record<string, unknown> = { ...note };
  if (Object.keys(rec).length !== prevEntries.length) return false;
  for (let i = 0; i < prevEntries.length; i += 1) {
    const [k, v] = prevEntries[i];
    if (k === "blocks") continue;
    if (!Object.is(rec[k], v)) return false;
  }
  return true;
}

function samePrunedArray(a: NoteBlockLike[], b: NoteBlockLike[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function getOrComputeCompactNote(note: KnowledgeNote): CachedCompactNote {
  const prunedBlocks = Array.isArray(note.blocks) ? note.blocks.map(pruneBlockDefaults) : [];
  const hit = compactNoteCache.get(note);
  if (hit && samePrunedArray(hit.prunedBlocks, prunedBlocks) && sameNoteShallowFields(note, hit.entries)) {
    return hit;
  }
  const compact: KnowledgeNote = {
    ...note,
    blocks: prunedBlocks,
  };
  const noteRec: Record<string, unknown> = { ...note };
  const compactRec: Record<string, unknown> = { ...compact };
  const entries = Object.entries(noteRec);
  const created: CachedCompactNote = {
    entries,
    prunedBlocks,
    compact,
    json: undefined,
  };
  compactNoteCache.set(note, created);
  compactNoteCache.set(compact, {
    entries: Object.entries(compactRec),
    prunedBlocks,
    compact,
    json: undefined,
  });
  return created;
}

export function serializeCompactNote(note: KnowledgeNote): string {
  const entry = getOrComputeCompactNote(note);
  if (entry.json !== undefined) return entry.json;
  const blockJsons = Array.isArray(note.blocks) ? note.blocks.map(serializePrunedBlock) : [];
  const { blocks: _ignoredBlocks, ...meta } = entry.compact;
  const metaJson = JSON.stringify(meta);
  const blocksJson = `[${blockJsons.join(",")}]`;
  const json = metaJson === "{}"
    ? `{"blocks":${blocksJson}}`
    : `${metaJson.slice(0, -1)},"blocks":${blocksJson}}`;
  entry.json = json;
  const selfHit = compactNoteCache.get(entry.compact);
  if (selfHit) selfHit.json = json;
  return json;
}

function compactNotesForStorage(notes: readonly KnowledgeNote[]): KnowledgeNote[] {
  return notes.map((n) => getOrComputeCompactNote(n).compact);
}

function serializeCompactNotesList(notes: readonly KnowledgeNote[]): string {
  return `[${notes.map(serializeCompactNote).join(",")}]`;
}

function saveNotesToIndexedDbAsync(payload: string): void {
  if (typeof indexedDB === "undefined") return;
  try {
    const req = indexedDB.open("openresearch-notes-idb", 1);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains("vault")) db.createObjectStore("vault");
    };
    req.onsuccess = () => {
      try {
        const db = req.result;
        const tx = db.transaction("vault", "readwrite");
        tx.objectStore("vault").put(payload, NOTES_STORAGE_KEY);
        tx.oncomplete = () => db.close();
        tx.onerror = () => db.close();
      } catch {
        // ignore IndexedDB transaction errors
      }
    };
  } catch {
    // ignore IndexedDB restricted contexts
  }
}

function persistNotesToLocalStorage(notes: readonly KnowledgeNote[]): void {
  const storage = safeGetLocalStorage();
  lastTrackedStorageRef = storage;
  const payload = serializeCompactNotesList(notes);
  saveNotesToIndexedDbAsync(payload);
  if (!storage) {
    inMemoryNotesFallback = compactNotesForStorage(notes);
    return;
  }
  try {
    storage.setItem(NOTES_STORAGE_KEY, payload);
    inMemoryNotesFallback = null;
    return;
  } catch {
    // QuotaExceededError or restricted storage: evict offline history mirrors first.
  }
  evictLocalHistoryMirrors();
  try {
    storage.setItem(NOTES_STORAGE_KEY, payload);
    inMemoryNotesFallback = null;
    return;
  } catch {
    // Still over quota: strip derived paper/webclip caches recursively and retry.
  }
  const stripped = compactNotesForStorage(stripDerivedCachesForQuota(notes));
  try {
    storage.setItem(NOTES_STORAGE_KEY, serializeCompactNotesList(stripped));
    inMemoryNotesFallback = null;
  } catch {
    // Keep live notes safe in memory so large drafts never crash or vanish during the session.
    inMemoryNotesFallback = compactNotesForStorage(notes);
  }
}

export function flushScheduledNotesSave(): void {
  if (localSaveTimer !== null) {
    clearTimeout(localSaveTimer);
    localSaveTimer = null;
  }
  if (pendingLocalNotes !== null) {
    const snapshot = pendingLocalNotes;
    pendingLocalNotes = null;
    persistNotesToLocalStorage(snapshot);
  }
}

if (typeof window !== "undefined") {
  window.addEventListener("pagehide", flushScheduledNotesSave);
  window.addEventListener("beforeunload", flushScheduledNotesSave);
}

export function saveKnowledgeNotes(notes: readonly KnowledgeNote[]): void {
  if (localSaveTimer !== null) {
    clearTimeout(localSaveTimer);
    localSaveTimer = null;
  }
  pendingLocalNotes = null;
  persistNotesToLocalStorage(notes);
}

/** Debounced localStorage save for high-frequency typing so main-thread JSON.stringify never blocks keystrokes. */
export function scheduleSaveKnowledgeNotes(notes: readonly KnowledgeNote[], delayMs = 260): void {
  pendingLocalNotes = notes;
  if (localSaveTimer !== null) clearTimeout(localSaveTimer);
  localSaveTimer = setTimeout(flushScheduledNotesSave, delayMs);
}

export function loadActiveNoteId(): string | null {
  try {
    return localStorage.getItem(ACTIVE_NOTE_KEY);
  } catch {
    return null;
  }
}

export function saveActiveNoteId(id: string | null): void {
  try {
    if (id) localStorage.setItem(ACTIVE_NOTE_KEY, id);
    else localStorage.removeItem(ACTIVE_NOTE_KEY);
  } catch {
    // Ignore storage errors.
  }
}

export function createKnowledgeNote(
  notes: readonly KnowledgeNote[],
  options: {
    id?: string;
    title?: string;
    folderId?: string | null;
    parentId?: string | null;
    kind?: NoteKind;
    databaseId?: string | null;
    props?: Record<string, unknown>;
    database?: NoteDatabaseConfig | null;
    icon?: string | null;
    cover?: NoteCoverTheme | null;
    tags?: string[];
    blocks?: NoteBlockLike[];
  } = {},
): { notes: KnowledgeNote[]; created: KnowledgeNote } {
  const createdId = options.id ?? nextId("note");
  const parent =
    options.parentId && options.parentId !== createdId
      ? notes.find((n) => n.id === options.parentId)
      : null;
  const blocks = options.blocks
    ? ensureUniqueBlockIds(options.blocks)
    : [
        {
          id: nextId("blk"),
          type: "toggleListItem",
          content: [],
          children: [{ id: nextId("blk"), type: "paragraph", content: [] }],
        },
      ];
  const created: KnowledgeNote = {
    id: createdId,
    title: options.title ?? "",
    folderId: options.folderId !== undefined ? options.folderId : (parent?.folderId ?? null),
    parentId: parent ? parent.id : null,
    ...(options.kind === "database" ? { kind: "database" as const } : {}),
    ...(options.databaseId ? { databaseId: options.databaseId } : {}),
    ...(options.props ? { props: { ...options.props } } : {}),
    ...(options.database ? { database: options.database } : {}),
    icon: options.icon ?? null,
    cover: options.cover ?? null,
    pinned: false,
    tags: options.tags ?? [],
    fullWidth: options.kind === "database",
    smallText: false,
    fontStyle: "latex",
    locked: false,
    comments: [],
    blocks,
    updatedAt: Date.now(),
  };
  return { notes: [created, ...notes], created };
}

export function updateKnowledgeNote(
  notes: readonly KnowledgeNote[],
  id: string,
  patch: Partial<
    Pick<
      KnowledgeNote,
      | "title"
      | "folderId"
      | "parentId"
      | "kind"
      | "databaseId"
      | "props"
      | "database"
      | "deletedAt"
      | "icon"
      | "cover"
      | "pinned"
      | "tags"
      | "fullWidth"
      | "smallText"
      | "fontStyle"
      | "locked"
      | "comments"
      | "blocks"
    >
  >,
): KnowledgeNote[] {
  const cyclicParent =
    "parentId" in patch &&
    Boolean(patch.parentId) &&
    wouldCreateNoteParentCycle(notes, id, patch.parentId);

  if (cyclicParent) {
    const nonMoveKeys = Object.keys(patch).filter((k) => k !== "parentId" && k !== "folderId");
    if (nonMoveKeys.length === 0) {
      return [...notes];
    }
  }

  return notes.map((note) => {
    if (note.id !== id) return note;
    const safePatch = cyclicParent
      ? {
          ...patch,
          parentId: wouldCreateNoteParentCycle(notes, id, note.parentId) ? null : (note.parentId ?? null),
        }
      : patch;
    const normalizedBlocks =
      safePatch.blocks !== undefined ? ensureUniqueBlockIds(safePatch.blocks) : undefined;
    return {
      ...note,
      ...safePatch,
      ...(normalizedBlocks !== undefined ? { blocks: normalizedBlocks } : {}),
      updatedAt: Math.max(Date.now(), note.updatedAt + 1),
    };
  });
}

export function toggleNotePinned(notes: readonly KnowledgeNote[], id: string): KnowledgeNote[] {
  return notes.map((note) =>
    note.id === id ? { ...note, pinned: !note.pinned, updatedAt: Date.now() } : note,
  );
}

export function duplicateKnowledgeNote(
  notes: readonly KnowledgeNote[],
  id: string,
  newId?: string,
): { notes: KnowledgeNote[]; created: KnowledgeNote | null } {
  const source = notes.find((n) => n.id === id);
  if (!source) return { notes: [...notes], created: null };
  const idMap = new Map<string, string>();
  const clonedBlocks = cloneBlocksWithFreshIds(source.blocks, idMap);
  const clonedComments = (source.comments ?? []).map((c) => ({
    ...c,
    id: nextId("cmt"),
    ...(c.blockId ? { blockId: idMap.get(c.blockId) ?? c.blockId } : {}),
  }));
  const created: KnowledgeNote = {
    ...source,
    id: newId ?? nextId("note"),
    title: source.title.trim() ? `${source.title.trim()}（副本）` : "未命名笔记（副本）",
    pinned: false,
    locked: false,
    comments: clonedComments,
    blocks: clonedBlocks,
    updatedAt: Date.now(),
  };
  return { notes: [created, ...notes], created };
}

export function deleteKnowledgeNote(notes: readonly KnowledgeNote[], id: string): KnowledgeNote[] {
  const target = notes.find((n) => n.id === id);
  const fallbackParent = target?.parentId && target.parentId !== id ? target.parentId : null;
  const next = notes
    .filter((note) => note.id !== id)
    .map((note) =>
      note.parentId === id
        ? { ...note, parentId: fallbackParent === note.id ? null : fallbackParent }
        : note,
    );
  return sanitizeNoteParentCycles(next);
}

export function getActiveNotes(notes: readonly KnowledgeNote[]): KnowledgeNote[] {
  return notes.filter((n) => !n.deletedAt);
}

export function getTrashedNotes(notes: readonly KnowledgeNote[]): KnowledgeNote[] {
  return notes
    .filter((n) => Boolean(n.deletedAt))
    .sort((a, b) => (b.deletedAt ?? 0) - (a.deletedAt ?? 0));
}

export function softDeleteKnowledgeNote(
  notes: readonly KnowledgeNote[],
  id: string,
  now = Date.now(),
): KnowledgeNote[] {
  return notes.map((n) =>
    n.id === id ? { ...n, deletedAt: now, pinned: false } : n,
  );
}

export function restoreKnowledgeNote(notes: readonly KnowledgeNote[], id: string): KnowledgeNote[] {
  return notes.map((n) => {
    if (n.id !== id) return n;
    const copy = { ...n };
    delete copy.deletedAt;
    return { ...copy, updatedAt: Date.now() };
  });
}

export function emptyNotesTrash(notes: readonly KnowledgeNote[]): KnowledgeNote[] {
  return notes.filter((n) => !n.deletedAt);
}

export function getNoteAncestors(notes: readonly KnowledgeNote[], noteId: string): KnowledgeNote[] {
  const byId = new Map(notes.map((n) => [n.id, n]));
  const chain: KnowledgeNote[] = [];
  const visited = new Set<string>([noteId]);
  let cur = byId.get(noteId)?.parentId ?? null;
  while (cur && !visited.has(cur)) {
    visited.add(cur);
    const parent = byId.get(cur);
    if (!parent) break;
    chain.unshift(parent);
    cur = parent.parentId ?? null;
  }
  return chain;
}

export function createNoteFolder(
  folders: readonly NoteFolder[],
  name: string,
  id?: string,
): { folders: NoteFolder[]; created: NoteFolder } {
  const created: NoteFolder = { id: id ?? nextId("nfold"), name: name.trim(), collapsed: false };
  return { folders: [...folders, created], created };
}

export function toggleNoteFolderCollapsed(folders: readonly NoteFolder[], id: string): NoteFolder[] {
  return folders.map((folder) =>
    folder.id === id ? { ...folder, collapsed: !folder.collapsed } : folder,
  );
}

export function renameNoteFolder(folders: readonly NoteFolder[], id: string, name: string): NoteFolder[] {
  const trimmed = name.trim();
  return folders.map((folder) => (folder.id === id ? { ...folder, name: trimmed } : folder));
}

export function deleteNoteFolder(
  folders: readonly NoteFolder[],
  notes: readonly KnowledgeNote[],
  folderId: string,
): { folders: NoteFolder[]; notes: KnowledgeNote[] } {
  return {
    folders: folders.filter((folder) => folder.id !== folderId),
    notes: notes.map((note) => (note.folderId === folderId ? { ...note, folderId: null } : note)),
  };
}

function inlineContentToText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!isUnknownArray(content)) return "";
  const parts: string[] = [];
  for (const item of content) {
    if (!isRecord(item)) continue;
    if (item.type === "inlineMath" && isRecord(item.props) && typeof item.props.latex === "string") {
      parts.push(item.props.latex);
    } else if (item.type === "paperCitation" && isRecord(item.props)) {
      const p = item.props;
      parts.push([p.paperId, p.title].filter((x): x is string => typeof x === "string" && x.length > 0).join(" "));
    } else if (item.type === "noteLink" && isRecord(item.props)) {
      const p = item.props;
      const label = asStr(p.display) || asStr(p.raw) || asStr(p.noteId);
      const anchorStr = asStr(p.anchor);
      const anchor = anchorStr ? `#${anchorStr}` : "";
      if (label) parts.push(`${label}${anchor}`);
    } else if (typeof item.text === "string") parts.push(item.text);
    else if (Array.isArray(item.content)) parts.push(inlineContentToText(item.content));
  }
  return parts.join("");
}

interface PerBlockDerived {
  id: string | undefined;
  type: string | undefined;
  propsRef: Record<string, unknown> | undefined;
  contentRef: unknown;
  childDerived: readonly PerBlockDerived[];
  totalBlocks: number;
  totalChars: number;
  selfText: string;
  selfOutline: NotesOutlineItem | null;
  topToggleOutline: NotesOutlineItem | null;
  nestedOutlines: readonly NotesOutlineItem[];
}

interface CachedBlockDerived {
  readonly plainText: string;
  readonly lowerText: string;
  stats: { blocks: number; chars: number };
  outline: NotesOutlineItem[];
}

const perBlockDerivedCache = new WeakMap<NoteBlockLike, PerBlockDerived>();
const blockDerivedCache = new WeakMap<readonly NoteBlockLike[], CachedBlockDerived>();

function countNonWhitespaceChars(str: string): number {
  let count = 0;
  for (let i = 0; i < str.length; i += 1) {
    const c = str.charCodeAt(i);
    if (c !== 32 && c !== 9 && c !== 10 && c !== 13 && c !== 12 && c !== 11 && c !== 160) {
      if (c < 0x2000 || !/\s/.test(str[i])) count += 1;
    }
  }
  return count;
}

function sameDerivedChildren(a: readonly PerBlockDerived[], b: readonly PerBlockDerived[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function computePerBlockDerived(block: NoteBlockLike): PerBlockDerived {
  const childDerived: PerBlockDerived[] = [];
  if (Array.isArray(block.children) && block.children.length > 0) {
    for (const child of block.children) {
      childDerived.push(computePerBlockDerived(child));
    }
  }

  const hit = perBlockDerivedCache.get(block);
  if (
    hit &&
    hit.id === block.id &&
    hit.type === block.type &&
    hit.propsRef === block.props &&
    hit.contentRef === block.content &&
    sameDerivedChildren(hit.childDerived, childDerived)
  ) {
    return hit;
  }

  const id = typeof block.id === "string" ? block.id : "";
  let selfText = "";
  let selfOutline: NotesOutlineItem | null = null;
  let topToggleOutline: NotesOutlineItem | null = null;

  if (block.type === "math" && typeof block.props?.latex === "string" && block.props.latex.trim()) {
    selfText = block.props.latex.trim();
  } else if (block.type === "mediaAsset") {
    const parts = [
      typeof block.props?.caption === "string" ? block.props.caption.trim() : "",
      typeof block.props?.name === "string" ? block.props.name.trim() : "",
      typeof block.props?.sourceLabel === "string" ? block.props.sourceLabel.trim() : "",
      typeof block.props?.summary === "string" ? block.props.summary.trim() : "",
      typeof block.props?.platform === "string" ? block.props.platform.trim() : "",
      typeof block.props?.linkUrl === "string" ? block.props.linkUrl.trim() : "",
    ].filter(Boolean);
    if (parts.length > 0) selfText = parts.join(" ");
  } else if (block.type === "chatEmbed") {
    const label =
      (typeof block.props?.customTitle === "string" && block.props.customTitle.trim()) ||
      (typeof block.props?.title === "string" && block.props.title.trim()) ||
      "";
    if (label) selfText = label;
    const chatTitle =
      label ||
      (typeof block.props?.sessionId === "string" && block.props.sessionId.trim()
        ? `对话 ${block.props.sessionId.trim().slice(0, 10)}`
        : "");
    if (chatTitle) selfOutline = { id, title: chatTitle, level: 2, kind: "chat" };
  } else if (block.type === "paperCard") {
    const parts = [
      typeof block.props?.title === "string" ? block.props.title.trim() : "",
      typeof block.props?.paperId === "string" ? block.props.paperId.trim() : "",
      typeof block.props?.authors === "string" ? block.props.authors.trim() : "",
      typeof block.props?.userNote === "string" ? block.props.userNote.trim() : "",
    ].filter(Boolean);
    if (parts.length > 0) selfText = parts.join(" ");
    const paperTitle =
      (typeof block.props?.title === "string" && block.props.title.trim()) ||
      (typeof block.props?.paperId === "string" && block.props.paperId.trim()
        ? `arXiv:${block.props.paperId.trim()}`
        : "");
    if (paperTitle) selfOutline = { id, title: paperTitle, level: 2, kind: "paper" };
  } else if (block.type === "widget") {
    const parts = [
      typeof block.props?.componentId === "string" ? block.props.componentId.trim() : "",
      typeof block.props?.caption === "string" ? block.props.caption.trim() : "",
      typeof block.props?.propsJson === "string" ? block.props.propsJson.slice(0, 400) : "",
    ].filter(Boolean);
    if (parts.length > 0) selfText = parts.join(" ");
  } else {
    const text = inlineContentToText(block.content).trim();
    if (text) {
      selfText = text;
      if (block.type === "heading") {
        const lvl = typeof block.props?.level === "number" ? block.props.level : 1;
        selfOutline = { id, title: text, level: Math.min(Math.max(lvl, 1), 3), kind: "heading" };
      } else if (block.type === "toggleListItem") {
        topToggleOutline = { id, title: text, level: 2, kind: "toggle" };
      }
    }
  }

  let totalBlocks = 1;
  let totalChars = selfText ? countNonWhitespaceChars(selfText) : 0;
  const nestedOutlines: NotesOutlineItem[] = [];
  for (const child of childDerived) {
    totalBlocks += child.totalBlocks;
    totalChars += child.totalChars;
    if (child.selfOutline) nestedOutlines.push(child.selfOutline);
    if (child.nestedOutlines.length > 0) nestedOutlines.push(...child.nestedOutlines);
  }

  const entry: PerBlockDerived = {
    id: block.id,
    type: block.type,
    propsRef: block.props,
    contentRef: block.content,
    childDerived,
    totalBlocks,
    totalChars,
    selfText,
    selfOutline,
    topToggleOutline,
    nestedOutlines,
  };
  perBlockDerivedCache.set(block, entry);
  return entry;
}

function collectDerivedChunks(node: PerBlockDerived, out: string[]): void {
  if (node.selfText) out.push(node.selfText);
  for (const child of node.childDerived) collectDerivedChunks(child, out);
}

function computeBlockDerived(blocks: readonly NoteBlockLike[]): CachedBlockDerived {
  const hit = blockDerivedCache.get(blocks);
  if (hit) return hit;

  const topNodes: PerBlockDerived[] = [];
  let blockCount = 0;
  let charCount = 0;
  const outline: NotesOutlineItem[] = [];

  for (const block of blocks) {
    const d = computePerBlockDerived(block);
    topNodes.push(d);
    blockCount += d.totalBlocks;
    charCount += d.totalChars;
    if (d.selfOutline) outline.push(d.selfOutline);
    else if (d.topToggleOutline) outline.push(d.topToggleOutline);
    if (d.nestedOutlines.length > 0) outline.push(...d.nestedOutlines);
  }

  let memoPlain: string | undefined;
  let memoLower: string | undefined;

  const computed: CachedBlockDerived = {
    stats: { blocks: blockCount, chars: charCount },
    outline,
    get plainText() {
      if (memoPlain === undefined) {
        const chunks: string[] = [];
        for (const d of topNodes) collectDerivedChunks(d, chunks);
        memoPlain = chunks.join("\n");
      }
      return memoPlain;
    },
    get lowerText() {
      if (memoLower === undefined) {
        memoLower = computed.plainText.toLowerCase();
      }
      return memoLower;
    },
  };
  blockDerivedCache.set(blocks, computed);
  return computed;
}

export function extractBlocksPlainText(blocks: readonly NoteBlockLike[]): string {
  return computeBlockDerived(blocks).plainText;
}

function blockHasAnyNonEmptyText(block: NoteBlockLike): boolean {
  const cached = perBlockDerivedCache.get(block);
  if (
    cached &&
    cached.id === block.id &&
    cached.type === block.type &&
    cached.propsRef === block.props &&
    cached.contentRef === block.content &&
    (!Array.isArray(block.children) || block.children.length === cached.childDerived.length)
  ) {
    if (cached.totalChars > 0) return true;
  }
  const p = block.props;
  if (block.type === "math") {
    if (typeof p?.latex === "string" && /\S/.test(p.latex)) return true;
  } else if (block.type === "mediaAsset") {
    if (
      (typeof p?.caption === "string" && /\S/.test(p.caption)) ||
      (typeof p?.name === "string" && /\S/.test(p.name)) ||
      (typeof p?.sourceLabel === "string" && /\S/.test(p.sourceLabel)) ||
      (typeof p?.summary === "string" && /\S/.test(p.summary)) ||
      (typeof p?.platform === "string" && /\S/.test(p.platform)) ||
      (typeof p?.linkUrl === "string" && /\S/.test(p.linkUrl))
    ) {
      return true;
    }
  } else if (block.type === "chatEmbed") {
    if (
      (typeof p?.customTitle === "string" && /\S/.test(p.customTitle)) ||
      (typeof p?.title === "string" && /\S/.test(p.title))
    ) {
      return true;
    }
  } else if (block.type === "paperCard") {
    if (
      (typeof p?.title === "string" && /\S/.test(p.title)) ||
      (typeof p?.paperId === "string" && /\S/.test(p.paperId)) ||
      (typeof p?.authors === "string" && /\S/.test(p.authors)) ||
      (typeof p?.userNote === "string" && /\S/.test(p.userNote))
    ) {
      return true;
    }
  } else if (block.type === "widget") {
    if (
      (typeof p?.componentId === "string" && /\S/.test(p.componentId)) ||
      (typeof p?.caption === "string" && /\S/.test(p.caption)) ||
      (typeof p?.propsJson === "string" && /\S/.test(p.propsJson))
    ) {
      return true;
    }
  } else if (/\S/.test(inlineContentToText(block.content))) {
    return true;
  }
  if (Array.isArray(block.children)) {
    for (let i = 0; i < block.children.length; i += 1) {
      if (blockHasAnyNonEmptyText(block.children[i])) return true;
    }
  }
  return false;
}

/** O(1)-short-circuit check equivalent to `countNoteStats(blocks).chars > 0` without full-tree scan on cold notes. */
export function hasNoteBlockContent(blocks: readonly NoteBlockLike[]): boolean {
  const hit = blockDerivedCache.get(blocks);
  if (hit) return hit.stats.chars > 0;
  for (let i = 0; i < blocks.length; i += 1) {
    if (blockHasAnyNonEmptyText(blocks[i])) return true;
  }
  return false;
}

export function countNoteStats(blocks: readonly NoteBlockLike[]): { blocks: number; chars: number } {
  return computeBlockDerived(blocks).stats;
}

export function extractNoteOutline(blocks: readonly NoteBlockLike[]): NotesOutlineItem[] {
  return computeBlockDerived(blocks).outline;
}

function isPlainRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function findFirstMatchingBlockId(blocks: readonly NoteBlockLike[], q: string): string | null {
  for (const block of blocks) {
    const parts: string[] = [];
    const { content } = block;
    if (Array.isArray(content)) {
      for (const item of content as readonly unknown[]) {
        if (typeof item === "string") {
          parts.push(item);
        } else if (isPlainRecord(item)) {
          if (typeof item.text === "string") parts.push(item.text);
          if (isPlainRecord(item.props)) {
            for (const v of Object.values(item.props)) {
              if (typeof v === "string") parts.push(v);
            }
          }
        }
      }
    }
    if (block.props) {
      for (const v of Object.values(block.props)) {
        if (typeof v === "string") parts.push(v);
      }
    }
    if (parts.join(" ").toLowerCase().includes(q) && block.id) {
      return block.id;
    }
    if (block.children?.length) {
      const nested = findFirstMatchingBlockId(block.children, q);
      if (nested) return nested;
    }
  }
  return null;
}

export function searchKnowledgeNotes(
  notes: readonly KnowledgeNote[],
  rawQuery: string,
  tagFilter?: string | null,
): NoteSearchResult[] {
  const q = rawQuery.trim().toLowerCase();
  const results: NoteSearchResult[] = [];
  for (const note of notes) {
    if (tagFilter && !(note.tags ?? []).includes(tagFilter)) continue;
    if (!q) {
      results.push({ note, snippet: null, matchedBlockId: null });
      continue;
    }
    const titleHit = (note.title || "").toLowerCase().includes(q);
    const tagHit = (note.tags ?? []).some((t) => t.toLowerCase().includes(q));
    const derived = computeBlockDerived(note.blocks);
    const bodyIdx = derived.lowerText.indexOf(q);
    if (titleHit || tagHit || bodyIdx !== -1) {
      let snippet: string | null = null;
      if (bodyIdx !== -1) {
        const body = derived.plainText;
        const start = Math.max(0, bodyIdx - 18);
        const end = Math.min(body.length, bodyIdx + q.length + 34);
        snippet = `${start > 0 ? "…" : ""}${body.slice(start, end).replace(/\n+/g, " ")}${end < body.length ? "…" : ""}`;
      }
      const matchedBlockId = bodyIdx !== -1 ? findFirstMatchingBlockId(note.blocks, q) : null;
      results.push({ note, snippet, matchedBlockId });
    }
  }
  return results;
}

const ARXIV_URL_OR_ID_RE =
  /^(?:https?:\/\/(?:www\.)?(?:alphaxiv\.org|arxiv\.org)\/(?:abs|pdf|html|overview)\/|arxiv:)?([0-9]{4}\.[0-9]{4,5}(?:v\d+)?|[a-z-]+\/\d{7}(?:v\d+)?)(?:[?#].*)?$/i;

/** Extracts an arXiv / alphaXiv paper ID from a URL or bare ID, or returns null. */
export function extractAlphaXivPaperId(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const match = ARXIV_URL_OR_ID_RE.exec(trimmed);
  return match ? match[1] : null;
}

export function alphaXivAbsUrl(paperId: string): string {
  return `https://alphaxiv.org/abs/${encodeURIComponent(paperId.replace(/v\d+$/i, ""))}`;
}

const blockShape = (block: NoteBlockLike) => serializePrunedBlock(block);

function textEdit(base: string, edited: string) {
  let start = 0;
  while (start < base.length && start < edited.length && base[start] === edited[start]) start++;
  let end = base.length;
  let editedEnd = edited.length;
  while (end > start && editedEnd > start && base[end - 1] === edited[editedEnd - 1]) {
    end--;
    editedEnd--;
  }
  return { start, end, text: edited.slice(start, editedEnd) };
}

function mergeBlockContent(base: unknown, draft: unknown, incoming: unknown): unknown {
  // Rich inline structure can only be combined safely when the same plain-text run survives.
  const plainText = (content: unknown): string | null => {
    if (content === undefined) return "";
    if (typeof content === "string") return content;
    if (!isUnknownArray(content) || content.length !== 1) return null;
    const item = content[0];
    if (!isRecord(item) || item.type !== "text" || typeof item.text !== "string") return null;
    const styles = isRecord(item.styles) ? item.styles : {};
    return Object.keys(styles).length === 0 ? item.text : null;
  };
  const originalText = plainText(base);
  const draftText = plainText(draft);
  const incomingText = plainText(incoming);
  if (originalText === null || draftText === null || incomingText === null) return draft;
  const localEdit = textEdit(originalText, draftText);
  const remoteEdit = textEdit(originalText, incomingText);
  const [first, second] = localEdit.start <= remoteEdit.start
    ? [localEdit, remoteEdit] : [remoteEdit, localEdit];
  // Keep the active draft for overlapping edits. The saved remote revision is in note history.
  if (first.end > second.start || first.start === second.start) return draft;
  const text = originalText.slice(0, first.start) + first.text +
    originalText.slice(first.end, second.start) + second.text + originalText.slice(second.end);
  return typeof draft === "string" ? text : [{ type: "text", text, styles: {} }];
}

function collectBlockIds(blocks: readonly NoteBlockLike[], ids = new Set<string>()): Set<string> {
  for (const block of blocks) {
    if (block.id) ids.add(block.id);
    if (block.children?.length) collectBlockIds(block.children, ids);
  }
  return ids;
}

// A remote move must not create a second copy when recovering a locally edited subtree.
function recoverAbsentBlock(block: NoteBlockLike, incomingIds: Set<string>): NoteBlockLike[] {
  if (block.id && incomingIds.has(block.id)) return [];
  if (block.id) incomingIds.add(block.id);
  if (!block.children?.length) return [block];
  return [{ ...block, children: block.children.flatMap((child) => recoverAbsentBlock(child, incomingIds)) }];
}

/** Restore a removed subtree without duplicating blocks that were independently restored or moved. */
export function recoverMissingNoteBlock(block: NoteBlockLike, current: readonly NoteBlockLike[]) {
  return recoverAbsentBlock(block, collectBlockIds(current))[0];
}

type BlockShapeCache = Map<NoteBlockLike, string>;

function cachedBlockShape(block: NoteBlockLike, cache: BlockShapeCache): string {
  let shape = cache.get(block);
  if (shape === undefined) {
    shape = blockShape(block);
    cache.set(block, shape);
  }
  return shape;
}

function sameShapes(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function rebaseNoteBlocks(
  baseline: readonly NoteBlockLike[],
  local: readonly NoteBlockLike[],
  remote: NoteBlockLike[],
  incomingIds?: Set<string>,
  shapes: BlockShapeCache = new Map(),
): NoteBlockLike[] {
  const shapeOf = (block: NoteBlockLike) => cachedBlockShape(block, shapes);
  const baseShape = baseline.map(shapeOf);
  const localShape = local.map(shapeOf);
  const remoteShape = remote.map(shapeOf);
  if (sameShapes(localShape, baseShape)) return remote;
  if (sameShapes(localShape, remoteShape)) return remote;
  if (sameShapes(remoteShape, baseShape)) return [...local];

  const diskIds = incomingIds ?? collectBlockIds(remote);
  const before = new Map(baseline.flatMap((block, i) => block.id ? [[block.id, { block, shape: baseShape[i] }]] : []));
  const drafts = new Map(local.flatMap((block, i) => block.id ? [[block.id, { block, shape: localShape[i] }]] : []));
  const merged = remote.flatMap((block, i) => {
    if (!block.id) return [block];
    const base = before.get(block.id);
    if (!base) return [block];
    const draft = drafts.get(block.id);
    if (base.shape === remoteShape[i]) return draft ? [draft.block] : [];
    if (!draft || draft.shape === base.shape || draft.shape === remoteShape[i]) return [block];

    const original = pruneBlockDefaults(base.block);
    const edited = pruneBlockDefaults(draft.block);
    const incoming = pruneBlockDefaults(block);
    const children = rebaseNoteBlocks(base.block.children ?? [], draft.block.children ?? [], block.children ?? [], diskIds, shapes);
    const withChildren = children.length || block.children ? { children } : {};
    if (draft.block.type !== block.type || draft.block.type !== base.block.type) return [{ ...block, ...withChildren }];

    const originalContent = JSON.stringify(original.content);
    const editedContent = JSON.stringify(edited.content);
    const incomingContent = JSON.stringify(incoming.content);
    let {content} = block;
    if (editedContent !== originalContent && editedContent !== incomingContent) {
      content = originalContent === incomingContent ? draft.block.content
        : mergeBlockContent(original.content, edited.content, incoming.content);
    }
    return [{ ...block, content, ...withChildren }];
  });

  // Recovered local blocks go right after the last local block still present in `merged`.
  const mergedIndex = new Map<string, number>();
  merged.forEach((entry, i) => {
    if (entry.id && !mergedIndex.has(entry.id)) mergedIndex.set(entry.id, i);
  });
  const inserts = new Map<number, NoteBlockLike[]>();
  let after = -1;
  for (const block of local) {
    if (!block.id) continue;
    const present = mergedIndex.get(block.id);
    if (present !== undefined) {
      after = present;
    } else if (!diskIds.has(block.id) && drafts.get(block.id)?.shape !== before.get(block.id)?.shape) {
      const recovered = recoverAbsentBlock(block, diskIds);
      if (recovered.length > 0) {
        const group = inserts.get(after);
        if (group) group.push(...recovered);
        else inserts.set(after, recovered);
      }
    }
  }
  let result = merged;
  if (inserts.size > 0) {
    result = [...(inserts.get(-1) ?? [])];
    merged.forEach((entry, i) => {
      result.push(entry);
      const group = inserts.get(i);
      if (group) result.push(...group);
    });
  }
  return sameShapes(result.map(shapeOf), remoteShape) ? remote : result;
}

const quotaFallbackBaselines = new WeakSet<KnowledgeNote>();

/**
 * Marks a lightweight placeholder baseline created when `pendingNoteEdits` had to omit the full
 * baseline of an existing note due to storage quota pressure, so `rebasePendingNotes` preserves
 * the recovered draft instead of silently discarding it.
 */
export function createQuotaFallbackBaseline(draft: KnowledgeNote): KnowledgeNote {
  const stub: KnowledgeNote = {
    id: draft.id,
    title: "",
    folderId: null,
    parentId: null,
    blocks: [],
    updatedAt: 0,
  };
  quotaFallbackBaselines.add(stub);
  return stub;
}

export function rebasePendingNotes(
  baseline: readonly KnowledgeNote[],
  local: readonly KnowledgeNote[],
  remote: KnowledgeNote[],
): KnowledgeNote[] {
  const before = new Map(baseline.map((note) => [note.id, note]));
  const drafts = new Map(local.map((note) => [note.id, note]));
  const remoteIds = new Set(remote.map((note) => note.id));
  const created = local.filter((note) => !before.has(note.id) && !remoteIds.has(note.id));
  let changed = created.length > 0;

  const rebased = remote.map((note) => {
    const base = before.get(note.id);
    const draft = drafts.get(note.id);
    if (!base || !draft || draft === base) return note;
    if (quotaFallbackBaselines.has(base)) {
      if ((note.locked && !draft.locked) || (note.deletedAt && !draft.deletedAt)) return note;
      if (draft.updatedAt < note.updatedAt) return note;
      if (serializeCompactNote(draft) === serializeCompactNote(note)) return note;
      changed = true;
      return { ...draft, updatedAt: Math.max(Date.now(), note.updatedAt + 1) };
    }
    if ((note.locked && !base.locked) || (note.deletedAt && note.deletedAt !== base.deletedAt)) return note;

    const next = { ...note };
    const fields = [
      "title", "folderId", "parentId", "kind", "databaseId", "props", "database", "deletedAt",
      "icon", "cover", "pinned", "tags", "fullWidth", "smallText", "fontStyle", "locked", "comments",
    ] as const;
    let metadataChanged = false;
    for (const key of fields) {
      if (draft[key] === base[key]) continue;
      const previous = JSON.stringify(base[key]);
      if (JSON.stringify(draft[key]) !== previous && JSON.stringify(note[key]) === previous) {
        Object.assign(next, { [key]: draft[key] });
        metadataChanged = true;
      }
    }

    const remoteBlocks = preservePluginPendingBlocks(base.blocks, draft.blocks, note.blocks);
    const blocks = rebaseNoteBlocks(base.blocks, draft.blocks, remoteBlocks);
    if (!metadataChanged && blocks === note.blocks) return note;
    changed = true;
    return { ...next, blocks, updatedAt: Math.max(Date.now(), note.updatedAt + 1) };
  });
  return changed ? sanitizeNoteParentCycles([...created, ...rebased]) : remote;
}

export interface NotesStateRevision {
  notes: Record<string, string>;
  folders: string;
}

interface NotesSnapshot {
  folders: NoteFolder[];
  notes: KnowledgeNote[];
  exists?: boolean;
  revision?: NotesStateRevision;
  requestOrder?: number;
}

let notesRequestOrder = 0;
export const NOTES_SYNC_ERROR_EVENT = "orx:notes-sync-error";

export interface NotesSyncErrorDetail {
  statusCode: number;
  message: string;
}

export type NotesSyncResult =
  | { status: "saved"; revision?: NotesStateRevision; requestOrder: number }
  | { status: "conflict" }
  | { status: "unavailable"; fatal?: boolean; statusCode?: number; error?: string };

type SharedRemoteNotesData = Omit<NotesSnapshot, "requestOrder">;
const inFlightRemoteNotesFetchByKey = new Map<string, Promise<SharedRemoteNotesData | null>>();

async function fetchRemoteNotesOnce(options?: {
  indexOnly?: boolean;
  activeNoteId?: string | null;
}): Promise<SharedRemoteNotesData | null> {
  const qs = options?.indexOnly
    ? `?view=index${options.activeNoteId ? `&activeId=${encodeURIComponent(options.activeNoteId)}` : ""}`
    : "";
  const devRes = await fetch(`/__notes/state${qs}`, { cache: "no-store" });
  if (!devRes.ok) return null;
  const ct = devRes.headers.get("content-type") ?? "";
  if (!ct.includes("application/json")) return null;
  const data: unknown = await devRes.json();
  if (!isRecord(data)) return null;
  return {
    exists: typeof data.exists === "boolean" ? data.exists : undefined,
    revision: isNotesStateRevision(data.revision) ? data.revision : undefined,
    folders: isUnknownArray(data.folders)
      ? data.folders.map(normalizeNoteFolder).filter((x): x is NoteFolder => x !== null)
      : [],
    notes: isUnknownArray(data.notes)
      ? sanitizeNoteParentCycles(
          data.notes.map(normalizeKnowledgeNote).filter((x): x is KnowledgeNote => x !== null),
        )
      : [],
  };
}

/** Fetches a single note's full block payload on demand when lazy-hydrated from index-only boot. */
export async function fetchSingleRemoteNote(noteId: string): Promise<KnowledgeNote | null> {
  if (!noteId) return null;
  try {
    const res = await fetch(`/__notes/note/${encodeURIComponent(noteId)}`, { cache: "no-store" });
    if (!res.ok) return null;
    const data: unknown = await res.json();
    return isRecord(data) && data.note ? normalizeKnowledgeNote(data.note) : null;
  } catch {
    return null;
  }
}

/** Dev-bridge persistence helpers (gracefully fall back to /api/notes when running under full `orx`). */
export async function fetchRemoteKnowledgeNotes(
  apiFallback?: () => Promise<{ folders: NoteFolder[]; notes: KnowledgeNote[] }>,
  options?: { indexOnly?: boolean; activeNoteId?: string | null },
): Promise<NotesSnapshot | null> {
  const requestOrder = ++notesRequestOrder;
  const fetchKey = options?.indexOnly ? `index:${options.activeNoteId ?? ""}` : "full";
  try {
    let pending = inFlightRemoteNotesFetchByKey.get(fetchKey);
    if (!pending) {
      pending = fetchRemoteNotesOnce(options).finally(() => {
        if (inFlightRemoteNotesFetchByKey.get(fetchKey) === pending) {
          inFlightRemoteNotesFetchByKey.delete(fetchKey);
        }
      });
      inFlightRemoteNotesFetchByKey.set(fetchKey, pending);
    }
    const shared = await pending;
    if (shared) {
      return {
        exists: shared.exists,
        revision: shared.revision
          ? { folders: shared.revision.folders, notes: { ...shared.revision.notes } }
          : undefined,
        requestOrder,
        folders: shared.folders.map((f) => ({ ...f })),
        notes: shared.notes.map((n) => ({ ...n })),
      };
    }
  } catch {
    // Fall through to backend API
  }
  if (apiFallback) {
    try {
      const remote = await apiFallback();
      return {
        requestOrder,
        folders: remote.folders.map(normalizeNoteFolder).filter((x): x is NoteFolder => x !== null),
        notes: sanitizeNoteParentCycles(
          remote.notes.map(normalizeKnowledgeNote).filter((x): x is KnowledgeNote => x !== null),
        ),
      };
    } catch {
      return null;
    }
  }
  return null;
}

export async function syncRemoteKnowledgeNotes(
  payload: { folders: NoteFolder[]; notes: KnowledgeNote[] },
  options?: {
    revision?: NotesStateRevision;
    baselineNotes: readonly KnowledgeNote[];
    deletedNoteIds?: readonly string[];
  },
  apiFallback?: (body: { folders: NoteFolder[]; notes: KnowledgeNote[] }) => Promise<unknown>,
): Promise<NotesSyncResult> {
  const baseline = options?.revision;
  const before = new Map(options?.baselineNotes.map((note) => [note.id, note]));
  const updatedNoteIds = baseline
    ? payload.notes.filter((note) => before.get(note.id) !== note).map((note) => note.id)
    : [];
  const updatedSet = new Set(updatedNoteIds);

  // Rebase metadata edits (including trash) on a full snapshot before sending any omitted body.
  if (payload.notes.some((note) => note.blocksOmitted && (!baseline || updatedSet.has(note.id)))) {
    return { status: "conflict" };
  }

  let serializedBody: string;
  if (baseline) {
    const noteJsons = payload.notes.map((note) =>
      updatedSet.has(note.id) ? serializeCompactNote(note) : JSON.stringify({ id: note.id }),
    );
    serializedBody = `{"folders":${JSON.stringify(payload.folders)},"notes":[${noteJsons.join(",")}],"baseline":${JSON.stringify(baseline)},"updatedNoteIds":${JSON.stringify(updatedNoteIds)},"deletedNoteIds":${JSON.stringify(options.deletedNoteIds ?? [])}}`;
  } else {
    serializedBody = `{"folders":${JSON.stringify(payload.folders)},"notes":${serializeCompactNotesList(payload.notes)}}`;
  }

  try {
    const devRes = await fetch("/__notes/state", {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: serializedBody,
    });
    if (devRes.status === 409) return { status: "conflict" };
    if (devRes.status === 400 || devRes.status === 413) {
      const errBody: unknown = await devRes.json().catch(() => null);
      const rawErr = isRecord(errBody) && typeof errBody.error === "string" ? errBody.error.trim() : "";
      const message =
        devRes.status === 413 || /too large|10\s*mb|limit/i.test(rawErr)
          ? "笔记保存失败：内容超过 10 MB 请求上限，请将大型图片或视频拆分为独立素材文件。"
          : `笔记保存请求被拒绝（HTTP ${devRes.status}）${rawErr ? `：${rawErr}` : ""}`;
      if (typeof window !== "undefined") {
        window.dispatchEvent(
          new CustomEvent<NotesSyncErrorDetail>(NOTES_SYNC_ERROR_EVENT, {
            detail: { statusCode: devRes.status, message },
          }),
        );
      }
      return { status: "unavailable", fatal: true, statusCode: devRes.status, error: message };
    }
    if (devRes.ok && (devRes.headers.get("content-type") ?? "").includes("application/json")) {
      const result: unknown = await devRes.json();
      if (isRecord(result) && result.mergedExternal) return { status: "conflict" };
      const revision = isRecord(result) && isNotesStateRevision(result.revision) ? result.revision : undefined;
      // A read started before this write was confirmed can still contain its old baseline.
      return { status: "saved", revision, requestOrder: ++notesRequestOrder };
    }
  } catch {
    // Fall through to backend API.
  }
  if (apiFallback && !baseline) {
    try {
      await apiFallback({
        folders: payload.folders,
        notes: compactNotesForStorage(payload.notes),
      });
      return { status: "saved", requestOrder: ++notesRequestOrder };
    } catch {
      // Offline / dev fallback keeps localStorage as truth.
    }
  }
  return { status: "unavailable" };
}

export const MEDIA_ASSET_NOTE_ID = "note_media_assets";
export const NOTES_EXTERNAL_UPDATE_EVENT = "orx:notes-external-update";

export interface MediaAssetInput {
  kind: "image" | "video";
  src: string;
  name?: string;
  caption?: string;
  sourceLabel?: string;
}

export interface NotesExternalUpdateDetail extends NotesSnapshot {
  targetNoteId: string;
}

/**
 * Pure helper: append a `mediaAsset` block into either `targetNoteId` (if found) or
 * the dedicated `素材库（图/视频）` note (auto-creating it on first use).
 */
export function appendMediaAssetToNotes(
  notes: readonly KnowledgeNote[],
  asset: MediaAssetInput,
  targetNoteId?: string | null,
): { notes: KnowledgeNote[]; targetNote: KnowledgeNote; duplicate: boolean } {
  const cleanSrc = asset.src.trim();
  const cleanName = (asset.name || "").trim() || (asset.kind === "video" ? "video.mp4" : "image.png");
  const cleanCaption = (asset.caption || "").trim();
  const cleanSource = (asset.sourceLabel || "").trim();
  const now = Date.now();

  const existingTarget =
    (targetNoteId ? notes.find((n) => n.id === targetNoteId) : undefined) ??
    (!targetNoteId
      ? notes.find((n) => n.id === MEDIA_ASSET_NOTE_ID) ??
        notes.find((n) => (n.tags ?? []).includes("素材") && n.title.includes("素材库"))
      : undefined);

  const assetBlock: NoteBlockLike = {
    id: `media_${now.toString(36)}_${Math.random().toString(36).slice(2, 7)}`,
    type: "mediaAsset",
    props: {
      kind: asset.kind,
      src: cleanSrc,
      name: cleanName,
      caption: cleanCaption,
      sourceLabel: cleanSource,
      widthPx: 0,
    },
  };

  if (existingTarget) {
    const alreadyPresent = existingTarget.blocks.some(
      (b) => b.type === "mediaAsset" && typeof b.props?.src === "string" && b.props.src === cleanSrc,
    );
    if (alreadyPresent) {
      return { notes: [...notes], targetNote: existingTarget, duplicate: true };
    }
    const updatedTarget: KnowledgeNote = {
      ...existingTarget,
      blocks: [...existingTarget.blocks, assetBlock],
      updatedAt: now,
    };
    const nextNotes = notes.map((n) => (n.id === existingTarget.id ? updatedTarget : n));
    return { notes: nextNotes, targetNote: updatedTarget, duplicate: false };
  }

  const createdInbox: KnowledgeNote = {
    id: MEDIA_ASSET_NOTE_ID,
    title: "素材库（图/视频）",
    folderId: null,
    parentId: null,
    icon: "🎬",
    cover: null,
    pinned: false,
    tags: ["素材"],
    blocks: [
      {
        id: `media_intro_${now.toString(36)}`,
        type: "callout",
        props: { tone: "paper", icon: "🎬" },
        content: [
          {
            type: "text",
            text: "从 OpenResearch 对话、产物或预览中收藏的图片与视频会自动汇总在这里，可自由填写实验备注、调整大小或整理到其他笔记。",
            styles: {},
          },
        ],
      },
      assetBlock,
    ],
    updatedAt: now,
  };
  return {
    notes: [createdInbox, ...notes],
    targetNote: createdInbox,
    duplicate: false,
  };
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : "");
    reader.onerror = () => reject(reader.error ?? new Error("Failed to read file"));
    reader.readAsDataURL(file);
  });
}

export async function uploadNoteMediaFile(
  file: File,
): Promise<{ url: string; name: string; kind: "image" | "video" }> {
  const kind: "image" | "video" = file.type.startsWith("video/") ? "video" : "image";
  const fallbackName = file.name || (kind === "video" ? "pasted-video.mp4" : "pasted-image.png");
  try {
    const res = await fetch("/__notes/assets", {
      method: "POST",
      headers: {
        "content-type": file.type || (kind === "video" ? "video/mp4" : "image/png"),
        "x-filename": encodeURIComponent(fallbackName),
      },
      body: file,
    });
    if (res.ok && (res.headers.get("content-type") ?? "").includes("application/json")) {
      const data: unknown = await res.json();
      if (isRecord(data) && typeof data.url === "string" && data.url) {
        const name = typeof data.name === "string" && data.name ? data.name : fallbackName;
        return { url: data.url, name, kind };
      }
    }
  } catch {
    // Fall back to inline data URL when local asset bridge is unavailable
  }
  const dataUrl = await readFileAsDataUrl(file);
  return { url: dataUrl, name: fallbackName, kind };
}

/**
 * Collect any image or video from anywhere in OpenResearch into the dedicated
 * 「素材库（图/视频）」 note or currently active note, persisting safely to disk
 * and notifying any mounted `NotesTab` live.
 */
export async function collectMediaAssetToNotes(
  asset: MediaAssetInput,
  mode: "inbox" | "active" = "inbox",
): Promise<{ targetNote: KnowledgeNote; duplicate: boolean }> {
  const targetId = mode === "active" ? loadActiveNoteId() : null;
  for (let attempt = 0; attempt < 3; attempt++) {
    const remote = await fetchRemoteKnowledgeNotes();
    if (!remote && attempt > 0) continue;
    const useRemote = remote && (remote.exists === true || remote.notes.length > 0 || remote.folders.length > 0);
    const baseNotes = useRemote ? remote.notes : loadKnowledgeNotes();
    const folders = useRemote ? remote.folders : loadNoteFolders();
    const result = appendMediaAssetToNotes(baseNotes, asset, targetId);
    if (result.duplicate) return result;

    const save = remote ? await syncRemoteKnowledgeNotes({ folders, notes: result.notes }, {
      baselineNotes: useRemote ? baseNotes : [],
      revision: remote.revision,
    }) : undefined;
    if (save?.status === "conflict") continue;
    if (save?.status === "unavailable" && remote?.revision) break;

    const unclaimed = typeof window === "undefined" || window.dispatchEvent(
      new CustomEvent<NotesExternalUpdateDetail>(NOTES_EXTERNAL_UPDATE_EVENT, {
        cancelable: true,
        detail: {
          notes: result.notes,
          folders,
          revision: save?.status === "saved" ? save.revision : undefined,
          requestOrder: save?.status === "saved" ? save.requestOrder : undefined,
          targetNoteId: result.targetNote.id,
        },
      }),
    );
    if (unclaimed) {
      saveKnowledgeNotes(result.notes);
      saveNoteFolders(folders);
    }
    return result;
  }
  throw new Error("笔记保存时发生冲突，请重新收藏。");
}

/* ============================================================================
 * Collaboration, Peer-Review Bundle (.orxnote.json) & Academic LaTeX (.tex) Export
 * ============================================================================ */
export interface NoteShareBundle {
  format: "openresearch-note-v1";
  exportedAt: number;
  note: KnowledgeNote;
  components: Array<{ manifest: Record<string, unknown>; code: string }>;
}

export function buildNoteShareBundle(
  note: KnowledgeNote,
  allComponents: ReadonlyArray<{ manifest: { id: string } & Record<string, unknown>; code: string }>,
): NoteShareBundle {
  const usedIds = new Set<string>();
  const walk = (list: readonly NoteBlockLike[]) => {
    for (const b of list) {
      if (b.type === "widget" && typeof b.props?.componentId === "string" && b.props.componentId) {
        usedIds.add(b.props.componentId);
      }
      if (Array.isArray(b.children)) walk(b.children);
    }
  };
  walk(note.blocks);
  const bundledComponents = allComponents
    .filter((c) => usedIds.has(c.manifest.id))
    .map((c) => ({ manifest: { ...c.manifest }, code: c.code }));
  const clonedNoteRaw: unknown = JSON.parse(JSON.stringify(note));
  const clonedNote = normalizeKnowledgeNote(clonedNoteRaw) ?? { ...note };
  return {
    format: "openresearch-note-v1",
    exportedAt: Date.now(),
    note: clonedNote,
    components: bundledComponents,
  };
}

export function parseNoteShareBundle(raw: string): NoteShareBundle {
  const parsed: unknown = JSON.parse(raw);
  if (!isRecord(parsed)) {
    throw new Error("无效的笔记协作包 JSON");
  }
  const rawNote = parsed.format === "openresearch-note-v1" ? parsed.note : parsed;
  const note = normalizeKnowledgeNote(rawNote);
  if (!note) {
    throw new Error("协作包中未找到合法的笔记结构");
  }
  const components = isUnknownArray(parsed.components)
    ? parsed.components.filter(
        (c): c is { manifest: Record<string, unknown>; code: string } =>
          isRecord(c) && isRecord(c.manifest) && typeof c.code === "string",
      )
    : [];
  return {
    format: "openresearch-note-v1",
    exportedAt: typeof parsed.exportedAt === "number" ? parsed.exportedAt : Date.now(),
    note: { ...note, id: nextId("note") },
    components,
  };
}

function escapeLatexText(s: string): string {
  return s
    .replace(/\\/g, "\\textbackslash{}")
    .replace(/([&%$#_{}])/g, "\\$1")
    .replace(/~/g, "\\textasciitilde{}")
    .replace(/\^/g, "\\textasciicircum{}");
}

function inlineToLatex(content: unknown): string {
  if (typeof content === "string") return escapeLatexText(content);
  if (!isUnknownArray(content)) return "";
  return content
    .map((item) => {
      if (!isRecord(item)) return "";
      if (item.type === "inlineMath" && isRecord(item.props) && typeof item.props.latex === "string") {
        return `$${item.props.latex}$`;
      }
      if (item.type === "paperCitation" && isRecord(item.props)) {
        const p = item.props;
        const pid = asStr(p.paperId);
        const title = escapeLatexText(asStr(p.title, pid));
        const href = asStr(p.url, pid ? alphaXivAbsUrl(pid) : "");
        return href ? `\\href{${href}}{[${escapeLatexText(pid || "Paper")}] ${title}}` : title;
      }
      if (item.type === "noteLink" && isRecord(item.props)) {
        const p = item.props;
        const label = asStr(p.display) || asStr(p.raw) || asStr(p.noteId);
        const anchorStr = asStr(p.anchor);
        const anchor = anchorStr ? `#${anchorStr}` : "";
        return escapeLatexText(`${label}${anchor}`);
      }
      if (item.type === "link" && typeof item.href === "string") {
        const label = inlineToLatex(item.content) || escapeLatexText(item.href);
        return `\\href{${item.href}}{${label}}`;
      }
      if (typeof item.text === "string") {
        let t = escapeLatexText(item.text);
        const styles = isRecord(item.styles) ? item.styles : {};
        if (styles.code) t = `\\texttt{${t}}`;
        if (styles.bold) t = `\\textbf{${t}}`;
        if (styles.italic) t = `\\textit{${t}}`;
        return t;
      }
      return "";
    })
    .join("");
}

export function exportNoteToLatex(note: KnowledgeNote): string {
  const lines: string[] = [
    "\\documentclass[11pt,a4paper]{article}",
    "\\usepackage[UTF8]{ctex}",
    "\\usepackage{amsmath,amssymb,graphicx,hyperref,booktabs}",
    "\\usepackage[margin=2.4cm]{geometry}",
    `\\title{${escapeLatexText(note.title.trim() || "Untitled Research Note")}}`,
    `\\date{${new Date(note.updatedAt).toISOString().slice(0, 10)}}`,
    "\\begin{document}",
    "\\maketitle",
    "",
  ];

  const emitBlocks = (blocks: readonly NoteBlockLike[]) => {
    for (const b of blocks) {
      if (b.type === "heading") {
        const lvl = Number(b.props?.level ?? 1);
        const cmd = lvl === 1 ? "section" : lvl === 2 ? "subsection" : "subsubsection";
        lines.push(`\\${cmd}{${inlineToLatex(b.content)}}`);
      } else if (b.type === "math") {
        const latex = asStr(b.props?.latex).trim();
        if (latex) lines.push("\\begin{equation}", latex, "\\end{equation}");
      } else if (b.type === "mediaAsset") {
        const kind = asStr(b.props?.kind, "image");
        const src = asStr(b.props?.src);
        const linkUrl = asStr(b.props?.linkUrl, src);
        const cap = asStr(b.props?.caption, asStr(b.props?.name)).trim();
        if (kind === "social") {
          lines.push(
            `\\noindent\\textbf{[${escapeLatexText(asStr(b.props?.platform) || "Link")}]} \\href{${linkUrl}}{${escapeLatexText(cap || linkUrl)}}`,
            "",
          );
        } else {
          lines.push(
            "\\begin{figure}[htbp]",
            "  \\centering",
            `  % Asset URL: ${src}`,
            `  \\includegraphics[width=0.82\\textwidth]{${escapeLatexText(asStr(b.props?.name) || "figure.png")}}`,
            ...(cap ? [`  \\caption{${escapeLatexText(cap)}}`] : []),
            "\\end{figure}",
          );
        }
      } else if (b.type === "codeBlock") {
        const raw = typeof b.content === "string" ? b.content : inlineContentToText(b.content);
        lines.push("\\begin{verbatim}", raw, "\\end{verbatim}");
      } else if (b.type === "callout") {
        lines.push("\\begin{quote}", inlineToLatex(b.content), "\\end{quote}");
      } else if (b.type === "paperCard") {
        const pTitle = asStr(b.props?.title, asStr(b.props?.paperId, "Paper")).trim();
        const pUrl = asStr(b.props?.url).trim();
        const pNote = asStr(b.props?.userNote).trim();
        lines.push(`\\subsection{${escapeLatexText(pTitle)}}`);
        if (pUrl) lines.push(`\\noindent\\href{${pUrl}}{${escapeLatexText(pUrl)}}`, "");
        if (pNote) lines.push(escapeLatexText(pNote), "");
      } else if (b.type === "widget") {
        const cid = asStr(b.props?.componentId, "widget");
        lines.push(`% [Interactive MCP Component: ${cid}]`);
      } else {
        const txt = inlineToLatex(b.content).trim();
        if (txt) lines.push(txt, "");
      }
      if (Array.isArray(b.children) && b.children.length > 0) {
        emitBlocks(b.children);
      }
    }
  };

  emitBlocks(note.blocks);
  if ((note.comments ?? []).length > 0) {
    lines.push("", "\\section*{Peer Review Comments}", "\\begin{itemize}");
    for (const c of note.comments ?? []) {
      lines.push(`  \\item \\textbf{${escapeLatexText(c.author)}}: ${escapeLatexText(c.text)}`);
    }
    lines.push("\\end{itemize}");
  }
  lines.push("\\end{document}", "");
  return lines.join("\n");
}

export interface CitedPaperInfo {
  paperId: string;
  title: string;
  authors?: string;
  url: string;
  anchorBlockId?: string | null;
}

function cleanMdSnippet(raw: string, maxLen = 280): string {
  const stripped = raw
    .replace(/^#+\s+.*$/gm, "")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, "")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/[*_`>#]/g, "")
    .replace(/\s+/g, " ")
    .trim();
  if (stripped.length <= maxLen) return stripped;
  return `${stripped.slice(0, maxLen).trim()}…`;
}

// Only the bridge-generated introduction has these labels. The full article follows a rule.
export function splitPaperOverview(markdown: string) {
  const lead = /^> \*\*(AI 核心导读)\*\* — (.+)(?:\r?\n\r?\n|$)/.exec(markdown);
  const body = markdown.slice(lead?.[0].length ?? 0);
  const boundary = body.search(/^---[ \t]*\r?$/m);
  const outline = /^\*\*(研究问题|核心方法|关键洞察|实验结果)\*\*\r?\n- /.test(body)
    ? body.slice(0, boundary < 0 ? body.length : boundary)
    : "";
  return {
    heading: lead?.[1],
    summary: lead?.[2] ?? "",
    outline: outline.replace(/^\*\*(研究问题|核心方法|关键洞察|实验结果)\*\*\r?$/gm, "### $1\n"),
    article: body.slice(outline.length),
  };
}

/**
 * Extracts a concise AI Summary AND structured 4-Element Academic Digest
 * (`任务 Task` · `问题 Problem` · `方法 Method` · `结果 Results`) from alphaXiv overview/abstract markdown.
 */
export function extractPaperAcademicDigest(
  markdown: string,
  paperTitle: string,
): {
  summary: string;
  task: string;
  problem: string;
  method: string;
  results: string;
} {
  const src = (markdown || "").trim();
  if (!src) {
    return {
      summary: `《${paperTitle}》核心内容概览（可点击右侧栏查看原文 PDF 或与 Agent 共读）。`,
      task: `围绕《${paperTitle}》展开的核心研究任务。`,
      problem: "现有方法在效率、泛化性或精度上的关键瓶颈（待补充）。",
      method: "论文提出的核心建模框架与关键算法设计（待补充）。",
      results: "主实验与消融实验相对基线的核心指标提升（待补充）。",
    };
  }

  const { summary: lead, outline, article } = splitPaperOverview(src);
  const sections: Array<{ heading: string; body: string }> = [];
  const lines = (outline + article).split(/\r?\n/);
  let curHeading = "intro";
  let curBuf: string[] = [];
  for (const line of lines) {
    const hm = /^#{1,4}\s+(.+)$/.exec(line.trim());
    if (hm) {
      if (curBuf.join("\n").trim()) {
        sections.push({ heading: curHeading.toLowerCase(), body: curBuf.join("\n").trim() });
      }
      curHeading = hm[1].trim();
      curBuf = [];
    } else {
      curBuf.push(line);
    }
  }
  if (curBuf.join("\n").trim()) {
    sections.push({ heading: curHeading.toLowerCase(), body: curBuf.join("\n").trim() });
  }

  const pickSection = (keywords: string[]): string => {
    for (const s of sections) {
      if (keywords.some((k) => s.heading.includes(k))) {
        if (outline && s.body.startsWith("- ")) return s.body.slice(2).split("\n", 1)[0].trim();
        const cleaned = cleanMdSnippet(s.body, 220);
        if (cleaned.length > 20) return cleaned;
      }
    }
    return "";
  };

  const fullPlain = cleanMdSnippet(src, 900);
  const sentences = fullPlain
    .split(/(?<=[.!?。！？])\s+/)
    .map((s) => s.trim())
    .filter((s) => s.length > 12);

  const summary =
    lead ||
    pickSection(["summary", "tl;dr", "abstract", "overview", "摘要", "概述"]) ||
    sentences.slice(0, 3).join(" ") ||
    cleanMdSnippet(src, 260);

  const task =
    (/^.+?(?:[。！？]|[.!?](?=\s|$)|$)/.exec(lead))?.[0] ||
    pickSection(["introduction", "background", "task", "goal", "objective", "任务", "背景"]) ||
    sentences[0] ||
    summary;

  const problem =
    pickSection(["problem", "challenge", "motivation", "limitation", "痛点", "问题", "挑战", "动机"]) ||
    sentences.find((s) => /however|challenge|limit|bottleneck|struggle|lack|difficult|问题|瓶颈|挑战|然而/i.test(s)) ||
    sentences[1] ||
    "针对现有基线在复杂场景下的性能与泛化瓶颈展开改进。";

  const method =
    pickSection(["method", "approach", "architecture", "framework", "model", "algorithm", "方法", "模型", "架构"]) ||
    sentences.find((s) => /propose|introduce|present|design|formulate|framework|method|提出|设计|构建|引入/i.test(s)) ||
    sentences[Math.min(2, Math.max(0, sentences.length - 1))] ||
    "见右侧文献导读中的核心架构与公式推导。";

  const results =
    pickSection(["experiment", "result", "evaluation", "performance", "ablation", "实验", "结果", "评估"]) ||
    sentences.find((s) => /outperform|achieve|improve|gain|sota|state-of-the-art|benchmark|%|提升|超越|实验表明/i.test(s)) ||
    sentences[sentences.length - 1] ||
    "在基准评测与消融实验中取得稳定优于基线的表现。";

  return { summary, task, problem, method, results };
}

export function buildSummaryNoteBlocks(paper: CitedPaperInfo, summary: string): NoteBlockLike[] {
  const tag = paper.paperId ? `arXiv:${paper.paperId.replace(/v\d+$/i, "")}` : paper.title;
  return [
    {
      type: "callout",
      props: { tone: "paper", icon: "†" },
      content: [
        { type: "text", text: `[${tag}] AI 摘要 — `, styles: { bold: true } },
        { type: "text", text: summary, styles: {} },
      ],
    },
  ];
}

export function buildFourElementsNoteBlocks(
  paper: CitedPaperInfo,
  digest: { task: string; problem: string; method: string; results: string },
): NoteBlockLike[] {
  const shortTitle =
    paper.title.length > 56 ? `${paper.title.slice(0, 56).trim()}…` : paper.title;
  return [
    {
      type: "toggleListItem",
      content: [
        {
          type: "text",
          text: `文献精要 · ${shortTitle}${paper.paperId ? ` (${paper.paperId.replace(/v\d+$/i, "")})` : ""}`,
          styles: { bold: true },
        },
      ],
      children: [
        {
          type: "bulletListItem",
          content: [
            { type: "text", text: "任务 (Task)：", styles: { bold: true } },
            { type: "text", text: digest.task, styles: {} },
          ],
        },
        {
          type: "bulletListItem",
          content: [
            { type: "text", text: "问题 (Problem)：", styles: { bold: true } },
            { type: "text", text: digest.problem, styles: {} },
          ],
        },
        {
          type: "bulletListItem",
          content: [
            { type: "text", text: "方法 (Method)：", styles: { bold: true } },
            { type: "text", text: digest.method, styles: {} },
          ],
        },
        {
          type: "bulletListItem",
          content: [
            { type: "text", text: "结果 (Results)：", styles: { bold: true } },
            { type: "text", text: digest.results, styles: {} },
          ],
        },
      ],
    },
  ];
}

export type SocialPlatformId =
  | "xiaohongshu"
  | "bilibili"
  | "youtube"
  | "github"
  | "arxiv"
  | "x"
  | "zhihu"
  | "web";

export interface ParsedSocialShare {
  url: string;
  extractedTitle: string;
  summary: string;
  platform: SocialPlatformId;
  platformLabel: string;
  badgeIcon: string;
  embedVideoUrl: string | null;
}

export function detectSocialPlatform(url: string): {
  platform: SocialPlatformId;
  platformLabel: string;
  badgeIcon: string;
  embedVideoUrl: string | null;
} {
  const lower = url.toLowerCase();
  if (lower.includes("xiaohongshu.com") || lower.includes("xhslink.com")) {
    return { platform: "xiaohongshu", platformLabel: "小红书", badgeIcon: "📕", embedVideoUrl: null };
  }
  if (lower.includes("bilibili.com") || lower.includes("b23.tv")) {
    const bvMatch = /\/video\/(BV[0-9A-Za-z]+)/i.exec(url);
    const embedVideoUrl = bvMatch
      ? `https://player.bilibili.com/player.html?bvid=${encodeURIComponent(bvMatch[1])}&high_quality=1&autoplay=0`
      : null;
    return { platform: "bilibili", platformLabel: "Bilibili", badgeIcon: "📺", embedVideoUrl };
  }
  if (lower.includes("youtube.com") || lower.includes("youtu.be")) {
    const ytMatch =
      /(?:youtube\.com\/watch\?v=|youtu\.be\/|youtube\.com\/shorts\/)([0-9A-Za-z_-]{6,})/.exec(url);
    const embedVideoUrl = ytMatch ? `https://www.youtube.com/embed/${ytMatch[1]}` : null;
    return { platform: "youtube", platformLabel: "YouTube", badgeIcon: "▶️", embedVideoUrl };
  }
  if (lower.includes("github.com")) {
    return { platform: "github", platformLabel: "GitHub", badgeIcon: "🐙", embedVideoUrl: null };
  }
  if (lower.includes("arxiv.org") || lower.includes("alphaxiv.org")) {
    return { platform: "arxiv", platformLabel: "arXiv", badgeIcon: "📄", embedVideoUrl: null };
  }
  if (lower.includes("x.com/") || lower.includes("twitter.com/")) {
    return { platform: "x", platformLabel: "X", badgeIcon: "𝕏", embedVideoUrl: null };
  }
  if (lower.includes("zhihu.com")) {
    return { platform: "zhihu", platformLabel: "知乎", badgeIcon: "📘", embedVideoUrl: null };
  }
  return { platform: "web", platformLabel: "网页收藏", badgeIcon: "🌐", embedVideoUrl: null };
}

/**
 * Parses raw Xiaohongshu share text (`62 【标题...】 http://xhslink.com/... 复制后打开【小红书】...`),
 * Bilibili share text (`【标题】 https://www.bilibili.com/video/BV...`), or any URL into structured metadata!
 */
export function parseSocialShareInput(raw: string): ParsedSocialShare | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  const urlMatch = /https?:\/\/[^\s"'<>，。！？）】\]]+/i.exec(trimmed);
  if (!urlMatch) return null;
  const cleanUrl = urlMatch[0].replace(/[.,;!?，。！？]+$/, "");
  const meta = detectSocialPlatform(cleanUrl);

  // Extract bracketed title `【...】` (standard in Xiaohongshu & Bilibili share copy!)
  const bracketMatches = Array.from(trimmed.matchAll(/【([^】]+)】/g))
    .map((m) => m[1].trim())
    .filter((t) => t && t !== "小红书" && !/^小红书\s*App$/i.test(t));

  let extractedTitle = bracketMatches[0] ?? "";
  let summary = "";

  if (!extractedTitle) {
    const withoutUrl = trimmed
      .replace(urlMatch[0], "")
      .replace(/复制本条信息.*$/i, "")
      .replace(/复制后打开.*$/i, "")
      .replace(/^\d+\s+/, "")
      .trim();
    if (withoutUrl.length >= 2) {
      extractedTitle = withoutUrl.slice(0, 96);
    }
  } else {
    const rest = trimmed
      .replace(`【${extractedTitle}】`, "")
      .replace(urlMatch[0], "")
      .replace(/复制本条信息.*$/i, "")
      .replace(/复制后打开.*$/i, "")
      .replace(/【小红书】/g, "")
      .replace(/^\d+\s+/, "")
      .trim();
    if (rest.length >= 4) summary = rest.slice(0, 180);
  }

  return {
    url: cleanUrl,
    extractedTitle,
    summary,
    ...meta,
  };
}

/**
 * Upgrades standalone `@Paper` link paragraphs or standalone `paperCitation` paragraphs
 * into the unified collapsible `paperCard` block (`跟对话一样的折叠式文献组件`).
 */
export function upgradeStandalonePaperParagraphs(
  blocks: readonly NoteBlockLike[],
): { blocks: NoteBlockLike[]; changed: boolean } {
  const upgradeList = (
    list: readonly NoteBlockLike[],
  ): { list: NoteBlockLike[]; changed: boolean } => {
    let listChanged = false;
    const nextList: NoteBlockLike[] = [];
    for (const b of list) {
      let nextChildren = b.children;
      if (Array.isArray(b.children) && b.children.length > 0) {
        const sub = upgradeList(b.children);
        if (sub.changed) {
          listChanged = true;
          nextChildren = sub.list;
        }
      }

      if (b.type === "paragraph" && isUnknownArray(b.content) && b.content.length > 0) {
        const meaningful = b.content.filter(
          (node): node is Record<string, unknown> =>
            isRecord(node) && !(node.type === "text" && asStr(node.text).trim() === ""),
        );
        if (meaningful.length === 1) {
          const single = meaningful[0];
          if (single.type === "paperCitation" && isRecord(single.props)) {
            const p = single.props;
            listChanged = true;
            nextList.push({
              id: b.id,
              type: "paperCard",
              props: {
                paperId: asStr(p.paperId),
                title: asStr(p.title, asStr(p.paperId, "论文")),
                authors: asStr(p.authors),
                url: asStr(p.url),
                collapsed: true,
                activeTab: "digest",
                userNote: "",
                aiOverviewCache: "",
                aiOverviewSource: "",
                chatSessionId: "",
                chatProjectId: "",
                widthPx: 0,
                heightPx: 0,
              },
              children: nextChildren ?? [],
            });
            continue;
          }
          if (single.type === "link" && typeof single.href === "string") {
            const pid = extractAlphaXivPaperId(single.href);
            if (pid) {
              const rawLabel = inlineContentToText(single.content).replace(/^[@＠]\s*/, "").trim();
              listChanged = true;
              nextList.push({
                id: b.id,
                type: "paperCard",
                props: {
                  paperId: pid,
                  title: rawLabel || `arXiv:${pid}`,
                  authors: "",
                  url: single.href,
                  collapsed: true,
                  activeTab: "digest",
                  userNote: "",
                  aiOverviewCache: "",
                  aiOverviewSource: "",
                  chatSessionId: "",
                  chatProjectId: "",
                  widthPx: 0,
                  heightPx: 0,
                },
                children: nextChildren ?? [],
              });
              continue;
            }
          }
        }
      }

      nextList.push(nextChildren !== b.children ? { ...b, children: nextChildren } : b);
    }
    return { list: nextList, changed: listChanged };
  };

  const upgraded = upgradeList(blocks);
  return { blocks: upgraded.list, changed: upgraded.changed };
}
