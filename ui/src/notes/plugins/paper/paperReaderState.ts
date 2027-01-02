// Persistent per-paper reader state: highlights/annotations, reading progress,
// non-occluding selection popover geometry, and cross-pane page-jump events.
import { useCallback, useMemo, useSyncExternalStore } from "react";
import { formatPdfPageTag } from "./paperListModel.ts";

export type PaperHighlightColor = "amber" | "blue" | "green" | "pink";

export interface PaperHighlightTone {
  readonly id: PaperHighlightColor;
  readonly label: string;
  readonly swatchClass: string;
  readonly badgeClass: string;
  readonly cardClass: string;
}

export const PAPER_HIGHLIGHT_TONES: readonly PaperHighlightTone[] = [
  {
    id: "amber",
    label: "琥珀重点",
    swatchClass: "bg-accent-amber",
    badgeClass: "bg-accent-amber-subtle text-ink-amber",
    cardClass: "border-border-variant bg-accent-amber-subtle/60",
  },
  {
    id: "blue",
    label: "蓝色方法",
    swatchClass: "bg-accent-blue",
    badgeClass: "bg-accent-blue-subtle text-accent-blue-strong",
    cardClass: "border-accent-blue-border bg-accent-blue-subtle/55",
  },
  {
    id: "green",
    label: "绿色结论",
    swatchClass: "bg-accent-green",
    badgeClass: "bg-accent-green-subtle text-ink-green",
    cardClass: "border-accent-green-border bg-accent-green-subtle/55",
  },
  {
    id: "pink",
    label: "粉色存疑",
    swatchClass: "bg-accent-pink",
    badgeClass: "bg-accent-pink-subtle text-ink-red",
    cardClass: "border-accent-red-border bg-accent-pink-subtle/55",
  },
] as const;

export function getHighlightTone(color: PaperHighlightColor | undefined): PaperHighlightTone {
  return PAPER_HIGHLIGHT_TONES.find((tone) => tone.id === color) ?? PAPER_HIGHLIGHT_TONES[0];
}

export interface PaperAnnotation {
  id: string;
  paperKey: string;
  page: number;
  endPage?: number;
  quote: string;
  note: string;
  color: PaperHighlightColor;
  createdAt: number;
  updatedAt: number;
}

export interface PaperReadingProgress {
  page: number;
  totalPages: number;
  zoomPct: number;
  fitMode: "width" | "custom";
  updatedAt: number;
}

export interface PaperPageJumpDetail {
  paperKey: string;
  page: number;
  annotationId?: string;
  quote?: string;
}

const ANNOTATIONS_EVENT = "orx:paper-annotations-change";
const PROGRESS_EVENT = "orx:paper-progress-change";
const JUMP_EVENT = "orx:paper-page-jump";
const ANNOTATIONS_LIMIT = 200;

const memoryAnnotations = new Map<string, string>();
const memoryProgress = new Map<string, string>();

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isHighlightColor(value: unknown): value is PaperHighlightColor {
  return value === "amber" || value === "blue" || value === "green" || value === "pink";
}

export function paperAnnotationsStorageKey(paperKey: string): string {
  return `orx:paper-annotations:v1:${paperKey.trim()}`;
}

export function paperProgressStorageKey(paperKey: string): string {
  return `orx:paper-reading-progress:v1:${paperKey.trim()}`;
}

function readStorageRaw(key: string, fallback: Map<string, string>): string {
  if (!key) return "";
  if (typeof window !== "undefined") {
    try {
      return window.localStorage.getItem(key) ?? "";
    } catch {
      return fallback.get(key) ?? "";
    }
  }
  return fallback.get(key) ?? "";
}

function writeStorageRaw(key: string, value: string, fallback: Map<string, string>, eventName: string): void {
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(key, value);
      fallback.delete(key);
    } catch {
      fallback.set(key, value);
    }
    window.dispatchEvent(new CustomEvent(eventName, { detail: key }));
    return;
  }
  fallback.set(key, value);
}

function parseAnnotation(raw: unknown, fallbackPaperKey: string): PaperAnnotation | null {
  if (!isRecord(raw)) return null;
  if (typeof raw.id !== "string" || !raw.id.trim()) return null;
  const quote = typeof raw.quote === "string" ? raw.quote.trim() : "";
  const note = typeof raw.note === "string" ? raw.note.trim() : "";
  if (!quote && !note) return null;
  const pageRaw = Number(raw.page);
  const page = Number.isFinite(pageRaw) && pageRaw >= 1 ? Math.floor(pageRaw) : 1;
  const endRaw = raw.endPage !== undefined ? Number(raw.endPage) : Number.NaN;
  const endPage = Number.isFinite(endRaw) && Math.floor(endRaw) > page ? Math.floor(endRaw) : undefined;
  const createdAt = Number.isFinite(Number(raw.createdAt)) ? Number(raw.createdAt) : 0;
  const updatedAt = Number.isFinite(Number(raw.updatedAt)) ? Number(raw.updatedAt) : createdAt;
  return {
    id: raw.id,
    paperKey: typeof raw.paperKey === "string" && raw.paperKey ? raw.paperKey : fallbackPaperKey,
    page,
    ...(endPage !== undefined ? { endPage } : {}),
    quote,
    note,
    color: isHighlightColor(raw.color) ? raw.color : "amber",
    createdAt,
    updatedAt,
  };
}

