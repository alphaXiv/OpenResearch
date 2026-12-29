import { useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { fmtNumber, type Run } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import { fmtSignal } from "@/utils/runs/monitor/format";
import type { SignalSpec } from "@/api/runMonitorTypes";
import { runActive, runDisplay } from "@/utils/runs/runDisplay";
import { getLocale } from "@/paraglide/runtime.js";
import { tabOpenGestureHandlers, type TabOpenIntent } from "@/utils/tabPreview";
import { StatusBadge } from "./StatusBadge";
import { RunTiming } from "./RunTiming";
import { useBoxSize } from "@/hooks/useBoxSize";
import { ticks } from "@/components/runs/blocks/Chart";
import { SEGMENTED_CLASS_NAME } from "@/components/ui";

type Better = "lower" | "higher";
type Axis = "experiment" | "time";
type ListView = "improvements" | "missing";

interface Reading {
  ordinal: number;
  experiment: LocalExperiment;
  run: Run;
  value: number;
  live: boolean;
  rerun: boolean;
  tentative: boolean;
  at: number;
}

interface Measured extends Reading {
  kept: boolean;
  bestBefore: number | null;
}

interface Missing {
  ordinal: number;
  experiment: LocalExperiment;
  run: Run | undefined;
  unavailable: boolean;
}

const MARGIN = { top: 16, end: 20, bottom: 56, start: 20 };
const LINE = 20;
const LABEL_MAX = 260;
const LABEL_GAP = 8;
const LABEL_COUNT = 4;
const CHAR_WIDTH = 6.5;
const HOVER_RADIUS = 18;
const TICK = 4;
const Y_TICK_SPACING = 56;
const X_TICK_SPACING = 80;
const TIME_TICK_SPACING = 120;
const SEGMENTED = `${SEGMENTED_CLASS_NAME} flex-none [&_button]:px-2 [&_button]:text-xs`;
const HEAD_ROW = "[&_th]:h-8 [&_th]:px-2 [&_th]:font-normal [&_th:first-child]:ps-5 [&_th:last-child]:pe-5";
const BODY_ROW = "cursor-pointer border-t border-divider-subtle [&_td]:h-8 [&_td]:px-2 [&_td:first-child]:ps-5 [&_td:last-child]:pe-5 hover:bg-surface";

const titleOf = (experiment: LocalExperiment) => experiment.title || experiment.slug;

const headlineOf = (run: Run) => {
  const headline = run.monitor?.headline;
  const value = headline?.value;
  return headline && typeof value === "number" && Number.isFinite(value) ? { name: headline.name, label: headline.label, value } : null;
};

export function measureClimb(experiments: LocalExperiment[], runs: Run[]) {
  const runsByExperiment = new Map<string, Run[]>();
  for (const run of runs) {
    const list = runsByExperiment.get(run.experimentId);
    if (list) list.push(run);
    else runsByExperiment.set(run.experimentId, [run]);
  }
  const ordered = [...experiments]
    .sort((a, b) => a.createdAt - b.createdAt)
    .map((experiment) => ({ experiment, runs: [...(runsByExperiment.get(experiment.id) ?? [])].sort((a, b) => b.createdAt - a.createdAt) }));
  const candidates = ordered.map(({ experiment, runs: own }) => {
    const settled = own.find((run) => !runActive(run.status) && headlineOf(run));
    const newest = own.at(0);
    const reading = [settled, newest].find((run) => run && headlineOf(run));
    return { experiment, own, newest, reading };
  });
  const counts = new Map<string, number>();
  for (const { reading } of candidates) {
    const headline = reading && headlineOf(reading);
    if (headline) counts.set(headline.name, (counts.get(headline.name) ?? 0) + 1);
  }
  const name = [...counts].sort((a, b) => b[1] - a[1])[0]?.[0];
  if (!name) return null;
  const spec = ordered.flatMap(({ runs: own }) => own).map((run) => run.monitor?.signals[name]).find((signal) => signal?.better);
  const better = spec?.better;
  if (!spec || !better || spec.labels) return null;

  let label = name;
  const readings: Reading[] = [];
  const missing: Missing[] = [];
  candidates.forEach(({ experiment, own, newest }, index) => {
    const run = own.find((candidate) => !runActive(candidate.status) && headlineOf(candidate)?.name === name) ?? (newest && headlineOf(newest)?.name === name ? newest : undefined);
    const headline = run && headlineOf(run);
    if (!run || !headline) {
      const monitor = newest?.monitor;
      const unavailable = !!newest && !runActive(newest.status) && (!monitor || !!monitor.unavailable);
      missing.push({ ordinal: index + 1, experiment, run: newest, unavailable });
      return;
    }
    label = headline.label || label;
    const live = runActive(run.status);
    readings.push({
      ordinal: index + 1,
      experiment,
      run,
      value: headline.value,
      live,
      rerun: !live && !!newest && runActive(newest.status),
      tentative: !live && run.monitor?.availability?.state === "rebuilding",
      at: run.endedAt ?? run.updatedAt,
    });
  });
  if (readings.length === 0) return null;
  return { label, spec, better, readings, missing, total: ordered.length };
}

type Climb = NonNullable<ReturnType<typeof measureClimb>>;

function plain(spec: SignalSpec, value: number) {
  const scaled = value * (spec.scale ?? 1);
  const size = Math.abs(scaled);
  if (spec.as || (size !== 0 && size < 1e-6)) return fmtSignal({ ...spec, digits: undefined }, value);
  const whole = size === 0 ? 0 : Math.floor(Math.log10(size)) + 1;
  const options: Intl.NumberFormatOptions = {
    maximumSignificantDigits: Math.min(21, Math.max(3, whole)),
    ...(spec.sign ? { signDisplay: "exceptZero" } : {}),
    ...(spec.unit === "%" ? { style: "unit", unit: "percent" } : {}),
  };
  return new Intl.NumberFormat(getLocale(), options).format(scaled);
}

function climb(readings: Reading[], better: Better): Measured[] {
  let best: number | null = null;
  return [...readings].sort((a, b) => a.ordinal - b.ordinal).map((point) => {
    const kept = point.run.status === "done" && (best === null || (better === "lower" ? point.value < best : point.value > best));
    const measured = { ...point, kept, bestBefore: best };
    if (kept) best = point.value;
    return measured;
  });
}

function Choices<T extends string>({ label, value, choices, onChange }: { label: string; value: T; choices: { id: T; label: string }[]; onChange: (id: T) => void }) {
  return (
    <div className={SEGMENTED} role="group" aria-label={label}>
      {choices.map((choice) => (
        <button key={choice.id} type="button" aria-pressed={value === choice.id} className={value === choice.id ? "active" : ""} onClick={() => onChange(choice.id)}>
          {choice.label}
        </button>
      ))}
    </div>
  );
}

function Row({ ordinal, title, open, active, onHover, onFocus, children }: { ordinal: number; title: string; open: (intent: TabOpenIntent) => void; active?: boolean; onHover?: (on: boolean) => void; onFocus?: (on: boolean) => void; children: ReactNode }) {
  return (
    <tr
      className={`${BODY_ROW} ${active ? "bg-surface" : ""}`}
      onMouseEnter={onHover && (() => onHover(true))}
      onMouseLeave={onHover && (() => onHover(false))}
      onClick={() => open("preview")}
      onDoubleClick={() => open("keepOpen")}
    >
      <td className="text-end tabular-nums text-ink-subtext">{fmtNumber(ordinal)}</td>
      <td className="max-w-0">
        <button
          type="button"
          data-keyboard-item
          dir="auto"
          className="block w-full truncate text-start text-text focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
          onFocus={onFocus && (() => onFocus(true))}
          onBlur={onFocus && (() => onFocus(false))}
          {...tabOpenGestureHandlers<HTMLButtonElement>(open, { stopPropagation: true })}
        >
          {title}
        </button>
      </td>
      {children}
    </tr>
  );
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
  const { label, spec, better, readings, missing, total } = measured;
  const [list, setList] = useState<ListView>("improvements");
  const [axis, setAxis] = useState<Axis>("experiment");
  const points = useMemo(() => climb(readings, better), [readings, better]);
  const [boxRef, { width, height }] = useBoxSize<HTMLDivElement>();
  const [hoverId, setHoverId] = useState<string | null>(null);
  const [focusId, setFocusId] = useState<string | null>(null);
  const percent = new Intl.NumberFormat(getLocale(), { style: "percent", signDisplay: "exceptZero", maximumFractionDigits: 2 });

  const kept = points.filter((point) => point.kept);
  const baseline = kept.at(0);
  const best = kept.at(-1);
  const showing = missing.length > 0 && (list === "missing" || kept.length === 0) ? "missing" : "improvements";
  const liveCount = points.filter((point) => point.live || point.rerun).length + missing.filter((entry) => entry.run && runActive(entry.run.status)).length;
  const loadingCount = points.filter((point) => point.tentative).length;
  const fmt = (value: number) => ltr(plain(spec, value));
  const unsigned = { ...spec, sign: undefined };
  const signed = (value: number) => `${value < 0 ? "−" : "+"}${plain(unsigned, Math.abs(value))}`;
  const sinceBaseline = (value: number) => (baseline && baseline.value !== 0 ? (value - baseline.value) / Math.abs(baseline.value) : null);
  const gain = (point: Measured) => (point.bestBefore === null ? null : point.value - point.bestBefore);
  const hover = (point: Measured) => (on: boolean) => setHoverId(on ? point.experiment.id : null);
  const focus = (point: Measured) => (on: boolean) => setFocusId(on ? point.experiment.id : null);

  const innerHeight = Math.max(0, height - MARGIN.top - MARGIN.bottom);
  const values = points.map((point) => point.value);
  const lo = Math.min(...values);
  const hi = Math.max(...values);
  const pad = (hi - lo) * 0.06 || Math.abs(hi) * 0.01 || 0.5;
  const [yLo, yHi] = [lo - pad, hi + pad];
  const yTicks = ticks(yLo, yHi, Math.max(2, Math.floor(innerHeight / Y_TICK_SPACING))).filter((tick) => tick >= yLo && tick <= yHi);
  const scale = spec.scale ?? 1;
  const tickStep = yTicks.length > 1 ? Math.abs((yTicks[1] - yTicks[0]) * scale) : 0;
  const tickDigits = tickStep > 0 ? Math.min(20, Math.max(0, -Math.floor(Math.log10(tickStep) + 1e-9))) : 3;
  const tickFormat = new Intl.NumberFormat(getLocale(), {
    minimumFractionDigits: tickDigits,
    maximumFractionDigits: tickDigits,
    ...(spec.unit === "%" ? { style: "unit", unit: "percent" } : {}),
  });
  const tickText = (tick: number) => tickFormat.format(tick * scale);
  const start = MARGIN.start + Math.max(0, ...yTicks.map((tick) => tickText(tick).length)) * CHAR_WIDTH + 12;
  const innerWidth = Math.max(0, width - start - MARGIN.end);
  const times = points.map((point) => point.at);
  const [firstAt, lastAt] = [Math.min(...times), Math.max(Math.max(...times), Math.min(...times) + 60_000)];
  const xPad = axis === "time" ? (lastAt - firstAt) * 0.02 : 0.3;
  const [xLo, xHi] = axis === "time" ? [firstAt - xPad, lastAt + xPad] : [1 - xPad, Math.max(total, 2) + xPad];
  const xOf = (point: Measured) => (axis === "time" ? point.at : point.ordinal);
  const xAt = (value: number) => start + ((value - xLo) / (xHi - xLo)) * innerWidth;
  const x = (point: Measured) => xAt(xOf(point));
  const y = (value: number) => MARGIN.top + (1 - (value - yLo) / (yHi - yLo)) * innerHeight;
  const timeFormat = new Intl.DateTimeFormat(getLocale(), lastAt - firstAt < 86_400_000 ? { hour: "numeric", minute: "2-digit" } : { month: "short", day: "numeric", hour: "numeric" });
  const timeSteps = Math.max(2, Math.floor(innerWidth / TIME_TICK_SPACING));
  const xLabel = (tick: number) => (axis === "time" ? timeFormat.format(tick) : fmtNumber(tick));
  const xTicks = (axis === "time"
    ? Array.from({ length: timeSteps + 1 }, (_, index) => firstAt + ((lastAt - firstAt) * index) / timeSteps)
    : ticks(1, Math.max(total, 2), Math.max(2, Math.floor(innerWidth / X_TICK_SPACING))).filter((tick) => Number.isInteger(tick) && tick >= 1)
  ).filter((tick, index, all) => index === 0 || xLabel(tick) !== xLabel(all[index - 1]));

  const stairPoints: Measured[] = [];
  for (const point of points.filter((candidate) => candidate.run.status === "done").sort((a, b) => x(a) - x(b))) {
    const last = stairPoints.at(-1);
    if (!last || (better === "lower" ? point.value < last.value : point.value > last.value)) stairPoints.push(point);
  }
  const stair = stairPoints.length === 0
    ? null
    : `${stairPoints.map((point, index) => (index === 0 ? `M${x(point)} ${y(point.value)}` : `H${x(point)} V${y(point.value)}`)).join(" ")} H${xAt(xHi)}`;
  const labels: { point: Measured; text: string; delta: string; left: number; base: number; right: number }[] = [];
  const biggest = kept
    .filter((point) => point.bestBefore !== null)
    .sort((a, b) => Math.abs(gain(b) ?? 0) - Math.abs(gain(a) ?? 0))
    .slice(0, LABEL_COUNT);
  for (const point of biggest) {
    const title = titleOf(point.experiment);
    const delta = signed(gain(point) ?? 0);
    const left = x(point) + LABEL_GAP;
    const base = y(point.value) - LABEL_GAP;
    const room = Math.min(LABEL_MAX, start + innerWidth - left) - (delta.length + 1) * CHAR_WIDTH;
    const chars = Math.floor(room / CHAR_WIDTH);
    if (chars < 12) continue;
    const text = title.length > chars ? `${title.slice(0, chars - 1)}…` : title;
    const right = left + (text.length + delta.length + 1) * CHAR_WIDTH;
    if (labels.some((placed) => left < placed.right + 6 && placed.left < right + 6 && Math.abs(placed.base - base) < 15)) continue;
    labels.push({ point, text, delta, left, base, right });
  }

  const hovered = points.find((point) => point.experiment.id === (hoverId ?? focusId)) ?? null;
  const step = (event: KeyboardEvent<HTMLDivElement>) => {
    const order = [...points].sort((a, b) => x(a) - x(b));
    const at = order.findIndex((point) => point.experiment.id === focusId);
    const keys: Record<string, number> = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: order.length - 1 };
    if (event.key in keys) {
      event.preventDefault();
      const next = order.at(Math.min(order.length - 1, Math.max(0, at < 0 && event.key === "ArrowLeft" ? order.length - 1 : keys[event.key])));
      setHoverId(null);
      setFocusId(next?.experiment.id ?? null);
    } else if ((event.key === "Enter" || event.key === " ") && hovered) {
      event.preventDefault();
      onOpen(hovered.experiment, event.key === "Enter" && (event.metaKey || event.ctrlKey) ? "keepOpen" : "preview");
    }
  };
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
  const openAt = (event: MouseEvent<HTMLDivElement>, intent: TabOpenIntent) => {
    const point = pointAt(event.clientX, event.clientY, event.currentTarget.getBoundingClientRect());
    if (point) onOpen(point.experiment, intent);
  };
  const axisLabel = axis === "time" ? m.experiments_climb_axis_time() : m.experiments_climb_axis();

  return (
    <div className="absolute inset-0 flex flex-col bg-background">
      <div className="flex flex-col gap-3 px-5 pt-4 pb-1">
        <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-6 gap-y-1">
          <h2 dir="auto" className="m-0 truncate text-base font-semibold text-text">{label}</h2>
          <Choices
            label={m.experiments_climb_axis_choice()}
            value={axis}
            onChange={setAxis}
            choices={[{ id: "experiment", label: m.experiments_climb_axis() }, { id: "time", label: m.experiments_climb_axis_time() }]}
          />
        </div>
        <p role="status" className="m-0 flex min-h-4 gap-4 text-xs text-ink-subtext">
          {liveCount > 0 && <span>{m.experiments_climb_running()} <span className="tabular-nums text-text">{fmtNumber(liveCount)}</span></span>}
          {loadingCount > 0 && <span>{m.experiments_climb_loading()} <span className="tabular-nums text-text">{fmtNumber(loadingCount)}</span></span>}
        </p>
      </div>
      <div
        ref={boxRef}
        dir="ltr"
        className={`relative min-h-60 flex-1 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:-outline-offset-2 ${hovered ? "cursor-pointer" : ""}`}
        tabIndex={0}
        role="group"
        aria-label={axis === "time" ? m.experiments_climb_chart_label_time({ label }) : m.experiments_climb_chart_label({ label })}
        aria-keyshortcuts="ArrowLeft ArrowRight Home End Enter"
        onKeyDown={step}
        onBlur={() => setFocusId(null)}
        onMouseMove={(event) => setHoverId(pointAt(event.clientX, event.clientY, event.currentTarget.getBoundingClientRect())?.experiment.id ?? null)}
        onMouseLeave={() => setHoverId(null)}
        onClick={(event) => openAt(event, "preview")}
        onDoubleClick={(event) => openAt(event, "keepOpen")}
      >
        {width > 0 && height > 0 && (
          <svg width={width} height={height} aria-hidden="true" className="absolute inset-0 overflow-visible text-xs">
            {yTicks.map((tick) => (
              <g key={tick}>
                <line x1={start} x2={start + innerWidth} y1={y(tick)} y2={y(tick)} stroke="var(--border-variant)" shapeRendering="crispEdges" />
                <line x1={start - TICK} x2={start} y1={y(tick)} y2={y(tick)} stroke="var(--subtext)" shapeRendering="crispEdges" />
                <text x={MARGIN.start} y={y(tick) + 4} className="fill-ink-subtext tabular-nums">{ltr(tickText(tick))}</text>
              </g>
            ))}
            {xTicks.map((tick) => (
              <line key={tick} x1={xAt(tick)} x2={xAt(tick)} y1={MARGIN.top} y2={MARGIN.top + innerHeight + TICK} stroke="var(--border-variant)" shapeRendering="crispEdges" />
            ))}
            <path d={`M${start} ${MARGIN.top} V${MARGIN.top + innerHeight} H${start + innerWidth}`} fill="none" stroke="var(--subtext)" shapeRendering="crispEdges" />
            {xTicks.map((tick) => (
              <g key={tick}>
                <line x1={xAt(tick)} x2={xAt(tick)} y1={MARGIN.top + innerHeight} y2={MARGIN.top + innerHeight + TICK} stroke="var(--subtext)" shapeRendering="crispEdges" />
                <text x={xAt(tick)} y={MARGIN.top + innerHeight + LINE - 2} textAnchor="middle" className="fill-ink-subtext tabular-nums">{xLabel(tick)}</text>
              </g>
            ))}
            <text x={start + innerWidth / 2} y={MARGIN.top + innerHeight + LINE * 2 - 2} textAnchor="middle" className="fill-ink-subtext">{axisLabel}</text>
            {stair && <path d={stair} fill="none" stroke="var(--mark-green)" strokeWidth="1.75" />}
            {points.filter((point) => !point.kept && !point.live).map((point) => (
              <circle key={point.experiment.id} cx={x(point)} cy={y(point.value)} r={point === hovered ? 4.5 : 3} fill={point === hovered ? "var(--text)" : "var(--subtext)"} />
            ))}
            {points.filter((point) => point.live).map((point) => (
              <circle key={point.experiment.id} cx={x(point)} cy={y(point.value)} r={point === hovered ? 5.5 : 4.5} fill="var(--base)" stroke="var(--mark-blue)" strokeWidth="1.75" strokeDasharray="2.5 1.5" className="motion-safe:animate-[or-pulse_1.2s_ease-in-out_infinite]" />
            ))}
            {labels.map(({ point, text, delta, left, base }) => (
              <text key={point.experiment.id} x={left} y={base} stroke="var(--base)" strokeWidth="3" strokeLinejoin="round" paintOrder="stroke" className="pointer-events-none fill-ink-green">
                {text}
                <tspan dx="6" className="fill-ink-subtext tabular-nums">{ltr(delta)}</tspan>
              </text>
            ))}
            {best && <circle cx={x(best)} cy={y(best.value)} r={9} fill="var(--mark-green)" fillOpacity="0.15" stroke="var(--mark-green)" strokeWidth="1.5" />}
            {kept.map((point) => (
              <circle key={point.experiment.id} cx={x(point)} cy={y(point.value)} r={point === hovered ? 5 : 3.5} fill="var(--mark-green)" stroke="var(--base)" />
            ))}
            {points.filter((point) => point.rerun).map((point) => (
              <circle key={point.experiment.id} cx={x(point)} cy={y(point.value)} r={7.5} fill="none" stroke="var(--mark-blue)" strokeWidth="1.5" strokeDasharray="2.5 1.5" className="motion-safe:animate-[or-pulse_1.2s_ease-in-out_infinite]" />
            ))}
          </svg>
        )}
        <p aria-live="polite" className="sr-only">{focusId && hovered ? `${m.experiments_climb_number({ number: fmtNumber(hovered.ordinal) })}, ${titleOf(hovered.experiment)}, ${plain(spec, hovered.value)}` : ""}</p>
        {hovered && <ClimbReadout point={hovered} at={{ x: x(hovered), y: y(hovered.value) }} box={{ width, height }} spec={spec} />}
      </div>
      <div className="flex shrink-0 flex-wrap justify-center gap-x-5 gap-y-1 px-5 pb-3 text-xs text-ink-subtext">
        {best && (
          <span className="inline-flex items-center gap-1.5">
            <svg width="16" height="8" aria-hidden="true"><line x1="0" x2="16" y1="4" y2="4" stroke="var(--mark-green)" strokeWidth="1.75" /></svg>
            {m.experiments_climb_legend_best()}
            <span className="font-semibold tabular-nums text-ink-green">{fmt(best.value)}</span>
          </span>
        )}
        <span className="inline-flex items-center gap-1.5">
          <svg width="8" height="8" aria-hidden="true"><circle cx="4" cy="4" r="3.5" fill="var(--mark-green)" /></svg>
          {m.experiments_climb_legend_kept()}
        </span>
        <span className="inline-flex items-center gap-1.5">
          <svg width="8" height="8" aria-hidden="true"><circle cx="4" cy="4" r="3" fill="var(--subtext)" /></svg>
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
          <Choices
            label={m.experiments_climb_list_choice()}
            value={showing}
            onChange={setList}
            choices={[
              { id: "improvements", label: m.experiments_climb_improvements() },
              { id: "missing", label: m.experiments_climb_no_result({ count: fmtNumber(missing.length) }) },
            ]}
          />
        </div>
      )}
      {(showing === "missing" || kept.length > 0) && (
        <div className={`max-h-[38%] min-h-0 shrink scroll-pt-8 overflow-auto ${missing.length > 0 ? "" : "border-t border-divider-subtle"}`} data-keyboard-list>
          <table className="w-full border-collapse text-xs" aria-label={showing === "missing" ? m.experiments_climb_no_result({ count: fmtNumber(missing.length) }) : m.experiments_climb_improvements()}>
            <thead className="sticky top-0 bg-background text-ink-subtext">
              <tr className={HEAD_ROW}>
                <th className="w-10 text-end">#</th>
                <th className="w-1/2 text-start">{m.experiments_climb_axis()}</th>
                {showing === "missing" ? (
                  <th className="text-end">{m.experiments_climb_col_status()}</th>
                ) : (
                  <>
                    <th dir="auto" className="text-end">{label}</th>
                    <th className="text-end">{m.experiments_climb_col_gain()}</th>
                    <th className="text-end">{m.experiments_climb_col_total()}</th>
                  </>
                )}
              </tr>
            </thead>
            <tbody>
              {showing === "missing"
                ? [...missing].reverse().map(({ ordinal, experiment, run, unavailable }) => (
                    <Row key={experiment.id} ordinal={ordinal} title={titleOf(experiment)} open={(intent) => (run ? onOpenLogs(experiment, run.id, intent) : onOpen(experiment, intent))}>
                      <td className="text-end">
                        {!run
                          ? <span className="text-ink-subtext">{m.experiments_climb_not_run()}</span>
                          : unavailable
                          ? <span className="text-ink-subtext">{m.experiments_climb_result_unavailable()}</span>
                          : <StatusBadge {...runDisplay(run)} className="justify-end text-xs" />}
                      </td>
                    </Row>
                  ))
                : [...kept].reverse().map((point) => {
                    const step = gain(point);
                    const change = point === baseline ? null : sinceBaseline(point.value);
                    return (
                      <Row key={point.experiment.id} ordinal={point.ordinal} title={titleOf(point.experiment)} open={(intent) => onOpen(point.experiment, intent)} active={point === hovered} onHover={hover(point)} onFocus={focus(point)}>
                        <td className="text-end tabular-nums text-text">{fmt(point.value)}</td>
                        <td className="text-end tabular-nums text-ink-green">{step === null ? <span className="text-ink-subtext">{m.experiments_climb_baseline()}</span> : ltr(signed(step))}</td>
                        <td className="text-end tabular-nums text-ink-subtext">{change === null ? "" : ltr(percent.format(change))}</td>
                      </Row>
                    );
                  })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

function ClimbReadout({ point, at, box, spec }: { point: Measured; at: { x: number; y: number }; box: { width: number; height: number }; spec: SignalSpec }) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const card = ref.current;
    if (!card) return;
    const { offsetWidth: w, offsetHeight: h } = card;
    const left = at.x > box.width / 2 ? at.x - w - 14 : at.x + 14;
    card.style.left = `${Math.max(8, Math.min(left, box.width - w - 8))}px`;
    card.style.top = `${Math.max(8, Math.min(at.y - 12, box.height - h - 8))}px`;
  }, [at.x, at.y, box.width, box.height, point]);
  let verdict: ReactNode = null;
  if (point.live) verdict = m.experiments_climb_still_running();
  else if (point.tentative) verdict = m.experiments_climb_loading();
  else if (point.kept && point.bestBefore === null) verdict = m.experiments_climb_baseline();
  else if (point.kept && point.bestBefore !== null) verdict = <span className="text-ink-green">{m.experiments_climb_new_best({ delta: ltr(plain({ ...spec, sign: undefined }, Math.abs(point.value - point.bestBefore))) })}</span>;
  else if (point.bestBefore !== null) verdict = m.experiments_climb_vs_best({ best: ltr(plain(spec, point.bestBefore)) });
  return (
    <div
      ref={ref}
      className="pointer-events-none absolute z-10 flex w-72 max-w-[calc(100%-1rem)] flex-col gap-1.5 rounded-md border border-border bg-background px-3 py-2.5 text-xs text-ink-subtext shadow-popover"
    >
      <span>{m.experiments_climb_number({ number: fmtNumber(point.ordinal) })}</span>
      <b dir="auto" className="line-clamp-2 font-medium text-text">{titleOf(point.experiment)}</b>
      <span className="flex items-baseline gap-2">
        <b className="text-sm font-medium tabular-nums text-text">{ltr(plain(spec, point.value))}</b>
        <span>{verdict}</span>
      </span>
      {point.experiment.description && <span dir="auto" className="line-clamp-3">{point.experiment.description}</span>}
      <span className="flex items-center gap-3">
        <StatusBadge {...runDisplay(point.run)} className="text-xs" />
        <RunTiming run={point.run} className="inline-flex text-xs" />
      </span>
    </div>
  );
}
