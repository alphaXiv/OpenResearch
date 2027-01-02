import { useLayoutEffect, useState, type CSSProperties, type PointerEvent as ReactPointerEvent, type RefObject } from "react";

export interface ResizableContainerBounds {
  viewportWidth: number;
  parentWidth: number;
  /** Signed distance (px) from the scroll viewport's inline-start inner edge to the parent's inline-start edge. */
  parentStartInset: number;
}

const VIEWPORT_INLINE_PADDING_PX = 24;

/**
 * Measure `[data-notes-scroll-viewport]` and the immediate parent column so wide breakout
 * capsules (`widthPx > columnWidth`) never overflow past the right or left edge of the
 * notes pane—even with an open sidebar, open Global Planner, asymmetric padding, or nested
 * toggle indentation.
 */
export function computeResizableContainerBounds(boxEl: HTMLElement | null): ResizableContainerBounds | null {
  if (!boxEl || typeof window === "undefined") return null;
  const parentEl = boxEl.parentElement;
  if (!parentEl) return null;
  const viewportEl = boxEl.closest<HTMLElement>("[data-notes-scroll-viewport]");
  const parentRect = parentEl.getBoundingClientRect();
  if (parentRect.width <= 0) return null;
  if (!viewportEl) {
    return {
      viewportWidth: window.innerWidth,
      parentWidth: parentRect.width,
      parentStartInset: parentRect.left,
    };
  }
  const vpRect = viewportEl.getBoundingClientRect();
  const viewportWidth = viewportEl.clientWidth > 0 ? viewportEl.clientWidth : vpRect.width;
  if (viewportWidth <= 0) return null;
  const isRtl = window.getComputedStyle(parentEl).direction === "rtl";
  const parentStartInset = isRtl ? vpRect.right - parentRect.right : parentRect.left - vpRect.left;
  return {
    viewportWidth,
    parentWidth: parentRect.width,
    parentStartInset,
  };
}

export function useResizableContainerBounds(
  boxRef: RefObject<HTMLElement | null>,
  enabled: boolean,
): ResizableContainerBounds | null {
  const [bounds, setBounds] = useState<ResizableContainerBounds | null>(null);

  useLayoutEffect(() => {
    if (!enabled) {
      setBounds(null);
      return undefined;
    }
    const el = boxRef.current;
    if (!el || typeof window === "undefined") return undefined;

    const update = () => {
      const next = computeResizableContainerBounds(boxRef.current);
      setBounds((prev) => {
        if (!next && !prev) return prev;
        if (
          prev &&
          next &&
          Math.abs(prev.viewportWidth - next.viewportWidth) < 1 &&
          Math.abs(prev.parentWidth - next.parentWidth) < 1 &&
          Math.abs(prev.parentStartInset - next.parentStartInset) < 1
        ) {
          return prev;
        }
        return next;
      });
    };

    update();
    const viewportEl = el.closest<HTMLElement>("[data-notes-scroll-viewport]");
    const parentEl = el.parentElement;
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(update) : null;
    if (ro) {
      if (viewportEl) ro.observe(viewportEl);
      if (parentEl) ro.observe(parentEl);
    }
    window.addEventListener("resize", update);
    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", update);
    };
  }, [boxRef, enabled]);

  return enabled ? bounds : null;
}

/**
 * Pure-CSS / viewport-clamped centered width style supporting BOTH narrowing (`< column width`)
 * AND LaTeX `figure*` wide breakout (`> column width` up to the notes scroll viewport)
 * without `transform` (preserving `position: fixed` descendants) and using logical
 * `marginInlineStart` so right-side capsule actions never clip off-viewport.
 */
export function centeredResizableWidthStyle(
  widthPx: number,
  bounds?: ResizableContainerBounds | null,
): CSSProperties | undefined {
  if (!widthPx || widthPx <= 0) return undefined;
  const targetWidth = Math.round(widthPx);

  if (bounds && bounds.viewportWidth > 0 && bounds.parentWidth > 0) {
    const maxAllowed = Math.max(220, Math.floor(bounds.viewportWidth - VIEWPORT_INLINE_PADDING_PX * 2));
    const clampedW = Math.min(targetWidth, maxAllowed);
    const centeredOffset = (bounds.parentWidth - clampedW) / 2;
    const minStartInViewport = VIEWPORT_INLINE_PADDING_PX;
    const maxStartInViewport = Math.max(
      minStartInViewport,
      bounds.viewportWidth - VIEWPORT_INLINE_PADDING_PX - clampedW,
    );
    const idealStartInViewport = bounds.parentStartInset + centeredOffset;
    const clampedStartInViewport = Math.max(
      minStartInViewport,
      Math.min(maxStartInViewport, idealStartInViewport),
    );
    const marginInlineStart = Math.round(clampedStartInViewport - bounds.parentStartInset);
    return {
      width: `${clampedW}px`,
      maxWidth: "none",
      marginInlineStart: `${marginInlineStart}px`,
    };
  }

  const clampedExpr = `min(${targetWidth}px, 100%)`;
  return {
    width: clampedExpr,
    maxWidth: "none",
    marginInlineStart: `calc(50% - (${clampedExpr}) / 2)`,
  };
}

