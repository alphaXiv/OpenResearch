import { m } from "../../../paraglide/messages.js";
import { getLocale } from "../../../paraglide/runtime.js";
import { fmtSignal } from "../../../runMonitor/format";
import type { ChartBlock, Point, RunMonitor, Signals, SignalValue } from "../../../runMonitor/types";

const COLORS = ["var(--mark-blue)", "var(--accent-orange)", "var(--accent-purple)", "var(--accent-teal)", "var(--accent-pink)", "var(--accent-amber)", "var(--accent-indigo)", "var(--accent-green)"];

const MOST = 8;

export interface Series {
  name: string;
  label: string;
  color: string;
  points: Point[];
  ghost: boolean;
  x: string;
  y: string;
}

export interface ChartData {
  series: Series[];
  categories: string[] | null;
  notes: string[];
  rows: number | null;
  log: { x: LogLimit | "categorical"; y: LogLimit };
}

type LogLimit = "non-positive" | "no-points" | null;

type Row = Record<string, SignalValue>;
type Shape = { name: string; label: string; x: string; y: string; by?: SignalValue; ghost?: boolean };
type Line = Omit<Series, "points"> & { pairs: [SignalValue, SignalValue][] };

function numberOf(value: SignalValue | undefined): number | null {
  const number = typeof value === "number" ? value : typeof value === "string" && value.trim() !== "" ? Number(value) : NaN;
  return Number.isFinite(number) ? number : null;
}

const plural = (count: number, one: (inputs: { count: string }) => string, other: (inputs: { count: string }) => string) =>
  (new Intl.PluralRules(getLocale()).select(count) === "one" ? one : other)({ count: new Intl.NumberFormat(getLocale()).format(count) });

function shapesOf(monitor: RunMonitor, block: ChartBlock, rows: Row[], notes: string[]): Shape[] {
  const { signals }: { signals: Partial<Signals> } = monitor.view;
  const label = (name: string) => signals[name]?.label ?? name;
  const x = block.x ?? "step";
  if (block.series?.length) return block.series.map((one) => ({ name: `${one.x} ${one.y}`, label: one.label ?? label(one.y), x: one.x, y: one.y, ghost: one.ghost }));
  if (!block.by) return block.chart.map((y) => ({ name: y, label: label(y), x, y }));

  const { by } = block;
  const word = (value: SignalValue) => typeof value === "number"
    ? m.run_chart_by_value({ label: label(by), value: fmtSignal(signals[by], value) })
    : fmtSignal(signals[by], value);
  const shapes = [...new Set(rows.map((row) => row[by] ?? null))].flatMap((value) => block.chart.map((y) => ({
    name: `${String(value)} ${y}`,
    label: block.chart.length > 1 ? m.run_chart_by_measure({ value: word(value), label: label(y) }) : word(value),
    x,
    y,
    by: value,
  })));
  if (shapes.length > MOST) notes.push(m.run_chart_series_capped({ shown: String(MOST), count: String(shapes.length) }));
  return shapes.slice(0, MOST);
}

const pairsOf = (shape: Shape, rows: Row[], by: string | undefined): [SignalValue, SignalValue][] =>
  rows.filter((row) => by === undefined || !("by" in shape) || (row[by] ?? null) === shape.by).map((row) => [row[shape.x] ?? null, row[shape.y] ?? null]);

function categoriesOf(lines: Line[], monitor: RunMonitor) {
  const values = lines.flatMap((line) => line.pairs.map(([x]) => x)).filter((x) => x !== null);
  const seen = [...new Map(values.map((x) => [String(x), x])).values()];
  const numbered = seen.flatMap((x) => {
    const number = numberOf(x);
    return number === null ? [] : [{ x, number }];
  });
  const unique = numbered.length === seen.length ? numbered.sort((a, b) => a.number - b.number).map(({ x }) => x) : seen;
  const spec = monitor.view.signals[lines.find((line) => !line.ghost)?.x ?? ""];
  return { keys: unique.map(String), words: unique.map((value) => fmtSignal(spec, value)) };
}

