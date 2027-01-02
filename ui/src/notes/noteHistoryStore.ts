import { pruneBlockDefaults } from "./blockActionHelpers.ts";
import type { KnowledgeNote, NoteBlockLike } from "./notesStore.ts";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isUnknownArray(value: unknown): value is unknown[] {
  return Array.isArray(value);
}

function asStr(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function isNoteVersionSource(value: unknown): value is NoteVersionSource {
  return value === "auto" || value === "manual" || value === "mcp" || value === "restore-backup";
}

function isNoteVersionSnapshot(value: unknown): value is NoteVersionSnapshot {
  return (
    isRecord(value) &&
    typeof value.id === "string" &&
    typeof value.noteId === "string" &&
    typeof value.ts === "number" &&
    isNoteVersionSource(value.source) &&
    typeof value.title === "string" &&
    Array.isArray(value.blocks) &&
    typeof value.chars === "number" &&
    typeof value.blockCount === "number" &&
    typeof value.contentHash === "string"
  );
}

function isNoteBlockLike(value: unknown): value is NoteBlockLike {
  return isRecord(value);
}

function inlineTextOf(content: unknown): string {
  if (typeof content === "string") return content;
  if (!isUnknownArray(content)) return "";
  return content
    .map((item) => {
      if (!isRecord(item)) return "";
      if (item.type === "inlineMath" && isRecord(item.props) && typeof item.props.latex === "string") {
        return item.props.latex;
      }
      if (typeof item.text === "string") return item.text;
      if (Array.isArray(item.content)) return inlineTextOf(item.content);
      return "";
    })
    .join("");
}

function summarizeBlocks(blocks: readonly NoteBlockLike[]): { plainText: string; blocks: number; chars: number } {
  const lines: string[] = [];
  let count = 0;
  const walk = (list: readonly NoteBlockLike[]) => {
    for (const b of list) {
      count += 1;
      if (b.type === "math" && typeof b.props?.latex === "string" && b.props.latex.trim()) {
        lines.push(b.props.latex.trim());
      } else if (b.type === "paperCard") {
        const s = [b.props?.title, b.props?.paperId, b.props?.userNote]
          .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
          .join(" ");
        if (s) lines.push(s);
      } else if (b.type === "mediaAsset") {
        const s = [b.props?.caption, b.props?.name]
          .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
          .join(" ");
        if (s) lines.push(s);
      } else if (b.type === "chatEmbed") {
        const s = (asStr(b.props?.customTitle) || asStr(b.props?.title)).trim();
        if (s) lines.push(s);
      } else if (b.type === "widget") {
        const s = asStr(b.props?.componentId).trim();
        if (s) lines.push(s);
      } else {
        const t = inlineTextOf(b.content).trim();
        if (t) lines.push(t);
      }
      if (Array.isArray(b.children) && b.children.length > 0) walk(b.children);
    }
  };
  walk(blocks);
  const plainText = lines.join("\n");
  return { plainText, blocks: count, chars: plainText.replace(/\s+/g, "").length };
}

export type NoteVersionSource = "auto" | "manual" | "mcp" | "restore-backup";

export interface NoteVersionSnapshot {
  id: string;
  noteId: string;
  ts: number;
  source: NoteVersionSource;
  label?: string;
  title: string;
  blocks: NoteBlockLike[];
  chars: number;
  blockCount: number;
  contentHash: string;
}

export interface LineDiffRow {
  kind: "same" | "add" | "del";
  text: string;
}

const LOCAL_HISTORY_PREFIX = "openresearch-notes-history:";
export const MAX_NOTE_HISTORY_VERSIONS = 80;
export const AUTO_SNAPSHOT_MIN_INTERVAL_MS = 2 * 60 * 1000;

const TRANSIENT_LAYOUT_KEYS = new Set(["heightPx", "widthPx", "collapsed", "sideMapOpen"]);

function stripTransientReplacer(key: string, value: unknown): unknown {
  return TRANSIENT_LAYOUT_KEYS.has(key) ? undefined : value;
}

interface CachedFingerprintBlock {
  id: string | undefined;
  type: string | undefined;
  propsRef: Record<string, unknown> | undefined;
  nonTransientProps: Array<[string, unknown]> | null;
  contentRef: unknown;
  contentTextSnapshot: Array<unknown> | null;
  childJsons: readonly string[];
  json: string;
}

const EMPTY_CHILD_JSONS: readonly string[] = [];
const fingerprintBlockCache = new WeakMap<NoteBlockLike, CachedFingerprintBlock>();
const fingerprintArrayCache = new WeakMap<
  readonly NoteBlockLike[],
  { title: string; blockJsons: readonly string[]; hash: string }
>();
let lastFingerprintMemo: { title: string; blockJsons: readonly string[]; hash: string } | null = null;

function snapshotNonTransientProps(props: Record<string, unknown> | undefined): Array<[string, unknown]> | null {
  if (!props || typeof props !== "object") return [];
  const out: Array<[string, unknown]> = [];
  for (const [k, v] of Object.entries(props)) {
    if (TRANSIENT_LAYOUT_KEYS.has(k)) continue;
    if (v !== null && typeof v === "object") return null;
    out.push([k, v]);
  }
  return out;
}

function sameNonTransientProps(
  prevRef: Record<string, unknown> | undefined,
  prev: Array<[string, unknown]> | null,
  nextProps: Record<string, unknown> | undefined,
): boolean {
  if (!prev) return false;
  if (!nextProps || typeof nextProps !== "object") return prev.length === 0;
  let count = 0;
  for (const k in nextProps) {
    if (!Object.prototype.hasOwnProperty.call(nextProps, k)) continue;
    if (TRANSIENT_LAYOUT_KEYS.has(k)) continue;
    const v = nextProps[k];
    if (v !== null && typeof v === "object") return false;
    if (prevRef === nextProps) {
      if (count >= prev.length || prev[count][0] !== k || !Object.is(prev[count][1], v)) return false;
    } else {
      if (count >= prev.length || prev[count][0] !== k || !Object.is(prev[count][1], v)) return false;
    }
    count += 1;
  }
  return count === prev.length;
}

function snapshotFingerprintContent(content: unknown): Array<unknown> | null {
  if (!isUnknownArray(content)) return null;
  const out: Array<unknown> = [];
  for (const item of content) {
    if (isRecord(item)) {
      if (item.props && typeof item.props === "object") return null;
      if ("content" in item && item.content !== undefined) return null;
      out.push(item, item.text, item.styles, item.href);
    } else {
      out.push(item);
    }
  }
  return out;
}

function sameFingerprintContent(
  prevRef: unknown,
  prevSnap: Array<unknown> | null,
  nextContent: unknown,
): boolean {
  if (typeof nextContent !== "object" || nextContent === null) {
    return Object.is(prevRef, nextContent);
  }
  if (prevRef !== nextContent || !isUnknownArray(nextContent) || !prevSnap) return false;
  let cursor = 0;
  for (const item of nextContent) {
    if (isRecord(item)) {
      if (item.props && typeof item.props === "object") return false;
      if ("content" in item && item.content !== undefined) return false;
      if (
        prevSnap[cursor] !== item ||
        prevSnap[cursor + 1] !== item.text ||
        prevSnap[cursor + 2] !== item.styles ||
        prevSnap[cursor + 3] !== item.href
      ) {
        return false;
      }
      cursor += 4;
    } else {
      if (prevSnap[cursor] !== item) return false;
      cursor += 1;
    }
  }
  return cursor === prevSnap.length;
}

function sameStringSeq(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function fingerprintBlockJson(block: NoteBlockLike): string {
  const childJsons =
    Array.isArray(block.children) && block.children.length > 0
      ? block.children.map(fingerprintBlockJson)
      : EMPTY_CHILD_JSONS;
  const hit = fingerprintBlockCache.get(block);
  if (
    hit &&
    hit.id === block.id &&
    hit.type === block.type &&
    (hit.childJsons === childJsons || sameStringSeq(hit.childJsons, childJsons)) &&
    sameNonTransientProps(hit.propsRef, hit.nonTransientProps, block.props) &&
    sameFingerprintContent(hit.contentRef, hit.contentTextSnapshot, block.content)
  ) {
    return hit.json;
  }

  const json = JSON.stringify(block, stripTransientReplacer);
  fingerprintBlockCache.set(block, {
    id: block.id,
    type: block.type,
    propsRef: block.props,
    nonTransientProps: snapshotNonTransientProps(block.props),
    contentRef: block.content,
    contentTextSnapshot: snapshotFingerprintContent(block.content),
    childJsons,
    json,
  });
  return json;
}

/** Lightweight deterministic FNV-1a fingerprint for note title + blocks (ignoring transient resize/collapse UI state). */
export function computeNoteContentFingerprint(title: string, blocks: readonly NoteBlockLike[]): string {
  const blockJsons = blocks.map(fingerprintBlockJson);
  const arrHit = fingerprintArrayCache.get(blocks);
  if (arrHit?.title === title && sameStringSeq(arrHit.blockJsons, blockJsons)) {
    return arrHit.hash;
  }
  if (
    lastFingerprintMemo?.title === title &&
    sameStringSeq(lastFingerprintMemo.blockJsons, blockJsons)
  ) {
    fingerprintArrayCache.set(blocks, lastFingerprintMemo);
    return lastFingerprintMemo.hash;
  }

  let h = 0x811c9dc5;
  let totalLen = 0;
  const feed = (chunk: string) => {
    totalLen += chunk.length;
    for (let i = 0; i < chunk.length; i += 1) {
      h ^= chunk.charCodeAt(i);
      h = Math.imul(h, 0x01000193);
    }
  };

  feed(title);
  feed("\0[");
  for (let i = 0; i < blockJsons.length; i += 1) {
    if (i > 0) feed(",");
    feed(blockJsons[i]);
  }
  feed("]");

  const hash = `${(h >>> 0).toString(16).padStart(8, "0")}_${totalLen}`;
  const memo = { title, blockJsons, hash };
  fingerprintArrayCache.set(blocks, memo);
  lastFingerprintMemo = memo;
  return hash;
}

/**
 * Prune version list to `maxVersions` while always protecting `manual` and `restore-backup` milestones
 * so automatic or external snapshots never roll off user-saved checkpoints.
 */
export function pruneNoteHistoryVersions(
  versions: readonly NoteVersionSnapshot[],
  maxVersions = MAX_NOTE_HISTORY_VERSIONS,
): NoteVersionSnapshot[] {
  if (versions.length <= maxVersions) return [...versions];
  const protectedIds = new Set<string>();
  for (const v of versions) {
    if (v.source === "manual" || v.source === "restore-backup") {
      protectedIds.add(v.id);
    }
    if (protectedIds.size >= Math.floor(maxVersions / 2)) break;
  }
  const kept: NoteVersionSnapshot[] = [];
  for (const v of versions) {
    if (kept.length < maxVersions - protectedIds.size || protectedIds.has(v.id)) {
      kept.push(v);
      protectedIds.delete(v.id);
    }
    if (kept.length >= maxVersions) break;
  }
  return kept;
}

export function shouldCaptureAutoSnapshot(
  latest: Pick<NoteVersionSnapshot, "ts" | "contentHash" | "chars" | "blockCount"> | null,
  next: { ts: number; contentHash: string; chars: number; blockCount: number; source: NoteVersionSource },
): boolean {
  if (!latest) return true;
  if (latest.contentHash === next.contentHash) return false;
  if (next.source !== "auto") return true;
  if (next.ts - latest.ts >= AUTO_SNAPSHOT_MIN_INTERVAL_MS) return true;
  if (Math.abs(next.chars - latest.chars) >= 120) return true;
  if (Math.abs(next.blockCount - latest.blockCount) >= 2) return true;
  return false;
}

/** Max cells of the LCS table for the changed middle part (after trimming the common prefix/suffix). */
const LINE_DIFF_MAX_CELLS = 160_000;

/**
 * Clean LCS line-level diff between an older snapshot's plain text and the current note's plain text.
 * The common prefix/suffix is trimmed first, so only the changed middle part goes through LCS; when
 * that middle part is still huge it falls back to a compact sequential diff to stay instantaneous.
 */
export function computeLineDiff(oldText: string, newText: string): LineDiffRow[] {
  const a = oldText ? oldText.split("\n") : [];
  const b = newText ? newText.split("\n") : [];
  if (a.length === 0 && b.length === 0) return [];

  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start += 1;
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA -= 1;
    endB -= 1;
  }

  const out: LineDiffRow[] = [];
  for (let k = 0; k < start; k += 1) out.push({ kind: "same", text: a[k] });
  const m = endA - start;
  const n = endB - start;

  if (m * n > LINE_DIFF_MAX_CELLS) {
    const maxLen = Math.max(m, n);
    for (let k = 0; k < maxLen; k += 1) {
      const x = start + k;
      if (k < m && k < n && a[x] === b[x]) {
        out.push({ kind: "same", text: a[x] });
      } else {
        if (k < m) out.push({ kind: "del", text: a[x] });
        if (k < n) out.push({ kind: "add", text: b[x] });
      }
    }
  } else if (m > 0 || n > 0) {
    // Intern lines into 32-bit integer IDs so the O(m*n) LCS inner loop compares integers instead of JS strings.
    const linePool = new Map<string, number>();
    let nextId = 1;
    const idsA = new Int32Array(m);
    const idsB = new Int32Array(n);
    for (let i = 0; i < m; i += 1) {
      const s = a[start + i];
      let id = linePool.get(s);
      if (id === undefined) {
        id = nextId++;
        linePool.set(s, id);
      }
      idsA[i] = id;
    }
    for (let j = 0; j < n; j += 1) {
      const s = b[start + j];
      let id = linePool.get(s);
      if (id === undefined) {
        id = nextId++;
        linePool.set(s, id);
      }
      idsB[j] = id;
    }

    const stride = n + 1;
    const dp = new Uint32Array((m + 1) * stride);
    for (let i = m - 1; i >= 0; i -= 1) {
      const rowOffset = i * stride;
      const nextRowOffset = (i + 1) * stride;
      const idA = idsA[i];
      for (let j = n - 1; j >= 0; j -= 1) {
        if (idA === idsB[j]) {
          dp[rowOffset + j] = dp[nextRowOffset + j + 1] + 1;
        } else {
          const down = dp[nextRowOffset + j];
          const right = dp[rowOffset + j + 1];
          dp[rowOffset + j] = down >= right ? down : right;
        }
      }
    }
    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (idsA[i] === idsB[j]) {
        out.push({ kind: "same", text: a[start + i] });
        i += 1;
        j += 1;
      } else if (dp[(i + 1) * stride + j] >= dp[i * stride + j + 1]) {
        out.push({ kind: "del", text: a[start + i] });
        i += 1;
      } else {
        out.push({ kind: "add", text: b[start + j] });
        j += 1;
      }
    }
    while (i < m) out.push({ kind: "del", text: a[start + i++] });
    while (j < n) out.push({ kind: "add", text: b[start + j++] });
  }

  for (let k = endA; k < a.length; k += 1) out.push({ kind: "same", text: a[k] });
  return out;
}

