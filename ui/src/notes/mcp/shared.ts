/// <reference types="node" />
import { closeSync, linkSync, mkdirSync, openSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import type { KnowledgeNote, NoteBlockLike, NoteFolder } from "../notesStore.ts";

export type ToolArgs = Record<string, unknown>;
export type ToolResult = Record<string, unknown>;
export interface McpToolDef {
  name: string;
  aliases?: readonly string[];
  description: string;
  inputSchema: Record<string, unknown>;
  run: (args: ToolArgs) => ToolResult | Promise<ToolResult>;
}
export interface McpPluginPack { id: string; name: string; tools: readonly McpToolDef[]; }
export interface NotesState { raw: Record<string, unknown>; folders: NoteFolder[]; notes: KnowledgeNote[]; }
export interface DiskComponentManifest extends Record<string, unknown> {
  id: string; name?: string; icon?: string; description?: string; slashCommand?: string; version?: string; author?: string;
  defaultHeight?: number; propsSchema?: Record<string, unknown>; defaultProps?: Record<string, unknown>; updatedAt?: number;
}
export interface DiskComponentEntry { manifest: DiskComponentManifest; code: string; }
export interface CoreNativeManifest {
  id: string; blockType: string; name: string; icon: string; slashCommand: string;
  version: string; author: string; description: string; defaultProps: Record<string, string | number | boolean>;
}
export interface BugLedgerIssue extends Record<string, unknown> {
  id: string; title?: string; status?: string; priority?: string; parentId?: string | null; report?: string; tags?: string[];
  debug?: Record<string, string>; notes?: string[]; evidence?: Array<{ src: string; caption?: string }>; bodyBlocks?: NoteBlockLike[]; createdAt?: string;
}
export interface NoteVersionSnapshot {
  id: string; noteId: string; ts: number; source: "auto" | "manual" | "mcp" | "restore-backup";
  label?: string; title: string; blocks: NoteBlockLike[]; chars: number; blockCount: number; contentHash: string;
}

export const STATE_DIR = process.env.ORX_NOTES_STATE_DIR || join(homedir(), ".local", "share", "openresearch");
export const STATE_FILE = join(STATE_DIR, "notion-notes-dev.json");
export const STATE_LOCK_FILE = join(STATE_DIR, ".notes-state.lock");
export const ASSETS_DIR = join(STATE_DIR, "notes-assets");
export const HISTORY_DIR = join(STATE_DIR, "notes-history");
export const COMPONENTS_DIR = process.env.ORX_NOTES_COMPONENTS_DIR || join(STATE_DIR, "notes-components");

const SAFE_NOTE_ID_RE = /^[a-zA-Z0-9_-]{1,80}$/;
const STATE_LOCK_LIVE_PID_STALE_MS = 10 * 60_000;
const STATE_LOCK_TIMEOUT_MS = 5_000;
const MAX_HISTORY_VERSIONS = 80;
const SYNC_WAIT_BUF = new Int32Array(new SharedArrayBuffer(4));

export const WIDGET_API_GUIDE = `# OpenResearch Notes Widget Guide
Components live in \`${COMPONENTS_DIR}/<id>/\` (\`manifest.json\` + \`widget.html\`) inside sandboxed iframes.
CSS vars: --bg, --surface, --panel, --text, --subtext, --muted, --border, --accent.
Runtime JS (\`window.orxWidget\`): .props, .theme, .editable, .onProps(fn), .onTheme(fn), .setProps(patch), .toast(msg, level).`;

export const CORE_NATIVE_MANIFESTS: readonly CoreNativeManifest[] = [
  { id: "chat-embed", blockType: "chatEmbed", name: "嵌入对话 · 思维导图", icon: "💬", slashCommand: "chat", version: "builtin", author: "core", description: "内置组件：嵌入对话活页与 2D 思维导图", defaultProps: { sessionId: "", projectId: "", title: "", customTitle: "", collapsed: false, sideMapOpen: false, widthPx: 0, heightPx: 420, heightMode: "normal", composerDensity: "standard", chatTheme: "inherit" } },
  { id: "paper-reader", blockType: "paperCard", name: "文献阅读与精读卡", icon: "📚", slashCommand: "paper", version: "builtin", author: "core", description: "内置组件：arXiv / alphaXiv 论文精读与个人批注", defaultProps: { paperId: "", title: "", authors: "", url: "", collapsed: false, activeTab: "digest", userNote: "", aiOverviewCache: "", aiOverviewSource: "", chatSessionId: "", chatProjectId: "", widthPx: 0, heightPx: 0 } },
];

export const NATIVE_COMPONENT_LINKS: Record<string, { name: string; blockType: string; sourceFile: string; slashCommand: string }> = {
  "chat-embed": { name: "嵌入对话 · 思维导图", blockType: "chatEmbed", sourceFile: "ui/src/notes/plugins/chat/NotesChatEmbed.tsx", slashCommand: "chat" },
  "paper-card": { name: "文献阅读与精读卡", blockType: "paperCard", sourceFile: "ui/src/notes/plugins/paper/NotesPaperCard.tsx", slashCommand: "paper" },
  "web-clip": { name: "网页 · 小红书 · 传输助手卡", blockType: "webClip", sourceFile: "note-extensions/web-clip/NotesWebClip.tsx", slashCommand: "clip" },
  "math-block": { name: "LaTeX 块级公式", blockType: "math", sourceFile: "ui/src/notes/notesBlocks.tsx", slashCommand: "math" },
  "media-asset": { name: "图片 / 视频科研素材", blockType: "mediaAsset", sourceFile: "ui/src/notes/NotesMediaAsset.tsx", slashCommand: "media" },
};


export const MCP_STARTER_COMPONENTS: readonly DiskComponentEntry[] = [
  {
    manifest: {
      id: "bug-ledger",
      name: "任务与 Bug 清单",
      icon: "🐞",
      description: "三栏任务 / Bug 追踪清单与思维导图视图，支持 MCP / CLI 原子更新",
      slashCommand: "task-list",
      version: "1.0.0",
      defaultHeight: 460,
      defaultProps: { issues: [] },
      updatedAt: 1,
    },
    code: "<div style='padding:12px;font-size:12px;'>Bug & Task Ledger</div>",
  },
  {
    manifest: {
      id: "paper-list",
      name: "三栏文献精读列表",
      icon: "📚",
      description: "批量追踪 arXiv / alphaXiv 论文，支持精读笔记、PDF 阅读与优先级过滤",
      slashCommand: "paper-list",
      version: "1.0.0",
      defaultHeight: 480,
      defaultProps: { items: [] },
      updatedAt: 1,
    },
    code: "<div style='padding:12px;font-size:12px;'>Paper List</div>",
  },
  {
    manifest: {
      id: "slidev",
      name: "Slidev 幻灯片",
      icon: "📽️",
      description: "Markdown 科研演示文稿（纯 React 渲染，零外部二进制包）",
      slashCommand: "slides",
      version: "1.0.0",
      defaultHeight: 420,
      defaultProps: {
        title: "研究进展汇报",
        slides: [{ markdown: "# 研究进展汇报\n\n- 核心问题\n- 方法\n- 实验" }],
      },
      updatedAt: 1,
    },
    code: "<div style='padding:12px;font-size:12px;'>Slidev Deck</div>",
  },
];

// Compact JSON Schema & Tool builders
export const S: Record<string, unknown> = { type: "string" };
export const N: Record<string, unknown> = { type: "number" };
export const B: Record<string, unknown> = { type: "boolean" };
export const O: Record<string, unknown> = { type: "object" };
export const str = (extra?: Record<string, unknown>): Record<string, unknown> => ({ type: "string", ...(extra ?? {}) });
export const arr = (items: Record<string, unknown>, extra?: Record<string, unknown>): Record<string, unknown> => ({ type: "array", items, ...(extra ?? {}) });
export const enumStr = (values: readonly string[]): Record<string, unknown> => ({ type: "string", enum: [...values] });
export const schemaObj = (properties: Record<string, unknown> = {}, required?: readonly string[], additionalProperties = false): Record<string, unknown> =>
  ({ type: "object", properties, ...(required?.length ? { required: [...required] } : {}), additionalProperties });
export const defineTool = (
  name: string, description: string, inputSchema: Record<string, unknown>,
  run: (args: ToolArgs) => ToolResult | Promise<ToolResult>, aliases?: readonly string[],
): McpToolDef => (aliases ? { name, aliases, description, inputSchema, run } : { name, description, inputSchema, run });
export const aliasTool = (name: string, target: McpToolDef): McpToolDef => ({ name, description: target.description, inputSchema: target.inputSchema, run: target.run });

// Runtime guards & value helpers
export const isPlainObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v);
export const parseJsonUnknown = (raw: string): unknown => { const parsed: unknown = JSON.parse(raw); return parsed; };
export const parseJsonObject = (raw: string): Record<string, unknown> | null => { try { const p = parseJsonUnknown(raw); return isPlainObject(p) ? p : null; } catch { return null; } };
export const getErrorCode = (err: unknown): string | undefined => err !== null && typeof err === "object" && "code" in err && typeof err.code === "string" ? err.code : undefined;
export const toText = (v: unknown): string => typeof v === "string" ? v : typeof v === "number" || typeof v === "boolean" || typeof v === "bigint" ? String(v) : "";
export const stringifyScalar = (v: unknown): string => toText(v) || (v === null || v === undefined ? "" : JSON.stringify(v));
export const isKnowledgeNote = (v: unknown): v is KnowledgeNote => isPlainObject(v) && typeof v.id === "string";
export const isNoteFolder = (v: unknown): v is NoteFolder => isPlainObject(v) && typeof v.id === "string";
export const isNoteBlockLike = (v: unknown): v is NoteBlockLike => isPlainObject(v);
export const isBugLedgerIssue = (v: unknown): v is BugLedgerIssue => isPlainObject(v) && typeof v.id === "string";
export const bumpPatchVersion = (ver: unknown): string => { const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(toText(ver)); return m ? `${m[1]}.${m[2]}.${Number(m[3]) + 1}` : "1.0.1"; };
export const bumpNoteTimestamp = (note: KnowledgeNote | null | undefined): number => Math.max(Date.now(), (Number(note?.updatedAt) || 0) + 1);
export function parseNoteRef(rawRef: unknown): { noteId: string; blockId: string | null } {
  const s = toText(rawRef).trim();
  if (!s) return { noteId: "", blockId: null };
  const body = s.startsWith("orx-note://") ? s.slice("orx-note://".length) : s;
  const idx = body.indexOf("#");
  return idx === -1 ? { noteId: body.trim(), blockId: null } : { noteId: body.slice(0, idx).trim(), blockId: body.slice(idx + 1).trim() || null };
}
export function findCoreNativeManifest(id: unknown): CoreNativeManifest | null {
  const low = toText(id).trim().toLowerCase();
  if (low === "chatembed" || low === "chat-embed") return CORE_NATIVE_MANIFESTS[0];
  if (low === "papercard" || low === "paper-reader") return CORE_NATIVE_MANIFESTS[1];
  return CORE_NATIVE_MANIFESTS.find((c) => c.id === low) ?? null;
}
export const makeNoteShell = (overrides: Partial<KnowledgeNote> & { id: string; title: string; updatedAt: number }): KnowledgeNote => ({
  folderId: null, parentId: null, icon: null, cover: null, pinned: false, tags: [],
  fullWidth: false, fontStyle: "latex", locked: false, comments: [], blocks: [], ...overrides,
});