export function parsePaperAnnotations(raw: string | null | undefined, paperKey: string): PaperAnnotation[] {
  if (!raw?.trim()) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const items: PaperAnnotation[] = [];
    for (const entry of parsed) {
      const item = parseAnnotation(entry, paperKey);
      if (item) items.push(item);
    }
    return items;
  } catch {
    return [];
  }
}

export function loadPaperAnnotations(paperKey: string): PaperAnnotation[] {
  const clean = paperKey.trim();
  if (!clean) return [];
  return parsePaperAnnotations(readStorageRaw(paperAnnotationsStorageKey(clean), memoryAnnotations), clean);
}

export function savePaperAnnotations(paperKey: string, items: readonly PaperAnnotation[]): void {
  const clean = paperKey.trim();
  if (!clean) return;
  const key = paperAnnotationsStorageKey(clean);
  writeStorageRaw(key, JSON.stringify(items.slice(0, ANNOTATIONS_LIMIT)), memoryAnnotations, ANNOTATIONS_EVENT);
}

function makeAnnotationId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `ann-${crypto.randomUUID().slice(0, 12)}`;
  }
  return `ann-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

export function addPaperAnnotation(
  paperKey: string,
  input: {
    page: number;
    endPage?: number;
    quote: string;
    note?: string;
    color?: PaperHighlightColor;
    now?: number;
    id?: string;
  },
): PaperAnnotation | null {
  const clean = paperKey.trim();
  const quote = input.quote.trim();
  const note = (input.note ?? "").trim();
  if (!clean || (!quote && !note)) return null;
  const page = Number.isFinite(input.page) && input.page >= 1 ? Math.floor(input.page) : 1;
  const endPage =
    input.endPage !== undefined && Number.isFinite(input.endPage) && Math.floor(input.endPage) > page
      ? Math.floor(input.endPage)
      : undefined;
  const now = input.now ?? Date.now();
  const color: PaperHighlightColor = input.color ?? "amber";
  const current = loadPaperAnnotations(clean);
  const existingIdx = current.findIndex(
    (entry) => entry.page === page && entry.quote === quote && entry.note === note && entry.color === color,
  );
  if (existingIdx >= 0) {
    return current[existingIdx];
  }
  const created: PaperAnnotation = {
    id: input.id ?? makeAnnotationId(),
    paperKey: clean,
    page,
    ...(endPage !== undefined ? { endPage } : {}),
    quote,
    note,
    color,
    createdAt: now,
    updatedAt: now,
  };
  savePaperAnnotations(clean, [created, ...current]);
  return created;
}

export function updatePaperAnnotation(
  paperKey: string,
  id: string,
  patch: Partial<Pick<PaperAnnotation, "note" | "color">>,
  now = Date.now(),
): PaperAnnotation[] {
  const clean = paperKey.trim();
  if (!clean) return [];
  const next = loadPaperAnnotations(clean).map((entry) =>
    entry.id === id
      ? {
          ...entry,
          ...(patch.note !== undefined ? { note: patch.note.trim() } : {}),
          ...(patch.color !== undefined ? { color: patch.color } : {}),
          updatedAt: now,
        }
      : entry,
  );
  savePaperAnnotations(clean, next);
  return next;
}

export function deletePaperAnnotation(paperKey: string, id: string): PaperAnnotation[] {
  const clean = paperKey.trim();
  if (!clean) return [];
  const next = loadPaperAnnotations(clean).filter((entry) => entry.id !== id);
  savePaperAnnotations(clean, next);
  return next;
}

export function parsePaperReadingProgress(raw: string | null | undefined): PaperReadingProgress | null {
  if (!raw?.trim()) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isRecord(parsed)) return null;
    const pageRaw = Number(parsed.page);
    if (!Number.isFinite(pageRaw) || pageRaw < 1) return null;
    const totalRaw = Number(parsed.totalPages);
    const totalPages = Number.isFinite(totalRaw) && totalRaw >= 0 ? Math.floor(totalRaw) : 0;
    const zoomRaw = Number(parsed.zoomPct);
    const zoomPct = Number.isFinite(zoomRaw) ? Math.min(250, Math.max(50, Math.round(zoomRaw))) : 100;
    const fitMode: "width" | "custom" = parsed.fitMode === "custom" ? "custom" : "width";
    const updatedAt = Number.isFinite(Number(parsed.updatedAt)) ? Number(parsed.updatedAt) : 0;
    return {
      page: totalPages > 0 ? Math.min(Math.floor(pageRaw), totalPages) : Math.floor(pageRaw),
      totalPages,
      zoomPct,
      fitMode,
      updatedAt,
    };
  } catch {
    return null;
  }
}

export function loadPaperReadingProgress(paperKey: string): PaperReadingProgress | null {
  const clean = paperKey.trim();
  if (!clean) return null;
  return parsePaperReadingProgress(readStorageRaw(paperProgressStorageKey(clean), memoryProgress));
}

export function savePaperReadingProgress(
  paperKey: string,
  input: {
    page: number;
    totalPages?: number;
    zoomPct?: number;
    fitMode?: "width" | "custom";
    updatedAt?: number;
  },
): PaperReadingProgress | null {
  const clean = paperKey.trim();
  if (!clean) return null;
  const prev = loadPaperReadingProgress(clean);
  const page = Number.isFinite(input.page) && input.page >= 1 ? Math.floor(input.page) : prev?.page ?? 1;
  const totalPages =
    input.totalPages !== undefined && Number.isFinite(input.totalPages) && input.totalPages >= 0
      ? Math.floor(input.totalPages)
      : prev?.totalPages ?? 0;
  const zoomPct =
    input.zoomPct !== undefined && Number.isFinite(input.zoomPct)
      ? Math.min(250, Math.max(50, Math.round(input.zoomPct)))
      : prev?.zoomPct ?? 100;
  const fitMode: "width" | "custom" = input.fitMode ?? prev?.fitMode ?? "width";
  const next: PaperReadingProgress = {
    page: totalPages > 0 ? Math.min(page, totalPages) : page,
    totalPages,
    zoomPct,
    fitMode,
    updatedAt: input.updatedAt ?? Date.now(),
  };
  writeStorageRaw(paperProgressStorageKey(clean), JSON.stringify(next), memoryProgress, PROGRESS_EVENT);
  return next;
}

export function readingProgressPercent(progress: PaperReadingProgress | null): number {
  if (!progress || progress.totalPages <= 0) return 0;
  return Math.min(100, Math.max(0, Math.round((progress.page / progress.totalPages) * 100)));
}

export function formatPaperAnnotationsMarkdown(
  annotations: readonly PaperAnnotation[],
  paperTitle?: string,
): string {
  if (annotations.length === 0) return "";
  const sorted = [...annotations].sort((a, b) => a.page - b.page || a.createdAt - b.createdAt);
  const lines: string[] = [];
  if (paperTitle?.trim()) {
    lines.push(`### 批注汇总 · ${paperTitle.trim()}`);
  }
  for (const ann of sorted) {
    const tag = formatPdfPageTag(ann.page, ann.endPage);
    if (ann.quote) {
      lines.push(`- ${tag} > ${ann.quote}`);
    }
    if (ann.note) {
      lines.push(ann.quote ? `  - 批注：${ann.note}` : `- ${tag} 批注：${ann.note}`);
    }
  }
  return lines.join("\n");
}

