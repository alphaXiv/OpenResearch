import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  ExternalLink,
  FileText,
  Globe,
  Highlighter,
  Loader2,
  MessageSquarePlus,
  Minus,
  MoveHorizontal,
  NotebookPen,
  PanelRight,
  Plus,
  RefreshCw,
  Search,
  Sparkles,
  X,
} from "lucide-react";
import { MediaToolbarSlot, m, showAlert } from "../../host";
import { copyToClipboard } from "../../notesClipboard";
import { NotesSegmentedTabs } from "../../NotesUiPrimitives";
import { PaperAnnotationsPanel } from "./PaperAnnotationsPanel";
import {
  formatPdfPageTag,
  formatPdfSelectionQuote,
  normalizePdfSelectionText,
  paperPdfReaderMode,
  type PaperPdfReaderMode,
  type PaperPdfSelection,
} from "./paperListModel";
import {
  loadPdfPreviewModule,
  notePdfAssetUrl,
  normalizeCleanPaperId,
  paperAlphaXivPdfUrl,
  paperArxivHtmlUrl,
  paperDirectExportPdfUrl,
  paperPdfLocalUrl,
  prefetchPaperPdf,
} from "./paperPdfPrefetch";
import {
  PAPER_HIGHLIGHT_TONES,
  addPaperAnnotation,
  computeNonOccludingSelectionPosition,
  loadPaperReadingProgress,
  savePaperReadingProgress,
  subscribePaperPageJump,
  usePaperAnnotations,
  type PaperHighlightColor,
} from "./paperReaderState";

export {
  normalizeCleanPaperId,
  paperAlphaXivPdfUrl,
  paperArxivHtmlUrl,
  paperDirectExportPdfUrl,
  paperPdfLocalUrl,
  prefetchPaperPdf,
};

const LazyPdfPreview = lazy(loadPdfPreviewModule);

const MIN_ZOOM_PCT = 50;
const MAX_ZOOM_PCT = 250;
const ZOOM_STEP_PCT = 15;
const COMPACT_POPOVER_HEIGHT = 44;
const NOTE_POPOVER_HEIGHT = 122;

function closestPageNumber(node: Node | null): number | null {
  const el = node instanceof Element ? node : node?.parentElement ?? null;
  const parsed = Number(el?.closest("[data-page-number]")?.getAttribute("data-page-number"));
  return Number.isFinite(parsed) && parsed >= 1 ? Math.floor(parsed) : null;
}

export function detectCurrentPdfPageInStage(
  stage: HTMLElement | null,
): { page: number; totalPages: number } | null {
  if (!stage) return null;
  const pages = Array.from(stage.querySelectorAll<HTMLElement>(".page[data-page-number]"));
  if (pages.length === 0) return null;
  const scroller = stage.querySelector<HTMLElement>('[role="document"]') ?? stage;
  const sr = scroller.getBoundingClientRect();
  const probeY = sr.height > 0 ? sr.top + sr.height * 0.35 : scroller.scrollTop + 120;
  let bestPage = Number(pages[0].getAttribute("data-page-number")) || 1;
  let bestDist = Number.POSITIVE_INFINITY;
  for (const el of pages) {
    const num = Number(el.getAttribute("data-page-number"));
    if (!Number.isFinite(num) || num < 1) continue;
    const r = el.getBoundingClientRect();
    if (sr.height > 0 && r.height > 0) {
      if (probeY >= r.top && probeY <= r.bottom) {
        bestPage = Math.floor(num);
        break;
      }
      const d = probeY < r.top ? r.top - probeY : probeY - r.bottom;
      if (d < bestDist) {
        bestDist = d;
        bestPage = Math.floor(num);
      }
    } else if (probeY >= el.offsetTop && probeY <= el.offsetTop + (el.offsetHeight || 800)) {
      bestPage = Math.floor(num);
      break;
    }
  }
  return { page: bestPage, totalPages: pages.length };
}

export interface PdfStageSelectionSnapshot extends PaperPdfSelection {
  hasGeometry: boolean;
  leftPx: number;
  topPx: number;
  placeBelow: boolean;
  overlapsSelection: boolean;
  collidesTopBar: boolean;
  selectionRect?: {
    left: number;
    top: number;
    right: number;
    bottom: number;
    stageWidth: number;
    stageHeight: number;
  };
}