export function noteSnapshotPlainText(title: string, blocks: readonly NoteBlockLike[]): string {
  const body = summarizeBlocks(blocks).plainText;
  const cleanTitle = title.trim();
  return cleanTitle ? `# ${cleanTitle}\n${body}` : body;
}

function readLocalHistory(noteId: string): NoteVersionSnapshot[] {
  try {
    const raw = localStorage.getItem(`${LOCAL_HISTORY_PREFIX}${noteId}`);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return isUnknownArray(parsed) ? parsed.filter(isNoteVersionSnapshot) : [];
  } catch {
    return [];
  }
}

/** Max per-note UTF-16 chars mirrored in localStorage so history caches never starve primary note storage. */
const LOCAL_HISTORY_MAX_CHARS = 180_000;

export function evictLocalHistoryMirrors(exceptNoteId?: string): number {
  let evicted = 0;
  try {
    if (typeof localStorage === "undefined" || typeof localStorage.length !== "number" || typeof localStorage.key !== "function") {
      return 0;
    }
    const skipKey = exceptNoteId ? `${LOCAL_HISTORY_PREFIX}${exceptNoteId}` : null;
    const keys: string[] = [];
    for (let i = 0; i < localStorage.length; i += 1) {
      const k = localStorage.key(i);
      if (k?.startsWith(LOCAL_HISTORY_PREFIX) && k !== skipKey) {
        keys.push(k);
      }
    }
    for (const k of keys) {
      localStorage.removeItem(k);
      evicted += 1;
    }
  } catch {
    // Ignore restricted storage errors.
  }
  return evicted;
}

