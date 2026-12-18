import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { m } from "../paraglide/messages.js";
import { ltr } from "../i18n";
import { fmtNumber, type Run } from "../api";
import type { LocalExperiment } from "../api.gen";
import { fmtSignal } from "../runMonitor/format";
import type { SignalSpec } from "../runMonitor/types";
import { runActive, runDisplay } from "../runDisplay";
import { getLocale } from "../paraglide/runtime.js";
import type { TabOpenIntent } from "../tabPreview";
import { StatusBadge } from "./StatusBadge";
import { RunTiming } from "./RunTiming";
import { useBoxSize } from "./run/useBoxSize";
import { ticks } from "./run/blocks/Chart";
import { SEGMENTED_CLASS_NAME } from "./ui";

interface Measured {
  ordinal: number;
  experiment: LocalExperiment;
  run: Run;
  value: number;
  kept: boolean;
  live: boolean;
  at: number;
  bestBefore: number | null;
}

type Axis = "experiment" | "time";

const MARGIN = { top: 16, end: 20, bottom: 56, start: 20 };
const LABEL_MAX = 260;
const CHAR_WIDTH = 6.5;
const HOVER_RADIUS = 18;
const TICK = 4;
const LABEL_COUNT = 4;

export function measureClimb(experiments: LocalExperiment[], runs: Run[]) {
  const runsByExperiment = new Map<string, Run[]>();
  for (const run of runs) {
    const list = runsByExperiment.get(run.experimentId);
    if (list) list.push(run);
    else runsByExperiment.set(run.experimentId, [run]);
  }
  const headlineOf = (run: Run) => {
    const headline = run.monitor?.headline;
    const value = headline?.value;
    return headline && typeof value === "number" && Number.isFinite(value) ? { name: headline.name, label: headline.label, value } : null;
  };
  const counts = new Map<string, number>();
  for (const run of runs) {
    const headline = headlineOf(run);
    if (headline) counts.set(headline.name, (counts.get(headline.name) ?? 0) + 1);
  }
  const name = [...counts].sort((a, b) => b[1] - a[1])[0]?.[0];
  const ordered = [...experiments].sort((a, b) => a.createdAt - b.createdAt);
  if (!name) return { name: null, label: "", spec: undefined, better: "lower" as const, points: [], missing: [], total: ordered.length };

  let spec: SignalSpec | undefined;
  let label = name;
  const points: Measured[] = [];
  const missing: { ordinal: number; experiment: LocalExperiment; run: Run | undefined }[] = [];
  let better: "lower" | "higher" = "lower";
  ordered.forEach((experiment, index) => {
    const own = [...(runsByExperiment.get(experiment.id) ?? [])].sort((a, b) => b.createdAt - a.createdAt);
    const latest = own.find((run) => headlineOf(run)?.name === name);
    const headline = latest && headlineOf(latest);
    if (!latest || !headline) {
      missing.push({ ordinal: index + 1, experiment, run: own[0] });
      return;
    }
    spec ??= latest.monitor?.signals[name];
    label = headline.label || label;
    better = spec?.better ?? better;
    const { value } = headline;
    points.push({ ordinal: index + 1, experiment, run: latest, value, kept: false, live: runActive(latest.status), at: latest.endedAt ?? latest.updatedAt, bestBefore: null });
  });
  return { name, label, spec, better, points, missing, total: ordered.length };
}

export type Climb = ReturnType<typeof measureClimb>;

function figure(spec: SignalSpec | undefined, value: number) {
  const scaled = value * (spec?.scale ?? 1);
  const size = Math.abs(scaled);
  if (spec?.as || spec?.labels || (size !== 0 && size < 1e-6)) return ltr(fmtSignal(spec && { ...spec, digits: undefined }, value));
  const whole = size === 0 ? 0 : Math.floor(Math.log10(size)) + 1;
  const options: Intl.NumberFormatOptions = { maximumSignificantDigits: Math.max(3, whole), ...(spec?.unit === "%" ? { style: "unit", unit: "percent" } : {}) };
  return ltr(new Intl.NumberFormat(getLocale(), options).format(scaled));
}