// Cross-process `.notes-state.lock` & atomic JSON persistence
let lockDepth = 0;
let atomicSeq = 0;
let heldLockToken: string | null = null;

function isProcessAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  if (pid === process.pid) return true;
  try { process.kill(pid, 0); return true; } catch (err) { return getErrorCode(err) !== "ESRCH"; }
}
function tryTakeOverStaleStateLock(): boolean {
  const st = statSync(STATE_LOCK_FILE, { throwIfNoEntry: false });
  if (!st) return true;
  let observed: string;
  try { observed = readFileSync(STATE_LOCK_FILE, "utf8"); } catch (err) { return getErrorCode(err) === "ENOENT"; }
  const parsed = observed ? parseJsonObject(observed) : null;
  const pid = Number(parsed?.pid || 0);
  const ts = Number(parsed?.ts || 0) || st.mtimeMs;
  if (!(!parsed ? Date.now() - st.mtimeMs > 1_500 : pid && isProcessAlive(pid) ? Date.now() - ts > STATE_LOCK_LIVE_PID_STALE_MS : true)) return false;
  const grave = `${STATE_LOCK_FILE}.stale.${process.pid}.${Date.now()}.${++atomicSeq}`;
  try { renameSync(STATE_LOCK_FILE, grave); } catch (err) { return getErrorCode(err) === "ENOENT"; }
  let moved = "";
  try { moved = readFileSync(grave, "utf8"); } catch { moved = ""; }
  if (moved === observed) { rmSync(grave, { force: true }); return true; }
  try { linkSync(grave, STATE_LOCK_FILE); } catch { /* fencing guards commit */ }
  rmSync(grave, { force: true });
  return false;
}
export function withNotesStateLock<T>(fn: () => T): T {
  if (lockDepth > 0) return fn();
  mkdirSync(STATE_DIR, { recursive: true });
  const token = `${process.pid}_${Date.now()}_${++atomicSeq}`;
  const deadline = Date.now() + STATE_LOCK_TIMEOUT_MS;
  for (let attempt = 0; ; attempt += 1) {
    try {
      const fd = openSync(STATE_LOCK_FILE, "wx");
      try { writeFileSync(fd, JSON.stringify({ pid: process.pid, ts: Date.now(), token }), "utf8"); } finally { closeSync(fd); }
      break;
    } catch (err) {
      if (getErrorCode(err) !== "EEXIST") throw new Error(`Failed to acquire lock (${STATE_LOCK_FILE}): ${err instanceof Error ? err.message : String(err)}`);
      if (tryTakeOverStaleStateLock()) continue;
      if (Date.now() >= deadline) throw new Error(`Timed out waiting for notes state lock (${STATE_LOCK_FILE}).`);
      Atomics.wait(SYNC_WAIT_BUF, 0, 0, Math.min(20, 2 + attempt));
    }
  }
  lockDepth += 1;
  heldLockToken = token;
  try { return fn(); } finally {
    lockDepth -= 1;
    heldLockToken = null;
    try { if (parseJsonObject(readFileSync(STATE_LOCK_FILE, "utf8"))?.token === token) rmSync(STATE_LOCK_FILE, { force: true }); } catch { /* cleaned */ }
  }
}
export function writeAtomic(filePath: string, content: string): void {
  mkdirSync(dirname(filePath), { recursive: true });
  const tmp = `${filePath}.${process.pid}.${Date.now()}.${++atomicSeq}.tmp`;
  try { writeFileSync(tmp, content, "utf8"); renameSync(tmp, filePath); } catch (err) { rmSync(tmp, { force: true }); throw err; }
}
export function readNotesState(): NotesState {
  let rawText: string;
  try { rawText = readFileSync(STATE_FILE, "utf8"); } catch (err) {
    if (getErrorCode(err) === "ENOENT") return { raw: {}, folders: [], notes: [] };
    throw new Error(`Failed to read notes state file (${STATE_FILE}): ${err instanceof Error ? err.message : String(err)}`);
  }
  let parsed: unknown;
  try { parsed = parseJsonUnknown(rawText); } catch (err) { throw new Error(`Failed to parse notes state JSON (${STATE_FILE}): ${err instanceof Error ? err.message : String(err)}`); }
  if (!isPlainObject(parsed)) throw new Error(`Invalid root JSON in notes state file (${STATE_FILE}).`);
  const badField = ["notes", "folders"].find((k) => k in parsed && !Array.isArray(parsed[k]));
  if (badField) throw new Error(`Invalid ${badField} in notes state file (${STATE_FILE}). Restore the array from a backup before saving.`);
  return { raw: parsed, folders: Array.isArray(parsed.folders) ? parsed.folders.filter(isNoteFolder) : [], notes: Array.isArray(parsed.notes) ? parsed.notes.filter(isKnowledgeNote) : [] };
}
export function writeNotesState(state: NotesState, nextNotes: KnowledgeNote[], nextFolders: NoteFolder[] = state.folders): void {
  let cur: Record<string, unknown> | null = null;
  try { cur = parseJsonObject(readFileSync(STATE_LOCK_FILE, "utf8")); } catch { cur = null; }
  if (!heldLockToken || cur?.token !== heldLockToken) throw new Error("Another writer took over the notes storage lock; please retry.");
  writeAtomic(STATE_FILE, JSON.stringify({ ...state.raw, folders: nextFolders, notes: nextNotes }, null, 2));
}