function writeLocalHistory(noteId: string, versions: readonly NoteVersionSnapshot[]): void {
  const key = `${LOCAL_HISTORY_PREFIX}${noteId}`;
  try {
    if (versions.length === 0) {
      localStorage.removeItem(key);
      return;
    }
    const pruned = pruneNoteHistoryVersions(versions, MAX_NOTE_HISTORY_VERSIONS).map((v) => ({
      ...v,
      blocks: Array.isArray(v.blocks) ? v.blocks.map(pruneBlockDefaults) : [],
    }));
    let candidate = pruned;
    let payload = JSON.stringify(candidate);
    while (payload.length > LOCAL_HISTORY_MAX_CHARS && candidate.length > 1) {
      candidate = pruneNoteHistoryVersions(candidate, Math.max(1, Math.floor(candidate.length / 2)));
      payload = JSON.stringify(candidate);
    }
    try {
      localStorage.setItem(key, payload);
      return;
    } catch {
      evictLocalHistoryMirrors(noteId);
    }
    while (candidate.length >= 1) {
      try {
        localStorage.setItem(key, JSON.stringify(candidate));
        return;
      } catch {
        if (candidate.length === 1) break;
        candidate = pruneNoteHistoryVersions(candidate, Math.max(1, Math.floor(candidate.length / 2)));
      }
    }
    try {
      localStorage.removeItem(key);
    } catch {
      // Ignore quota / restricted storage errors.
    }
  } catch {
    // Ignore quota errors
  }
}

