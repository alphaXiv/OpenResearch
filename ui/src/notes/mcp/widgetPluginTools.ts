import { createHash, randomUUID } from "node:crypto";
import { mkdirSync, readdirSync, readFileSync, rmSync, statSync, utimesSync } from "node:fs";
import { join } from "node:path";
import type { KnowledgeNote, NoteBlockLike } from "../notesStore.ts";
import { isReservedCoreComponentId, isValidComponentId } from "../widgetTypes.ts";
import {
  aliasTool, arr, B, backupNoteBeforeMcpWrite, bumpNoteTimestamp, bumpPatchVersion, COMPONENTS_DIR,
  CORE_NATIVE_MANIFESTS, MCP_STARTER_COMPONENTS, defineTool, enumStr, findBlockById, findCoreNativeManifest, findTargetNote,
  isBugLedgerIssue, isPlainObject, makeNoteShell, mapBlockTree, N, O, parseJsonObject, parseJsonUnknown,
  readNotesState, S, schemaObj, str, stringifyScalar, toText, withLockedNote, withNotesStateLock, writeAtomic,
  writeNotesState, type BugLedgerIssue, type DiskComponentEntry, type DiskComponentManifest, type McpPluginPack,
  type ToolArgs, type ToolResult,
} from "./shared.ts";

// Disk component repository helpers
function readComponentEntry(id: string, strict: boolean): DiskComponentEntry | null {
  const dir = join(COMPONENTS_DIR, id);
  const mPath = join(dir, "manifest.json");
  if (!statSync(mPath, { throwIfNoEntry: false })?.isFile()) return null;
  let raw: unknown;
  try { raw = parseJsonUnknown(readFileSync(mPath, "utf8")); } catch (err) {
    if (strict) throw new Error(`Corrupted component manifest (${mPath}): ${err instanceof Error ? err.message : String(err)}`);
    return null;
  }
  if (!isPlainObject(raw)) { if (strict) throw new Error(`Invalid component manifest (${mPath}).`); return null; }
  const cPath = join(dir, "widget.html");
  const code = statSync(cPath, { throwIfNoEntry: false })?.isFile() ? readFileSync(cPath, "utf8") : "";
  return { manifest: { ...raw, id }, code };
}
const touchComponentsDir = (): void => { try { const now = new Date(); utimesSync(COMPONENTS_DIR, now, now); } catch { /* ignore */ } };
export function ensureStarterComponents(): void {
  mkdirSync(COMPONENTS_DIR, { recursive: true });
  const marker = join(COMPONENTS_DIR, ".starters-seeded");
  if (statSync(marker, { throwIfNoEntry: false })?.isFile()) return;
  for (const item of MCP_STARTER_COMPONENTS) {
    const dir = join(COMPONENTS_DIR, item.manifest.id);
    if (statSync(join(dir, "manifest.json"), { throwIfNoEntry: false })?.isFile()) continue;
    mkdirSync(dir, { recursive: true });
    writeAtomic(join(dir, "widget.html"), item.code);
    writeAtomic(join(dir, "manifest.json"), JSON.stringify(item.manifest, null, 2));
  }
  writeAtomic(marker, `${Date.now()}\n`);
}
export function listDiskComponents(): DiskComponentEntry[] {
  ensureStarterComponents();
  return readdirSync(COMPONENTS_DIR, { withFileTypes: true })
    .filter((e) => e.isDirectory() && isValidComponentId(e.name))
    .map((e) => readComponentEntry(e.name, false))
    .filter((c): c is DiskComponentEntry => c !== null)
    .sort((a, b) => (Number(b.manifest.updatedAt) || 0) - (Number(a.manifest.updatedAt) || 0));
}
export function getDiskComponent(id: string): DiskComponentEntry | null {
  if (!isValidComponentId(id)) return null;
  ensureStarterComponents();
  return readComponentEntry(id, true);
}