// Pure-JSON history snapshot writer (~35 lines, matches Rust `/__notes/history` JSON schema)
const TRANSIENT_KEYS = new Set(["heightPx", "widthPx", "collapsed", "sideMapOpen"]);
const stripTransient = (v: unknown): unknown =>
  Array.isArray(v) ? v.map(stripTransient)
    : isPlainObject(v) ? Object.fromEntries(Object.entries(v).filter(([k]) => !TRANSIENT_KEYS.has(k)).map(([k, val]) => [k, stripTransient(val)])) : v;
export function hashNoteContent(title: string, blocks: readonly NoteBlockLike[]): string {
  const payload = `${title}\0${JSON.stringify(stripTransient(blocks))}`;
  let h = 0x811c9dc5;
  for (let i = 0; i < payload.length; i += 1) { h ^= payload.charCodeAt(i); h = Math.imul(h, 0x01000193); }
  return `${(h >>> 0).toString(16).padStart(8, "0")}_${payload.length}`;
}
const isVersionSnap = (v: unknown): v is NoteVersionSnapshot =>
  isPlainObject(v) && typeof v.id === "string" && typeof v.noteId === "string" && typeof v.ts === "number" &&
  (v.source === "auto" || v.source === "manual" || v.source === "mcp" || v.source === "restore-backup") &&
  typeof v.title === "string" && Array.isArray(v.blocks) && typeof v.chars === "number" && typeof v.blockCount === "number" && typeof v.contentHash === "string";
