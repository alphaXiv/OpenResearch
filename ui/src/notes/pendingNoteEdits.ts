import { evictLocalHistoryMirrors } from "./noteHistoryStore.ts";
import {
  createQuotaFallbackBaseline,
  normalizeKnowledgeNote,
  serializeCompactNote,
  stripNoteDerivedCaches,
  type KnowledgeNote,
} from "./notesStore.ts";

type PendingNoteEdit = {
  baseline: KnowledgeNote | null;
  draft: KnowledgeNote;
  /** True when `baseline` was dropped to `null` only due to storage quota on an existing note. */
  existingNote?: boolean;
};
export type PendingNoteEdits = Map<string, PendingNoteEdit>;

interface StoredPendingEntry extends PendingNoteEdit {
  tabId: string | null;
  savedAt: number;
}

const STORAGE_KEY = "openresearch-pending-note-edits-v1";
const TAB_ID_KEY = "openresearch-pending-tab-id-v1";
/** How long another tab's `localStorage` entry is treated as owned by a live peer tab before crash adoption. */
export const LIVE_TAB_GRACE_MS = 15_000;

let inMemoryPendingFallback: { tabId: string; edits: PendingNoteEdit[] } | null = null;
let adoptedEntries = new Map<string, StoredPendingEntry>();
let adoptingTabId: string | null = null;
let closing = false;
let lastLocalStorageRef: Storage | undefined;
let lastWrittenTabId: string | null = null;
let lastWrittenLocalRaw: string | null = null;
let cachedOtherTabEntries: StoredPendingEntry[] = [];
let fallbackTabId: string | null = null;

function safeGetStorage(kind: "local" | "session"): Storage | undefined {
  try {
    return kind === "local"
      ? (typeof localStorage !== "undefined" ? localStorage : undefined)
      : (typeof sessionStorage !== "undefined" ? sessionStorage : undefined);
  } catch {
    return undefined;
  }
}

