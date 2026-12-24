import { matchesKeyboardEvent } from "@tanstack/react-hotkeys";
import { useCallback, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { navigateKeyboardRow } from "../keyboardNavigation";

const DRAG_THRESHOLD = 4;
const SCROLL_EDGE = 32;

function glideTabs(row: HTMLElement, tabs: HTMLElement[], change: () => void) {
  const before = tabs.map((tab) => tab.getBoundingClientRect().left);
  const { paddingRight } = row.style;
  for (const item of [row, ...tabs]) for (const animation of item.getAnimations()) animation.cancel();
  change();
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;

  const timing = { duration: 150, easing: "ease" };
  if (paddingRight) row.animate([{ paddingRight }, { paddingRight: "0px" }], timing);
  tabs.forEach((tab, index) => {
    const offset = before[index] - tab.getBoundingClientRect().left;
    if (!offset) return;
    tab.animate([{ transform: `translateX(${offset}px)` }, { transform: "none" }], timing);
  });
}

export function TabStrip({ activeKey, pinned, onMove, children }: {
  activeKey: string;
  pinned: number;
  onMove: (from: number, to: number) => void;
  children: React.ReactNode;
}) {
  const stripRef = useRef<HTMLDivElement>(null);
  const thumbRef = useRef<HTMLDivElement>(null);
  const [overflowing, setOverflowing] = useState(false);
  const [thumbVisible, setThumbVisible] = useState(false);
  const hovered = useRef(false);
  const hideTimer = useRef<number | undefined>(undefined);
  const drag = useRef<{ x: number; scrollLeft: number } | null>(null);
  const followActive = useRef(true);

  const groupOf = (index: number, count: number) => index < pinned ? { first: 0, last: pinned - 1 } : { first: pinned, last: count - 1 };

  const startTabDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    const strip = stripRef.current;
    const row = event.currentTarget;
    const { target, pointerId, clientX: startX } = event;
    if (!strip || event.button !== 0 || event.ctrlKey || event.pointerType === "touch") return;
    if (!(target instanceof Element) || target.closest(".tab-close")) return;
    const tabs = [...row.children].filter((child) => child instanceof HTMLElement);
    const from = tabs.findIndex((tab) => tab.contains(target));
    if (from < 0) return;
    const { first, last } = groupOf(from, tabs.length);
    const endsStrip = last === tabs.length - 1;
    if (first === last && !endsStrip) return;

    const tab = tabs[from];
    let boxes: DOMRect[] = [];
    let minOffset = 0;
    let maxOffset = 0;
    let room = 0;
    let x = startX;
    let startScroll = strip.scrollLeft;
    let to = from;
    let dragging = false;
    let frame = 0;

    const place = () => {
      if (tabs.length !== row.children.length || tabs.some((item, index) => item !== row.children[index])) {
        finish(false);
        return;
      }
      const { left, right } = strip.getBoundingClientRect();
      if (!room && x < left + SCROLL_EDGE) strip.scrollLeft -= (left + SCROLL_EDGE - x) / 4;
      else if (!room && x > right - SCROLL_EDGE) strip.scrollLeft += (x - right + SCROLL_EDGE) / 4;

      const box = boxes[from];
      const offset = Math.min(maxOffset + room, Math.max(minOffset, x - startX + strip.scrollLeft - startScroll));
      tab.style.transform = `translateX(${offset}px)`;
      row.style.paddingRight = `${Math.max(0, offset - maxOffset)}px`;
      to = from;
      for (let index = first; index <= last; index++) {
        if (index === from) continue;
        const other = boxes[index];
        const centre = other.left + other.width / 2;
        const passed = other.left > box.left ? box.right + offset > centre : box.left + offset < centre;
        if (passed) to += index > from ? 1 : -1;
        const shift = other.left > box.left ? -box.width : box.width;
        tabs[index].style.transform = passed ? `translateX(${shift}px)` : "";
      }
      frame = requestAnimationFrame(place);
    };

    const onPointerMove = (move: PointerEvent) => {
      if (move.pointerId !== pointerId) return;
      x = move.clientX;
      if (dragging || Math.abs(x - startX) < DRAG_THRESHOLD) return;
      dragging = true;
      followActive.current = false;
      startScroll = strip.scrollLeft;
      for (const item of [row, ...tabs]) for (const animation of item.getAnimations()) animation.cancel();
      boxes = tabs.map((item) => item.getBoundingClientRect());
      const group = boxes.slice(first, last + 1);
      minOffset = Math.min(...group.map(({ left }) => left)) - boxes[from].left;
      maxOffset = Math.max(...group.map(({ right }) => right)) - boxes[from].right;
      if (endsStrip) {
        const { width } = row.getBoundingClientRect();
        row.style.paddingRight = "100vw";
        room = Math.max(0, strip.getBoundingClientRect().width - width);
      }
      tab.setPointerCapture(pointerId);
      tab.dataset.dragged = "";
      row.dataset.dragging = "";

      const swallowClick = (click: MouseEvent) => click.stopPropagation();
      const releaseClick = () => setTimeout(() => window.removeEventListener("click", swallowClick, true));
      window.addEventListener("click", swallowClick, true);
      window.addEventListener("pointerup", releaseClick, { once: true });
      window.addEventListener("pointercancel", releaseClick, { once: true });
      place();
    };

    const finish = (drop: boolean) => {
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("keydown", onKeyDown, true);
      if (!dragging) return;
      cancelAnimationFrame(frame);

      glideTabs(row, tabs, () => {
        delete tab.dataset.dragged;
        delete row.dataset.dragging;
        row.style.paddingRight = "";
        for (const item of tabs) item.style.transform = "";
        if (drop && to !== from) flushSync(() => onMove(from, to));
      });
    };
    const onPointerUp = () => finish(true);
    const onCancel = () => finish(false);
    const onKeyDown = (key: KeyboardEvent) => {
      if (!dragging || key.key !== "Escape") return;
      key.preventDefault();
      key.stopPropagation();
      finish(false);
    };
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("keydown", onKeyDown, true);
  };

  const moveFocusedTab = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const step = matchesKeyboardEvent(event.nativeEvent, "Control+Shift+PageDown") ? 1
      : matchesKeyboardEvent(event.nativeEvent, "Control+Shift+PageUp") ? -1 : 0;
    if (!step) return;
    const tabs = [...event.currentTarget.children].filter((child) => child instanceof HTMLElement);
    const from = tabs.findIndex((tab) => tab === event.target);
    const { first, last } = groupOf(from, tabs.length);
    const to = from + step;
    if (from < 0) return;
    event.preventDefault();
    if (to >= first && to <= last) glideTabs(event.currentTarget, tabs, () => flushSync(() => onMove(from, to)));
  };

  const measure = useCallback(() => {
    const strip = stripRef.current;
    if (!strip) return;
    const ratio = strip.clientWidth / strip.scrollWidth;
    setOverflowing(strip.scrollWidth - strip.clientWidth > 1);
    const thumb = thumbRef.current;
    if (!thumb) return;
    thumb.style.width = `${strip.clientWidth * ratio}px`;
    thumb.style.transform = `translateX(${strip.scrollLeft * ratio}px)`;
  }, []);

  const revealActiveTab = useCallback(() => {
    const strip = stripRef.current;
    const tab = strip?.querySelector<HTMLElement>(".tab.active");
    if (!strip || !tab) return;
    if (tab.offsetLeft < strip.scrollLeft) strip.scrollLeft = tab.offsetLeft;
    else if (tab.offsetLeft + tab.offsetWidth > strip.scrollLeft + strip.clientWidth) {
      strip.scrollLeft = tab.offsetLeft + tab.offsetWidth - strip.clientWidth;
    }
  }, []);

  const flashThumb = useCallback(() => {
    setThumbVisible(true);
    window.clearTimeout(hideTimer.current);
    hideTimer.current = window.setTimeout(() => {
      if (!hovered.current) setThumbVisible(false);
    }, 1000);
  }, []);

  useEffect(() => () => window.clearTimeout(hideTimer.current), []);

  useEffect(() => {
    const strip = stripRef.current;
    const content = strip?.firstElementChild;
    if (!strip || !content) return;
    const stripObserver = new ResizeObserver(measure);
    const contentObserver = new ResizeObserver(() => {
      if (followActive.current) revealActiveTab();
      measure();
    });
    stripObserver.observe(strip);
    contentObserver.observe(content);
    return () => {
      stripObserver.disconnect();
      contentObserver.disconnect();
    };
  }, [measure, revealActiveTab]);

  useEffect(() => {
    if (overflowing) {
      measure();
      setThumbVisible(hovered.current);
      return;
    }
    drag.current = null;
    window.clearTimeout(hideTimer.current);
    setThumbVisible(false);
  }, [overflowing, measure]);

  useEffect(() => {
    followActive.current = true;
    revealActiveTab();
  }, [activeKey, revealActiveTab]);

  return (
    <div
      className="relative z-1 min-w-0"
      onKeyDown={navigateKeyboardRow}
      onPointerEnter={() => {
        hovered.current = true;
        window.clearTimeout(hideTimer.current);
        setThumbVisible(true);
      }}
      onPointerLeave={() => {
        hovered.current = false;
        flashThumb();
      }}
    >
      {/* `relative` makes the strip the tabs' offsetParent for the reveal math. */}
      <div
        ref={stripRef}
        className="tab-strip relative overflow-x-auto overflow-y-hidden [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
        onScroll={() => {
          measure();
          flashThumb();
        }}
        onWheel={(event) => {
          if (event.ctrlKey) return;
          followActive.current = false;
          if (Math.abs(event.deltaY) <= Math.abs(event.deltaX)) return;
          const strip = event.currentTarget;
          strip.scrollLeft += event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? strip.clientWidth : 1);
        }}
      >
        <div
          className="flex items-end w-max data-dragging:[&>.tab::before]:hidden data-dragging:[&>.tab:not([data-dragged])]:motion-safe:transition-transform data-dragging:[&>.tab:not([data-dragged])]:duration-150 data-dragging:[&>.tab:not([data-dragged])]:ease-standard"
          onPointerDown={startTabDrag}
          onKeyDown={moveFocusedTab}
        >
          {children}
        </div>
      </div>
      {overflowing && (
        <div
          ref={thumbRef}
          aria-hidden="true"
          className={`absolute start-0 -bottom-px flex items-end h-0.5 ${thumbVisible ? "" : "pointer-events-none"}`}
          onPointerDown={(event) => {
            const strip = stripRef.current;
            if (!strip) return;
            event.preventDefault();
            followActive.current = false;
            event.currentTarget.setPointerCapture(event.pointerId);
            drag.current = { x: event.clientX, scrollLeft: strip.scrollLeft };
          }}
          onPointerMove={(event) => {
            const strip = stripRef.current;
            if (!strip || !drag.current) return;
            const scale = strip.scrollWidth / strip.clientWidth;
            strip.scrollLeft = drag.current.scrollLeft + (event.clientX - drag.current.x) * scale;
          }}
          onLostPointerCapture={() => {
            drag.current = null;
          }}
        >
          <div className={`h-0.5 w-full rounded-full bg-muted transition-opacity duration-300 motion-reduce:transition-none ${thumbVisible ? "opacity-100" : "opacity-0"}`} />
        </div>
      )}
    </div>
  );
}