export async function fetchNoteHistory(noteId: string): Promise<NoteVersionSnapshot[]> {
  try {
    const res = await fetch(`/__notes/history/${encodeURIComponent(noteId)}`, { cache: "no-store" });
    if (res.ok && (res.headers.get("content-type") ?? "").includes("application/json")) {
      const data: unknown = await res.json();
      if (isRecord(data) && isUnknownArray(data.versions)) {
        const versions = data.versions.filter(isNoteVersionSnapshot);
        writeLocalHistory(noteId, versions);
        return versions;
      }
    }
  } catch {
    // Fall back to localStorage
  }
  return readLocalHistory(noteId);
}

export async function createNoteVersionSnapshot(
  note: Pick<KnowledgeNote, "id" | "title" | "blocks">,
  opts: { source?: NoteVersionSource; label?: string } = {},
): Promise<NoteVersionSnapshot> {
  const source: NoteVersionSource = opts.source ?? "manual";
  const label = opts.label?.trim() || undefined;
  const stats = summarizeBlocks(note.blocks);
  const ts = Date.now();
  const clonedRaw: unknown = JSON.parse(JSON.stringify(note.blocks));
  const clonedBlocks = isUnknownArray(clonedRaw) ? clonedRaw.filter(isNoteBlockLike) : [];
  const localSnap: NoteVersionSnapshot = {
    id: `ver_${ts.toString(36)}_${Math.random().toString(36).slice(2, 6)}`,
    noteId: note.id,
    ts,
    source,
    label,
    title: note.title,
    blocks: clonedBlocks,
    chars: stats.chars,
    blockCount: stats.blocks,
    contentHash: computeNoteContentFingerprint(note.title, clonedBlocks),
  };

  try {
    const res = await fetch(`/__notes/history/${encodeURIComponent(note.id)}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        title: note.title,
        blocks: clonedBlocks,
        source,
        label,
      }),
    });
    if (res.ok && (res.headers.get("content-type") ?? "").includes("application/json")) {
      const data: unknown = await res.json();
      if (isRecord(data)) {
        if (isUnknownArray(data.versions)) {
          writeLocalHistory(note.id, data.versions.filter(isNoteVersionSnapshot));
        }
        if (isNoteVersionSnapshot(data.version)) return data.version;
      }
    }
  } catch {
    // Offline fallback below
  }

  const prev = readLocalHistory(note.id);
  writeLocalHistory(note.id, [localSnap, ...prev]);
  return localSnap;
}

export async function deleteNoteVersionSnapshot(noteId: string, versionId: string): Promise<NoteVersionSnapshot[]> {
  try {
    const res = await fetch(
      `/__notes/history/${encodeURIComponent(noteId)}/${encodeURIComponent(versionId)}`,
      { method: "DELETE" },
    );
    if (res.ok && (res.headers.get("content-type") ?? "").includes("application/json")) {
      const data: unknown = await res.json();
      if (isRecord(data) && isUnknownArray(data.versions)) {
        const versions = data.versions.filter(isNoteVersionSnapshot);
        writeLocalHistory(noteId, versions);
        return versions;
      }
    }
  } catch {
    // Offline fallback below
  }
  const next = readLocalHistory(noteId).filter((v) => v.id !== versionId);
  writeLocalHistory(noteId, next);
  return next;
}