export function readNoteVersions(filePath: string): NoteVersionSnapshot[] {
  try {
    const parsed = parseJsonUnknown(readFileSync(filePath, "utf8"));
    if (!Array.isArray(parsed)) throw new Error("Expected a list of versions.");
    return parsed.filter(isVersionSnap);
  } catch (err) {
    if (getErrorCode(err) === "ENOENT") return [];
    throw new Error(`Cannot read note history (${filePath}): ${err instanceof Error ? err.message : String(err)}`);
  }
}
export function backupNoteBeforeMcpWrite(note: KnowledgeNote, toolName: string): void {
  try {
    if (!SAFE_NOTE_ID_RE.test(note.id) || !Array.isArray(note.blocks) || !note.blocks.length) return;
    const title = typeof note.title === "string" ? note.title : "";
    const contentHash = hashNoteContent(title, note.blocks);
    mkdirSync(HISTORY_DIR, { recursive: true });
    const fp = join(HISTORY_DIR, `${note.id}.json`);
    const existing = readNoteVersions(fp);
    if (existing[0]?.contentHash === contentHash) return;
    let blockCount = 0;
    let chars = 0;
    const countWalk = (list: readonly NoteBlockLike[] | undefined) => {
      for (const b of list ?? []) { blockCount += 1; chars += mcpInlineText(b.content).replace(/\s+/g, "").length; if (b.children?.length) countWalk(b.children); }
    };
    countWalk(note.blocks);
    const cloned = parseJsonUnknown(JSON.stringify(note.blocks));
    const ts = Date.now();
    const merged: NoteVersionSnapshot[] = [{
      id: `ver_${ts.toString(36)}_${Math.random().toString(36).slice(2, 6)}`, noteId: note.id, ts,
      source: toolName === "replaceBlocks" ? "restore-backup" : "mcp", label: `MCP 修改前自动备份 (${toolName})`,
      title, blocks: Array.isArray(cloned) ? cloned.filter(isNoteBlockLike) : [], chars, blockCount, contentHash,
    }, ...existing];
    const prot = new Set(merged.filter((v) => v.source === "manual" || v.source === "restore-backup").slice(0, MAX_HISTORY_VERSIONS / 2).map((v) => v.id));
    const kept: NoteVersionSnapshot[] = [];
    for (const v of merged) { if (kept.length < MAX_HISTORY_VERSIONS - prot.size || prot.delete(v.id)) kept.push(v); if (kept.length >= MAX_HISTORY_VERSIONS) break; }
    writeAtomic(fp, JSON.stringify(kept, null, 2));
  } catch (err) { console.error(`Could not back up note ${note.id} before ${toolName}:`, err); }
}