export function startSymmetricalResize(opts: {
  event: ReactPointerEvent<HTMLElement>;
  boxEl: HTMLElement | null;
  measureEl?: HTMLElement | null;
  axis: "left" | "right" | "height" | "corner-right" | "corner-left";
  minWidth?: number;
  minHeight?: number;
  maxHeight?: number;
  initialHeight?: number;
  onWidthPreview?: (w: number) => void;
  onHeightPreview?: (h: number) => void;
  onCommit: (res: { widthPx?: number; heightPx?: number; maxWidthPx: number }) => void;
}) {
  const {
    event,
    boxEl,
    measureEl,
    axis,
    minWidth = 220,
    minHeight = 160,
    maxHeight = 1100,
    initialHeight = 0,
    onWidthPreview,
    onHeightPreview,
    onCommit,
  } = opts;
  if (!boxEl) return;
  event.preventDefault();
  event.stopPropagation();
  const handleEl = event.currentTarget;
  const {pointerId} = event;
  try {
    handleEl.setPointerCapture(pointerId);
  } catch {
    // Older WebKit/synthetic events may reject pointer capture.
  }
  const prevUserSelect = document.body.style.userSelect;
  const prevCursor = document.body.style.cursor;
  document.body.style.userSelect = "none";
  document.body.style.cursor =
    axis === "height"
      ? "ns-resize"
      : axis === "corner-left"
        ? "nesw-resize"
        : axis === "corner-right"
          ? "nwse-resize"
          : "ew-resize";

  const shieldedFrames = Array.from(boxEl.querySelectorAll("iframe"));
  const prevFramePointerEvents = shieldedFrames.map((frame) => frame.style.pointerEvents);
  for (const frame of shieldedFrames) {
    frame.style.pointerEvents = "none";
  }

  const startX = event.clientX;
  const startY = event.clientY;
  const startW = boxEl.getBoundingClientRect().width;
  const measuredH = (measureEl ?? boxEl).getBoundingClientRect().height;
  const resolvedStartH = initialHeight > 0 ? initialHeight : measuredH > 0 ? measuredH : 360;
  const startH = Math.min(maxHeight, Math.max(minHeight, Math.round(resolvedStartH)));

  const scrollViewport = boxEl.closest<HTMLElement>("[data-notes-scroll-viewport]");
  const scrollCanvas = boxEl.closest<HTMLElement>("[data-notes-scroll-canvas]");
  const colW = boxEl.parentElement?.getBoundingClientRect().width ?? startW;
  const viewportMaxW =
    scrollViewport && scrollViewport.clientWidth > 0
      ? Math.max(minWidth, scrollViewport.clientWidth - VIEWPORT_INLINE_PADDING_PX * 2)
      : Math.max(colW, minWidth);
  const maxW = Math.max(minWidth, viewportMaxW);

  // Hold scrollHeight cushion during vertical resize so shrinking a bottom block NEVER shifts its top downward!
  const touchesHeight = axis === "height" || axis === "corner-right" || axis === "corner-left";
  const touchesWidth = axis === "left" || axis === "right" || axis === "corner-right" || axis === "corner-left";
  const prevMinHeight = scrollCanvas?.style.minHeight ?? "";
  if (touchesHeight && scrollCanvas) {
    scrollCanvas.style.minHeight = `${scrollCanvas.scrollHeight + 700}px`;
  }

  let latestW = Math.round(Math.min(maxW, Math.max(minWidth, startW || minWidth)));
  let latestH = Math.round(startH);
  if (touchesWidth) onWidthPreview?.(latestW);
  if (touchesHeight) onHeightPreview?.(latestH);

  const onMove = (e: PointerEvent) => {
    if (touchesWidth) {
      const sign = axis === "left" || axis === "corner-left" ? -1 : 1;
      const dx = (e.clientX - startX) * sign;
      // Symmetrical centered resize (`* 2`) keeps the grabbed edge 1:1 under the cursor!
      latestW = Math.round(Math.min(maxW, Math.max(minWidth, startW + dx * 2)));
      onWidthPreview?.(latestW);
    }
    if (touchesHeight) {
      const dy = e.clientY - startY;
      latestH = Math.round(Math.min(maxHeight, Math.max(minHeight, startH + dy)));
      onHeightPreview?.(latestH);
    }
  };

  const onUp = () => {
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onUp);
    try {
      if (handleEl.hasPointerCapture(pointerId)) {
        handleEl.releasePointerCapture(pointerId);
      }
    } catch {
      // Ignore synthetic pointer release errors.
    }
    shieldedFrames.forEach((frame, idx) => {
      frame.style.pointerEvents = prevFramePointerEvents[idx] ?? "";
    });
    document.body.style.userSelect = prevUserSelect;
    document.body.style.cursor = prevCursor;
    if (touchesHeight && scrollCanvas) {
      scrollCanvas.style.minHeight = prevMinHeight;
    }
    onCommit({
      widthPx: touchesWidth ? latestW : undefined,
      heightPx: touchesHeight ? latestH : undefined,
      maxWidthPx: colW,
    });
  };

  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onUp);
}