function generateTabId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `tab_${crypto.randomUUID().slice(0, 8)}`;
  }
  return `tab_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

function getCurrentTabId(session: Storage | undefined): string {
  if (session) {
    try {
      const existing = session.getItem(TAB_ID_KEY);
      if (existing) return existing;
      const created = generateTabId();
      session.setItem(TAB_ID_KEY, created);
      return created;
    } catch {
      // Fall through to in-memory tab id.
    }
  }
  fallbackTabId ??= generateTabId();
  return fallbackTabId;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isUnknownArray(value: unknown): value is unknown[] {
  return Array.isArray(value);
}

function parsePendingEntries(raw: string | null): StoredPendingEntry[] {
  if (!raw) return [];
  const data: unknown = JSON.parse(raw);
  if (!isUnknownArray(data)) throw new Error("Invalid pending note journal.");
  const out: StoredPendingEntry[] = [];
  for (const entry of data) {
    if (!isRecord(entry)) continue;
    const rec = entry;
    const draft = normalizeKnowledgeNote(rec.draft);
    const baseline = rec.baseline === null ? null : normalizeKnowledgeNote(rec.baseline);
    if (draft && (rec.baseline === null || baseline?.id === draft.id)) {
      const existingNote = rec.existing === true || rec.existingNote === true;
      const tabId = typeof rec.tabId === "string" && rec.tabId ? rec.tabId : null;
      const savedAt = typeof rec.savedAt === "number" && Number.isFinite(rec.savedAt) ? rec.savedAt : 0;
      out.push({
        draft,
        baseline,
        ...(existingNote ? { existingNote: true } : {}),
        tabId,
        savedAt,
      });
    }
  }
  return out;
}

function readStorageEntries(storage: Storage | undefined): StoredPendingEntry[] {
  if (!storage) return [];
  try {
    return parsePendingEntries(storage.getItem(STORAGE_KEY));
  } catch {
    return [];
  }
}

function isOwnedByOtherLiveTab(entry: StoredPendingEntry, myTabId: string, now: number): boolean {
  if (!entry.tabId || entry.tabId === myTabId) return false;
  return now - entry.savedAt < LIVE_TAB_GRACE_MS;
}

export function loadPendingNoteEdits(now = Date.now()): PendingNoteEdits {
  const edits: PendingNoteEdits = new Map();
  const session = safeGetStorage("session");
  const local = safeGetStorage("local");
  const myTabId = getCurrentTabId(session);

  const fromSession = readStorageEntries(session);
  const fromLocal = readStorageEntries(local);

  lastWrittenLocalRaw = null;
  adoptingTabId = myTabId;
  adoptedEntries = new Map();
  const candidates = new Map<string, StoredPendingEntry>();
  for (const entry of fromLocal) {
    if (isOwnedByOtherLiveTab(entry, myTabId, now)) continue;
    const prev = candidates.get(entry.draft.id);
    if (!prev || entry.savedAt >= prev.savedAt) candidates.set(entry.draft.id, entry);
  }
  const localCandidates = new Map(candidates);
  for (const entry of fromSession) {
    const prev = candidates.get(entry.draft.id);
    if (!prev || entry.savedAt > prev.savedAt ||
      (entry.savedAt === prev.savedAt && entry.draft.updatedAt >= prev.draft.updatedAt)) {
      candidates.set(entry.draft.id, entry);
    }
  }
  for (const [id, entry] of candidates) {
    if (entry.tabId === myTabId && inMemoryPendingFallback?.tabId === myTabId) continue;
    const localEntry = localCandidates.get(id);
    if (localEntry && localEntry.tabId !== myTabId && (entry === localEntry
      || serializeCompactNote(localEntry.draft) === serializeCompactNote(entry.draft))) {
      adoptedEntries.set(id, localEntry);
    }
    edits.set(id, {
      baseline: entry.baseline,
      draft: entry.draft,
      ...(entry.existingNote ? { existingNote: true } : {}),
    });
  }
  if (inMemoryPendingFallback?.tabId === myTabId) {
    for (const entry of inMemoryPendingFallback.edits) edits.set(entry.draft.id, entry);
  }
  return edits;
}

function serializeEntries(
  entries: readonly StoredPendingEntry[],
  mode: "full" | "stripped" | "draft-only",
): string {
  const parts = entries.map(({ baseline, draft, existingNote, tabId, savedAt }) => {
    const tabJson = tabId === null ? "null" : JSON.stringify(tabId);
    const metaSuffix = `,"tabId":${tabJson},"savedAt":${savedAt}`;
    if (mode === "full") {
      const baseJson = baseline ? serializeCompactNote(baseline) : "null";
      const ex = existingNote ? ',"existing":true' : "";
      return `{"baseline":${baseJson},"draft":${serializeCompactNote(draft)}${ex}${metaSuffix}}`;
    }
    if (mode === "stripped") {
      const baseJson = baseline ? serializeCompactNote(stripNoteDerivedCaches(baseline)) : "null";
      const ex = existingNote ? ',"existing":true' : "";
      return `{"baseline":${baseJson},"draft":${serializeCompactNote(stripNoteDerivedCaches(draft))}${ex}${metaSuffix}}`;
    }
    const isExisting = Boolean(baseline) || Boolean(existingNote);
    const ex = isExisting ? ',"existing":true' : "";
    return `{"baseline":null,"draft":${serializeCompactNote(stripNoteDerivedCaches(draft))}${ex}${metaSuffix}}`;
  });
  return `[${parts.join(",")}]`;
}

function writeWithQuotaFallback(
  storage: Storage | undefined,
  entries: readonly StoredPendingEntry[],
  evictHistoryOnQuota: boolean,
): string | null {
  if (!storage) return null;
  if (entries.length === 0) {
    try {
      storage.removeItem(STORAGE_KEY);
      return "";
    } catch {
      return null;
    }
  }
  const modes: Array<"full" | "stripped" | "draft-only"> = ["full", "stripped", "draft-only"];
  for (let i = 0; i < modes.length; i += 1) {
    const serialized = serializeEntries(entries, modes[i]);
    try {
      storage.setItem(STORAGE_KEY, serialized);
      return serialized;
    } catch {
      if (i === 0 && evictHistoryOnQuota) {
        evictLocalHistoryMirrors();
        try {
          storage.setItem(STORAGE_KEY, serialized);
          return serialized;
        } catch {
          // Continue to smaller representations.
        }
      }
    }
  }
  return null;
}

function readOtherTabLocalEntries(
  local: Storage,
  myTabId: string,
): StoredPendingEntry[] | null {
  try {
    const raw = local.getItem(STORAGE_KEY);
    if (!raw) {
      lastLocalStorageRef = local;
      lastWrittenTabId = myTabId;
      lastWrittenLocalRaw = null;
      cachedOtherTabEntries = [];
      return [];
    }
    if (local === lastLocalStorageRef && myTabId === lastWrittenTabId && raw === lastWrittenLocalRaw) {
      return cachedOtherTabEntries;
    }
    return parsePendingEntries(raw).filter((entry) => {
      if (entry.tabId === myTabId) return false;
      const adopted = adoptingTabId === myTabId ? adoptedEntries.get(entry.draft.id) : undefined;
      return !adopted || adopted.tabId !== entry.tabId || adopted.savedAt !== entry.savedAt
        || adopted.draft.updatedAt !== entry.draft.updatedAt
        || serializeCompactNote(adopted.draft) !== serializeCompactNote(entry.draft);
    });
  } catch {
    return null;
  }
}

/**
 * Releases this tab's `localStorage` entries as orphaned (`tabId: null`) on tab close (`pagehide`),
 * so the next tab that opens immediately adopts any unsynced drafts without waiting for `LIVE_TAB_GRACE_MS`.
 */
export function releasePendingNoteEditsForTab(): void {
  const session = safeGetStorage("session");
  const local = safeGetStorage("local");
  if (!local) return;
  const myTabId = getCurrentTabId(session);
  const all = readStorageEntries(local);
  if (!all.some((entry) => entry.tabId === myTabId)) return;
  const next = all.map((entry) =>
    entry.tabId === myTabId ? { ...entry, tabId: null } : entry,
  );
  const written = writeWithQuotaFallback(local, next, false);
  if (written !== null) {
    lastLocalStorageRef = local;
    lastWrittenTabId = null;
    lastWrittenLocalRaw = written || null;
    adoptingTabId = myTabId;
    for (const entry of all) {
      if (entry.tabId === myTabId) adoptedEntries.set(entry.draft.id, { ...entry, tabId: null });
    }
  }
}

if (typeof window !== "undefined") {
  window.addEventListener("pagehide", (event) => {
    closing = !event.persisted;
    if (closing) releasePendingNoteEditsForTab();
  });
  window.addEventListener("pageshow", () => { closing = false; });
}

export function storePendingNoteEdits(edits: PendingNoteEdits, now = Date.now()): void {
  const session = safeGetStorage("session");
  const local = safeGetStorage("local");
  const myTabId = getCurrentTabId(session);

  const currentEntries: StoredPendingEntry[] = Array.from(edits.values(), (edit) => ({
    ...edit,
    tabId: myTabId,
    savedAt: now,
  }));

  const sessionWritten = writeWithQuotaFallback(session, currentEntries, false);

  let localWritten: string | null = null;
  const others = local ? readOtherTabLocalEntries(local, myTabId) : null;
  if (local && others !== null) {
    localWritten = writeWithQuotaFallback(local, [...others, ...currentEntries], true);
    if (localWritten !== null) {
      lastLocalStorageRef = local;
      lastWrittenTabId = myTabId;
      lastWrittenLocalRaw = localWritten || null;
      cachedOtherTabEntries = others;
      adoptedEntries.clear();
    }
  }
  // Editors may flush their last keystroke after the journal's pagehide listener runs.
  if (closing && localWritten !== null) releasePendingNoteEditsForTab();
  inMemoryPendingFallback =
    sessionWritten !== null || localWritten !== null
      ? null
      : { tabId: myTabId, edits: Array.from(edits.values()) };
}

export function restorePendingNoteEdits(
  edits: PendingNoteEdits,
  baseline: readonly KnowledgeNote[],
  local: readonly KnowledgeNote[],
): { baseline: readonly KnowledgeNote[]; local: readonly KnowledgeNote[] } {
  if (edits.size === 0) return { baseline, local };
  return {
    baseline: [
      ...baseline.filter((note) => !edits.has(note.id)),
      ...Array.from(edits.values()).flatMap((edit) => {
        if (edit.baseline) return [edit.baseline];
        if (edit.existingNote) return [createQuotaFallbackBaseline(edit.draft)];
        return [];
      }),
    ],
    local: [
      ...local.filter((note) => !edits.has(note.id)),
      ...Array.from(edits.values(), (edit) => edit.draft),
    ],
  };
}