// Shared widget insert / update handlers
export const slidevRevision = (raw: string): string => createHash("sha256").update(raw).digest("hex").slice(0, 24);
export function insertWidgetIntoNote(args: ToolArgs): ToolResult {
  const compId = toText(args.componentId).trim();
  const core = findCoreNativeManifest(compId);
  const normalizedId = core ? core.id : compId.toLowerCase();
  const comp = core ? null : getDiskComponent(normalizedId);
  if (!core && !comp) throw new Error(`Component not found in repository: ${compId}`);
  if (args.props !== undefined && !isPlainObject(args.props)) throw new Error("Invalid component props: expected JSON object.");
  return withLockedNote(args.noteId, "insert_component_into_note", (target, now) => {
    let block: NoteBlockLike & { id: string };
    let propsJson = "";
    if (core) {
      const merged: Record<string, string | number | boolean> = { ...core.defaultProps };
      if (isPlainObject(args.props)) {
        for (const [k, v] of Object.entries(args.props)) if (Object.hasOwn(merged, k) && (typeof v === "string" || typeof v === "number" || typeof v === "boolean")) merged[k] = v;
      }
      block = { id: `${core.blockType}_${now.toString(36)}_${Math.random().toString(36).slice(2, 7)}`, type: core.blockType, props: merged };
    } else {
      propsJson = JSON.stringify({ ...(isPlainObject(comp?.manifest.defaultProps) ? comp.manifest.defaultProps : {}), ...(isPlainObject(args.props) ? args.props : {}) });
      block = { id: `widget_${now.toString(36)}_${Math.random().toString(36).slice(2, 7)}`, type: "widget", props: { componentId: normalizedId, propsJson, heightPx: 0 } };
    }
    return {
      nextNote: { ...target, blocks: [...target.blocks, block], updatedAt: now },
      result: { ok: true, noteId: target.id, noteTitle: target.title || "未命名笔记", blockId: block.id, componentId: normalizedId, ...(normalizedId === "slidev" ? { revision: slidevRevision(propsJson) } : {}) },
    };
  }, normalizedId !== "slidev");
}
export function updateWidgetInNote(args: ToolArgs): ToolResult {
  const targetBlockId = toText(args.blockId).trim();
  if (!targetBlockId) throw new Error("Missing required non-empty string: blockId");
  if ((args.replaceProps !== undefined && !isPlainObject(args.replaceProps)) || (args.propsPatch !== undefined && !isPlainObject(args.propsPatch))) throw new Error("Invalid widget props");
  let nextCompId: string | null = null;
  if (typeof args.componentId === "string" && args.componentId.trim()) {
    nextCompId = args.componentId.trim().toLowerCase();
    if (isReservedCoreComponentId(nextCompId) || findCoreNativeManifest(nextCompId)) throw new Error(`Cannot rebind to reserved core component: ${nextCompId}`);
    if (!isValidComponentId(nextCompId) || !getDiskComponent(nextCompId)) throw new Error(`Component not found: ${nextCompId}`);
  }
  return withLockedNote(args.noteId, "update_widget_in_note", (target, now) => {
    const st: { updated: string | null } = { updated: null };
    const nextBlocks = mapBlockTree(target.blocks, (b) => {
      if (b.id !== targetBlockId || b.type !== "widget") return b;
      if (typeof args.expectedPropsJson === "string" && b.props?.propsJson !== args.expectedPropsJson) throw new Error("WIDGET_PROPS_CHANGED");
      const cur = parseJsonObject(toText(b.props?.propsJson) || "{}") ?? {};
      const nextPropsJson = JSON.stringify(isPlainObject(args.replaceProps) ? args.replaceProps : { ...cur, ...(isPlainObject(args.propsPatch) ? args.propsPatch : {}) });
      st.updated = nextPropsJson;
      return { ...b, props: { ...b.props, ...(nextCompId ? { componentId: nextCompId } : {}), ...(typeof args.caption === "string" ? { caption: args.caption } : {}), propsJson: nextPropsJson } };
    });
    if (st.updated === null) throw new Error(`Widget block not found: ${targetBlockId}`);
    return { nextNote: { ...target, blocks: nextBlocks, updatedAt: now }, result: { ok: true, noteId: target.id, blockId: targetBlockId, updatedProps: parseJsonUnknown(st.updated) } };
  }, typeof args.expectedPropsJson !== "string");
}

