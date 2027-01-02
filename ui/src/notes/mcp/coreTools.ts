import { join } from "node:path";
import { buildNotesIndex, findUnlinkedMentions } from "../notesIndex.ts";
import { searchNotesRanked } from "../notesSearch.ts";
import type { KnowledgeNote, NoteBlockLike, NoteFolder } from "../notesStore.ts";
import {
  arr, B, backupNoteBeforeMcpWrite, bumpNoteTimestamp, defineTool, enumStr, findBlockById, findTargetNote,
  formatCompactBlocks, HISTORY_DIR, insertChildBlock, isNoteBlockLike, isPlainObject, makeNoteShell, makeTextBlock,
  mapBlockTree, mcpInlineText, N, O, parseJsonObject, parseNoteRef, pruneBlockDefaults, readNotesState,
  readNoteVersions, S, schemaObj, shortTagForBlock, STATE_FILE, stringifyScalar, toText, withLockedNote,
  withNotesStateLock, writeNotesState, type McpPluginPack, type ToolArgs, type ToolResult,
} from "./shared.ts";

export function listNotesData(args: ToolArgs = {}) {
  const { notes } = readNotesState();
  const list = args.includeDeleted ? notes : notes.filter((n) => !n.deletedAt);
  return {
    stateFile: STATE_FILE, count: list.length, trashedCount: notes.filter((n) => Boolean(n.deletedAt)).length,
    notes: list.map((n) => ({
      id: n.id, title: n.title || "未命名笔记",
      ...(n.kind === "database" ? { kind: "database" as const } : {}), ...(n.databaseId ? { databaseId: n.databaseId } : {}),
      ...(n.deletedAt ? { deletedAt: n.deletedAt } : {}), tags: Array.isArray(n.tags) ? n.tags : [],
      blockCount: Array.isArray(n.blocks) ? n.blocks.length : 0, updatedAt: n.updatedAt || 0,
    })),
  };
}

export function getNoteData(args: ToolArgs = {}) {
  const ref = parseNoteRef(args.noteId);
  const blockId = (typeof args.blockId === "string" && args.blockId) || ref.blockId || null;
  const target = findTargetNote(readNotesState().notes, ref.noteId || undefined);
  if (!target) throw new Error(ref.noteId ? `Note not found: ${ref.noteId}` : "No notes exist yet.");
  const fmt = typeof args.format === "string" && args.format ? args.format : blockId ? "compact" : "pruned";
  const title = target.title || "未命名笔记";
  if (blockId) {
    const blk = findBlockById(target.blocks, blockId);
    if (!blk) throw new Error(`Block not found in ${target.id}: ${blockId}`);
    if (fmt === "raw") return { id: target.id, title, blockId, block: blk };
    const compact = formatCompactBlocks([blk], { includeIds: args.includeIds !== false });
    return fmt === "pruned"
      ? { id: target.id, title, blockId, assets: compact.assets, block: pruneBlockDefaults(blk) }
      : { id: target.id, title, blockId, outline: compact.outline, assets: compact.assets };
  }
  const widgets: Array<{ blockId: string; componentId: string; caption: string; props: Record<string, unknown> }> = [];
  const collect = (blocks: readonly NoteBlockLike[] | undefined) => {
    for (const b of blocks ?? []) {
      if (b.type === "widget") widgets.push({ blockId: b.id || "", componentId: toText(b.props?.componentId), caption: toText(b.props?.caption), props: parseJsonObject(toText(b.props?.propsJson) || "{}") ?? {} });
      if (b.children?.length) collect(b.children);
    }
  };
  collect(target.blocks);
  if (fmt === "compact") {
    const compact = formatCompactBlocks(target.blocks, { includeIds: args.includeIds !== false });
    return { id: target.id, title, tags: target.tags || [], widgets, outline: compact.outline, assets: compact.assets };
  }
  return { id: target.id, title, tags: target.tags || [], widgets, blocks: fmt === "raw" ? target.blocks : target.blocks.map(pruneBlockDefaults) };
}