export function chartOf(monitor: RunMonitor, block: ChartBlock): ChartData {
  const { signals }: { signals: Partial<Signals> } = monitor.view;
  const notes: string[] = [];
  const broken = new Set<string>();
  const bars = block.mark === "bars";
  let lines: Line[];
  let count: number | null = null;

  if (block.from === undefined) {
    lines = block.chart.map((name, index) => ({
      name, label: signals[name]?.label ?? name, color: COLORS[index % COLORS.length],
      pairs: monitor.series[name] ?? [], ghost: false, x: monitor.x.name, y: name,
    }));
    const ghosts = block.ghost === "parent" ? lines.flatMap((line) => {
      const parent = monitor.parent?.series[line.y];
      return parent ? [{ ...line, name: `parent ${line.name}`, color: "var(--subtext)", pairs: parent, ghost: true }] : [];
    }) : [];
    lines.unshift(...ghosts);
  } else {
    const { from } = block;
    const rows = monitor.rows[from] ?? [];
    count = rows.length;
    const shapes = shapesOf(monitor, block, rows, notes);
    lines = shapes.map((shape, index) => ({ name: shape.name, label: shape.label, x: shape.x, y: shape.y, color: COLORS[index % COLORS.length], ghost: false, pairs: pairsOf(shape, rows, block.by) }));
    const parentRows = block.ghost === "parent" ? monitor.parent?.rows?.[from] ?? [] : [];
    if (parentRows.length > 0) {
      const ghosted = shapes.filter((shape) => shape.ghost !== false);
      lines.unshift(...ghosted.map((shape) => ({ name: `parent ${shape.name}`, label: shape.label, x: shape.x, y: shape.y, color: "var(--subtext)", ghost: true, pairs: pairsOf(shape, parentRows, block.by) })));
    }
    for (const column of new Set(shapes.flatMap((shape) => [shape.x, shape.y]))) {
      const cells = rows.filter((row) => column in row);
      if (rows.length > 0 && cells.length === 0) notes.push(m.run_chart_no_column({ table: from, column }));
      else if (cells.length > 0 && !(bars && shapes.some((shape) => shape.x === column)) && cells.every((row) => numberOf(row[column]) === null)) notes.push(m.run_chart_not_number({ table: from, column }));
      else continue;
      broken.add(column);
    }
  }

  const categories = bars ? categoriesOf(lines, monitor) : null;
  const counts = block.from !== undefined;
  let leftOut = 0;
  let offScale = 0;
  let hasPoint = false;
  let positiveX = true;
  let positiveY = true;
  const series = lines.map(({ pairs, ...line }): Series => {
    const own = !line.ghost;
    const points: Point[] = [];
    for (const [rawX, rawY] of pairs) {
      const index = categories && rawX !== null ? categories.keys.indexOf(String(rawX)) : -1;
      const x = categories ? (index < 0 ? null : index) : numberOf(rawX);
      let y = numberOf(rawY);
      if (x === null) {
        if (counts && own && !broken.has(line.x)) leftOut++;
        continue;
      }
      if (y !== null) {
        hasPoint = true;
        positiveX &&= x > 0;
        positiveY &&= y > 0;
      }
      if (!categories && block.xScale === "log" && x <= 0) {
        if (own) offScale++;
        continue;
      }
      if (y === null && counts && own && !broken.has(line.y)) leftOut++;
      if (y !== null && block.yScale === "log" && y <= 0) {
        if (own) offScale++;
        y = null;
      }
      points.push([x, y]);
    }
    if (counts) points.sort((a, b) => a[0] - b[0]);
    return { ...line, points };
  });
  if (leftOut > 0) notes.push(plural(leftOut, m.run_chart_left_out_one, m.run_chart_left_out_other));
  if (offScale > 0) notes.push(plural(offScale, m.run_chart_off_log_one, m.run_chart_off_log_other));
  const limit = (positive: boolean): LogLimit => !hasPoint ? "no-points" : positive ? null : "non-positive";
  return { series, categories: categories?.words ?? null, notes, rows: count, log: { x: bars ? "categorical" : limit(positiveX), y: limit(positiveY) } };
}

export const seriesOf = (monitor: RunMonitor, block: ChartBlock) => chartOf(monitor, block).series;
