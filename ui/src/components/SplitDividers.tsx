import { useState } from "react";
import { m } from "../paraglide/messages.js";
import { clamp, dividerRange, evenSplits, findJunctions, levelDivider, measureSplits, moveDivider, type SplitDivider, type SplitTree } from "../panelSplits";
import { cn } from "./ui/cn";

const LEVEL = 4;
const STEP = 8;
const LEAP = 40;

const percent = (value: number) => `${value * 100}%`;
const nameOf = ({ path, index }: SplitDivider) => [...path, index].join("-");

export function SplitDividers({ tree, onResizing, onResize }: {
  tree: SplitTree;
  onResizing: (tree: SplitTree | null) => void;
  onResize: (tree: SplitTree) => void;
}) {
  const [lit, setLit] = useState<string[]>([]);
  const { dividers } = measureSplits(tree);

  const startResize = (event: React.PointerEvent<HTMLElement>, moving: SplitDivider[]) => {
    const { currentTarget: handle, pointerId, clientX, clientY } = event;
    const root = handle.offsetParent;
    if (event.button !== 0 || !root) return;
    event.preventDefault();
    handle.setPointerCapture(pointerId);
    const size = { row: root.clientWidth, column: root.clientHeight };
    let next = tree;

    const onMove = (move: PointerEvent) => {
      const by = { row: (move.clientX - clientX) / size.row, column: (move.clientY - clientY) / size.column };
      next = moving.reduce((moved, divider) => {
        const at = divider.edges[1] + by[divider.direction];
        const level = moving.length > 1 ? at : levelDivider(dividers, divider, at, LEVEL / size[divider.direction]);
        return moveDivider(moved, divider, clamp(level, ...dividerRange(divider, size)));
      }, tree);
      onResizing(next);
    };
    const stop = () => {
      handle.removeEventListener("pointermove", onMove);
      handle.removeEventListener("lostpointercapture", stop);
      onResizing(null);
      if (next !== tree) onResize(next);
    };
    handle.addEventListener("pointermove", onMove);
    handle.addEventListener("lostpointercapture", stop);
  };

  const resizeByKey = (event: React.KeyboardEvent<HTMLElement>, divider: SplitDivider) => {
    const root = event.currentTarget.offsetParent;
    if (!root) return;
    const [back, forward] = divider.direction === "row" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
    const [start, end] = dividerRange(divider, { row: root.clientWidth, column: root.clientHeight });
    const step = (event.shiftKey ? LEAP : STEP) / (divider.direction === "row" ? root.clientWidth : root.clientHeight);
    const [, at] = divider.edges;
    const to = new Map([[back, at - step], [forward, at + step], ["Home", start], ["End", end]]).get(event.key);
    if (to === undefined) return;
    event.preventDefault();
    onResize(moveDivider(tree, divider, clamp(to, start, end)));
  };

  return (
    <>
      {dividers.map((divider) => {
        const { direction, edges: [start, at, end], span: [from, to] } = divider;
        const row = direction === "row";
        return (
          <div key={nameOf(divider)} role="separator" tabIndex={0} aria-label={m.panel_resize_splits()} aria-orientation={row ? "vertical" : "horizontal"} aria-valuenow={Math.round((at - start) / (end - start) * 100)}
            data-lit={lit.includes(nameOf(divider)) ? "" : undefined}
            onPointerDown={(event) => startResize(event, [divider])} onKeyDown={(event) => resizeByKey(event, divider)} onDoubleClick={() => onResize(evenSplits(tree, divider))}
            style={row ? { left: percent(at), top: percent(from), height: percent(to - from) } : { top: percent(at), left: percent(from), width: percent(to - from) }}
            className={cn("resize-bar absolute z-20", row ? "w-2 -translate-x-1/2 cursor-col-resize" : "h-2 -translate-y-1/2 cursor-row-resize")} />
        );
      })}
      {findJunctions(dividers).map(({ at, dividers: meeting }) => {
        const names = meeting.map(nameOf);
        return (
          <div key={names.join()} aria-hidden="true" className="absolute z-21 size-3 -translate-1/2 cursor-move" style={{ left: percent(at.row), top: percent(at.column) }}
            onPointerEnter={() => setLit(names)} onPointerLeave={() => setLit([])} onPointerDown={(event) => startResize(event, meeting)} />
        );
      })}
    </>
  );
}