export function requestPaperPageJump(detail: PaperPageJumpDetail): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent<PaperPageJumpDetail>(JUMP_EVENT, { detail }));
}

export function subscribePaperPageJump(
  paperKey: string,
  handler: (detail: PaperPageJumpDetail) => void,
): () => void {
  const clean = paperKey.trim();
  if (!clean || typeof window === "undefined") return () => {};
  const onJump = (event: Event) => {
    if (!(event instanceof CustomEvent)) return;
    const raw: unknown = event.detail;
    if (!isRecord(raw) || raw.paperKey !== clean) return;
    const pageRaw = Number(raw.page);
    if (!Number.isFinite(pageRaw) || pageRaw < 1) return;
    handler({
      paperKey: clean,
      page: Math.floor(pageRaw),
      annotationId: typeof raw.annotationId === "string" ? raw.annotationId : undefined,
      quote: typeof raw.quote === "string" ? raw.quote : undefined,
    });
  };
  window.addEventListener(JUMP_EVENT, onJump);
  return () => window.removeEventListener(JUMP_EVENT, onJump);
}

export function usePaperAnnotations(paperKey: string): readonly PaperAnnotation[] {
  const clean = paperKey.trim();
  const storageKey = clean ? paperAnnotationsStorageKey(clean) : "";
  const getSnapshot = useCallback(
    () => (storageKey ? readStorageRaw(storageKey, memoryAnnotations) : ""),
    [storageKey],
  );
  const subscribe = useCallback(
    (notify: () => void) => {
      if (!storageKey || typeof window === "undefined") return () => {};
      const onStorage = (event: StorageEvent) => {
        if (event.key === storageKey || event.key === null) notify();
      };
      const onChange = (event: Event) => {
        if (event instanceof CustomEvent && event.detail === storageKey) notify();
      };
      window.addEventListener("storage", onStorage);
      window.addEventListener(ANNOTATIONS_EVENT, onChange);
      return () => {
        window.removeEventListener("storage", onStorage);
        window.removeEventListener(ANNOTATIONS_EVENT, onChange);
      };
    },
    [storageKey],
  );
  const raw = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return useMemo(() => (clean ? parsePaperAnnotations(raw, clean) : []), [clean, raw]);
}