// Block & Note tree helpers
export function mcpInlineText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content.map((item: unknown) => {
    if (!isPlainObject(item)) return "";
    if (item.type === "noteLink" && isPlainObject(item.props)) return toText(item.props.display || item.props.raw || item.props.noteId);
    if (item.type === "inlineMath" && isPlainObject(item.props)) return toText(item.props.latex);
    return typeof item.text === "string" ? item.text : Array.isArray(item.content) ? mcpInlineText(item.content) : "";
  }).join("");
}
export function findTargetNote(notes: readonly KnowledgeNote[], noteId?: unknown, titleHint?: unknown): KnowledgeNote | null {
  if (typeof noteId === "string" && noteId) return notes.find((n) => n.id === noteId) ?? null;
  if (typeof titleHint === "string" && titleHint.trim()) {
    const q = titleHint.trim().toLowerCase();
    return notes.find((n) => (n.title || "").trim().toLowerCase() === q) ?? notes.find((n) => (n.title || "").trim().toLowerCase().includes(q)) ?? null;
  }
  return notes.length ? [...notes].sort((a, b) => (b.updatedAt || 0) - (a.updatedAt || 0))[0] : null;
}
export function findBlockById(blocks: readonly NoteBlockLike[] | undefined, blockId: string): NoteBlockLike | null {
  for (const b of blocks ?? []) {
    if (b.id === blockId) return b;
    if (b.children?.length) { const hit = findBlockById(b.children, blockId); if (hit) return hit; }
  }
  return null;
}
export function mapBlockTree(blocks: readonly NoteBlockLike[] | undefined, fn: (b: NoteBlockLike) => NoteBlockLike | null): NoteBlockLike[] {
  const out: NoteBlockLike[] = [];
  for (const b of blocks ?? []) {
    const next = fn(b);
    if (next) out.push(next === b && b.children?.length ? { ...b, children: mapBlockTree(b.children, fn) } : next);
  }
  return out;
}
export const makeTextBlock = (id: string, type: string, text: string, props?: Record<string, unknown>): NoteBlockLike & { id: string } =>
  ({ id, type, ...(props ? { props } : {}), content: [{ type: "text", text, styles: {} }], children: [] });