// 1. Widget & Component Repository Plugin
const saveComponentTool = defineTool(
  "save_component",
  "Create or update a reusable HTML/CSS/JS note component with snapshot history.",
  schemaObj({ id: S, name: S, icon: S, description: S, slashCommand: S, defaultHeight: N, defaultProps: O, propsSchema: O, code: S }, ["id", "code"]),
  (args) => {
    const id = toText(args.id).trim().toLowerCase();
    if (isReservedCoreComponentId(id) || findCoreNativeManifest(id)) throw new Error(`Reserved core component id: ${id}`);
    if (!isValidComponentId(id)) throw new Error("Invalid component id: must match /^[a-z0-9][a-z0-9_-]{1,48}$/");
    const existing = getDiskComponent(id);
    const name = typeof args.name === "string" && args.name.trim() ? args.name.trim() : toText(existing?.manifest.name);
    if (!name || typeof args.code !== "string" || !args.code.trim()) throw new Error("Missing required non-empty name or code");
    if ((args.defaultProps !== undefined && !isPlainObject(args.defaultProps)) || (args.propsSchema !== undefined && !isPlainObject(args.propsSchema))) throw new Error("Invalid defaultProps or propsSchema");
    const propsSchema = isPlainObject(args.propsSchema) ? args.propsSchema : isPlainObject(existing?.manifest.propsSchema) ? existing.manifest.propsSchema : undefined;
    const manifest: DiskComponentManifest = {
      ...(existing?.manifest ?? {}), id, name,
      icon: typeof args.icon === "string" && args.icon.trim() ? args.icon.trim() : toText(existing?.manifest.icon) || "🧩",
      description: typeof args.description === "string" && args.description.trim() ? args.description.trim() : toText(existing?.manifest.description),
      slashCommand: toText(args.slashCommand ?? existing?.manifest.slashCommand ?? id).trim().replace(/^\/+/, "") || id,
      version: existing ? bumpPatchVersion(existing.manifest.version) : "1.0.0", author: "mcp",
      defaultHeight: typeof args.defaultHeight === "number" && Number.isFinite(args.defaultHeight) && args.defaultHeight > 0 ? Math.round(args.defaultHeight) : Number(existing?.manifest.defaultHeight) || 180,
      ...(propsSchema ? { propsSchema } : {}),
      defaultProps: isPlainObject(args.defaultProps) ? args.defaultProps : isPlainObject(existing?.manifest.defaultProps) ? existing.manifest.defaultProps : {},
      updatedAt: Math.max(Date.now(), (Number(existing?.manifest.updatedAt) || 0) + 1),
    };
    const dir = join(COMPONENTS_DIR, id);
    mkdirSync(dir, { recursive: true });
    if (existing?.code && existing.code !== args.code) {
      const verDir = join(dir, "versions");
      mkdirSync(verDir, { recursive: true });
      writeAtomic(join(verDir, `${Date.now()}_${toText(existing.manifest.version) || "1.0.0"}.html`), existing.code);
      const snaps = readdirSync(verDir).sort((a, b) => a.localeCompare(b));
      while (snaps.length > 10) { const oldest = snaps.shift(); if (oldest) rmSync(join(verDir, oldest), { force: true }); }
    }
    writeAtomic(join(dir, "widget.html"), args.code);
    writeAtomic(join(dir, "manifest.json"), JSON.stringify(manifest, null, 2));
    touchComponentsDir();
    return { ok: true, action: existing ? "updated" : "created", version: manifest.version, path: dir, manifest };
  },
);
const insertWidgetTool = defineTool("insert_widget_in_note", "Insert a live component or core native block into a note.", schemaObj({ noteId: S, componentId: S, props: O }, ["componentId"]), insertWidgetIntoNote);