export function searchNotesData(args: ToolArgs) {
  const query = toText(args.query).trim();
  const hits = searchNotesRanked(readNotesState().notes, query, { limit: Number(args.limit) || 20, tagFilter: typeof args.tag === "string" && args.tag.trim() ? args.tag.trim() : null, includeDeleted: Boolean(args.includeDeleted) });
  return { query, model: "lexical", count: hits.length, hits: hits.map((h) => ({ noteId: h.note.id, title: h.note.title || "未命名笔记", ref: h.matchedBlockId ? `orx-note://${h.note.id}#${h.matchedBlockId}` : `orx-note://${h.note.id}`, score: Number(h.score.toFixed(1)), matchField: h.matchField, snippet: h.snippet })) };
}
export function outlineNoteData(args: ToolArgs = {}) {
  const ref = parseNoteRef(args.noteId);
  const target = findTargetNote(readNotesState().notes.filter((n) => !n.deletedAt), ref.noteId || undefined);
  if (!target) throw new Error(ref.noteId ? `Note not found: ${ref.noteId}` : "No notes exist yet.");
  const maxDepth = Math.max(1, Math.min(6, Number(args.maxDepth) || 3));
  const sections: Array<{ blockId: string; type: string; depth: number; childCount: number; preview: string }> = [];
  const countDesc = (kids: readonly NoteBlockLike[] | undefined): number => (kids ?? []).reduce((a, c) => a + 1 + countDesc(c.children), 0);
  const walk = (list: readonly NoteBlockLike[] | undefined, depth: number) => {
    for (const b of list ?? []) {
      if (b.type === "heading" || b.type === "toggleListItem" || b.type === "widget" || b.type === "paperCard" || b.type === "chatEmbed") {
        const label = mcpInlineText(b.content).trim() || toText(b.props?.caption || b.props?.title || b.props?.componentId || b.type);
        sections.push({ blockId: b.id || "", type: shortTagForBlock(b), depth, childCount: countDesc(b.children), preview: label.slice(0, 96) });
      }
      if (depth + 1 < maxDepth && b.children?.length) walk(b.children, depth + 1);
    }
  };
  walk(target.blocks, 0);
  return { noteId: target.id, title: target.title || "未命名笔记", sectionCount: sections.length, sections };
}
export function backlinksData(args: ToolArgs = {}) {
  const { notes } = readNotesState();
  const target = findTargetNote(notes, args.noteId, args.title);
  if (!target) throw new Error(typeof args.noteId === "string" && args.noteId ? `Note not found: ${args.noteId}` : "No notes exist yet.");
  const idx = buildNotesIndex(notes);
  return { noteId: target.id, title: target.title || "未命名笔记", backlinks: (idx.backlinks[target.id] ?? []).flatMap((g) => g.refs), unlinkedMentions: findUnlinkedMentions(target, idx), outgoing: idx.outgoing[target.id] ?? [], unresolved: idx.unresolved[target.id] ?? {} };
}

export function tasksData(args: ToolArgs = {}) {
  let { tasks } = buildNotesIndex(readNotesState().notes);
  if (typeof args.noteId === "string" && args.noteId) tasks = tasks.filter((t) => t.noteId === args.noteId);
  if (args.onlyOpen) tasks = tasks.filter((t) => !t.checked);
  return { count: tasks.length, tasks };
}

export function historyData(args: ToolArgs = {}) {
  const target = findTargetNote(readNotesState().notes, args.noteId);
  if (!target) throw new Error(typeof args.noteId === "string" && args.noteId ? `Note not found: ${args.noteId}` : "No notes exist yet.");
  const versions = readNoteVersions(join(HISTORY_DIR, `${target.id}.json`));
  const summary = versions.slice(0, Math.max(1, Math.min(50, Number(args.limit) || 10))).map(({ id, ts, source, label, title, blockCount, chars }) => ({ id, ts, source, label: label || "", title: title || "", blockCount, chars }));
  const diffId = typeof args.diffWithVersionId === "string" ? args.diffWithVersionId : "";
  if (!diffId) return { noteId: target.id, totalVersions: versions.length, versions: summary };
  const snap = versions.find((v) => v.id === diffId);
  if (!snap) throw new Error(`Snapshot not found: ${diffId}`);
  const flatten = (blocks: readonly NoteBlockLike[] | undefined, out: string[] = []): string[] => {
    for (const b of blocks ?? []) { const t = mcpInlineText(b.content).trim(); if (t) out.push(t); if (b.children?.length) flatten(b.children, out); }
    return out;
  };
  const oldSet = new Set(flatten(snap.blocks));
  const newLines = flatten(target.blocks);
  const newSet = new Set(newLines);
  return { noteId: target.id, totalVersions: versions.length, versions: summary, diff: { versionId: snap.id, added: newLines.filter((l) => !oldSet.has(l)).slice(0, 40), removed: [...oldSet].filter((l) => !newSet.has(l)).slice(0, 40) } };
}

