import type { Box } from "./motion";

export type SplitSide = keyof Box;
type SplitDirection = "row" | "column";
type SplitPart = { size: number; tree: SplitTree };

export type SplitTree = string | { direction: SplitDirection; children: SplitPart[] };

export type SplitSize = Record<SplitDirection, number>;

export interface SplitDivider {
  path: number[];
  index: number;
  direction: SplitDirection;
  edges: [number, number, number];
  span: [number, number];
}

export interface SplitJunction {
  at: SplitSize;
  dividers: SplitDivider[];
}

export type NewSplit = { split: string; side: SplitSide } | { divider: SplitDivider; room: [number, number] };
export type DockTarget = { split: string; index: number } | NewSplit;

export const MAIN_SPLIT = "main";

const EDGE_ZONE = 0.25;
const DIVIDER_ZONE = 32;
const SIDES = { row: ["left", "right"], column: ["top", "bottom"] } as const;
const MIN_LENGTH = { row: 160, column: 120 };
const WHOLE: Box = { left: 0, top: 0, right: 1, bottom: 1 };

const across = (direction: SplitDirection) => direction === "row" ? "column" : "row";
const meet = (a: number, b: number) => Math.abs(a - b) < 1e-6;
export const clamp = (value: number, least: number, most: number) => Math.max(least, Math.min(most, value));

export const splitIds = (tree: SplitTree): string[] =>
  typeof tree === "string" ? [tree] : tree.children.flatMap((child) => splitIds(child.tree));

export function pruneSplits(tree: SplitTree, keep: ReadonlySet<string>): SplitTree | null {
  if (typeof tree === "string") return keep.has(tree) ? tree : null;

  const children = tree.children.flatMap(({ size, tree: child }) => {
    const kept = pruneSplits(child, keep);
    return kept === null ? [] : [{ size, tree: kept }];
  });
  if (children.length < 2) return children.at(0)?.tree ?? null;
  return { direction: tree.direction, children };
}

function changeParts(tree: SplitTree, path: number[], change: (parts: SplitPart[]) => SplitPart[]): SplitTree {
  if (typeof tree === "string") return tree;
  if (path.length === 0) return { ...tree, children: change(tree.children) };

  const [step, ...rest] = path;
  return { ...tree, children: tree.children.map((part, at) => at === step ? { ...part, tree: changeParts(part.tree, rest, change) } : part) };
}

export const evenSplits = (tree: SplitTree, { path }: SplitDivider): SplitTree =>
  changeParts(tree, path, (parts) => parts.map((part) => ({ ...part, size: 1 })));

export function moveDivider(tree: SplitTree, { path, index, edges: [start, , end] }: SplitDivider, at: number): SplitTree {
  return changeParts(tree, path, (parts) => {
    const both = parts[index].size + parts[index + 1].size;
    const size = both * (at - start) / (end - start);
    return parts.map((part, position) => {
      if (position === index) return { ...part, size };
      return position === index + 1 ? { ...part, size: both - size } : part;
    });
  });
}

function splitAt(tree: SplitTree, target: string, side: SplitSide, id: string): SplitTree {
  const direction = side === "left" || side === "right" ? "row" : "column";
  const pair = (size: number) => {
    const added = { size, tree: id };
    const kept = { size, tree: target };
    return side === "left" || side === "top" ? [added, kept] : [kept, added];
  };
  if (typeof tree === "string") return tree === target ? { direction, children: pair(1) } : tree;

  return {
    direction: tree.direction,
    children: tree.children.flatMap((child) => tree.direction === direction && child.tree === target
      ? pair(child.size / 2)
      : [{ size: child.size, tree: splitAt(child.tree, target, side, id) }]),
  };
}

export function openSplit(tree: SplitTree, target: NewSplit, id: string): SplitTree {
  if ("side" in target) return splitAt(tree, target.split, target.side, id);

  const { divider: { path, index, edges: [start, , end] }, room: [from, to] } = target;
  return changeParts(tree, path, (parts) => {
    const unit = (parts[index].size + parts[index + 1].size) / (end - start);
    return parts.flatMap((part, position) => {
      if (position === index) return [{ ...part, size: (from - start) * unit }, { size: (to - from) * unit, tree: id }];
      return [position === index + 1 ? { ...part, size: (end - to) * unit } : part];
    });
  });
}

export function measureSplits(tree: SplitTree, rect = WHOLE, path: number[] = []): { rects: Map<string, Box>; dividers: SplitDivider[] } {
  if (typeof tree === "string") return { rects: new Map([[tree, rect]]), dividers: [] };

  const { direction, children } = tree;
  const [start, end] = SIDES[direction];
  const [from, to] = SIDES[across(direction)];
  const unit = (rect[end] - rect[start]) / children.reduce((sum, { size }) => sum + size, 0);
  const edges = [rect[start]];
  for (const { size } of children) edges.push(edges[edges.length - 1] + size * unit);

  const rects = new Map<string, Box>();
  const dividers = children.slice(1).map((_, index): SplitDivider => ({
    path, index, direction, edges: [edges[index], edges[index + 1], edges[index + 2]], span: [rect[from], rect[to]],
  }));
  children.forEach((child, index) => {
    const inner = measureSplits(child.tree, { ...rect, [start]: edges[index], [end]: edges[index + 1] }, [...path, index]);
    for (const [id, innerRect] of inner.rects) rects.set(id, innerRect);
    dividers.push(...inner.dividers);
  });
  return { rects, dividers };
}