export function resolvePdfSelectionInStage(
  stage: HTMLElement | null,
  selection: Selection | null,
  fallbackPage = 1,
  popoverHeight = COMPACT_POPOVER_HEIGHT,
): PdfStageSelectionSnapshot | null {
  if (!stage || !selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (!stage.contains(range.commonAncestorContainer)) return null;
  const anc =
    range.commonAncestorContainer instanceof Element
      ? range.commonAncestorContainer
      : range.commonAncestorContainer.parentElement;
  if (anc?.closest("input, textarea, button, [data-pdf-selection-bar]")) return null;
  const text = normalizePdfSelectionText(selection.toString());
  if (text.length < 2) return null;

  const startPage = closestPageNumber(range.startContainer);
  const endPage = closestPageNumber(range.endContainer);
  const page = startPage ?? endPage ?? (fallbackPage >= 1 ? fallbackPage : 1);
  const resolvedEnd = endPage !== null && endPage > page ? endPage : undefined;

  const sr = stage.getBoundingClientRect();
  const rr = range.getBoundingClientRect();
  const hasGeometry = sr.width > 0 && sr.height > 0 && (rr.width > 0 || rr.height > 0);
  if (!hasGeometry) {
    return {
      text,
      page,
      ...(resolvedEnd ? { endPage: resolvedEnd } : {}),
      hasGeometry: false,
      leftPx: 12,
      topPx: 12,
      placeBelow: false,
      overlapsSelection: false,
      collidesTopBar: false,
    };
  }

  const relLeft = rr.left - sr.left;
  const relTop = rr.top - sr.top;
  const relRight = rr.right - sr.left;
  const relBottom = rr.bottom - sr.top;
  const placed = computeNonOccludingSelectionPosition({
    stageWidth: sr.width,
    stageHeight: sr.height,
    selectionLeft: relLeft,
    selectionTop: relTop,
    selectionRight: relRight,
    selectionBottom: relBottom,
    popoverWidth: 332,
    popoverHeight,
  });

  return {
    text,
    page,
    ...(resolvedEnd ? { endPage: resolvedEnd } : {}),
    hasGeometry: true,
    leftPx: placed.leftPx,
    topPx: placed.topPx,
    placeBelow: placed.placeBelow,
    overlapsSelection: placed.overlapsSelection,
    collidesTopBar: placed.collidesTopBar,
    selectionRect: {
      left: relLeft,
      top: relTop,
      right: relRight,
      bottom: relBottom,
      stageWidth: sr.width,
      stageHeight: sr.height,
    },
  };
}

function clickHiddenToolbarButton(host: HTMLElement | null, ariaLabel: string): boolean {
  if (!host) return false;
  const buttons = host.querySelectorAll<HTMLButtonElement>("button");
  for (const btn of buttons) {
    if (btn.getAttribute("aria-label") === ariaLabel) {
      btn.click();
      return true;
    }
  }
  return false;
}

function syncHiddenSearchInput(host: HTMLElement | null, query: string): void {
  if (!host) return;
  const input = host.querySelector<HTMLInputElement>('input[type="search"]');
  if (!input) return;
  const proto: unknown = Object.getPrototypeOf(input);
  const desc = proto && typeof proto === "object" ? Object.getOwnPropertyDescriptor(proto, "value") : undefined;
  const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
  if (typeof setter === "function") {
    Reflect.apply(setter, input, [query]);
  } else {
    input.value = query;
  }
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function stepHiddenSearch(host: HTMLElement | null, previous: boolean): void {
  if (!host) return;
  const input = host.querySelector<HTMLInputElement>('input[type="search"]');
  if (!input) return;
  input.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Enter", shiftKey: previous, bubbles: true, cancelable: true }),
  );
}

const PDF_READER_MODES = [
  { id: "local", icon: <FileText size={11} />, label: "本地极速 PDF" },
  { id: "alphaxiv", icon: <Highlighter size={11} />, label: "alphaXiv 批注" },
] as const;

export function FastPaperPdfViewer({
  paperId,
  pdfAssetUrl,
  title,
  hidden = false,
  className = "",
  style,
  readerMode,
  defaultReaderMode = "local",
  onReaderModeChange,
  onPageChange,
  onSelectionChange,
  onAskSelection,
  onExcerptSelection,
  onInsertAnnotationsMarkdown,
  askSelectionLabel = "选中提问",
  excerptSelectionLabel = "摘录进笔记",
  renderLocalPdf,
}: {
  paperId: string;
  pdfAssetUrl?: string;
  title: string;
  hidden?: boolean;
  className?: string;
  style?: React.CSSProperties;
  readerMode?: PaperPdfReaderMode;
  defaultReaderMode?: PaperPdfReaderMode;
  onReaderModeChange?: (mode: PaperPdfReaderMode) => void;
  onPageChange?: (page: number, totalPages: number) => void;
  onSelectionChange?: (selection: PaperPdfSelection | null) => void;
  onAskSelection?: (selection: PaperPdfSelection) => void;
  onExcerptSelection?: (selection: PaperPdfSelection) => void;
  onInsertAnnotationsMarkdown?: (markdown: string) => void;
  askSelectionLabel?: string;
  excerptSelectionLabel?: string;
  renderLocalPdf?: (props: { url: string; cleanId: string }) => React.ReactNode;
}) {
  const asset = notePdfAssetUrl(pdfAssetUrl);
  const cleanId = asset ? asset.slice(asset.lastIndexOf("/") + 1, -4) : normalizeCleanPaperId(paperId);
  const paperKey = asset || cleanId;

  const [hiddenToolbarEl, setHiddenToolbarEl] = useState<HTMLDivElement | null>(null);
  const [uncontrolledMode, setUncontrolledMode] = useState<PaperPdfReaderMode>(() =>
    paperPdfReaderMode(defaultReaderMode),
  );
  const activeMode = asset ? "local" : readerMode ? paperPdfReaderMode(readerMode) : uncontrolledMode;
  const [failedForId, setFailedForId] = useState<string | null>(null);
  const useFallbackIframe = Boolean(cleanId) && failedForId === cleanId;

  const [alphaXivOpenedForId, setAlphaXivOpenedForId] = useState<string | null>(() =>
    activeMode === "alphaxiv" && cleanId ? cleanId : null,
  );
  const [alphaXivNonce, setAlphaXivNonce] = useState(0);
  const [alphaXivLoading, setAlphaXivLoading] = useState(false);
  const [alphaXivTimedOut, setAlphaXivTimedOut] = useState(false);
  const alphaXivFrameRef = useRef<HTMLIFrameElement | null>(null);

  const pdfStageRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const noteInputRef = useRef<HTMLInputElement | null>(null);

  const initialProgress = useMemo(() => (paperKey ? loadPaperReadingProgress(paperKey) : null), [paperKey]);
  const [currentPage, setCurrentPage] = useState(() => initialProgress?.page ?? 1);
  const [totalPages, setTotalPages] = useState(() => initialProgress?.totalPages ?? 0);
  const [pageInput, setPageInput] = useState(() => String(initialProgress?.page ?? 1));
  const [zoomPct, setZoomPct] = useState(() => initialProgress?.zoomPct ?? 100);
  const [fitMode, setFitMode] = useState<"width" | "custom">(() => initialProgress?.fitMode ?? "width");
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchMatches, setSearchMatches] = useState<Array<{ page: number; el: HTMLElement }>>([]);
  const [searchIndex, setSearchIndex] = useState(0);
  const [companionOpen, setCompanionOpen] = useState(false);
  const [jumpedPage, setJumpedPage] = useState<number | null>(null);

  const [selectionSnap, setSelectionSnap] = useState<PdfStageSelectionSnapshot | null>(null);
  const [noteComposerOpen, setNoteComposerOpen] = useState(false);
  const [noteDraft, setNoteDraft] = useState("");
  const [noteColor, setNoteColor] = useState<PaperHighlightColor>("amber");

  const annotations = usePaperAnnotations(paperKey);
  const restoredForKeyRef = useRef<string>("");
  const userNavigatedRef = useRef(false);
  const jumpFlashTimerRef = useRef<number | null>(null);

  const onPageChangeRef = useRef(onPageChange);
  onPageChangeRef.current = onPageChange;
  const onSelectionChangeRef = useRef(onSelectionChange);
  onSelectionChangeRef.current = onSelectionChange;

  useEffect(() => () => {
    if (jumpFlashTimerRef.current !== null) window.clearTimeout(jumpFlashTimerRef.current);
  }, []);

  const updateSelection = useCallback((next: PdfStageSelectionSnapshot | null) => {
    setSelectionSnap(next);
    if (!next) {
      setNoteComposerOpen(false);
      setNoteDraft("");
    }
    onSelectionChangeRef.current?.(
      next
        ? { text: next.text, page: next.page, ...(next.endPage ? { endPage: next.endPage } : {}) }
        : null,
    );
  }, []);

  const clearSelection = useCallback(
    (clearDom = false) => {
      if (clearDom && typeof window !== "undefined") window.getSelection()?.removeAllRanges();
      updateSelection(null);
    },
    [updateSelection],
  );

  const switchMode = useCallback(
    (next: PaperPdfReaderMode) => {
      if (!readerMode) setUncontrolledMode(next);
      if (next === "alphaxiv" && cleanId) setAlphaXivOpenedForId(cleanId);
      clearSelection(false);
      onReaderModeChange?.(next);
    },
    [cleanId, clearSelection, onReaderModeChange, readerMode],
  );

  const scrollToPdfPage = useCallback(
    (targetPage: number, quote?: string) => {
      const stage = pdfStageRef.current;
      let highestMounted = totalPages;
      if (stage) {
        for (const el of stage.querySelectorAll<HTMLElement>(".page[data-page-number]")) {
          const num = Number(el.getAttribute("data-page-number"));
          if (Number.isFinite(num) && num > highestMounted) highestMounted = Math.floor(num);
        }
      }
      const requested = Math.max(1, Math.floor(targetPage));
      const clamped = highestMounted > 0 ? Math.min(highestMounted, requested) : requested;
      const effectiveTotal = Math.max(highestMounted, clamped);
      userNavigatedRef.current = true;
      setCurrentPage(clamped);
      setTotalPages((prev) => (effectiveTotal > prev ? effectiveTotal : prev));
      setPageInput(String(clamped));
      setJumpedPage(clamped);
      if (jumpFlashTimerRef.current !== null) window.clearTimeout(jumpFlashTimerRef.current);
      jumpFlashTimerRef.current = window.setTimeout(() => setJumpedPage(null), 1600);
      if (paperKey) savePaperReadingProgress(paperKey, { page: clamped, totalPages: effectiveTotal, zoomPct, fitMode });
      onPageChangeRef.current?.(clamped, effectiveTotal);

      if (!stage) return;
      const pageEl = stage.querySelector<HTMLElement>(`.page[data-page-number="${clamped}"]`);
      if (pageEl) {
        if (typeof pageEl.scrollIntoView === "function") {
          pageEl.scrollIntoView({ behavior: "smooth", block: "start" });
        }
        const scroller = stage.querySelector<HTMLElement>('[role="document"]');
        if (scroller && pageEl.offsetTop > 0) {
          scroller.scrollTop = pageEl.offsetTop;
        }
        if (quote) {
          const needle = quote.slice(0, 40).toLowerCase();
          const spans = pageEl.querySelectorAll<HTMLElement>(".textLayer span");
          for (const span of spans) {
            span.removeAttribute("data-pdf-jump-hit");
            if (needle && (span.textContent || "").toLowerCase().includes(needle)) {
              span.setAttribute("data-pdf-jump-hit", "true");
              if (typeof span.scrollIntoView === "function") {
                span.scrollIntoView({ behavior: "smooth", block: "center" });
              }
              break;
            }
          }
        }
      }
    },
    [fitMode, paperKey, totalPages, zoomPct],
  );

  // Restore saved progress when switching papers.
  useEffect(() => {
    const saved = paperKey ? loadPaperReadingProgress(paperKey) : null;
    const restoredPage = saved?.page ?? 1;
    restoredForKeyRef.current = "";
    userNavigatedRef.current = false;
    setCurrentPage(restoredPage);
    setTotalPages(saved?.totalPages ?? 0);
    setPageInput(String(restoredPage));
    setZoomPct(saved?.zoomPct ?? 100);
    setFitMode(saved?.fitMode ?? "width");
    setSearchQuery("");
    setSearchMatches([]);
    setSearchIndex(0);
    setAlphaXivTimedOut(false);
    updateSelection(null);
  }, [paperKey, updateSelection]);

  useEffect(() => {
    setPageInput(String(currentPage));
  }, [currentPage]);

  useEffect(() => {
    if (!hidden && activeMode === "alphaxiv" && cleanId && alphaXivOpenedForId !== cleanId) {
      setAlphaXivOpenedForId(cleanId);
    }
  }, [activeMode, alphaXivOpenedForId, cleanId, hidden]);

  useEffect(() => {
    if (hidden) updateSelection(null);
  }, [hidden, updateSelection]);

  useEffect(() => {
    if (!noteComposerOpen) return undefined;
    const raf = window.requestAnimationFrame(() => noteInputRef.current?.focus());
    return () => window.cancelAnimationFrame(raf);
  }, [noteComposerOpen]);

  useEffect(() => {
    if (!searchOpen) return undefined;
    const raf = window.requestAnimationFrame(() => searchInputRef.current?.focus());
    return () => window.cancelAnimationFrame(raf);
  }, [searchOpen]);

  // Listen for cross-component page-jump requests (e.g. from PaperReaderSidebar annotations).
  useEffect(() => {
    if (!paperKey) return undefined;
    return subscribePaperPageJump(paperKey, (detail) => {
      if (activeMode !== "local") switchMode("local");
      scrollToPdfPage(detail.page, detail.quote);
    });
  }, [activeMode, paperKey, scrollToPdfPage, switchMode]);

  const alphaXivPdfUrl = !asset && cleanId ? paperAlphaXivPdfUrl(cleanId) : "";
  const alphaXivKeepAlive = Boolean(alphaXivPdfUrl) && alphaXivOpenedForId === cleanId;

  useEffect(() => {
    if (!alphaXivKeepAlive || !alphaXivPdfUrl || !alphaXivFrameRef.current) return undefined;
    const frame = alphaXivFrameRef.current;
    let cancelled = false;
    setAlphaXivLoading(true);
    setAlphaXivTimedOut(false);
    const onLoad = () => {
      window.clearTimeout(timer);
      if (!cancelled) {
        setAlphaXivLoading(false);
        setAlphaXivTimedOut(false);
      }
    };
    const timer = window.setTimeout(() => {
      if (!cancelled) {
        setAlphaXivLoading(false);
        setAlphaXivTimedOut(true);
      }
    }, 2800);
    frame.addEventListener("load", onLoad);
    frame.dataset.paperId = cleanId;
    if (frame.getAttribute("src") !== alphaXivPdfUrl) frame.src = alphaXivPdfUrl;
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      frame.removeEventListener("load", onLoad);
    };
  }, [alphaXivKeepAlive, alphaXivNonce, alphaXivPdfUrl, cleanId]);

  // Track current PDF page on scroll and page mount + auto-restore saved reading progress once.
  useEffect(() => {
    if (hidden || activeMode !== "local" || useFallbackIframe || !cleanId || !pdfStageRef.current) {
      return undefined;
    }
    const stage = pdfStageRef.current;
    let rafId: number | null = null;
    const syncPage = () => {
      rafId = null;
      const detected = detectCurrentPdfPageInStage(stage);
      if (!detected) return;
      if (paperKey && restoredForKeyRef.current !== paperKey) {
        restoredForKeyRef.current = paperKey;
        const saved = loadPaperReadingProgress(paperKey);
        if (saved && saved.page > 1 && !userNavigatedRef.current) {
          const savedEl = stage.querySelector<HTMLElement>(`.page[data-page-number="${saved.page}"]`);
          if (savedEl) {
            if (typeof savedEl.scrollIntoView === "function") savedEl.scrollIntoView({ block: "start" });
            setCurrentPage(saved.page);
            setTotalPages(detected.totalPages);
            savePaperReadingProgress(paperKey, { page: saved.page, totalPages: detected.totalPages });
            onPageChangeRef.current?.(saved.page, detected.totalPages);
            return;
          }
        }
      }
      setCurrentPage((prev) => (prev === detected.page ? prev : detected.page));
      setTotalPages((prev) => (prev === detected.totalPages ? prev : detected.totalPages));
      if (paperKey) {
        savePaperReadingProgress(paperKey, { page: detected.page, totalPages: detected.totalPages });
      }
      onPageChangeRef.current?.(detected.page, detected.totalPages);
    };
    const schedule = () => {
      if (rafId === null) rafId = window.requestAnimationFrame(syncPage);
    };
    stage.addEventListener("scroll", schedule, { capture: true, passive: true });
    const observer = typeof MutationObserver !== "undefined" ? new MutationObserver(schedule) : null;
    observer?.observe(stage, { childList: true, subtree: true });
    schedule();
    return () => {
      stage.removeEventListener("scroll", schedule, { capture: true });
      observer?.disconnect();
      if (rafId !== null) window.cancelAnimationFrame(rafId);
    };
  }, [activeMode, cleanId, hidden, paperKey, useFallbackIframe]);

  useEffect(() => {
    if (!selectionSnap || typeof document === "undefined") return undefined;
    const onSel = () => {
      if (noteComposerOpen) return;
      const s = window.getSelection();
      if (!s || s.isCollapsed) updateSelection(null);
    };
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") clearSelection(false);
    };
    document.addEventListener("selectionchange", onSel);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("selectionchange", onSel);
      window.removeEventListener("keydown", onKey);
    };
  }, [clearSelection, noteComposerOpen, selectionSnap, updateSelection]);

  // Run lightweight DOM keyword search + mirror into PDF.js find controller.
  useEffect(() => {
    syncHiddenSearchInput(hiddenToolbarEl, searchQuery);
    const stage = pdfStageRef.current;
    if (!stage) return;
    const prevHits = stage.querySelectorAll<HTMLElement>("[data-pdf-search-hit]");
    for (const el of prevHits) el.removeAttribute("data-pdf-search-hit");
    const needle = searchQuery.trim().toLowerCase();
    if (!needle) {
      setSearchMatches([]);
      setSearchIndex(0);
      return;
    }
    const found: Array<{ page: number; el: HTMLElement }> = [];
    const spans = stage.querySelectorAll<HTMLElement>(".textLayer span");
    for (const span of spans) {
      if ((span.textContent || "").toLowerCase().includes(needle)) {
        const page = closestPageNumber(span) ?? 1;
        span.setAttribute("data-pdf-search-hit", "match");
        found.push({ page, el: span });
      }
    }
    setSearchMatches(found);
    setSearchIndex(0);
    if (found.length > 0) {
      found[0].el.setAttribute("data-pdf-search-hit", "active");
      scrollToPdfPage(found[0].page);
    }
  }, [hiddenToolbarEl, scrollToPdfPage, searchQuery]);

  const stepSearchMatch = useCallback(
    (delta: 1 | -1) => {
      stepHiddenSearch(hiddenToolbarEl, delta < 0);
      if (searchMatches.length === 0) return;
      const nextIdx = (searchIndex + delta + searchMatches.length) % searchMatches.length;
      for (let i = 0; i < searchMatches.length; i += 1) {
        searchMatches[i].el.setAttribute("data-pdf-search-hit", i === nextIdx ? "active" : "match");
      }
      setSearchIndex(nextIdx);
      const target = searchMatches[nextIdx];
      scrollToPdfPage(target.page);
      if (typeof target.el.scrollIntoView === "function") {
        target.el.scrollIntoView({ behavior: "smooth", block: "center" });
      }
    },
    [hiddenToolbarEl, scrollToPdfPage, searchIndex, searchMatches],
  );

  const applyZoom = useCallback(
    (nextZoom: number, mode: "width" | "custom") => {
      const clamped = Math.min(MAX_ZOOM_PCT, Math.max(MIN_ZOOM_PCT, Math.round(nextZoom)));
      setZoomPct(clamped);
      setFitMode(mode);
      if (paperKey) savePaperReadingProgress(paperKey, { page: currentPage, totalPages, zoomPct: clamped, fitMode: mode });
    },
    [currentPage, paperKey, totalPages],
  );

  const handleZoomOut = () => {
    clickHiddenToolbarButton(hiddenToolbarEl, m.image_zoom_out());
    applyZoom(zoomPct - ZOOM_STEP_PCT, "custom");
  };

  const handleZoomIn = () => {
    clickHiddenToolbarButton(hiddenToolbarEl, m.image_zoom_in());
    applyZoom(zoomPct + ZOOM_STEP_PCT, "custom");
  };

  const handleFitWidth = () => {
    clickHiddenToolbarButton(hiddenToolbarEl, m.pdf_preview_fit_width());
    applyZoom(100, "width");
  };

  const handleResetZoom = () => {
    clickHiddenToolbarButton(hiddenToolbarEl, m.pdf_preview_fit_width());
    applyZoom(100, "custom");
  };

  const captureSelection = useCallback(() => {
    if (typeof window === "undefined" || activeMode !== "local" || hidden) return;
    const stage = pdfStageRef.current;
    const d = detectCurrentPdfPageInStage(stage);
    if (d) {
      setCurrentPage(d.page);
      setTotalPages(d.totalPages);
      if (paperKey) savePaperReadingProgress(paperKey, { page: d.page, totalPages: d.totalPages });
      onPageChangeRef.current?.(d.page, d.totalPages);
    }
    updateSelection(
      resolvePdfSelectionInStage(
        stage,
        window.getSelection(),
        d?.page ?? currentPage,
        COMPACT_POPOVER_HEIGHT,
      ),
    );
  }, [activeMode, currentPage, hidden, paperKey, updateSelection]);

  const activePopoverPos = useMemo(() => {
    if (!selectionSnap) return null;
    if (!selectionSnap.hasGeometry || !selectionSnap.selectionRect) {
      return {
        leftPx: selectionSnap.leftPx,
        topPx: selectionSnap.topPx,
        placeBelow: selectionSnap.placeBelow,
        overlapsSelection: selectionSnap.overlapsSelection,
        collidesTopBar: selectionSnap.collidesTopBar,
      };
    }
    const { left, top, right, bottom, stageWidth, stageHeight } = selectionSnap.selectionRect;
    return computeNonOccludingSelectionPosition({
      stageWidth,
      stageHeight,
      selectionLeft: left,
      selectionTop: top,
      selectionRight: right,
      selectionBottom: bottom,
      popoverWidth: 332,
      popoverHeight: noteComposerOpen ? NOTE_POPOVER_HEIGHT : COMPACT_POPOVER_HEIGHT,
    });
  }, [noteComposerOpen, selectionSnap]);

  const saveHighlight = useCallback(
    (color: PaperHighlightColor, note = "") => {
      if (!selectionSnap || !paperKey) return;
      const saved = addPaperAnnotation(paperKey, {
        page: selectionSnap.page,
        endPage: selectionSnap.endPage,
        quote: selectionSnap.text,
        note,
        color,
      });
      if (!saved) return;
      const tag = formatPdfPageTag(saved.page, saved.endPage);
      showAlert(note.trim() ? `已保存 ${tag} 批注` : `已高亮保存 ${tag}`, "success");
      clearSelection(true);
    },
    [clearSelection, paperKey, selectionSnap],
  );

  if (!cleanId) {
    return (
      <div
        hidden={hidden}
        style={style}
        className={`${hidden ? "hidden" : "flex"} items-center justify-center p-6 text-center text-xs text-muted ${className}`}
      >
        未识别到标准 arXiv 编号，无法加载 PDF
      </div>
    );
  }

  const localPdfUrl = asset || paperPdfLocalUrl(cleanId);
  const fallbackPdfUrl = asset || paperDirectExportPdfUrl(cleanId);
  const htmlFastUrl = asset ? "" : paperArxivHtmlUrl(cleanId);
  const selectionPayload: PaperPdfSelection | null = selectionSnap
    ? {
        text: selectionSnap.text,
        page: selectionSnap.page,
        ...(selectionSnap.endPage ? { endPage: selectionSnap.endPage } : {}),
      }
    : null;

  return (
    <div
      hidden={hidden}
      style={style}
      data-fast-paper-pdf={cleanId}
      data-paper-pdf-reader-mode={activeMode}
      onKeyDown={(e) => {
        if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f" && activeMode === "local") {
          e.preventDefault();
          e.stopPropagation();
          setSearchOpen(true);
          window.requestAnimationFrame(() => searchInputRef.current?.select());
        }
      }}
      className={`${hidden ? "hidden" : "flex"} @container/pdf min-h-0 flex-col overflow-hidden bg-surface/25 ${className}`}
    >
      {/* Hidden host for PdfPreview's native portaled controls so our visible toolbar stays crisp and uncluttered */}
      <div ref={setHiddenToolbarEl} className="hidden" aria-hidden="true" />

      {/* Clean, responsive PDF toolbar */}
      <div
        data-pdf-toolbar
        className="flex min-h-9 shrink-0 flex-wrap items-center justify-between gap-1.5 border-b border-border-variant/70 bg-background/95 px-2.5 py-1 text-xs"
      >
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          {!asset && (
            <NotesSegmentedTabs<PaperPdfReaderMode>
              size="xs"
              value={activeMode}
              onChange={switchMode}
              items={PDF_READER_MODES}
            />
          )}

          {activeMode === "local" ? (
            <>
              {/* Zoom group: - / 100% / + / 适宽 */}
              <div
                role="group"
                aria-label="缩放控制"
                className="inline-flex h-6 shrink-0 items-center rounded-md border border-border-variant bg-surface/50 p-0.5"
              >
                <button
                  type="button"
                  data-pdf-zoom-out
                  aria-label="缩小"
                  title="缩小"
                  onClick={handleZoomOut}
                  className="grid size-5 cursor-pointer place-items-center rounded text-subtext hover:bg-background hover:text-text"
                >
                  <Minus size={11} />
                </button>
                <button
                  type="button"
                  data-pdf-zoom-pct
                  aria-label="重置缩放为 100%"
                  title="点击重置为 100%"
                  onClick={handleResetZoom}
                  className="min-w-10 cursor-pointer rounded px-1 font-mono text-2xs tabular-nums text-text hover:bg-background"
                >
                  {zoomPct}%
                </button>
                <button
                  type="button"
                  data-pdf-zoom-in
                  aria-label="放大"
                  title="放大"
                  onClick={handleZoomIn}
                  className="grid size-5 cursor-pointer place-items-center rounded text-subtext hover:bg-background hover:text-text"
                >
                  <Plus size={11} />
                </button>
                <span aria-hidden="true" className="mx-0.5 h-3 w-px bg-border-variant" />
                <button
                  type="button"
                  data-pdf-fit-width
                  aria-pressed={fitMode === "width"}
                  aria-label="适合宽度"
                  title="适合阅读区宽度"
                  onClick={handleFitWidth}
                  className={`inline-flex h-5 cursor-pointer items-center gap-0.5 rounded px-1.5 text-2xs ${
                    fitMode === "width" ? "bg-background font-medium text-text shadow-2xs" : "text-subtext hover:text-text"
                  }`}
                >
                  <MoveHorizontal size={10.5} />
                  <span className="hidden @min-[420px]/pdf:inline">适宽</span>
                </button>
              </div>

              {/* Page jump: 页码 / 总页数 */}
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  const parsed = Number(pageInput);
                  if (Number.isFinite(parsed) && parsed >= 1) scrollToPdfPage(parsed);
                  else setPageInput(String(currentPage));
                }}
                data-pdf-current-page={currentPage}
                className="inline-flex h-6 shrink-0 items-center gap-1 rounded-md border border-border-variant bg-surface/50 px-1.5 font-mono text-2xs tabular-nums text-subtext"
              >
                <input
                  type="text"
                  inputMode="numeric"
                  aria-label="跳转页码"
                  data-pdf-page-input
                  value={pageInput}
                  onChange={(e) => setPageInput(e.currentTarget.value.replace(/[^\d]/g, ""))}
                  onBlur={() => {
                    const parsed = Number(pageInput);
                    if (Number.isFinite(parsed) && parsed >= 1 && parsed !== currentPage) scrollToPdfPage(parsed);
                    else setPageInput(String(currentPage));
                  }}
                  className="orx-ghost-input w-7 text-center font-mono text-2xs text-text"
                />
                <span className="text-muted">/</span>
                <span data-pdf-total-pages>{totalPages > 0 ? totalPages : "-"}</span>
              </form>

              {/* Collapsible in-document search toggle */}
              <button
                type="button"
                data-pdf-search-toggle
                aria-expanded={searchOpen}
                aria-label="文内搜索"
                title="文内关键词搜索 (Ctrl/Cmd+F)"
                onClick={() => setSearchOpen((v) => !v)}
                className={`inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border px-1.5 text-2xs transition-colors ${
                  searchOpen
                    ? "border-border bg-surface font-medium text-text"
                    : "border-border-variant bg-surface/50 text-subtext hover:border-border hover:text-text"
                }`}
              >
                <Search size={11} />
                <span className="hidden @min-[520px]/pdf:inline">搜索</span>
              </button>

              {/* Non-duplicating companion annotations drawer toggle */}
              <button
                type="button"
                data-pdf-annotations-toggle
                aria-expanded={companionOpen}
                aria-label="批注汇总与进度"
                title="打开/收起批注汇总（绝不重复打开第二份 PDF）"
                onClick={() => setCompanionOpen((v) => !v)}
                className={`inline-flex h-6 cursor-pointer items-center gap-1 rounded-md border px-1.5 text-2xs transition-colors ${
                  companionOpen
                    ? "border-accent-blue-border bg-accent-blue-subtle font-medium text-accent-blue-strong"
                    : "border-border-variant bg-surface/50 text-subtext hover:border-border hover:text-text"
                }`}
              >
                <PanelRight size={11} />
                <span className="hidden @min-[480px]/pdf:inline">批注</span>
                {annotations.length > 0 && (
                  <span data-pdf-annotations-count className="font-mono text-2xs tabular-nums">
                    {annotations.length}
                  </span>
                )}
              </button>
            </>
          ) : (
            <span className="min-w-0 truncate text-2xs text-muted">
              支持在线高亮批注与助手同步
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1 text-subtext">
          {activeMode === "alphaxiv" && (
            <button
              type="button"
              data-paper-alphaxiv-pdf-reload
              aria-label="重新加载 alphaXiv 阅读器"
              onClick={() => {
                setAlphaXivLoading(true);
                setAlphaXivTimedOut(false);
                setAlphaXivNonce((n) => n + 1);
              }}
              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded border border-border-variant bg-surface/60 px-1.5 text-2xs text-subtext hover:border-border hover:text-text"
            >
              <RefreshCw size={10.5} className={alphaXivLoading ? "motion-safe:animate-spin" : undefined} />
              <span>刷新</span>
            </button>
          )}
          {alphaXivPdfUrl && (
            <a
              href={alphaXivPdfUrl}
              target="_blank"
              rel="noopener noreferrer"
              data-paper-alphaxiv-pdf-external
              aria-label="在 alphaXiv 阅读器打开 (/pdf)"
              title="在 alphaXiv 阅读器打开 (/pdf)，已登录浏览器用户可直接使用官方 PDF 批注与助手同步"
              className="inline-flex h-6 items-center gap-1 rounded border border-accent-blue-border bg-accent-blue-subtle/60 px-2 text-2xs font-medium text-accent-blue-strong no-underline hover:bg-accent-blue-subtle"
            >
              <Highlighter size={10.5} />
              <span>在 alphaXiv 阅读器打开 (/pdf)</span>
            </a>
          )}
          {activeMode === "local" && htmlFastUrl && (
            <a
              href={htmlFastUrl}
              target="_blank"
              rel="noopener noreferrer"
              title="打开 arXiv HTML 版"
              className="hidden h-6 items-center gap-1 rounded border border-border-variant bg-surface/60 px-1.5 text-2xs text-subtext no-underline hover:border-border hover:text-text @min-[680px]/pdf:inline-flex"
            >
              <Globe size={10.5} />
              <span>HTML</span>
            </a>
          )}
          <a
            href={fallbackPdfUrl}
            target="_blank"
            rel="noopener noreferrer"
            title="新标签页打开原 PDF"
            className="inline-flex h-6 items-center gap-1 rounded px-1.5 text-2xs text-subtext no-underline hover:bg-surface hover:text-text"
          >
            <ExternalLink size={10.5} />
            <span className="hidden @min-[560px]/pdf:inline">原 PDF</span>
          </a>
        </div>
      </div>

      {/* Collapsible in-document keyword search bar */}
      {activeMode === "local" && searchOpen && (
        <div
          data-pdf-search-bar
          className="flex shrink-0 items-center gap-1.5 border-b border-border-variant/70 bg-surface/40 px-2.5 py-1 text-xs"
        >
          <Search size={12} className="shrink-0 text-muted" />
          <input
            ref={searchInputRef}
            type="search"
            aria-label="在文档中搜索关键词"
            data-pdf-search-input
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                e.preventDefault();
                stepSearchMatch(e.shiftKey ? -1 : 1);
              } else if (e.key === "Escape") {
                e.preventDefault();
                setSearchOpen(false);
                setSearchQuery("");
              }
            }}
            placeholder="输入文内搜索关键词… (Enter 下一个 · Shift+Enter 上一个)"
            className="orx-ghost-input h-6 min-w-0 flex-1 text-xs text-text placeholder:text-muted"
          />
          {searchQuery.trim() && (
            <span data-pdf-search-count className="shrink-0 font-mono text-2xs tabular-nums text-subtext">
              {searchMatches.length > 0 ? `${searchIndex + 1} / ${searchMatches.length}` : "0 匹配"}
            </span>
          )}
          <button
            type="button"
            aria-label="上一个匹配"
            disabled={searchMatches.length === 0}
            onClick={() => stepSearchMatch(-1)}
            className="grid size-6 shrink-0 cursor-pointer place-items-center rounded text-subtext hover:bg-surface hover:text-text disabled:opacity-40"
          >
            <ChevronUp size={12} />
          </button>
          <button
            type="button"
            aria-label="下一个匹配"
            disabled={searchMatches.length === 0}
            onClick={() => stepSearchMatch(1)}
            className="grid size-6 shrink-0 cursor-pointer place-items-center rounded text-subtext hover:bg-surface hover:text-text disabled:opacity-40"
          >
            <ChevronDown size={12} />
          </button>
          <button
            type="button"
            aria-label="关闭文内搜索"
            onClick={() => {
              setSearchOpen(false);
              setSearchQuery("");
            }}
            className="grid size-6 shrink-0 cursor-pointer place-items-center rounded text-muted hover:bg-surface hover:text-text"
          >
            <X size={12} />
          </button>
        </div>
      )}

      {/* Primary local PDF stage + optional non-duplicating annotations drawer */}
      {!hidden && activeMode === "local" && (
        <div className="flex min-h-0 flex-1 overflow-hidden">
          <div
            ref={pdfStageRef}
            data-paper-pdf-stage="local"
            data-pdf-jumped-page={jumpedPage ?? undefined}
            onMouseUp={captureSelection}
            onKeyUp={(e) => {
              if (e.shiftKey || e.key.startsWith("Arrow")) captureSelection();
            }}
            className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
          >
            {renderLocalPdf ? (
              renderLocalPdf({ url: localPdfUrl, cleanId })
            ) : useFallbackIframe ? (
              <iframe
                key={`fallback:${cleanId}`}
                title={title || cleanId}
                src={fallbackPdfUrl}
                className="min-h-0 w-full flex-1 border-0"
              />
            ) : (
              <MediaToolbarSlot.Provider value={hiddenToolbarEl}>
                <Suspense
                  fallback={
                    <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2.5 p-6 text-xs text-muted">
                      <Loader2 size={15} className="motion-safe:animate-spin" />
                      <span>正在多线程加速拉取并缓存 PDF…</span>
                    </div>
                  }
                >
                  <LazyPdfPreview
                    key={localPdfUrl}
                    url={localPdfUrl}
                    name={`${cleanId}.pdf`}
                    download
                    onError={() => setFailedForId(cleanId)}
                  />
                </Suspense>
              </MediaToolbarSlot.Provider>
            )}

            {/* Non-occluding Selection Toolbar: 1-click color highlight, inline note, 摘录进笔记, 选中提问 */}
            {selectionSnap && selectionPayload && activePopoverPos && (
              <div
                role="toolbar"
                aria-label="PDF 选区快捷操作"
                data-pdf-selection-bar
                data-pdf-selection-place={activePopoverPos.placeBelow ? "below" : "above"}
                onMouseDown={(e) => {
                  const tag = e.target instanceof Element ? e.target.tagName : "";
                  if (tag !== "INPUT" && tag !== "TEXTAREA") e.preventDefault();
                  e.stopPropagation();
                }}
                style={
                  selectionSnap.hasGeometry
                    ? {
                        left: `${activePopoverPos.leftPx}px`,
                        top: `${activePopoverPos.topPx}px`,
                        transform: "translateX(-50%)",
                      }
                    : undefined
                }
                className={`${
                  selectionSnap.hasGeometry ? "absolute" : "absolute bottom-3 start-3"
                } z-30 flex max-w-[calc(100%-16px)] flex-col gap-1.5 rounded-xl border border-border bg-background/98 p-1.5 text-xs text-text shadow-popover backdrop-blur-xs`}
              >
                <div className="flex flex-wrap items-center gap-1">
                  <span
                    data-pdf-selection-page
                    className="shrink-0 rounded bg-surface px-1.5 py-0.5 font-mono text-2xs font-medium text-subtext"
                  >
                    {formatPdfPageTag(selectionPayload.page, selectionPayload.endPage)}
                  </span>

                  {/* 1-click highlight colors */}
                  <div role="group" aria-label="一键颜色高亮" className="inline-flex items-center gap-0.5 px-0.5">
                    {PAPER_HIGHLIGHT_TONES.map((tone) => (
                      <button
                        key={tone.id}
                        type="button"
                        data-pdf-highlight-color={tone.id}
                        aria-label={`一键高亮：${tone.label}`}
                        title={`一键高亮（${tone.label}）`}
                        onClick={() => saveHighlight(tone.id)}
                        className="grid size-5 cursor-pointer place-items-center rounded-full hover:bg-surface"
                      >
                        <span className={`size-3 rounded-full ${tone.swatchClass}`} />
                      </button>
                    ))}
                  </div>

                  <span aria-hidden="true" className="h-3.5 w-px bg-border-variant" />

                  <button
                    type="button"
                    data-pdf-selection-annotate
                    aria-pressed={noteComposerOpen}
                    onClick={() => setNoteComposerOpen((v) => !v)}
                    className={`inline-flex h-6 cursor-pointer items-center gap-1 rounded px-1.5 text-2xs ${
                      noteComposerOpen
                        ? "bg-surface font-medium text-text"
                        : "text-subtext hover:bg-surface hover:text-text"
                    }`}
                  >
                    <MessageSquarePlus size={10.5} />
                    <span>批注</span>
                  </button>

                  {onExcerptSelection && (
                    <button
                      type="button"
                      data-pdf-selection-excerpt
                      onClick={() => {
                        onExcerptSelection(selectionPayload);
                        clearSelection(true);
                      }}
                      className="inline-flex h-6 cursor-pointer items-center gap-1 rounded border border-border-variant bg-surface/70 px-2 text-2xs font-medium text-text hover:border-border hover:bg-panel"
                    >
                      <NotebookPen size={10.5} />
                      <span>{excerptSelectionLabel}</span>
                    </button>
                  )}

                  <button
                    type="button"
                    data-pdf-selection-ask
                    onClick={() => {
                      if (onAskSelection) {
                        onAskSelection(selectionPayload);
                        clearSelection(true);
                      } else {
                        void copyToClipboard(
                          formatPdfSelectionQuote(selectionPayload),
                          "已复制带页码选区，可粘贴向 OpenResearch 提问",
                        );
                      }
                    }}
                    className="inline-flex h-6 cursor-pointer items-center gap-1 rounded bg-text px-2 text-2xs font-medium text-background hover:opacity-90"
                  >
                    <Sparkles size={10.5} />
                    <span>{askSelectionLabel}</span>
                  </button>

                  <button
                    type="button"
                    data-pdf-selection-copy
                    aria-label="复制带页码引用"
                    title="复制引用"
                    onClick={() => {
                      void copyToClipboard(
                        formatPdfSelectionQuote(selectionPayload),
                        `已复制 ${formatPdfPageTag(selectionPayload.page, selectionPayload.endPage)} 引用`,
                      );
                    }}
                    className="grid size-6 shrink-0 cursor-pointer place-items-center rounded text-subtext hover:bg-surface hover:text-text"
                  >
                    <Copy size={10.5} />
                  </button>
                  <button
                    type="button"
                    aria-label="关闭选区工具栏"
                    onClick={() => clearSelection(false)}
                    className="grid size-5 shrink-0 cursor-pointer place-items-center rounded text-muted hover:bg-surface hover:text-text"
                  >
                    <X size={11} />
                  </button>
                </div>

                {noteComposerOpen && (
                  <form
                    data-pdf-selection-note-form
                    onSubmit={(e) => {
                      e.preventDefault();
                      saveHighlight(noteColor, noteDraft);
                    }}
                    className="flex items-center gap-1.5 border-t border-border-variant/70 pt-1.5"
                  >
                    <div className="flex shrink-0 items-center gap-0.5">
                      {PAPER_HIGHLIGHT_TONES.map((tone) => (
                        <button
                          key={tone.id}
                          type="button"
                          aria-label={`选择批注颜色：${tone.label}`}
                          aria-pressed={noteColor === tone.id}
                          onClick={() => setNoteColor(tone.id)}
                          className={`grid size-4.5 cursor-pointer place-items-center rounded-full border ${
                            noteColor === tone.id ? "border-border-strong bg-surface" : "border-transparent"
                          }`}
                        >
                          <span className={`size-2.5 rounded-full ${tone.swatchClass}`} />
                        </button>
                      ))}
                    </div>
                    <input
                      ref={noteInputRef}
                      value={noteDraft}
                      aria-label="输入行内批注笔记"
                      data-pdf-selection-note-input
                      onChange={(e) => setNoteDraft(e.currentTarget.value)}
                      onKeyDown={(e) => {
                        e.stopPropagation();
                        if (e.key === "Escape") {
                          e.preventDefault();
                          setNoteComposerOpen(false);
                        }
                      }}
                      placeholder="输入批注想法，回车保存并归档…"
                      className="orx-ghost-input h-6 min-w-0 flex-1 rounded border border-border-variant bg-surface/50 px-2 text-2xs text-text placeholder:text-muted focus:border-border"
                    />
                    <button
                      type="submit"
                      data-pdf-selection-note-save
                      className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-0.5 rounded bg-text px-2 text-2xs font-medium text-background hover:opacity-90"
                    >
                      <Check size={10.5} />
                      <span>保存</span>
                    </button>
                  </form>
                )}
              </div>
            )}
          </div>

          {/* Non-duplicating companion drawer: annotations summary & reading progress only */}
          {companionOpen && (
            <aside
              data-pdf-companion-drawer
              aria-label="批注汇总与阅读进度"
              className="flex w-64 shrink-0 flex-col border-s border-border-variant/70 bg-background"
            >
              <div className="flex h-8 shrink-0 items-center justify-between border-b border-border-variant/60 px-2.5 text-2xs font-medium text-text">
                <span>批注汇总</span>
                <button
                  type="button"
                  aria-label="关闭批注侧栏"
                  onClick={() => setCompanionOpen(false)}
                  className="grid size-5 cursor-pointer place-items-center rounded text-muted hover:bg-surface hover:text-text"
                >
                  <X size={11} />
                </button>
              </div>
              <PaperAnnotationsPanel
                paperKey={paperKey}
                paperTitle={title || cleanId}
                onJumpToAnnotation={(ann) => scrollToPdfPage(ann.page, ann.quote)}
                onJumpToPage={(page) => scrollToPdfPage(page)}
                onAskAnnotation={onAskSelection}
                onInsertSummaryMarkdown={onInsertAnnotationsMarkdown}
              />
            </aside>
          )}
        </div>
      )}

      {/* Keep-alive alphaXiv online annotation PDF reader (in-place mode switch, never side-by-side duplicate) */}
      {alphaXivKeepAlive && (
        <div
          data-paper-pdf-stage="alphaxiv"
          hidden={activeMode !== "alphaxiv"}
          className={
            activeMode === "alphaxiv"
              ? "relative flex min-h-0 flex-1 flex-col overflow-hidden"
              : "hidden"
          }
        >
          {alphaXivTimedOut && (
            <div
              data-paper-alphaxiv-pdf-fallback-banner
              className="flex shrink-0 items-center justify-between gap-2 border-b border-border-variant bg-surface/60 px-2.5 py-1 text-2xs text-subtext"
            >
              <span className="min-w-0 truncate">
                若内嵌阅读器受浏览器登录态限制未显示批注栏，可一键在外部标签页打开完整版。
              </span>
              <div className="flex shrink-0 items-center gap-1.5">
                <a
                  href={alphaXivPdfUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1 font-medium text-text hover:underline"
                >
                  <ExternalLink size={10} />
                  <span>在 alphaXiv 阅读器打开 (/pdf)</span>
                </a>
                <button
                  type="button"
                  aria-label="关闭提示"
                  onClick={() => setAlphaXivTimedOut(false)}
                  className="grid size-4 cursor-pointer place-items-center rounded text-muted hover:text-text"
                >
                  <X size={10} />
                </button>
              </div>
            </div>
          )}
          <div className="relative min-h-0 flex-1">
            <iframe
              key={`${cleanId}:${alphaXivNonce}`}
              ref={alphaXivFrameRef}
              data-paper-alphaxiv-pdf-frame={cleanId}
              title={`alphaXiv PDF · ${title || cleanId}`}
              allow="clipboard-write"
              className="absolute inset-0 h-full w-full border-0 bg-background"
            />
            {alphaXivLoading && (
              <div
                data-paper-alphaxiv-pdf-loading
                className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-background/95 px-6 text-center text-xs text-muted"
              >
                <div className="inline-flex items-center gap-1.5 text-subtext">
                  <Loader2 size={14} className="motion-safe:animate-spin" />
                  <span>正在加载 alphaXiv 在线批注阅读器…</span>
                </div>
                <a
                  href={alphaXivPdfUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1 text-subtext hover:text-text hover:underline"
                >
                  <ExternalLink size={11} />
                  <span>在 alphaXiv 阅读器打开 (/pdf)</span>
                </a>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