export function usePaperReadingProgress(paperKey: string): PaperReadingProgress | null {
  const clean = paperKey.trim();
  const storageKey = clean ? paperProgressStorageKey(clean) : "";
  const getSnapshot = useCallback(
    () => (storageKey ? readStorageRaw(storageKey, memoryProgress) : ""),
    [storageKey],
  );
  const subscribe = useCallback(
    (notify: () => void) => {
      if (!storageKey || typeof window === "undefined") return () => {};
      const onStorage = (event: StorageEvent) => {
        if (event.key === storageKey || event.key === null) notify();
      };
      const onChange = (event: Event) => {
        if (event instanceof CustomEvent && event.detail === storageKey) notify();
      };
      window.addEventListener("storage", onStorage);
      window.addEventListener(PROGRESS_EVENT, onChange);
      return () => {
        window.removeEventListener("storage", onStorage);
        window.removeEventListener(PROGRESS_EVENT, onChange);
      };
    },
    [storageKey],
  );
  const raw = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  return useMemo(() => (clean ? parsePaperReadingProgress(raw) : null), [clean, raw]);
}

export interface NonOccludingPopoverInput {
  stageWidth: number;
  stageHeight: number;
  selectionLeft: number;
  selectionTop: number;
  selectionRight: number;
  selectionBottom: number;
  popoverWidth?: number;
  popoverHeight?: number;
  topSafeInset?: number;
  bottomSafeInset?: number;
  gap?: number;
}

export interface NonOccludingPopoverPosition {
  leftPx: number;
  topPx: number;
  placeBelow: boolean;
  overlapsSelection: boolean;
  collidesTopBar: boolean;
}

/**
 * Deterministic, non-occluding selection popover geometry inside a PDF reading stage.
 * Always prefers placing cleanly above the selected lines (`popoverBottom <= selectionTop - gap`)
 * and flips cleanly below (`popoverTop >= selectionBottom + gap`) near the top edge so the popover
 * never covers the selected lines or collides with the top PDF toolbar.
 */
export function computeNonOccludingSelectionPosition(
  input: NonOccludingPopoverInput,
): NonOccludingPopoverPosition {
  const {
    stageWidth,
    stageHeight,
    selectionLeft,
    selectionTop,
    selectionRight,
    selectionBottom,
    popoverWidth = 316,
    popoverHeight = 42,
    topSafeInset = 8,
    bottomSafeInset = 8,
    gap = 10,
  } = input;

  const selTop = Math.min(selectionTop, selectionBottom);
  const selBottom = Math.max(selectionTop, selectionBottom);
  const spaceAbove = selTop - topSafeInset - gap;
  const spaceBelow = stageHeight - bottomSafeInset - selBottom - gap;

  let placeBelow: boolean;
  let rawTop: number;
  if (spaceAbove >= popoverHeight) {
    placeBelow = false;
    rawTop = selTop - gap - popoverHeight;
  } else if (spaceBelow >= popoverHeight) {
    placeBelow = true;
    rawTop = selBottom + gap;
  } else if (spaceBelow >= spaceAbove) {
    placeBelow = true;
    rawTop = Math.max(topSafeInset, Math.min(selBottom + gap, stageHeight - bottomSafeInset - popoverHeight));
  } else {
    placeBelow = false;
    rawTop = Math.max(topSafeInset, selTop - gap - popoverHeight);
  }

  const topPx = Math.round(Math.max(topSafeInset, rawTop));
  const effectiveWidth = Math.min(popoverWidth, Math.max(0, stageWidth - 16));
  const halfWidth = effectiveWidth / 2;
  const minCenter = halfWidth + 8;
  const maxCenter = Math.max(minCenter, stageWidth - halfWidth - 8);
  const centerX = (selectionLeft + selectionRight) / 2;
  const leftPx = Math.round(Math.min(Math.max(centerX, minCenter), maxCenter));

  const popoverBottom = topPx + popoverHeight;
  const overlapsSelection = topPx < selBottom && popoverBottom > selTop;
  const collidesTopBar = topPx < topSafeInset;

  return {
    leftPx,
    topPx,
    placeBelow,
    overlapsSelection,
    collidesTopBar,
  };
}