export const widgetPluginMcp: McpPluginPack = {
  id: "widget-components",
  name: "Widget & Component Repository Plugin",
  tools: [
    defineTool("list_components", "List installed and core note components.", schemaObj(), () => {
      const components = [...CORE_NATIVE_MANIFESTS, ...listDiskComponents().map((c) => c.manifest)];
      return { componentsDir: COMPONENTS_DIR, count: components.length, components };
    }),
    defineTool("get_component", "Get manifest and source code of a note component.", schemaObj({ id: S }, ["id"]), (args) => {
      const id = toText(args.id);
      const core = findCoreNativeManifest(id);
      if (core) return { manifest: core, nativeBlock: true };
      const comp = getDiskComponent(id);
      if (!comp) throw new Error(`Component not found: ${id}`);
      return { manifest: comp.manifest, code: comp.code };
    }),
    saveComponentTool,
    aliasTool("create_or_update_component", saveComponentTool),
    defineTool("delete_component", "Delete a custom component by id.", schemaObj({ id: S }, ["id"]), (args) => {
      const id = toText(args.id).trim().toLowerCase();
      if (isReservedCoreComponentId(id) || findCoreNativeManifest(id)) throw new Error(`Cannot delete built-in core component: ${id}`);
      if (!isValidComponentId(id)) throw new Error(`Invalid component id: ${id}`);
      ensureStarterComponents();
      const dir = join(COMPONENTS_DIR, id);
      if (!statSync(dir, { throwIfNoEntry: false })?.isDirectory()) throw new Error(`Component not found: ${id}`);
      rmSync(dir, { recursive: true, force: true });
      touchComponentsDir();
      return { ok: true, deletedId: id };
    }),
    defineTool("rollback_component", "Roll back a component to its previous snapshot.", schemaObj({ id: S }, ["id"]), (args) => {
      const id = toText(args.id).trim().toLowerCase();
      const existing = isValidComponentId(id) ? getDiskComponent(id) : null;
      if (!existing) throw new Error(`Component not found: ${id}`);
      const verDir = join(COMPONENTS_DIR, id, "versions");
      const latestSnap = statSync(verDir, { throwIfNoEntry: false })?.isDirectory() ? readdirSync(verDir).sort((a, b) => a.localeCompare(b)).pop() : undefined;
      if (!latestSnap) throw new Error(`No previous version snapshots found for: ${id}`);
      const restored = readFileSync(join(verDir, latestSnap), "utf8");
      rmSync(join(verDir, latestSnap), { force: true });
      const manifest: DiskComponentManifest = { ...existing.manifest, version: bumpPatchVersion(existing.manifest.version), updatedAt: Math.max(Date.now(), (Number(existing.manifest.updatedAt) || 0) + 1) };
      writeAtomic(join(COMPONENTS_DIR, id, "widget.html"), restored);
      writeAtomic(join(COMPONENTS_DIR, id, "manifest.json"), JSON.stringify(manifest, null, 2));
      touchComponentsDir();
      return { ok: true, id, restoredFrom: latestSnap, version: manifest.version };
    }),
    insertWidgetTool,
    aliasTool("insert_component_into_note", insertWidgetTool),
    defineTool("update_widget_in_note", "Update an existing widget block in-place (optional CAS expectedPropsJson).", schemaObj({ noteId: S, blockId: S, componentId: S, propsPatch: O, expectedPropsJson: S, replaceProps: O, caption: S }, ["blockId"]), updateWidgetInNote),
  ],
};