export function deleteOrRestoreNote(rawId: unknown, mode: "trash" | "forever" | "restore"): ToolResult {
  const { noteId } = parseNoteRef(rawId);
  if (!noteId) throw new Error("Missing noteId");
  return withNotesStateLock(() => {
    const state = readNotesState();
    const target = state.notes.find((n) => n.id === noteId);
    if (!target) throw new Error(`Note not found: ${noteId}`);
    const now = bumpNoteTimestamp(target);
    if (mode !== "restore") backupNoteBeforeMcpWrite(target, mode === "forever" ? "cli_purge_note" : "cli_trash_note");
    const nextNotes = mode === "forever"
      ? state.notes.filter((n) => n.id !== noteId)
      : mode === "trash"
        ? state.notes.map((n) => (n.id === noteId ? { ...n, deletedAt: now, updatedAt: now, pinned: false } : n))
        : state.notes.map((n) => { if (n.id !== noteId) return n; const copy: KnowledgeNote = { ...n, updatedAt: now }; delete copy.deletedAt; return copy; });
    writeNotesState(state, nextNotes);
    return mode === "restore" ? { ok: true, restoredNoteId: noteId } : { ok: true, deletedNoteId: noteId, permanent: mode === "forever" };
  });
}

export function mutateSingleBlock(opts: {
  noteId?: string; blockId?: string; oldText?: string; newText?: string; replaceAll?: boolean;
  text?: string; append?: string; remove?: boolean; bullet?: boolean; checked?: boolean; toolName?: string;
}): ToolResult {
  const ref = parseNoteRef(opts.noteId);
  const blockId = opts.blockId || ref.blockId;
  if (!blockId) throw new Error("Missing blockId (pass blockId or orx-note://<noteId>#<blockId>)");
  const hasReplace = typeof opts.oldText === "string" && opts.oldText.length > 0;
  const hasText = typeof opts.text === "string";
  const hasAppend = typeof opts.append === "string";
  const hasChecked = typeof opts.checked === "boolean";
  if (!opts.remove && !hasReplace && !hasText && !hasAppend && !hasChecked) throw new Error("Provide oldText+newText, text, append, checked, or remove");
  return withLockedNote(ref.noteId || undefined, opts.toolName || "notes_patch_block", (target, now) => {
    if (!findBlockById(target.blocks, blockId)) throw new Error(`Block not found in ${target.id}: ${blockId}`);
    const st: { replacements: number; createdId: string | null } = { replacements: 0, createdId: null };
    const oldText = opts.oldText ?? "";
    const newText = opts.newText ?? "";
    const patchStr = (t: string): string => {
      if (opts.replaceAll) { const parts = t.split(oldText); if (parts.length > 1) { st.replacements += parts.length - 1; return parts.join(newText); } return t; }
      const idx = t.indexOf(oldText);
      if (idx === -1) return t;
      st.replacements += 1;
      return `${t.slice(0, idx)}${newText}${t.slice(idx + oldText.length)}`;
    };
    const patchInline = (c: unknown): unknown =>
      typeof c === "string" ? patchStr(c) : !Array.isArray(c) ? c : c.map((item: unknown) => {
        if (!isPlainObject(item) || (!opts.replaceAll && st.replacements > 0)) return item;
        if (item.type === "text" && typeof item.text === "string") { const n = patchStr(item.text); return n === item.text ? item : { ...item, text: n }; }
        return Array.isArray(item.content) ? { ...item, content: patchInline(item.content) } : item;
      });
    const nextBlocks = mapBlockTree(target.blocks, (b) => {
      if (b.id !== blockId) return b;
      if (opts.remove) return null;
      if (hasAppend) {
        const children = insertChildBlock(b, makeTextBlock(`cli_${now.toString(36)}_${Math.random().toString(36).slice(2, 6)}`, opts.bullet ? "bulletListItem" : "paragraph", opts.append ?? ""));
        st.createdId = children.at(-1)?.id ?? null;
        return { ...b, children };
      }
      const content = hasReplace ? patchInline(b.content) : hasText ? (opts.text ? [{ type: "text", text: opts.text, styles: {} }] : []) : b.content;
      const props = hasChecked ? { ...(b.props || {}), checked: opts.checked } : b.props;
      return { ...b, content, ...(props ? { props } : {}) };
    });
    if (hasReplace && !st.replacements) throw new Error(`Substring not found in block ${blockId}: ${oldText}`);
    return {
      nextNote: { ...target, blocks: nextBlocks, updatedAt: now },
      result: {
        ok: true, noteId: target.id, blockId: st.createdId || blockId,
        ...(opts.remove ? { action: "deleted" } : hasAppend ? { action: "appended_child" } : hasText ? { action: "updated_text" } : { replacements: st.replacements }),
        ...(hasChecked ? { checked: opts.checked } : {}),
      },
    };
  });
}