function climb(raw: Measured[], better: "lower" | "higher", axis: Axis): Measured[] {
  let best: number | null = null;
  return [...raw].sort((a, b) => (axis === "time" ? a.at - b.at : a.ordinal - b.ordinal)).map((point) => {
    const kept = !point.live && (best === null || (better === "lower" ? point.value < best : point.value > best));
    const climbed = { ...point, kept, bestBefore: best };
    if (kept) best = point.value;
    return climbed;
  });
}

export function ExperimentsClimb({
  measured,
  onOpen,
  onOpenLogs,
}: {
  measured: Climb;
  onOpen: (experiment: LocalExperiment, intent: TabOpenIntent) => void;
  onOpenLogs: (experiment: LocalExperiment, runId: string, intent: TabOpenIntent) => void;
}) {
  const { label, spec, better, points: raw, missing, total } = measured;
  const [list, setList] = useState<"improvements" | "missing">("improvements");
  const [axis, setAxis] = useState<Axis>("experiment");
  const points = useMemo(() => climb(raw, better, axis), [raw, better, axis]);
  const [boxRef, { width, height }] = useBoxSize<HTMLDivElement>();
  const [hoverId, setHoverId] = useState<string | null>(null);

  const kept = points.filter((point) => point.kept);
  const baseline = kept.at(0);
  const best = kept.at(-1);
  const liveCount = points.filter((point) => point.live).length;
  const fmt = (value: number) => figure(spec, value);
  const percent = new Intl.NumberFormat(getLocale(), { style: "percent", signDisplay: "exceptZero", maximumFractionDigits: 2 });
  const sinceBaseline = (value: number) => (baseline && baseline.value !== 0 ? (value - baseline.value) / Math.abs(baseline.value) : null);
  const gain = (point: Measured) => (point.bestBefore === null ? null : point.value - point.bestBefore);
  const signed = (value: number) => ltr(`${value < 0 ? "−" : "+"}${figure(spec, Math.abs(value))}`);

  const innerHeight = Math.max(0, height - MARGIN.top - MARGIN.bottom);
  const values = points.map((point) => point.value);
  const lo = Math.min(...values);
  const hi = Math.max(...values);
  const pad = (hi - lo) * 0.06 || Math.abs(hi) * 0.01 || 0.5;
  const [yLo, yHi] = [lo - pad, hi + pad];
  const yTicks = ticks(yLo, yHi, Math.max(2, Math.floor(innerHeight / 56))).filter((tick) => tick >= yLo && tick <= yHi);
  const tickDigits = yTicks.length > 1 ? Math.max(0, -Math.floor(Math.log10(yTicks[1] - yTicks[0]) + 1e-9)) : 0;
  const tickFormat = new Intl.NumberFormat(getLocale(), { minimumFractionDigits: tickDigits, maximumFractionDigits: tickDigits });
  const tickLabel = (tick: number) => ltr(tickFormat.format(tick));
  const start = MARGIN.start + Math.max(0, ...yTicks.map((tick) => tickLabel(tick).length)) * CHAR_WIDTH + 12;
  const end = MARGIN.end;
  const innerWidth = Math.max(0, width - start - end);
  const times = points.map((point) => point.at);
  const [firstAt, lastAt] = [Math.min(...times), Math.max(Math.max(...times), Math.min(...times) + 60_000)];
  const xPad = axis === "time" ? (lastAt - firstAt) * 0.02 : 0.3;
  const [xLo, xHi] = axis === "time" ? [firstAt - xPad, lastAt + xPad] : [1 - xPad, Math.max(total, 2) + xPad];
  const xOf = (point: Measured) => (axis === "time" ? point.at : point.ordinal);
  const xAt = (value: number) => start + ((value - xLo) / (xHi - xLo)) * innerWidth;
  const x = (point: Measured) => xAt(xOf(point));
  const y = (value: number) => MARGIN.top + (1 - (value - yLo) / (yHi - yLo)) * innerHeight;
  const timeFormat = new Intl.DateTimeFormat(getLocale(), xHi - xLo < 86_400_000 ? { hour: "numeric", minute: "2-digit" } : { month: "short", day: "numeric", hour: "numeric" });
  const timeSteps = Math.max(2, Math.floor(innerWidth / 120));
  const xTicks = axis === "time"
    ? Array.from({ length: timeSteps + 1 }, (_, index) => firstAt + ((lastAt - firstAt) * index) / timeSteps)
    : ticks(1, Math.max(total, 2), Math.max(2, Math.floor(innerWidth / 80))).filter((tick) => Number.isInteger(tick) && tick >= 1);
  const xLabel = (tick: number) => (axis === "time" ? timeFormat.format(tick) : fmtNumber(tick));

  let stair = "";
  kept.forEach((point, index) => {
    stair += index === 0 ? `M${x(point)} ${y(point.value)}` : `H${x(point)} V${y(point.value)}`;
  });
  stair += `H${xAt(xHi)}`;
  const labels: { point: Measured; text: string; delta: string | null; left: number; base: number; right: number }[] = [];
  const biggest = kept
    .filter((point) => gain(point) !== null)
    .sort((a, b) => Math.abs(gain(b) ?? 0) - Math.abs(gain(a) ?? 0))
    .slice(0, LABEL_COUNT);
  for (const point of biggest) {
    const title = point.experiment.title || point.experiment.slug;
    const step = gain(point);
    const delta = step === null ? null : signed(step);
    const left = x(point) + 8;
    const base = y(point.value) - 8;
    const room = Math.min(LABEL_MAX, start + innerWidth - left) - (delta ? (delta.length + 1) * CHAR_WIDTH : 0);
    const chars = Math.floor(room / CHAR_WIDTH);
    if (chars < 12) continue;
    const text = title.length > chars ? `${title.slice(0, chars - 1)}…` : title;
    const right = left + (text.length + (delta ? delta.length + 1 : 0)) * CHAR_WIDTH;
    if (labels.some((placed) => left < placed.right + 6 && placed.left < right + 6 && Math.abs(placed.base - base) < 15)) continue;
    labels.push({ point, text, delta, left, base, right });
  }

  const hovered = points.find((point) => point.experiment.id === hoverId) ?? null;
  const pointAt = (clientX: number, clientY: number, box: DOMRect) => {
    let found: Measured | null = null;
    let distance = HOVER_RADIUS;
    for (const point of points) {
      const d = Math.hypot(x(point) - (clientX - box.left), y(point.value) - (clientY - box.top));
      if (d < distance) {
        distance = d;
        found = point;
      }
    }
    return found;
  };
  const stats: { label: string; value: string }[] = [
    ...(liveCount > 0 ? [{ label: m.experiments_climb_running(), value: fmtNumber(liveCount) }] : []),
  ];

  return (
    <div className="experiments-climb absolute inset-0 flex flex-col bg-background">
      <div className="flex flex-col gap-3 px-5 pt-4 pb-1">
        <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-6 gap-y-1">
          <h2 dir="auto" className="m-0 truncate text-base font-semibold text-text">{label}</h2>
          <div
            className={`${SEGMENTED_CLASS_NAME} flex-none [&_button]:h-5 [&_button]:px-2 [&_button]:text-xs`}
            role="radiogroup"
            aria-label={m.experiments_climb_axis_choice()}
          >
            {(["experiment", "time"] as const).map((choice) => (
              <button
                key={choice}
                type="button"
                role="radio"
                aria-checked={axis === choice}
                className={axis === choice ? "active" : ""}
                onClick={() => setAxis(choice)}
              >
                {choice === "time" ? m.experiments_climb_axis_time() : m.experiments_climb_axis()}
              </button>
            ))}
          </div>
        </div>
        {stats.length > 0 && (
          <dl className="m-0 flex flex-wrap gap-x-4 gap-y-1 text-xs text-ink-subtext">
            {stats.map((stat) => (
              <div key={stat.label} className="flex gap-1">
                <dt>{stat.label}</dt>
                <dd className="m-0 tabular-nums text-text">{stat.value}</dd>
              </div>
            ))}
          </dl>
        )}
      </div>
      <div
        ref={boxRef}
        dir="ltr"
        className="relative min-h-60 flex-1"
        style={{ cursor: hovered ? "pointer" : undefined }}
        onMouseMove={(event) => setHoverId(pointAt(event.clientX, event.clientY, event.currentTarget.getBoundingClientRect())?.experiment.id ?? null)}
        onMouseLeave={() => setHoverId(null)}
        onClick={() => hovered && onOpen(hovered.experiment, "preview")}
        onDoubleClick={() => hovered && onOpen(hovered.experiment, "keepOpen")}
      >
        {width > 0 && height > 0 && (
          <svg width={width} height={height} role="img" aria-label={m.experiments_climb_chart_label({ label, count: fmtNumber(points.length) })} className="absolute inset-0 overflow-visible text-xs">
            {yTicks.map((tick) => (
              <g key={tick}>
                <line x1={start} x2={start + innerWidth} y1={y(tick)} y2={y(tick)} stroke="var(--border-variant)" shapeRendering="crispEdges" />
                <line x1={start - TICK} x2={start} y1={y(tick)} y2={y(tick)} stroke="var(--muted)" shapeRendering="crispEdges" />
                <text x={MARGIN.start} y={y(tick) + 4} className="fill-ink-subtext tabular-nums">{tickLabel(tick)}</text>
              </g>
            ))}
            {xTicks.map((tick) => (
              <line key={`grid-${tick}`} x1={xAt(tick)} x2={xAt(tick)} y1={MARGIN.top} y2={MARGIN.top + innerHeight} stroke="var(--border-variant)" shapeRendering="crispEdges" />
            ))}
            <path d={`M${start} ${MARGIN.top} V${MARGIN.top + innerHeight} H${start + innerWidth}`} fill="none" stroke="var(--muted)" shapeRendering="crispEdges" />
            {xTicks.map((tick) => (
              <line key={tick} x1={xAt(tick)} x2={xAt(tick)} y1={MARGIN.top + innerHeight} y2={MARGIN.top + innerHeight + TICK} stroke="var(--muted)" shapeRendering="crispEdges" />
            ))}
            {xTicks.map((tick) => (
              <text key={tick} x={xAt(tick)} y={height - MARGIN.bottom + 18} textAnchor="middle" className="fill-ink-subtext tabular-nums">{xLabel(tick)}</text>
            ))}
            <text x={start + innerWidth / 2} y={height - MARGIN.bottom + 38} textAnchor="middle" className="fill-ink-subtext">{axis === "time" ? m.experiments_climb_axis_time() : m.experiments_climb_axis()}</text>
            <path d={stair} fill="none" stroke="var(--accent-green)" strokeWidth="1.75" />
            {points.filter((point) => !point.kept && !point.live).map((point) => (
              <circle key={point.experiment.id} cx={x(point)} cy={y(point.value)} r={point === hovered ? 4.5 : 3} fill="var(--muted)" fillOpacity={point === hovered ? 1 : 0.6} />
            ))}
            {points.filter((point) => point.live).map((point) => (
              <circle key={point.experiment.id} cx={x(point)} cy={y(point.value)} r={point === hovered ? 5.5 : 4.5} fill="var(--base)" stroke="var(--mark-blue)" strokeWidth="1.75" strokeDasharray="2.5 1.5" className="animate-[or-pulse_1.2s_ease-in-out_infinite]" />
            ))}
            {labels.map(({ point, text, delta, left, base }) => (
              <text key={point.experiment.id} x={left} y={base} stroke="var(--base)" strokeWidth="3" strokeLinejoin="round" paintOrder="stroke" className="pointer-events-none fill-ink-green">
                {text}
                {delta && <tspan dx="6" className="fill-ink-subtext tabular-nums">{delta}</tspan>}
              </text>
            ))}
            {best && <circle cx={x(best)} cy={y(best.value)} r={9} fill="var(--accent-green)" fillOpacity="0.15" stroke="var(--accent-green)" strokeWidth="1.5" />}
            {kept.map((point) => (
              <circle key={point.experiment.id} cx={x(point)} cy={y(point.value)} r={point === hovered ? 5 : 3.5} fill="var(--accent-green)" stroke="var(--base)" />
            ))}
          </svg>
        )}
        {hovered && <ClimbReadout point={hovered} at={{ x: x(hovered), y: y(hovered.value) }} box={{ width, height }} spec={spec} better={better} />}
      </div>
      <div className="flex shrink-0 flex-wrap justify-center gap-x-5 gap-y-1 px-5 pb-3 text-xs text-ink-subtext">
        <span className="inline-flex items-center gap-1.5">
          <svg width="16" height="8" aria-hidden="true"><line x1="0" x2="16" y1="4" y2="4" stroke="var(--accent-green)" strokeWidth="1.75" /></svg>
          {m.experiments_climb_legend_best()}
          {best && <span className="font-semibold tabular-nums text-ink-green">{fmt(best.value)}</span>}
        </span>
        <span className="inline-flex items-center gap-1.5">
          <svg width="8" height="8" aria-hidden="true"><circle cx="4" cy="4" r="3.5" fill="var(--accent-green)" /></svg>
          {m.experiments_climb_legend_kept()}
        </span>
        <span className="inline-flex items-center gap-1.5">
          <svg width="8" height="8" aria-hidden="true"><circle cx="4" cy="4" r="3" fill="var(--muted)" fillOpacity="0.6" /></svg>
          {m.experiments_climb_legend_discarded()}
        </span>
        {liveCount > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <svg width="10" height="10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="none" stroke="var(--mark-blue)" strokeWidth="1.5" strokeDasharray="2.5 1.5" /></svg>
            {m.experiments_climb_running()}
          </span>
        )}
      </div>
      {missing.length > 0 && (
        <div className="flex shrink-0 border-t border-divider-subtle px-5 pt-2.5 pb-1">
          <div className={`${SEGMENTED_CLASS_NAME} [&_button]:h-5 [&_button]:px-2 [&_button]:text-xs`} role="radiogroup" aria-label={m.experiments_climb_list_choice()}>
            {(["improvements", "missing"] as const).map((choice) => (
              <button key={choice} type="button" role="radio" aria-checked={list === choice} className={list === choice ? "active" : ""} onClick={() => setList(choice)}>
                {choice === "missing" ? m.experiments_climb_no_result({ count: fmtNumber(missing.length) }) : m.experiments_climb_improvements()}
              </button>
            ))}
          </div>
        </div>
      )}
      <div className={`max-h-[38%] shrink-0 overflow-auto ${missing.length > 0 ? "" : "border-t border-divider-subtle"}`}>
        {missing.length > 0 && list === "missing" ? (
          <table className="w-full border-collapse text-xs">
            <caption className="sr-only">{m.experiments_climb_no_result({ count: fmtNumber(missing.length) })}</caption>
            <thead className="sticky top-0 bg-background text-ink-subtext">
              <tr className="[&_th]:h-8 [&_th]:px-2 [&_th]:font-normal [&_th:first-child]:ps-5 [&_th:last-child]:pe-5">
                <th className="w-10 text-end">#</th>
                <th className="text-start">{m.experiments_climb_col_change()}</th>
                <th className="text-end">{m.experiments_climb_col_status()}</th>
              </tr>
            </thead>
            <tbody>
              {[...missing].reverse().map(({ ordinal, experiment, run }) => {
                const open = (intent: TabOpenIntent) => (run ? onOpenLogs(experiment, run.id, intent) : onOpen(experiment, intent));
                return (
                  <tr
                    key={experiment.id}
                    className="cursor-pointer border-t border-divider-subtle [&_td]:h-8 [&_td]:px-2 [&_td:first-child]:ps-5 [&_td:last-child]:pe-5 hover:bg-surface"
                    onClick={() => open("preview")}
                    onDoubleClick={() => open("keepOpen")}
                  >
                    <td className="text-end tabular-nums text-ink-subtext">{fmtNumber(ordinal)}</td>
                    <td dir="auto" className="max-w-0 truncate text-text">{experiment.title || experiment.slug}</td>
                    <td className="text-end">
                      {run ? <StatusBadge {...runDisplay(run)} className="justify-end text-xs" /> : <span className="text-ink-subtext">{m.experiments_climb_not_run()}</span>}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        ) : (
        <table className="w-full border-collapse text-xs">
          <caption className="sr-only">{m.experiments_climb_improvements()}</caption>
          <thead className="sticky top-0 bg-background text-ink-subtext">
            <tr className="[&_th]:h-8 [&_th]:px-2 [&_th]:font-normal [&_th:first-child]:ps-5 [&_th:last-child]:pe-5">
              <th className="w-10 text-end">#</th>
              <th className="text-start">{m.experiments_climb_col_change()}</th>
              <th className="text-end">{label}</th>
              <th className="text-end">{m.experiments_climb_col_gain()}</th>
              <th className="text-end">{m.experiments_climb_col_total()}</th>
            </tr>
          </thead>
          <tbody>
            {[...kept].reverse().map((point) => {
              const step = gain(point);
              const total = point === baseline ? null : sinceBaseline(point.value);
              return (
                <tr
                  key={point.experiment.id}
                  className={`cursor-pointer border-t border-divider-subtle [&_td]:h-8 [&_td]:px-2 [&_td:first-child]:ps-5 [&_td:last-child]:pe-5 hover:bg-surface ${point === hovered ? "bg-surface" : ""}`}
                  onMouseEnter={() => setHoverId(point.experiment.id)}
                  onMouseLeave={() => setHoverId(null)}
                  onClick={() => onOpen(point.experiment, "preview")}
                  onDoubleClick={() => onOpen(point.experiment, "keepOpen")}
                >
                  <td className="text-end tabular-nums text-ink-subtext">{fmtNumber(point.ordinal)}</td>
                  <td dir="auto" className="max-w-0 truncate text-text">{point.experiment.title || point.experiment.slug}</td>
                  <td className="text-end tabular-nums text-text">{fmt(point.value)}</td>
                  <td className="text-end tabular-nums text-ink-green">{step === null ? <span className="text-ink-subtext">{m.experiments_climb_baseline()}</span> : signed(step)}</td>
                  <td className="text-end tabular-nums text-ink-subtext">{total === null ? "—" : ltr(percent.format(total))}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
        )}
      </div>
    </div>
  );
}

function ClimbReadout({ point, at, box, spec, better }: { point: Measured; at: { x: number; y: number }; box: { width: number; height: number }; spec: SignalSpec | undefined; better: "lower" | "higher" }) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const card = ref.current;
    if (!card) return;
    const { offsetWidth: w, offsetHeight: h } = card;
    const left = at.x > box.width / 2 ? at.x - w - 14 : at.x + 14;
    card.style.left = `${Math.max(8, Math.min(left, box.width - w - 8))}px`;
    card.style.top = `${Math.max(8, Math.min(at.y - 12, box.height - h - 8))}px`;
  });
  const title = point.experiment.title || point.experiment.slug;
  const delta = point.bestBefore === null ? null : point.value - point.bestBefore;
  const improved = delta !== null && (better === "lower" ? delta < 0 : delta > 0);
  return (
    <div
      ref={ref}
      className="pointer-events-none absolute z-10 flex w-72 max-w-[calc(100%-1rem)] flex-col gap-1.5 rounded-md border border-border bg-background px-3 py-2.5 text-xs text-ink-subtext shadow-popover"
    >
      <span className="text-subtext">{m.experiments_climb_number({ number: fmtNumber(point.ordinal) })}</span>
      <b dir="auto" className="line-clamp-2 font-medium text-text">{title}</b>
      <span className="flex items-baseline gap-2">
        <b className="text-sm font-medium tabular-nums text-text">{figure(spec, point.value)}</b>
        {point.live
          ? <span>{m.experiments_climb_still_running()}</span>
          : point.bestBefore === null
          ? <span>{m.experiments_climb_baseline()}</span>
          : improved
          ? <span className="text-ink-green">{m.experiments_climb_new_best({ delta: figure(spec, Math.abs(delta)) })}</span>
          : <span>{m.experiments_climb_vs_best({ best: figure(spec, point.bestBefore) })}</span>}
      </span>
      {point.experiment.description && <span dir="auto" className="line-clamp-3">{point.experiment.description}</span>}
      <span className="flex items-center gap-3">
        <StatusBadge {...runDisplay(point.run)} className="text-xs" />
        <RunTiming run={point.run} className="inline-flex text-xs" />
      </span>
    </div>
  );
}