// 2. Task & Bug Ledger Plugin (atomic per-issue update under `.notes-state.lock`)
function findLedgerBlocks(blocks: readonly NoteBlockLike[] | undefined, out: NoteBlockLike[] = []): NoteBlockLike[] {
  for (const b of blocks ?? []) { if (b.type === "widget" && b.props?.componentId === "bug-ledger") out.push(b); if (b.children?.length) findLedgerBlocks(b.children, out); }
  return out;
}
const readLedgerIssues = (b: NoteBlockLike): BugLedgerIssue[] => {
  const parsed = parseJsonObject(toText(b.props?.propsJson) || "{}");
  return parsed && Array.isArray(parsed.issues) ? parsed.issues.filter(isBugLedgerIssue) : [];
};
const candidateNotes = (notes: readonly KnowledgeNote[], noteId?: unknown): KnowledgeNote[] => {
  if (!noteId) return notes.filter((n) => !n.deletedAt);
  const found = findTargetNote(notes, noteId);
  return found ? [found] : [];
};
export function collectBugLedgerIssues(noteFilter?: string, blockFilter?: string) {
  const rows: Array<{ noteId: string; noteTitle: string; blockId: string; issue: BugLedgerIssue }> = [];
  for (const note of candidateNotes(readNotesState().notes, noteFilter)) {
    for (const b of findLedgerBlocks(note.blocks)) {
      if (blockFilter && b.id !== blockFilter) continue;
      for (const issue of readLedgerIssues(b)) rows.push({ noteId: note.id, noteTitle: note.title, blockId: b.id || "", issue });
    }
  }
  return rows;
}
export function patchBugLedgerIssue(args: ToolArgs): ToolResult {
  const issueId = toText(args.issueId).trim();
  if (!issueId) throw new Error("Missing required non-empty string: issueId");
  const reqBlockId = typeof args.blockId === "string" ? args.blockId.trim() : "";
  const allowCreate = Boolean(args.create);
  return withNotesStateLock(() => {
    const state = readNotesState();
    const cands = candidateNotes(state.notes, args.noteId);
    if (!cands.length) throw new Error(typeof args.noteId === "string" && args.noteId ? `Note not found: ${args.noteId}` : "No notes exist yet.");
    let targetNote: KnowledgeNote | null = null;
    let targetBlockId = "";
    for (const note of cands) {
      const hit = findLedgerBlocks(note.blocks).find((b) => (!reqBlockId || b.id === reqBlockId) && readLedgerIssues(b).some((it) => it.id === issueId));
      if (hit?.id) { targetNote = note; targetBlockId = hit.id; break; }
    }
    if (!targetNote && allowCreate) {
      const fb = findTargetNote(state.notes, args.noteId);
      const picked = fb ? findLedgerBlocks(fb.blocks).find((b) => !reqBlockId || b.id === reqBlockId) : undefined;
      if (fb && picked?.id) { targetNote = fb; targetBlockId = picked.id; }
    }
    if (!targetNote || !targetBlockId) throw new Error(`Bug ledger issue not found: ${issueId}`);
    if (targetNote.locked || targetNote.deletedAt) throw new Error("Note is locked or in the trash.");

    const ref: { patched: BugLedgerIssue | null } = { patched: null };
    const normList = (v: unknown) => (Array.isArray(v) ? v.map((x) => stringifyScalar(x).trim()).filter(Boolean) : []);
    const nextBlocks = mapBlockTree(targetNote.blocks, (b) => {
      if (b.id !== targetBlockId || b.type !== "widget" || b.props?.componentId !== "bug-ledger") return b;
      const parsed = parseJsonObject(toText(b.props.propsJson) || "{}") ?? {};
      const list = Array.isArray(parsed.issues) ? parsed.issues.filter(isBugLedgerIssue) : [];
      const idx = list.findIndex((it) => it.id === issueId);
      if (idx === -1 && !allowCreate) throw new Error(`Bug ledger issue not found: ${issueId}`);
      const base: BugLedgerIssue = idx >= 0 ? { ...list[idx] } : { id: issueId, parentId: args.parentId === null || typeof args.parentId === "string" ? args.parentId : null, title: typeof args.title === "string" && args.title.trim() ? args.title.trim() : issueId, status: "待处理", createdAt: new Date().toISOString() };
      if (typeof args.title === "string") base.title = args.title;
      if (typeof args.status === "string") base.status = args.status;
      if (typeof args.priority === "string") base.priority = args.priority;
      if (args.parentId !== undefined) base.parentId = args.parentId === null || typeof args.parentId === "string" ? args.parentId : null;
      if (typeof args.report === "string") base.report = args.report;
      if (Array.isArray(args.tags)) base.tags = [...new Set(normList(args.tags))];
      if (Array.isArray(args.addTags) && args.addTags.length) base.tags = [...new Set([...(base.tags ?? []), ...normList(args.addTags)])];
      if (Array.isArray(args.removeTags) && args.removeTags.length) { const drop = new Set(normList(args.removeTags)); base.tags = (base.tags ?? []).filter((t) => !drop.has(t)); }
      if (isPlainObject(args.debugPatch)) {
        const dbg: Record<string, string> = Object.fromEntries(Object.entries(isPlainObject(base.debug) ? base.debug : {}).map(([k, v]) => [k, stringifyScalar(v)]));
        for (const [k, v] of Object.entries(args.debugPatch)) { const tv = stringifyScalar(v); if (v == null || !tv.trim()) delete dbg[k]; else dbg[k] = tv; }
        base.debug = dbg;
      }
      if (Array.isArray(args.appendNotes) && args.appendNotes.length) base.notes = [...(base.notes ?? []), ...normList(args.appendNotes)];
      if (Array.isArray(args.attachEvidence) && args.attachEvidence.length) {
        base.evidence = [...(base.evidence ?? []), ...args.attachEvidence.filter((e: unknown): e is Record<string, unknown> => isPlainObject(e) && typeof e.src === "string" && Boolean(e.src.trim())).map((e) => ({ src: toText(e.src).trim(), ...(typeof e.caption === "string" && e.caption.trim() ? { caption: e.caption.trim() } : {}) }))];
      }
      if (typeof args.appendBodyText === "string" && args.appendBodyText.trim()) {
        const line = args.appendBodyText.trim();
        if (Array.isArray(base.bodyBlocks)) base.bodyBlocks = [...base.bodyBlocks, { id: `blk_${randomUUID().slice(0, 8)}`, type: "paragraph", content: [{ type: "text", text: line, styles: {} }], children: [] }];
        else base.notes = [...(base.notes ?? []), line];
      }
      if (idx >= 0) list[idx] = base; else list.push(base);
      ref.patched = base;
      return { ...b, props: { ...b.props, propsJson: JSON.stringify({ ...parsed, issues: list }) } };
    });
    backupNoteBeforeMcpWrite(targetNote, "patch_bug_ledger_issue");
    const now = bumpNoteTimestamp(targetNote);
    const { id: targetId } = targetNote;
    writeNotesState(state, state.notes.map((n) => (n.id === targetId ? { ...n, blocks: nextBlocks, updatedAt: now } : n)));
    return { ok: true, noteId: targetId, blockId: targetBlockId, issueId, issue: ref.patched };
  });
}