export const coreNotePluginMcp: McpPluginPack = {
  id: "core-notes",
  name: "Core Notes, Folders, Knowledge Graph & History Plugin",
  tools: [
    defineTool("list_notes", "List notes (id, title, tags, blockCount, updatedAt).", schemaObj({ includeDeleted: B }), listNotesData),
    defineTool("get_note", "Inspect a note or block subtree in compact/pruned/raw format.", schemaObj({ noteId: S, blockId: S, format: enumStr(["compact", "pruned", "raw"]), includeIds: B }), getNoteData),
    defineTool("search_notes", "CJK-aware ranked search across notes.", schemaObj({ query: S, limit: N, tag: S, includeDeleted: B, semantic: B }, ["query"]), searchNotesData, ["notes_search"]),
    defineTool("create_note", "Create a new note.", schemaObj({ title: S, folderId: S, parentId: S, tags: arr(S), text: S }, ["title"]), (args) => {
      const title = toText(args.title).trim();
      if (!title) throw new Error("Missing non-empty string: title");
      return withNotesStateLock(() => {
        const state = readNotesState();
        const now = Date.now();
        const id = `note_${now.toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
        const blocks: NoteBlockLike[] = typeof args.text === "string" && args.text.trim() ? [makeTextBlock(`blk_${now.toString(36)}_1`, "paragraph", args.text.trim())] : [];
        const created = makeNoteShell({ id, title, updatedAt: now, blocks, folderId: typeof args.folderId === "string" && args.folderId.trim() ? args.folderId.trim() : null, parentId: typeof args.parentId === "string" && args.parentId.trim() ? args.parentId.trim() : null, tags: Array.isArray(args.tags) ? args.tags.map(stringifyScalar) : [] });
        writeNotesState(state, [created, ...state.notes]);
        return { ok: true, noteId: id, title, blockCount: blocks.length };
      });
    }, ["notes_create"]),
    defineTool("update_note_title", "Rename a note's title.", schemaObj({ noteId: S, title: S }, ["noteId", "title"]), (args) => {
      const title = toText(args.title).trim();
      if (!title) throw new Error("Missing non-empty string: title");
      return withLockedNote(args.noteId, "update_note_title", (target, now) => ({ nextNote: { ...target, title, updatedAt: now }, result: { ok: true, noteId: target.id, title } }));
    }),
    defineTool("update_note", "Update title, tags, or blocks (appendBlocks, upsertBlocks, or replaceBlocks).", schemaObj({ noteId: S, title: S, tags: arr(S), replaceBlocks: arr(O), upsertBlocks: arr(O), appendBlocks: arr(O) }), (args) => {
      const replaceBlocks = Array.isArray(args.replaceBlocks) ? args.replaceBlocks.filter(isNoteBlockLike) : null;
      const upsertBlocks = Array.isArray(args.upsertBlocks) ? args.upsertBlocks.filter(isNoteBlockLike) : null;
      const appendBlocks = Array.isArray(args.appendBlocks) ? args.appendBlocks.filter(isNoteBlockLike) : null;
      return withLockedNote(args.noteId, replaceBlocks ? "replaceBlocks" : "update_note", (target, now) => {
        const cur = Array.isArray(target.blocks) ? target.blocks : [];
        let blocks = cur;
        if (replaceBlocks) blocks = replaceBlocks;
        else if (upsertBlocks) {
          const byId = new Map(upsertBlocks.filter((i): i is NoteBlockLike & { id: string } => typeof i.id === "string").map((i) => [i.id, i]));
          const seen = new Set<string>();
          blocks = [...mapBlockTree(cur, (n) => { const r = typeof n.id === "string" ? byId.get(n.id) : undefined; if (r && n.id) { seen.add(n.id); return r; } return n; }), ...upsertBlocks.filter((i) => !i.id || !seen.has(i.id))];
        } else if (appendBlocks) blocks = [...cur, ...appendBlocks];
        const updated: KnowledgeNote = { ...target, ...(typeof args.title === "string" ? { title: args.title } : {}), ...(Array.isArray(args.tags) ? { tags: args.tags.map(stringifyScalar) } : {}), blocks, updatedAt: now };
        return { nextNote: updated, result: { ok: true, noteId: target.id, title: updated.title || "未命名笔记", blockCount: blocks.length } };
      });
    }),
    defineTool("delete_note", "Soft-delete a note (or permanently remove when forever=true).", schemaObj({ noteId: S, forever: B }, ["noteId"]), (args) => deleteOrRestoreNote(args.noteId, args.forever ? "forever" : "trash")),
    defineTool("append_blocks", "Append blocks or markdown paragraph/callout to a note.", schemaObj({ noteId: S, blocks: arr(O), text: S, callout: B, icon: S }), (args) => {
      const blocks = Array.isArray(args.blocks) ? args.blocks.filter(isNoteBlockLike) : null;
      const text = toText(args.text).trim();
      if (!blocks?.length && !text) throw new Error("Provide blocks array or non-empty text");
      return withLockedNote(args.noteId, blocks ? "append_blocks" : "append_note_markdown", (target, now) => {
        const sfx = Math.random().toString(36).slice(2, 6);
        const added = blocks?.length ? blocks : [args.callout
          ? makeTextBlock(`mcp_callout_${now.toString(36)}_${sfx}`, "callout", text, { tone: "tip", icon: typeof args.icon === "string" && args.icon ? args.icon : "✨" })
          : makeTextBlock(`mcp_p_${now.toString(36)}_${sfx}`, "paragraph", text)];
        return { nextNote: { ...target, blocks: [...target.blocks, ...added], updatedAt: now }, result: { ok: true, noteId: target.id, blockId: added[0]?.id ?? "", appendedCount: added.length } };
      });
    }, ["append_note_markdown"]),
    defineTool("update_block", "Patch substring, overwrite text, or toggle checked on a block.", schemaObj({ noteId: S, blockId: S, oldText: S, newText: S, replaceAll: B, text: S, checked: B }), (args) => mutateSingleBlock({
      noteId: typeof args.noteId === "string" ? args.noteId : undefined, blockId: typeof args.blockId === "string" ? args.blockId : undefined,
      oldText: typeof args.oldText === "string" ? args.oldText : undefined, newText: toText(args.newText), replaceAll: Boolean(args.replaceAll),
      text: typeof args.text === "string" ? args.text : undefined, checked: typeof args.checked === "boolean" ? args.checked : undefined,
    }), ["notes_patch_block"]),
    defineTool("delete_block", "Delete a block by blockId or orx-note ref.", schemaObj({ noteId: S, blockId: S }), (args) => mutateSingleBlock({
      noteId: typeof args.noteId === "string" ? args.noteId : undefined, blockId: typeof args.blockId === "string" ? args.blockId : undefined, remove: true, toolName: "delete_block",
    })),
    defineTool("move_note_folder", "Rename or move a note across folders/parent pages.", schemaObj({ noteId: S, title: S, folderId: { type: ["string", "null"] }, parentId: { type: ["string", "null"] } }, ["noteId"]), (args) =>
      withLockedNote(args.noteId, "notes_rename_or_move", (target, now, state) => {
        if (typeof args.parentId === "string" && args.parentId) {
          if (args.parentId === target.id) throw new Error("Cannot set a note as its own parent.");
          const byId = new Map(state.notes.map((n) => [n.id, n]));
          for (let cur = byId.get(args.parentId), guard = 0; cur && guard < 128; guard += 1) {
            if (cur.parentId === target.id) throw new Error("Cannot move note under one of its own descendants.");
            cur = cur.parentId ? byId.get(cur.parentId) : undefined;
          }
        }
        const folderId = args.folderId === null || typeof args.folderId === "string" ? args.folderId : undefined;
        const parentId = args.parentId === null || typeof args.parentId === "string" ? args.parentId : undefined;
        const updated: KnowledgeNote = { ...target, ...(typeof args.title === "string" && args.title.trim() ? { title: args.title.trim() } : {}), ...(folderId !== undefined ? { folderId } : {}), ...(parentId !== undefined ? { parentId } : {}), updatedAt: now };
        return { nextNote: updated, result: { ok: true, noteId: target.id, title: updated.title || "", folderId: updated.folderId ?? null, parentId: updated.parentId ?? null } };
      }), ["notes_rename_or_move"]),
    defineTool("list_folders", "List folders with note counts.", schemaObj(), () => {
      const { folders, notes } = readNotesState();
      const counts = new Map<string, number>();
      for (const n of notes) if (!n.deletedAt && n.folderId) counts.set(n.folderId, (counts.get(n.folderId) ?? 0) + 1);
      return { count: folders.length, folders: folders.map((f) => ({ id: f.id, name: f.name, noteCount: counts.get(f.id) ?? 0 })) };
    }),
    defineTool("create_folder", "Create a note folder.", schemaObj({ name: S, id: S }, ["name"]), (args) => {
      const name = toText(args.name).trim();
      if (!name) throw new Error("Missing non-empty string: name");
      return withNotesStateLock(() => {
        const state = readNotesState();
        const id = typeof args.id === "string" && args.id.trim() ? args.id.trim() : `folder_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
        if (state.folders.some((f) => f.id === id)) throw new Error(`Folder already exists: ${id}`);
        const folder: NoteFolder = { id, name, collapsed: false };
        writeNotesState(state, state.notes, [...state.folders, folder]);
        return { ok: true, folder };
      });
    }),
    defineTool("notes_outline", "Section outline of headings, toggles, and cards.", schemaObj({ noteId: S, maxDepth: N }), outlineNoteData),
    defineTool("notes_append_under_heading", "Insert a block under a matching heading or toggle.", schemaObj({ noteId: S, heading: S, text: S, bullet: B, prepend: B }, ["heading", "text"]), (args) => {
      const needle = toText(args.heading).trim().toLowerCase();
      const text = toText(args.text).trim();
      if (!needle || !text) throw new Error("Missing non-empty heading or text");
      return withLockedNote(args.noteId, "notes_append_under_heading", (target, now) => {
        const prepend = Boolean(args.prepend);
        const block = makeTextBlock(`mcp_h_${now.toString(36)}_${Math.random().toString(36).slice(2, 6)}`, args.bullet ? "bulletListItem" : "paragraph", text);
        const hit: { id: string | null } = { id: null };
        const walk = (src: readonly NoteBlockLike[] = []): NoteBlockLike[] => {
          const out: NoteBlockLike[] = [];
          for (let i = 0; i < src.length; i += 1) {
            const b = src[i];
            if (!hit.id && (b.type === "heading" || b.type === "toggleListItem") && mcpInlineText(b.content).trim().toLowerCase().includes(needle)) {
              hit.id = b.id || "";
              if (b.type === "toggleListItem" || Boolean(b.props?.isToggleable)) {
                const children = insertChildBlock(b, block, prepend);
                const placed = prepend ? children.at(0) : children.at(-1);
                if (placed?.id) block.id = placed.id;
                out.push({ ...b, children });
              } else {
                const lvl = Number(b.props?.level ?? 2);
                out.push(b);
                if (!prepend) { let j = i + 1; while (j < src.length && !(src[j].type === "heading" && Number(src[j].props?.level ?? 2) <= lvl)) out.push(src[j++]); i = j - 1; }
                out.push(block);
              }
              continue;
            }
            out.push(b.children?.length ? { ...b, children: walk(b.children) } : b);
          }
          return out;
        };
        const nextBlocks = walk(target.blocks);
        if (!hit.id) throw new Error(`Heading or toggle not found matching: ${toText(args.heading)}`);
        return { nextNote: { ...target, blocks: nextBlocks, updatedAt: now }, result: { ok: true, noteId: target.id, matchedHeadingId: hit.id, blockId: block.id } };
      });
    }),
    defineTool("notes_move_section", "Move a block subtree before/after/inside another block.", schemaObj({ noteId: S, blockId: S, targetBlockId: S, placement: enumStr(["before", "after", "inside"]) }, ["targetBlockId"]), (args) => {
      const ref = parseNoteRef(args.noteId);
      const blockId = (typeof args.blockId === "string" && args.blockId) || ref.blockId;
      const targetBlockId = toText(args.targetBlockId).trim();
      const placement = args.placement === "before" || args.placement === "inside" ? args.placement : "after";
      if (!blockId || !targetBlockId || blockId === targetBlockId) throw new Error("Invalid blockId/targetBlockId");
      return withLockedNote(ref.noteId || undefined, "notes_move_section", (target, now) => {
        const moving = findBlockById(target.blocks, blockId);
        if (!moving) throw new Error(`Source block not found: ${blockId}`);
        if (findBlockById(moving.children, targetBlockId)) throw new Error("Cannot move a block inside one of its own descendants");
        if (!findBlockById(target.blocks, targetBlockId)) throw new Error(`Target block not found: ${targetBlockId}`);
        const st = { inserted: false };
        const place = (list: readonly NoteBlockLike[] = []): NoteBlockLike[] => list.flatMap((b) => {
          if (!st.inserted && b.id === targetBlockId) {
            st.inserted = true;
            return placement === "before" ? [moving, b] : placement === "inside" ? [{ ...b, children: [...(b.children ?? []), moving] }] : [b, moving];
          }
          return [b.children?.length ? { ...b, children: place(b.children) } : b];
        });
        const nextBlocks = place(mapBlockTree(target.blocks, (b) => (b.id === blockId ? null : b)));
        if (!st.inserted) throw new Error(`Failed to place block relative to ${targetBlockId}`);
        return { nextNote: { ...target, blocks: nextBlocks, updatedAt: now }, result: { ok: true, noteId: target.id, blockId, targetBlockId, placement } };
      });
    }),
    defineTool("notes_backlinks", "Inspect backlinks, unlinked mentions, outgoing and unresolved links.", schemaObj({ noteId: S, title: S }), backlinksData),
    defineTool("notes_graph_health", "Audit knowledge graph links, orphans, deadends, and open tasks.", schemaObj(), () => {
      const { notes } = readNotesState();
      const idx = buildNotesIndex(notes);
      const mapIds = (ids: readonly string[]) => ids.map((id) => ({ id, title: idx.entries[id]?.title || "未命名笔记" }));
      return { noteCount: notes.length, resolvedLinks: idx.resolved, unresolvedLinks: idx.unresolved, orphans: mapIds(idx.orphans), deadends: mapIds(idx.deadends), openTaskCount: idx.tasks.filter((t) => !t.checked).length };
    }),
    defineTool("notes_tasks", "List checklist TODO items.", schemaObj({ noteId: S, onlyOpen: B }), tasksData),
    defineTool("notes_history", "List pure-JSON version snapshots and optional line diff.", schemaObj({ noteId: S, limit: N, diffWithVersionId: S }), historyData),
  ],
};
