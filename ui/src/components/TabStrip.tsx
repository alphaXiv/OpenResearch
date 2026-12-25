import { matchesKeyboardEvent } from "@tanstack/react-hotkeys";
import { Component, createRef, useCallback, useEffect, useRef, useState } from "react";
import { navigateKeyboardRow } from "../keyboardNavigation";
import { FOLD, reducedMotion } from "../motion";
import { clamp } from "../panelSplits";
import { isSwarmKey } from "../workspaceTabs";

interface TabRowProps {
  layout: string | null;
  order: string;
  tools: React.ReactNode;
  onKeyDown: (event: React.KeyboardEvent<HTMLDivElement>) => void;
  children: React.ReactNode;
}

class TabRow extends Component<TabRowProps> {
  private row = createRef<HTMLDivElement>();
  private slides = new WeakMap<HTMLElement, Animation>();

  private places() {
    const items = [...this.row.current?.querySelectorAll<HTMLElement>(":scope > :not([data-slot])") ?? []];
    return new Map(items.map((item) => [item, item.getBoundingClientRect()]));
  }

  override getSnapshotBeforeUpdate({ layout, order }: TabRowProps) {
    const { props } = this;
    return layout !== props.layout || order === props.order || reducedMotion() ? null : this.places();
  }

  override componentDidUpdate(_props: TabRowProps, _state: object, before: Map<HTMLElement, DOMRect> | null) {
    const { current: row } = this.row;
    const strip = row?.parentElement;
    if (!before || !row || !strip) return;

    const [start, end] = getComputedStyle(row).direction === "rtl" ? ["right", "left"] as const : ["left", "right"] as const;
    const moved = [...this.places()].filter(([item, box]) => Math.abs(box[start] - (before.get(item)?.[start] ?? Infinity)) > 0.01).map(([item]) => item);
    for (const item of moved) this.slides.get(item)?.cancel();
    const after = this.places();

    const cropped = end === "right" ? "inset(0 100% 0 0)" : "inset(0 0 0 100%)";
    for (const item of moved) {
      const was = before.get(item);
      const now = after.get(item);
      if (was && now) this.slides.set(item, item.animate([{ transform: `translateX(${was[start] - now[start]}px)` }, { transform: "none" }], FOLD));
      else item.animate([{ clipPath: cropped }, { clipPath: "inset(0)" }], FOLD);
    }

    const origin = strip.getBoundingClientRect().left - strip.scrollLeft;
    let edge = row.getBoundingClientRect()[start];
    for (const [item, was] of before) {
      edge = after.get(item)?.[end] ?? edge;
      if (item.isConnected) continue;

      item.removeAttribute("id");
      item.removeAttribute("data-tab-key");
      item.dataset.slot = "closed";
      item.inert = true;
      item.setAttribute("aria-hidden", "true");
      item.style.left = `${was.left - origin}px`;
      row.append(item);
      const closing = item.animate([{ clipPath: "inset(0)" }, { opacity: 0, clipPath: cropped, transform: `translateX(${edge - was[start]}px)` }], { ...FOLD, fill: "forwards" });
      closing.onfinish = () => item.remove();
    }
  }

  override render() {
    const { tools, onKeyDown, children } = this.props;
    return (
      <div ref={this.row} data-tab-row className="flex w-max min-w-full items-end" onKeyDown={onKeyDown}>
        {children}
        <div className="sticky end-0 z-2 flex h-8 shrink-0 grow items-center border-b border-border bg-background">
          <div data-tabs-end className="flex ps-1 transition-transform duration-250 ease-fold motion-reduce:transition-none">{tools}</div>
        </div>
      </div>
    );
  }
}

export function TabStrip({ layout, order, activeKey, holding, tools, onMove, children }: {
  layout: string | null;
  order: string;
  activeKey: string | undefined;
  holding: boolean;
  tools: React.ReactNode;
  onMove: (key: string, index: number) => void;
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

  const moveFocusedTab = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const step = matchesKeyboardEvent(event.nativeEvent, "Control+Shift+PageDown") ? 1
      : matchesKeyboardEvent(event.nativeEvent, "Control+Shift+PageUp") ? -1 : 0;
    const keys = [...event.currentTarget.querySelectorAll<HTMLElement>("[data-tab-key]")].map((tab) => tab.dataset.tabKey ?? "");
    const key = event.target instanceof HTMLElement ? event.target.dataset.tabKey : undefined;
    if (!step || key === undefined) return;
    event.preventDefault();
    const index = keys.indexOf(key) + step;
    if (index in keys && isSwarmKey(keys[index]) === isSwarmKey(key)) onMove(key, index);
  };

  const measure = useCallback(() => {
    const strip = stripRef.current;
    const row = strip?.firstElementChild;
    if (!strip || !row) return;
    const hidden = row.clientWidth - strip.clientWidth;
    setOverflowing(hidden > 1);
    const thumb = thumbRef.current;
    if (!thumb || hidden <= 1) return;

    const ratio = strip.clientWidth / row.clientWidth;
    thumb.style.width = `${strip.clientWidth * ratio}px`;
    thumb.style.transform = `translateX(${clamp(strip.scrollLeft, -hidden, hidden) * ratio}px)`;
  }, []);

  const revealActiveTab = useCallback(() => {
    const strip = stripRef.current;
    const tab = strip?.querySelector<HTMLElement>(".tab.active");
    const tools = strip?.querySelector<HTMLElement>("[data-tabs-end]");
    if (!strip || !tab || !tools) return;

    const rtl = getComputedStyle(strip).direction === "rtl";
    const least = tab.offsetLeft + tab.offsetWidth - strip.clientWidth + (rtl ? 0 : tools.offsetWidth);
    const most = tab.offsetLeft - (rtl ? tools.offsetWidth : 0);
    const left = Math.min(most, Math.max(least, strip.scrollLeft));
    if (left !== strip.scrollLeft) strip.scrollTo({ left, behavior: reducedMotion() ? "auto" : "smooth" });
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
    followActive.current = !holding && !stripRef.current?.matches(":active");
    if (followActive.current) revealActiveTab();
  }, [activeKey, holding, revealActiveTab]);

  return (
    <div
      className="relative z-1 min-w-0 flex-1"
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
        onClick={revealActiveTab}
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
        <TabRow layout={layout} order={order} tools={tools} onKeyDown={moveFocusedTab}>{children}</TabRow>
      </div>
      {overflowing && (
        <div
          ref={thumbRef}
          aria-hidden="true"
          className={`absolute start-0 -bottom-px z-2 flex items-end h-0.5 ${thumbVisible ? "" : "pointer-events-none"}`}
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