export const taskLedgerPluginMcp: McpPluginPack = {
  id: "task-ledger",
  name: "Task & Bug Ledger Plugin",
  tools: [
    defineTool("patch_bug_ledger_issue", "Atomically read/create/patch a single bug-ledger issue under .notes-state.lock.", schemaObj({
      noteId: S, blockId: S, issueId: S, create: B, title: S, status: enumStr(["待处理", "进行中", "已修复", "已归档"]),
      priority: enumStr(["urgent", "high", "normal", "low"]), parentId: { type: ["string", "null"] }, report: S,
      tags: arr(S), addTags: arr(S), removeTags: arr(S), debugPatch: { type: "object", additionalProperties: { type: ["string", "null"] } },
      appendNotes: arr(S), attachEvidence: arr(schemaObj({ src: S, caption: S }, ["src"], true)), appendBodyText: S,
    }, ["issueId"], true), patchBugLedgerIssue),
  ],
};

// 3. Paper Card & Web Clip Plugin
export const paperAndClipPluginMcp: McpPluginPack = {
  id: "paper-and-clip",
  name: "Paper Card & Web Clip Plugin",
  tools: [
    defineTool("insert_paper_card", "Insert a native paperCard block into a note.", schemaObj({ noteId: S, paperId: S, title: S, authors: S, url: S, userNote: S }, ["paperId"]), (args) =>
      insertWidgetIntoNote({ noteId: args.noteId, componentId: "paper-reader", props: { paperId: toText(args.paperId).trim(), ...(typeof args.title === "string" ? { title: args.title } : {}), ...(typeof args.authors === "string" ? { authors: args.authors } : {}), ...(typeof args.url === "string" ? { url: args.url } : {}), ...(typeof args.userNote === "string" ? { userNote: args.userNote } : {}) } })),
    defineTool("clip_url_to_note", "Clip a Xiaohongshu/WeChat/GitHub/Zhihu/web URL as a webClip card.", schemaObj({ input: S, title: S, summary: S, userNote: S, noteId: S }, ["input"]), (args) => {
      const m = /https?:\/\/[^\s"'<>，。！？；：、）》】]+/i.exec(toText(args.input).trim());
      if (!m) throw new Error("No valid http(s) URL found in input");
      const cleanUrl = m[0].replace(/[.,;:!?，。！？；：、）》】]+$/, "");
      let parsedUrl: URL;
      try { parsedUrl = new URL(cleanUrl); } catch { throw new Error(`Invalid URL: ${cleanUrl}`); }
      if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") throw new Error(`Unsupported URL protocol: ${parsedUrl.protocol}`);
      const h = parsedUrl.hostname.toLowerCase().replace(/^www\./, "") || "网页";
      const [sourceKind, domainLabel] = h.includes("xiaohongshu") || h.includes("xhslink") ? ["xiaohongshu", "小红书"]
        : h.includes("weixin.qq.com") ? ["wechat", "公众号"] : h === "github.com" ? ["github", "GitHub"] : h.includes("zhihu.com") ? ["zhihu", "知乎"] : ["web", h];
      return withNotesStateLock(() => {
        const state = readNotesState();
        let targetId = typeof args.noteId === "string" && args.noteId ? args.noteId : "note_web_clips";
        const existing = state.notes.find((n) => n.id === targetId);
        const now = bumpNoteTimestamp(existing);
        const block: NoteBlockLike & { id: string } = {
          id: `clip_${now.toString(36)}_${Math.random().toString(36).slice(2, 6)}`, type: "webClip",
          props: { url: cleanUrl, sourceKind, domainLabel, title: typeof args.title === "string" ? args.title.trim() : "", author: "", summary: toText(args.summary), contentCache: toText(args.summary), imagesJson: "[]", collapsed: false, activeTab: "preview", userNote: toText(args.userNote), chatSessionId: "", chatProjectId: "" },
        };
        let nextNotes: KnowledgeNote[];
        if (existing) {
          backupNoteBeforeMcpWrite(existing, "clip_url_to_note");
          nextNotes = state.notes.map((n) => (n.id === existing.id ? { ...n, blocks: [...n.blocks, block], updatedAt: now } : n));
        } else {
          targetId = "note_web_clips";
          nextNotes = [makeNoteShell({ id: targetId, title: "收集箱（小红书 / 网页 / 传输助手）", tags: ["收集箱"], blocks: [block], updatedAt: now }), ...state.notes];
        }
        writeNotesState(state, nextNotes);
        return { ok: true, noteId: targetId, blockId: block.id, url: cleanUrl, sourceKind };
      });
    }),
  ],
};

// 4. Slidev Markdown Deck Plugin (self-contained Markdown split/patch helpers)
const SLIDEV_LAYOUTS = ["default", "cover", "metric", "steps"] as const;
type SlideLayout = (typeof SLIDEV_LAYOUTS)[number];
type SlidePage = { markdown: string; notes?: string; layout?: SlideLayout };
const SLIDE_KEYS = new Set(["markdown", "notes", "layout"]);
const slidePageSchema = schemaObj({ markdown: str({ minLength: 1, maxLength: 16000 }), notes: str({ maxLength: 4000 }), layout: enumStr(SLIDEV_LAYOUTS) });
const slideNumSchema = { type: "integer", minimum: 1 };
const isSlideLayout = (v: unknown): v is SlideLayout => typeof v === "string" && (SLIDEV_LAYOUTS as readonly string[]).includes(v);

function validateSlidePage(v: unknown, partial = false): SlidePage {
  if (!isPlainObject(v) || !Object.keys(v).length || Object.keys(v).some((k) => !SLIDE_KEYS.has(k))) throw new Error("Invalid slide fields");
  if ((!partial || "markdown" in v) && (typeof v.markdown !== "string" || !v.markdown.trim() || v.markdown.length > 16000)) throw new Error("Invalid slide markdown");
  if ("notes" in v && (typeof v.notes !== "string" || v.notes.length > 4000)) throw new Error("Invalid speaker notes");
  if ("layout" in v && !isSlideLayout(v.layout)) throw new Error("Unknown slide layout");
  return { markdown: typeof v.markdown === "string" ? v.markdown : "", ...(typeof v.notes === "string" ? { notes: v.notes } : {}), ...(isSlideLayout(v.layout) ? { layout: v.layout } : {}) };
}
function validateSlides(slides: unknown): SlidePage[] {
  if (!Array.isArray(slides) || !slides.length || slides.length > 100) throw new Error("Expected 1 to 100 slides");
  const parsed = slides.map((s) => validateSlidePage(s));
  if (JSON.stringify(parsed).length > 250000) throw new Error("Presentation too long");
  return parsed;
}
function loadSlidevDeck(args: ToolArgs) {
  const noteId = toText(args.noteId).trim();
  const blockId = toText(args.blockId).trim();
  const note = readNotesState().notes.find((n) => n.id === noteId && !n.deletedAt);
  const block = note ? findBlockById(note.blocks, blockId) : null;
  if (!note || block?.type !== "widget" || block.props?.componentId !== "slidev") throw new Error(`Slidev block not found: ${blockId}`);
  const raw = typeof block.props.propsJson === "string" ? block.props.propsJson : "{}";
  const deck = parseJsonObject(raw) ?? {};
  return { noteId, blockId, title: toText(deck.title), raw, slides: validateSlides(deck.slides), revision: slidevRevision(raw) };
}
function mutateSlidev(mode: "update" | "insert", args: ToolArgs): ToolResult {
  const d = loadSlidevDeck(args);
  if (toText(args.revision).trim() !== d.revision) throw new Error(`Revision mismatch (actual ${d.revision}); call slidev_get first.`);
  const n = typeof args.number === "number" ? args.number : NaN;
  if (!Number.isInteger(n) || n < 1 || n > d.slides.length + (mode === "insert" ? 1 : 0)) throw new Error(`Slide ${n} out of range`);
  if (mode === "insert") d.slides.splice(n - 1, 0, validateSlidePage(args.slide));
  else {
    const p = validateSlidePage(args.patch, true);
    d.slides[n - 1] = { ...d.slides[n - 1], ...(isPlainObject(args.patch) && "markdown" in args.patch ? { markdown: p.markdown } : {}), ...(isPlainObject(args.patch) && "notes" in args.patch ? { notes: p.notes } : {}), ...(isPlainObject(args.patch) && "layout" in args.patch ? { layout: p.layout } : {}) };
  }
  validateSlides(d.slides);
  const res = updateWidgetInNote({ noteId: d.noteId, blockId: d.blockId, expectedPropsJson: d.raw, propsPatch: { slides: d.slides } });
  return { noteId: d.noteId, blockId: d.blockId, title: d.title, ok: true, number: n, slideCount: d.slides.length, revision: slidevRevision(JSON.stringify(res.updatedProps)) };
}

export const slidevPluginMcp: McpPluginPack = {
  id: "slidev-decks",
  name: "Slidev Markdown Deck Plugin",
  tools: [
    defineTool("slidev_create", "Create a Slidev deck (slides array or --- separated markdown).", schemaObj({ noteId: S, title: S, slides: arr({ ...slidePageSchema, required: ["markdown"] }), markdown: S }, ["noteId", "title"]), (args) => {
      const noteId = toText(args.noteId).trim();
      const title = toText(args.title).trim();
      if (!noteId || !title || title.length > 180) throw new Error("Expected nonempty noteId and title (<= 180 chars)");
      const rawSlides = args.slides ?? (typeof args.markdown === "string" ? args.markdown.split(/\r?\n---\r?\n/).map((c) => c.trim()).filter(Boolean).map((markdown) => ({ markdown })) : []);
      const slides = validateSlides(rawSlides);
      return { ...insertWidgetIntoNote({ noteId, componentId: "slidev", props: { title, slides } }), slideCount: slides.length };
    }),
    defineTool("slidev_get", "Read Slidev presentation, speaker notes, and revision.", schemaObj({ noteId: S, blockId: S, number: slideNumSchema }, ["noteId", "blockId"]), (args) => {
      const d = loadSlidevDeck(args);
      if (typeof args.number === "number") {
        if (!Number.isInteger(args.number) || args.number < 1 || args.number > d.slides.length) throw new Error(`Slide ${args.number} out of range`);
        return { noteId: d.noteId, blockId: d.blockId, title: d.title, revision: d.revision, slideCount: d.slides.length, number: args.number, slide: d.slides[args.number - 1] };
      }
      return { noteId: d.noteId, blockId: d.blockId, title: d.title, revision: d.revision, slideCount: d.slides.length, slides: d.slides };
    }),
    defineTool("slidev_update_slide", "Patch one Slidev page with optimistic revision check.", schemaObj({ noteId: S, blockId: S, revision: S, number: slideNumSchema, patch: { ...slidePageSchema, minProperties: 1 } }, ["noteId", "blockId", "revision", "number", "patch"]), (args) => mutateSlidev("update", args)),
    defineTool("slidev_insert_slide", "Insert a Slidev page before 1-based number with revision check.", schemaObj({ noteId: S, blockId: S, revision: S, number: slideNumSchema, slide: { ...slidePageSchema, required: ["markdown"] } }, ["noteId", "blockId", "revision", "number", "slide"]), (args) => mutateSlidev("insert", args)),
  ],
};
