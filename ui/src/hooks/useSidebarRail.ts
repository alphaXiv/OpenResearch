import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { useVirtualizer, defaultRangeExtractor } from "@tanstack/react-virtual";
import { DONE_PREVIEW_HEIGHT, sidebarRowHeight, sidebarRowKey, type RailSection, type SidebarRow } from "@/utils/sidebarLayout";
import type { SidebarGrouping } from "@/utils/sidebarPrefs";

const RAIL_MOVE_MS = 380;
const railSettled = (layout: Map<string, { row: SidebarRow }>) => [...layout.values()].some(({ row }) => "session" in row);
const RAIL_FADE_MS = 180;
const RAIL_CURVE = [0.47, 0.44, 0, 1] as const;
const RAIL_EASE = `cubic-bezier(${RAIL_CURVE.join(", ")})`;

function railEase(t: number) {
  const [x1, y1, x2, y2] = RAIL_CURVE;
  const at = (a: number, b: number, s: number) => 3 * a * s * (1 - s) ** 2 + 3 * b * s ** 2 * (1 - s) + s ** 3;
  let low = 0;
  let high = 1;
  for (let i = 0; i < 24; i++) {
    const mid = (low + high) / 2;
    if (at(x1, x2, mid) < t) low = mid;
    else high = mid;
  }
  return at(y1, y2, (low + high) / 2);
}