export function dividerRange({ direction, edges: [start, , end] }: SplitDivider, size: SplitSize): [number, number] {
  const least = Math.min(MIN_LENGTH[direction] / size[direction], (end - start) / 2);
  return [start + least, end - least];
}

export function levelDivider(dividers: SplitDivider[], divider: SplitDivider, at: number, reach: number): number {
  const facing = dividers.filter(({ direction, span }) =>
    direction === divider.direction && (meet(span[0], divider.span[1]) || meet(span[1], divider.span[0])));
  return facing.map(({ edges }) => edges[1]).find((other) => Math.abs(other - at) < reach) ?? at;
}

export function findJunctions(dividers: SplitDivider[]): SplitJunction[] {
  const junctions: SplitJunction[] = [];
  for (const ending of dividers) for (const end of ending.span) {
    const [, along] = ending.edges;
    const through = dividers.find(({ direction, edges, span }) =>
      direction !== ending.direction && meet(edges[1], end) && along > span[0] && along < span[1]);
    if (!through) continue;

    const shared = junctions.find(({ at, dividers: [first] }) => first === through && meet(at[ending.direction], along));
    if (shared) shared.dividers.push(ending);
    else {
      const at = ending.direction === "row" ? { row: along, column: end } : { row: end, column: along };
      junctions.push({ at, dividers: [through, ending] });
    }
  }
  return junctions;
}

export function findDock(
  tree: SplitTree,
  at: SplitSize,
  size: SplitSize,
  tabsHeight: number,
  own: { split: string; alone: boolean },
): DockTarget | null {
  const { rects, dividers } = measureSplits(tree);
  for (const divider of own.alone ? [] : dividers) {
    const { direction, edges: [start, middle, end], span } = divider;
    const beside = at[across(direction)];
    if (Math.abs(at[direction] - middle) * size[direction] > DIVIDER_ZONE || beside < span[0] || beside >= span[1]) continue;

    const least = MIN_LENGTH[direction] / size[direction];
    const length = Math.max((end - start) / 3, least);
    if (end - start < length + least * 2) continue;
    const from = clamp(middle - length / 2, start + least, end - least - length);
    return { divider, room: [from, from + length] };
  }

  const hit = [...rects].find(([, { left, top, right, bottom }]) => at.row >= left && at.row < right && at.column >= top && at.column < bottom);
  if (!hit) return null;

  const [split, rect] = hit;
  const body = { ...rect, top: rect.top + tabsHeight / size.column };
  const nearest = (["row", "column"] as const).flatMap((direction) => {
    const [start, end] = SIDES[direction];
    if ((rect[end] - rect[start]) * size[direction] < MIN_LENGTH[direction] * 2) return [];
    const share = (at[direction] - body[start]) / (body[end] - body[start]);
    return [{ side: start, distance: share }, { side: end, distance: 1 - share }];
  }).sort((a, b) => a.distance - b.distance).at(0);
  if (nearest && nearest.distance < EDGE_ZONE) return own.alone && split === own.split ? null : { split, side: nearest.side };
  return split === own.split ? null : { split, index: Infinity };
}

export function dockedRect(tree: SplitTree, target: DockTarget, emptied: string | null): Box {
  const id = "index" in target ? target.split : "opened";
  const opened = "index" in target ? tree : openSplit(tree, target, id);
  const kept = pruneSplits(opened, new Set(splitIds(opened).filter((split) => split !== emptied))) ?? opened;
  return measureSplits(kept).rects.get(id) ?? WHOLE;
}

export function openingRect(tree: SplitTree, id: string, to: Box, shown: ReadonlyMap<string, Box>): Box {
  if (typeof tree === "string") return to;

  const at = tree.children.findIndex((child) => child.tree === id);
  if (at < 0) return tree.children.map((child) => openingRect(child.tree, id, to, shown)).find((rect) => rect !== to) ?? to;

  const [start, end] = SIDES[tree.direction];
  const beside = (part: SplitPart | undefined) => part ? splitIds(part.tree).flatMap((split) => shown.get(split) ?? []) : [];
  const before = beside(tree.children[at - 1]).map((rect) => rect[end]);
  const after = beside(tree.children[at + 1]).map((rect) => rect[start]);
  const from = before.length ? Math.max(...before) : to[start];
  return { ...to, [start]: from, [end]: Math.max(from, after.length ? Math.min(...after) : to[end]) };
}