export function insertChildBlock(parent: NoteBlockLike, child: NoteBlockLike, prepend = false): NoteBlockLike[] {
  const kids = Array.isArray(parent.children) ? parent.children : [];
  const p = kids.at(0);
  if ((parent.type === "toggleListItem" || (parent.type === "heading" && parent.props?.isToggleable)) &&
      kids.length === 1 && p?.type === "paragraph" && p.id && !p.children?.length &&
      (!p.content || (Array.isArray(p.content) && !p.content.length)) && mcpInlineText(child.content).trim()) {
    return [{ ...p, type: child.type, content: child.content }];
  }
  return prepend ? [child, ...kids] : [...kids, child];
}

const DEFAULT_PROPS: Record<string, string | number> = { backgroundColor: "default", textColor: "default", textAlignment: "left", linkUrl: "", platform: "", summary: "", caption: "", widthPx: 0, heightPx: 0 };
export function pruneBlockDefaults(block: NoteBlockLike): NoteBlockLike {
  const out: NoteBlockLike = { ...(block.id ? { id: block.id } : {}), ...(block.type ? { type: block.type } : {}) };
  if (isPlainObject(block.props)) {
    const clean = Object.fromEntries(Object.entries(block.props).filter(([k, v]) => !(Object.hasOwn(DEFAULT_PROPS, k) && v === DEFAULT_PROPS[k])));
    if (Object.keys(clean).length) out.props = clean;
  }
  if (Array.isArray(block.content)) {
    const clean = block.content.map((item: unknown) => {
      if (!isPlainObject(item)) return item;
      const rec = { ...item };
      if (isPlainObject(rec.styles) && !Object.keys(rec.styles).length) delete rec.styles;
      return rec;
    });
    if (clean.length) out.content = clean;
  } else if (block.content != null && block.content !== "") out.content = block.content;
  if (block.children?.length) out.children = block.children.map(pruneBlockDefaults);
  return out;
}