export function useSidebarRail({
  sidebarRows,
  inboxEnd,
  sidebarGrouping,
  railFilter,
  sidebarScrollable,
  visible,
  railBodyRef,
  railHeight,
  focusedSidebarRow,
}: {
  sidebarRows: SidebarRow[];
  inboxEnd: number;
  sidebarGrouping: SidebarGrouping;
  railFilter: string;
  sidebarScrollable: boolean;
  visible: boolean;
  railBodyRef: RefObject<HTMLDivElement | null>;
  railHeight: number;
  focusedSidebarRow: string | null;
}) {
  const inboxPinned = sidebarScrollable && sidebarRows[inboxEnd]?.kind === "spacer";
  const sidebarVirtualizer = useVirtualizer({
    useFlushSync: false,
    count: sidebarRows.length,
    getScrollElement: () => railBodyRef.current,
    getItemKey: (index) => sidebarRowKey(sidebarRows[index]),
    estimateSize: (index) => sidebarRowHeight(sidebarRows[index]),
    overscan: 5,
    rangeExtractor: (range) => {
      const pinnedIndexes = sidebarRows.flatMap((row, index) => row.kind === "section" || (inboxPinned && index < inboxEnd) ? [index] : []);
      const indexes = [...new Set([...pinnedIndexes, ...railFlightIndexes, ...defaultRangeExtractor(range)])].sort((a, b) => a - b);
      const focused = sidebarRows.findIndex((row) => sidebarRowKey(row) === focusedSidebarRow);
      return focused < 0 || indexes.includes(focused) ? indexes : [...indexes, focused].sort((a, b) => a - b);
    },
    enabled: sidebarScrollable && visible,
  });

  let railTop = 0;
  const railTops = sidebarRows.map((row) => (railTop += sidebarRowHeight(row)) - sidebarRowHeight(row));
  const railLayout = new Map(sidebarRows.map((row, index) => [sidebarRowKey(row), { row, top: railTops[index] }]));
  const railCommitted = useRef<{ grouping: SidebarGrouping; filter: string; layout: typeof railLayout; scrollTop: number } | null>(null);
  const railGhosts = useRef(new Map<string, { row: SidebarRow; top: number }>());
  const [, setRailGhostsSettled] = useState(0);
  const railReducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const committedRail = railCommitted.current;
  const railSameList = committedRail?.grouping === sidebarGrouping && committedRail.filter === railFilter && sidebarScrollable && !railReducedMotion;
  if (!railSameList) railGhosts.current.clear();
  const railFlight = useRef(new Map<string, number>());
  const railReturns = useRef(new Map<string, number>());
  const now = performance.now();
  for (const [key, until] of railFlight.current) if (until < now) railFlight.current.delete(key);
  for (const [key, ghost] of railGhosts.current) {
    if (!railLayout.has(key)) continue;
    railGhosts.current.delete(key);
    railReturns.current.set(key, ghost.top);
    railFlight.current.set(key, now + RAIL_MOVE_MS);
  }
  if (railSameList && railSettled(committedRail.layout)) {
    const viewTop = sidebarVirtualizer.scrollOffset ?? 0;
    for (const [key, was] of committedRail.layout) {
      const onScreen = was.top < viewTop + railHeight && was.top + sidebarRowHeight(was.row) > viewTop;
      if (!onScreen || was.row.kind === "spacer") continue;
      const next = railLayout.get(key);
      if (!next) railGhosts.current.set(key, was);
      else if (next.top !== was.top) railFlight.current.set(key, now + RAIL_MOVE_MS);
    }
  }
  const railFlightIndexes = sidebarRows.flatMap((row, index) => railFlight.current.has(sidebarRowKey(row)) ? [index] : []);
  const sidebarVirtualItems = sidebarVirtualizer.getVirtualItems();

  const railReveal = useRef<RailSection | null>(null);
  const railRest = useRef(new Map<string, number>());
  useLayoutEffect(() => {
    const previous = railCommitted.current;
    const body = railBodyRef.current;
    railCommitted.current = { grouping: sidebarGrouping, filter: railFilter, layout: railLayout, scrollTop: body?.scrollTop ?? 0 };
    if (!body) return undefined;

    const reveal = railReveal.current;
    const start = sidebarRows.findIndex((row) => row.kind === "section" && row.section === reveal);
    if (reveal && start >= 0) {
      railReveal.current = null;
      let end = start;
      while (end + 1 < sidebarRows.length && sidebarRows[end + 1].kind !== "section") end++;
      const sectionTop = railTops[start];
      const shown = Math.min(railTops[end] + sidebarRowHeight(sidebarRows[end]), sectionTop + sidebarRowHeight(sidebarRows[start]) + DONE_PREVIEW_HEIGHT);
      const target = Math.min(sectionTop, shown + railStickyBottom(reveal) - body.clientHeight);
      if (target > body.scrollTop) body.scrollTo({ top: target, behavior: railReducedMotion ? "instant" : "smooth" });
    }

    const viewTop = body.getBoundingClientRect().top;
    syncRailPins();
    const pinnedSections = [...railPins.current?.querySelectorAll<HTMLElement>("[data-pin]") ?? []].filter((pin) => pin.style.visibility === "visible");
    const shown = [
      ...[...body.querySelectorAll<HTMLElement>("[data-rail-key]")].flatMap((el) => {
        const { railKey: key } = el.dataset;
        return key === undefined || el.style.visibility === "hidden" ? [] : [{ el, key }];
      }),
      ...pinnedSections.map((el) => ({ el, key: `section:${el.dataset.pin}` })),
    ];
    const rows = shown.flatMap(({ el, key }) => {
      const laid = railLayout.get(key);
      if (!laid) return [];
      const transform = el.getAnimations().length ? getComputedStyle(el).transform : "none";
      const drawn = transform === "none" ? 0 : new DOMMatrixReadOnly(transform).m42;
      return [{ el, key, drawn, at: el.getBoundingClientRect().top - viewTop - drawn, to: laid.top, height: sidebarRowHeight(laid.row) }];
    });
    const before = railRest.current;
    railRest.current = new Map(rows.map(({ key, at }) => [key, at]));

    if (!previous || previous.grouping !== sidebarGrouping || previous.filter !== railFilter || previous.layout === railLayout || !railSettled(previous.layout)) return undefined;
    const changed = previous.layout.size !== railLayout.size || [...railLayout].some(([key, { top }]) => previous.layout.get(key)?.top !== top);
    if (!changed) return undefined;
    if (railReducedMotion) return undefined;

    const delay = 0;

    const moves: { el: HTMLElement; key: string; at: number; to: number; height: number; offset: number; from: number | undefined }[] = [];
    for (const { el, key, drawn, at, to, height } of rows) {
      const known = previous.layout.get(key)?.top;
      const returning = railReturns.current.get(key);
      const was = returning !== undefined ? returning - previous.scrollTop : before.get(key) ?? (known === undefined ? undefined : known - previous.scrollTop);
      if (was === undefined) {
        el.animate([{ opacity: 0 }, { opacity: 1 }], { id: "rail-arrive", duration: RAIL_FADE_MS, delay, easing: "ease-out", fill: "backwards" });
        continue;
      }
      if (el.getAnimations().some((animation) => animation.id === "rail-arrive")) continue;
      moves.push({ el, key, at, to, height, offset: was + drawn - at, from: returning ?? known });
    }

    const move = { duration: RAIL_MOVE_MS, delay, easing: RAIL_EASE, fill: "backwards" } as const;
    const offsets = new Map(moves.map(({ key, offset }) => [key, offset]));
    for (const { el, key, at, to, height, offset, from } of moves) {
      el.getAnimations().forEach((animation) => animation.cancel());
      if (Math.abs(offset) < 0.5) continue;
      el.animate([{ transform: `translateY(${offset}px)` }, { transform: "none" }], move);

      const passed = from === undefined ? 0 : [...railLayout].filter(([other, { top }]) => {
        const otherWas = previous.layout.get(other)?.top;
        return other !== key && otherWas !== undefined && (otherWas < from) !== (top < to);
      }).length;
      if (passed < 2) continue;
      const frames = Array.from({ length: 25 }, (_, step) => {
        const progress = railEase(step / 24);
        const top = at + offset * (1 - progress);
        const covered = rows.reduce((sum, other) => {
          if (other.key === key) return sum;
          const otherTop = other.at + (offsets.get(other.key) ?? 0) * (1 - progress);
          return sum + Math.max(0, Math.min(top + height, otherTop + other.height) - Math.max(top, otherTop));
        }, 0);
        return { offset: step / 24, opacity: 1 - 0.8 * Math.min(1, covered / height) };
      });
      el.animate(frames, { ...move, easing: "linear" });
    }

    railReturns.current.clear();

    const scrolled = previous.scrollTop - body.scrollTop;
    for (const el of body.querySelectorAll<HTMLElement>("[data-rail-ghost]:not([data-fading])")) {
      const { railGhost: key } = el.dataset;
      if (key === undefined) continue;
      el.dataset.fading = "";
      const held = `translateY(${-scrolled}px)`;
      el.animate([{ opacity: 1, transform: held }, { opacity: 0, transform: held }], { duration: RAIL_FADE_MS / 2, easing: "ease-out", fill: "forwards" }).finished.then(() => {
        railGhosts.current.delete(key);
        setRailGhostsSettled((settled) => settled + 1);
      }, () => {});
    }

    if (!railFlight.current.size) return undefined;
    const landed = window.setTimeout(() => setRailGhostsSettled((settled) => settled + 1), RAIL_MOVE_MS + 20);
    return () => window.clearTimeout(landed);
  });

  const railStickyBottom = (section: RailSection) => {
    const start = sidebarRows.findIndex((row) => row.kind === "section" && row.section === section);
    return sidebarRows.slice(start + 1).reduce((height, row) => height + (row.kind === "section" ? sidebarRowHeight(row) : 0), 0);
  };
  const railGap = inboxPinned ? sidebarVirtualizer.measurementsCache[inboxEnd]?.size ?? 0 : 0;

  const railPins = useRef<HTMLDivElement>(null);
  const railPinState = useRef({ rows: sidebarRows, tops: railTops });
  railPinState.current = { rows: sidebarRows, tops: railTops };
  const syncRailPins = useCallback(() => {
    const body = railBodyRef.current;
    const pins = railPins.current;
    if (!body || !pins) return;
    const { rows, tops } = railPinState.current;
    const viewBottom = body.scrollTop + body.clientHeight;
    const pinnedSections = new Set<string>();
    let below = 0;
    for (let index = rows.length - 1; index >= 0; index--) {
      const row = rows[index];
      if (row.kind !== "section") continue;
      if (tops[index] + sidebarRowHeight(row) <= viewBottom - below + 0.5) break;
      pinnedSections.add(row.section);
      below += sidebarRowHeight(row);
    }
    for (const pin of pins.querySelectorAll<HTMLElement>("[data-pin]")) {
      const { pin: section } = pin.dataset;
      const shown = section !== undefined && pinnedSections.has(section);
      pin.style.visibility = shown ? "visible" : "hidden";
      const inList = body.querySelector<HTMLElement>(`[data-rail-key="section:${section}"]`);
      if (!inList) continue;
      inList.style.visibility = shown ? "hidden" : "";
      const [from, to] = shown ? [inList, pin] : [pin, inList];
      if (from.contains(document.activeElement)) to.querySelector<HTMLElement>("[data-sidebar-keyboard-row]")?.focus({ preventScroll: true });
    }
    body.style.setProperty("--rail-pinned", `${below}px`);
    body.toggleAttribute("data-pinned", below > 0);
  }, [railBodyRef]);
  useEffect(() => {
    const body = railBodyRef.current;
    body?.addEventListener("scroll", syncRailPins, { passive: true });
    return () => body?.removeEventListener("scroll", syncRailPins);
  }, [railBodyRef, syncRailPins, railHeight]);

  const revealSection = (row: Extract<SidebarRow, { kind: "section" }>) => {
    railReveal.current = row.section;
    if (!row.collapsed) setRailGhostsSettled((settled) => settled + 1);
  };
  return { sidebarVirtualizer, sidebarVirtualItems, railTops, railGap, railGhosts, railPins, railStickyBottom, revealSection };
}
