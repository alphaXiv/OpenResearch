import { useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { navigateKeyboardList } from "../keyboardNavigation";
import { FOLD, holdUntilDrawn, mix, progressOf, reducedMotion, type Box } from "../motion";
import { dockedRect, findDock, measureSplits, openingRect, type DockTarget, type SplitTree } from "../panelSplits";
import { startTabDrag, type HeldTab, type TabDragHost } from "../tabDrag";
import { SplitDividers } from "./SplitDividers";
import { TabStrip } from "./TabStrip";
import { cn } from "./ui/cn";

const SIDES = ["left", "top", "right", "bottom"] as const;

const percent = (value: number) => `${value * 100}%`;
const place = ({ left, top, right, bottom }: Box) => ({ left: percent(left), top: percent(top), right: percent(1 - right), bottom: percent(1 - bottom) });
const stripPlace = (rect: Box) => ({ ...place(rect), bottom: "auto" });
const bodyPlace = (rect: Box) => ({ ...place(rect), top: `calc(${percent(rect.top)} + var(--tabs-height))` });

export interface PanelSplit {
  id: string;
  tabs: string[];
  shown: string | undefined;
  beneath: string | undefined;
  tools: React.ReactNode;
}

export interface PanelBody {
  key: string;
  tabKey: string;
  keep?: boolean;
  labelledBy?: string;
  content: React.ReactNode;
}

export interface TabState {
  active: boolean;
  slot?: "gap" | "away";
}

function glideFrames(part: string | undefined, from: Box, to: Box, { clientWidth, clientHeight }: HTMLElement): Keyframe[] {
  if (part !== "body") {
    const lay = part === "strip" ? stripPlace : place;
    return [{ ...lay(from), clipPath: "inset(0px)" }, { ...lay(to), clipPath: "inset(0px)" }];
  }

  const laid = { ...from };
  for (const [start, end] of [["left", "right"], ["top", "bottom"]] as const) {
    if (to[start] > from[start] + 1e-6 || to[end] < from[end] - 1e-6) continue;
    laid[start] = to[start];
    laid[end] = to[end];
  }
  const covered = [(from.top - laid.top) * clientHeight, (laid.right - from.right) * clientWidth, (laid.bottom - from.bottom) * clientHeight, (from.left - laid.left) * clientWidth];
  return [
    { ...bodyPlace(laid), clipPath: `inset(${covered.map((side) => `${side}px`).join(" ")})` },
    { ...bodyPlace(to), clipPath: "inset(0px 0px 0px 0px)" },
  ];
}

export function PanelSplits({ layout, tree, splits, bodies, renderTab, controls, current, currentTab, canSplit, headerClassName, onFocusSplit, onResize, onDock }: {
  layout: string | null;
  tree: SplitTree;
  splits: PanelSplit[];
  bodies: PanelBody[];
  renderTab: (key: string, state: TabState) => React.ReactNode;
  controls: React.ReactNode;
  current: string;
  currentTab: string;
  canSplit: boolean;
  headerClassName?: string;
  onFocusSplit: (split: string) => void;
  onResize: (tree: SplitTree) => void;
  onDock: (tabKey: string, target: DockTarget) => void;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  const previewRef = useRef<HTMLDivElement>(null);
  const [held, setHeld] = useState<HeldTab | null>(null);
  const [resizing, setResizing] = useState<SplitTree | null>(null);
  const shownTree = resizing ?? tree;
  const { rects } = measureSplits(shownTree);

  const glide = useRef({ layout, shape: "", from: rects, to: rects, clock: null as Animation | null });
  useLayoutEffect(() => {
    const root = rootRef.current;
    const { layout: drawnLayout, shape: drawnShape, from: started, to: ended, clock: running } = glide.current;
    const shape = JSON.stringify(shownTree);
    glide.current.layout = layout;
    if (!root || shape === drawnShape) return;

    const still = drawnShape === "" || resizing !== null || layout === null || layout !== drawnLayout || reducedMotion();
    const progress = progressOf(running);
    const drawn = new Map([...ended].map(([id, to]) => [id, mix(started.get(id) ?? to, to, progress)]));
    const from = new Map([...rects].map(([id, to]) => [id, still ? to : drawn.get(id) ?? openingRect(shownTree, id, to, drawn)]));
    glide.current = { layout, shape, from, to: rects, clock: still ? null : root.animate(null, FOLD) };

    for (const part of root.querySelectorAll<HTMLElement>(":scope > [data-part]")) {
      for (const animation of part.getAnimations()) animation.cancel();
      const [start, end] = [from, rects].map((places) => places.get(part.dataset.split ?? ""));
      if (still || !start || !end || SIDES.every((side) => Math.abs(start[side] - end[side]) < 1e-6)) continue;
      part.animate(glideFrames(part.dataset.part, start, end, root), FOLD);
    }
    if (!still) holdUntilDrawn();
  });

  const latest = useRef({ tree, splits, canSplit, onDock });
  latest.current = { tree, splits, canSplit, onDock };
  const [host] = useState((): TabDragHost => {
    const ownOf = (key: string) => latest.current.splits.find(({ tabs }) => tabs.includes(key));

    return {
      hold: (next, drop) => flushSync(() => {
        setHeld(next);
        if (next && drop) latest.current.onDock(next.key, drop);
      }),

      find(key, { x, y }) {
        const root = rootRef.current;
        const strip = root?.querySelector<HTMLElement>("[data-part=strip]");
        const own = ownOf(key);
        if (!latest.current.canSplit || !root || !strip || !own) return null;

        const { left, top, width, height } = root.getBoundingClientRect();
        const at = { row: (x - left) / width, column: (y - top) / height };
        return findDock(latest.current.tree, at, { row: width, column: height }, strip.offsetHeight, { split: own.id, alone: own.tabs.length === 1 });
      },

      preview(key, target) {
        const box = previewRef.current;
        const own = ownOf(key);
        if (!box) return;
        if (!target || !own) {
          delete box.dataset.shown;
          return;
        }

        const rect = dockedRect(latest.current.tree, target, own.tabs.length === 1 ? own.id : null);
        const appears = box.dataset.shown === undefined;
        if (appears) box.style.transition = "none";
        Object.assign(box.style, "index" in target ? bodyPlace(rect) : place(rect));
        if (appears) {
          box.getBoundingClientRect();
          box.style.transition = "";
        }
        box.dataset.shown = "";
      },
    };
  });

  const home = held && splits.find(({ tabs }) => tabs.includes(held.key));
  const heldIn = !held || held.phase === "free" ? undefined : held.phase === "landing" ? home?.id : held.split;
  const underneath = ({ shown, beneath }: PanelSplit) => shown === held?.key ? beneath : shown;
  const standsIn = (key: string) => {
    if (key !== held?.key) return splits.find((split) => underneath(split) === key)?.id;
    return held.phase === "landing" ? home?.id : held.split;
  };

  const renderStrip = (split: PanelSplit) => {
    const { id, tabs, tools } = split;
    const active = held && heldIn === id ? held.key : underneath(split);
    const order = tabs.filter((key) => key !== held?.key);
    if (held && heldIn === id) order.splice(held.phase === "landing" ? tabs.indexOf(held.key) : held.index, 0, held.key);

    return (
      <TabStrip layout={layout} order={order.join("\n")} activeKey={active} holding={held !== null} tools={tools} onMove={(key, index) => onDock(key, { split: id, index })}>
        {order.map((key) => {
          if (key === held?.key && home?.id !== id) return <div key={key} data-slot="gap" className="shrink-0" style={{ width: held.width }} />;
          return renderTab(key, { active: key === active, slot: key === held?.key ? "gap" : undefined });
        })}
        {held && home?.id === id && heldIn !== id && renderTab(held.key, { active: true, slot: "away" })}
      </TabStrip>
    );
  };

  const focusSplit = (split: string | undefined) => ({ target, currentTarget }: React.SyntheticEvent<HTMLElement>) => {
    if (split === undefined || split === current || !(target instanceof Element)) return;
    if (currentTarget.contains(target) && !target.closest("[data-tab-key]")) onFocusSplit(split);
  };
  const rtl = document.documentElement.dir === "rtl";

  return (
    <div ref={rootRef} onPointerDown={(event) => startTabDrag(event, host)}
      className="panel-splits relative min-h-0 flex-1 overflow-hidden [--tabs-height:2.375rem] mac-titlebar:[--tabs-height:calc(2.5rem/min(1,var(--desktop-page-zoom,1)))] max-md:[--tabs-height:52px]">
      {splits.map((split) => {
        const { id } = split;
        const rect = rects.get(id);
        if (!rect) return null;
        const top = rect.top < 1e-6;
        const end = rtl ? rect.left < 1e-6 : rect.right > 1 - 1e-6;
        return (
          <div key={id} data-part="strip" data-split={id} data-top-end={top && end ? "" : undefined} data-aside={id !== current ? "" : undefined} style={stripPlace(rect)}
            onPointerDownCapture={focusSplit(id)} onKeyDownCapture={focusSplit(id)}
            className={cn("tabs absolute z-10 flex h-(--tabs-height) items-end bg-background ps-2 pe-1.5 transition-[padding-inline-start] duration-fold ease-fold data-top-end:pe-[calc(var(--panel-end,0px)+4.25rem)] after:absolute after:inset-x-0 after:bottom-0 after:h-px after:bg-border data-aside:[&_.tab.active]:text-subtext", top && rect.left < 1e-6 && headerClassName)}>
            {renderStrip(split)}
          </div>
        );
      })}
      <div className="absolute end-(--panel-end,0px) top-0 z-11 flex h-(--tabs-height) items-center pe-1.5">{controls}</div>

      {bodies.map(({ key, tabKey, keep, labelledBy, content }) => {
        const split = standsIn(tabKey);
        const rect = split === undefined ? undefined : rects.get(split);
        if (!rect && !keep) return null;
        const lifted = tabKey === held?.key;
        return (
          <div key={key} data-part="body" data-split={split} data-tab-body={tabKey} data-current={tabKey === currentTab ? "" : undefined} role="region" aria-labelledby={labelledBy} tabIndex={-1}
            style={rect && bodyPlace(rect)} onPointerDownCapture={focusSplit(split)} onFocusCapture={focusSplit(split)} onKeyDown={navigateKeyboardList}
            className={cn("absolute flex flex-col focus-visible:after:pointer-events-none focus-visible:after:absolute focus-visible:after:inset-0 focus-visible:after:z-50 focus-visible:after:border-2 focus-visible:after:border-focus focus-visible:after:content-['']",
              !lifted ? "overflow-hidden" : held.phase === "free" ? "z-30" : "z-5 overflow-hidden", !rect && "hidden")}>
            {lifted && <div data-tab-frame className="absolute rounded-md bg-background" />}
            <div data-tab-view className="relative flex min-h-0 flex-1 flex-col overflow-hidden bg-background">{content}</div>
            {lifted && <div data-tab-frame className={cn("dock-frame absolute", held.phase === "free" ? "before:bg-tab-lift" : "before:bg-background")} />}
          </div>
        );
      })}

      {[...rects].map(([id, rect]) => (
        <div key={id} data-part="edges" data-split={id} style={place(rect)}
          className={cn("pointer-events-none absolute z-15 border-border", rect.right < 1 - 1e-6 && "border-r", rect.bottom < 1 - 1e-6 && "border-b")} />
      ))}
      <SplitDividers tree={shownTree} onResizing={setResizing} onResize={onResize} />
      <div ref={previewRef} aria-hidden="true" className="dock-preview" />
    </div>
  );
}