const BLOCK_TAGS: Record<string, string> = {
  paragraph: "p", toggleListItem: "toggle", bulletListItem: "li", numberedListItem: "ol",
  quote: "quote", callout: "callout", codeBlock: "code", math: "math", paperCard: "paper", chatEmbed: "chat", webClip: "clip",
};
export function shortTagForBlock(b: NoteBlockLike): string {
  if (b.type === "heading") return `${b.props?.isToggleable ? "th" : "h"}${Number(b.props?.level ?? 2) || 2}`;
  if (b.type === "checkListItem") return b.props?.checked ? "todo:x" : "todo";
  if (b.type === "mediaAsset") return b.props?.kind === "video" ? "video" : "img";
  if (b.type === "widget") return `widget:${toText(b.props?.componentId) || "custom"}`;
  return (b.type && BLOCK_TAGS[b.type]) || b.type || "blk";
}
export function formatCompactBlocks(blocks: readonly NoteBlockLike[] | undefined, { includeIds = true, maxChars = 6000 } = {}): { outline: string; assets: string[] } {
  const lines: string[] = [];
  const assets: string[] = [];
  let chars = 0;
  let omitted = 0;
  const walk = (list: readonly NoteBlockLike[] | undefined, depth: number) => {
    for (const b of list ?? []) {
      let body = mcpInlineText(b.content).replace(/\s+/g, " ").trim();
      if (b.type === "mediaAsset" && b.props?.src) {
        const rawSrc = toText(b.props.src).trim();
        const abs = rawSrc.startsWith("/__notes/assets/") ? join(ASSETS_DIR, rawSrc.slice("/__notes/assets/".length)) : rawSrc;
        assets.push(abs);
        const cap = toText(b.props.caption).trim();
        body = cap ? `${abs} (${cap})` : abs;
      } else if (!body && b.props) {
        body = b.type === "math" ? toText(b.props.latex).trim()
          : b.type === "paperCard" ? `${toText(b.props.paperId)} ${toText(b.props.title)}`.trim()
          : b.type === "chatEmbed" ? toText(b.props.title || b.props.sessionId).trim()
          : b.type === "webClip" ? `${toText(b.props.title)} ${toText(b.props.url)}`.trim()
          : b.type === "widget" ? toText(b.props.caption || b.props.componentId).trim() : "";
      }
      if (!body && !b.children?.length) continue;
      const prefix = `${"  ".repeat(depth)}[${shortTagForBlock(b)}${includeIds && b.id ? `#${b.id}` : ""}]`;
      const line = body ? `${prefix} ${body}` : prefix;
      if (chars + line.length + 1 <= maxChars || !lines.length) { lines.push(line); chars += line.length + 1; } else { omitted += 1; continue; }
      if (b.children?.length) walk(b.children, depth + 1);
    }
  };
  walk(blocks, 0);
  if (omitted) lines.push(`… (+${omitted} more blocks)`);
  return { outline: lines.join("\n"), assets };
}
export function withLockedNote<T extends ToolResult>(
  noteId: unknown, toolName: string,
  fn: (target: KnowledgeNote, now: number, state: NotesState) => { nextNote?: KnowledgeNote; nextNotes?: KnowledgeNote[]; nextFolders?: NoteFolder[]; result: T },
  allowLocked = true,
): T {
  return withNotesStateLock(() => {
    const state = readNotesState();
    const target = findTargetNote(state.notes, noteId);
    if (!target) throw new Error(typeof noteId === "string" && noteId ? `Note not found: ${noteId}` : "No notes exist yet.");
    if (!allowLocked && (target.locked || target.deletedAt)) throw new Error("Note is locked or in the trash.");
    const now = bumpNoteTimestamp(target);
    const out = fn(target, now, state);
    backupNoteBeforeMcpWrite(target, toolName);
    const nextNotes = out.nextNotes ?? (out.nextNote ? state.notes.map((n) => (n.id === target.id ? out.nextNote ?? n : n)) : state.notes);
    writeNotesState(state, nextNotes, out.nextFolders ?? state.folders);
    return out.result;
  });
}
