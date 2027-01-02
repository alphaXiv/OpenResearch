import { useState, type ReactNode } from "react";
import { ArrowLeft, ChevronRight, TriangleAlert } from "lucide-react";
import { fmtDuration, timeAgo } from "@/api/api";
import type { createDialogs, DialogContentProps } from "@/components/ui/dialogs";
import { fmtBytes, fmtNumber, fmtPercent } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { BackendLogo } from "./BackendLogos";
import { Button, DialogContent, IconButton, Spinner, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { fmtMoney } from "./Usage";
import { average, BREAK_MS, gpuCounts, history, plural, restOf, usageBlocked, useActiveRuns, useAgentMachines, useComputeGroups, useMachineSample, useRunList, WINDOW_MS, type ActiveRun, type AgentMachine, type Allocation, type ComputeGroup, type FleetTarget, type GpuSample, type Holder, type MachineSample, type RunPlace } from "@/utils/usage";

type Dialogs = ReturnType<typeof createDialogs>;

function memPercent(sample: MachineSample) {
  return sample.mem ? (sample.mem.used / sample.mem.total) * 100 : null;
}

function gpuMemPercent(gpu: GpuSample) {
  return gpu.memUsed !== null && gpu.memTotal ? (gpu.memUsed / gpu.memTotal) * 100 : null;
}

function memTone(percent: number | null) {
  if (percent === null) return "";
  if (percent >= 95) return "text-accent-red";
  if (percent >= 85) return "text-accent-amber";
  return "";
}

function pressure(percent: number) {
  if (percent >= 95) return "bg-accent-red";
  if (percent >= 85) return "bg-accent-amber";
  return "bg-subtext";
}

function holderWords(holder: Holder) {
  switch (holder.kind) {
    case "run": return holder.name;
    case "user": return [holder.user, holder.command].filter(Boolean).join(" · ") || m.metrics_other_process();
    case "shared": return m.metrics_shared();
    case "free": return m.metrics_free();
    case "unknown": return m.metrics_not_visible();
    default: return holder satisfies never;
  }
}

function gpuTip(machine: string, gpu: GpuSample) {
  return [
    m.metrics_gpu_on_machine({ index: fmtNumber(gpu.index), machine, model: gpu.model }),
    holderWords(gpu.holder),
    gpu.util === null ? m.metrics_not_reported() : m.metrics_busy_percent({ percent: fmtPercent(gpu.util) }),
    gpu.memUsed === null || gpu.memTotal === null ? null : m.metrics_memory_of({ used: fmtBytes(gpu.memUsed), total: fmtBytes(gpu.memTotal) }),
  ].filter(Boolean).join("\n");
}

export function UsageLine({ sample, gpus = true }: { sample: MachineSample; gpus?: boolean }) {
  if (!sample.live) return <span className="min-w-0 truncate text-xs text-subtext">{sample.gap}</span>;

  const mem = memPercent(sample);
  const counts = gpuCounts([sample]);
  const duty = average(sample.tpu?.devices.map((device) => device.dutyCycle ?? null) ?? []);
  const busy = average(sample.gpus.map((gpu) => gpu.util));
  return (
    <span className={cn("flex h-4 min-w-0 flex-wrap items-center gap-x-1.5 overflow-hidden text-xs whitespace-nowrap tabular-nums text-subtext", sample.stale && "opacity-60")}>
      {sample.cpu && <span>{m.metrics_line_cpu({ percent: fmtPercent(sample.cpu.percent) })}</span>}
      {mem !== null && <span className={memTone(mem)}>{m.metrics_line_mem({ percent: fmtPercent(mem) })}</span>}
      {duty !== null && <span>TPU {fmtPercent(duty)}</span>}
      {gpus && busy !== null && <span>{m.metrics_line_gpu({ percent: fmtPercent(busy) })}</span>}
      {gpus && busy === null && counts.total > 1 && counts.unknown === 0 && (
        <Tooltip content={m.metrics_gpus_in_use({ used: fmtNumber(counts.total - counts.free), total: fmtNumber(counts.total) })}>
          <span>{m.metrics_line_gpus({ used: fmtNumber(counts.total - counts.free), total: fmtNumber(counts.total) })}</span>
        </Tooltip>
      )}
    </span>
  );
}

function Freshness({ sample }: { sample: MachineSample }) {
  if (!sample.live) return null;
  if (sample.stale) {
    return <span className="shrink-0 text-xs text-subtext">{sample.readAt ? m.metrics_last_reading({ age: timeAgo(sample.readAt) }) : m.metrics_no_reading()}</span>;
  }
  return (
    <span className="flex shrink-0 items-center gap-1.5 text-xs text-subtext">
      <span className="size-1.5 rounded-full bg-accent-green motion-safe:animate-pulse" />
      {m.metrics_live()}
    </span>
  );
}

function GlanceMetric({ label, value, tone = "", children }: { label: string; value: string; tone?: string; children: ReactNode }) {
  return (
    <span className="flex flex-col gap-1">
      <span className="flex items-baseline justify-between gap-2 text-xs">
        <span className="text-subtext">{label}</span>
        <span className={cn("tabular-nums text-text", tone)}>{value}</span>
      </span>
      {children}
    </span>
  );
}

export function MachineGlance({ sample }: { sample: MachineSample }) {
  if (!sample.live) return <span className="text-sm text-subtext">{sample.gap}</span>;

  const mem = memPercent(sample);
  const busy = average(sample.gpus.map((gpu) => gpu.util));
  return (
    <span className="flex w-full flex-col gap-2.5">
      <span className="flex items-center gap-2 text-xs text-subtext">
        <span className="min-w-0 flex-1 truncate">{sample.hardware}</span>
        <ChevronRight size={14} className="shrink-0 rtl:-scale-x-100" aria-hidden="true" />
      </span>
      {busy !== null && (
        <GlanceMetric label={sample.gpus.length === 1 ? m.metrics_gpu() : plural(sample.gpus.length, m.metrics_gpu_count_one, m.metrics_gpu_count_other)} value={fmtPercent(busy)}>
          <Spark series={`${sample.key}:gpu`} className="h-6 text-accent-teal" />
          {sample.gpus.length > 1 && <MachineCells sample={sample} />}
        </GlanceMetric>
      )}
      {sample.cpu && (
        <GlanceMetric label={m.metrics_cpu()} value={fmtPercent(sample.cpu.percent)}>
          <Spark series={`${sample.key}:cpu`} className="h-6 text-subtext" />
        </GlanceMetric>
      )}
      {mem !== null && (
        <GlanceMetric label={m.metrics_memory()} value={fmtPercent(mem)} tone={memTone(mem)}>
          <Spark series={`${sample.key}:mem`} className="h-6 text-subtext" />
        </GlanceMetric>
      )}
      <span className="flex items-center justify-between gap-2 text-xs text-subtext">
        <span>{m.metrics_last_two_minutes()}</span>
        <Freshness sample={sample} />
      </span>
    </span>
  );
}

function cellTone(holder: Holder["kind"]) {
  switch (holder) {
    case "run": return "border-accent-teal-border bg-accent-teal-subtle";
    case "user":
    case "shared": return "border-border-strong bg-border-strong";
    case "free": return "border-border-strong bg-transparent";
    case "unknown": return "border-dashed border-border-strong bg-background";
    default: return holder satisfies never;
  }
}

export function GpuCells({ name, gpus, allocation }: { name: string; gpus: GpuSample[]; allocation: Allocation | null }) {
  if (!gpus.length) return allocation ? <AllocationCells allocation={allocation} /> : null;

  return (
    <span className="flex flex-wrap gap-0.5">
      {gpus.map((gpu) => {
        const mem = gpuMemPercent(gpu);
        const tip = gpuTip(name, gpu);
        return (
          <Tooltip key={gpu.index} content={tip} className="shrink-0">
            <span
              role="img"
              aria-label={tip}
              className={cn("relative flex h-4 w-2.5 overflow-hidden rounded-xs border", cellTone(gpu.holder.kind), mem !== null && mem >= 97 && "border-accent-red")}
            >
              {gpu.util !== null && gpu.util > 0 && (
                <span className={cn("absolute inset-x-0 bottom-0", gpu.holder.kind === "run" ? "bg-accent-teal" : "bg-muted")} style={{ height: `${Math.min(100, gpu.util)}%` }} />
              )}
            </span>
          </Tooltip>
        );
      })}
    </span>
  );
}

function MachineCells({ sample }: { sample: MachineSample }) {
  return <GpuCells name={sample.name} gpus={sample.gpus} allocation={sample.allocation} />;
}

function allocationParts(allocation: Allocation) {
  const rest = restOf(allocation);
  return [
    ...allocation.runs.map((run) => ({ kind: "run" as const, count: run.count, words: `${run.name} · ${fmtNumber(run.count)}` })),
    { kind: "user" as const, count: allocation.others ?? 0, words: m.metrics_count_others({ count: fmtNumber(allocation.others ?? 0) }) },
    allocation.others === null
      ? { kind: "unknown" as const, count: rest, words: m.metrics_count_not_visible({ count: fmtNumber(rest) }) }
      : { kind: "free" as const, count: rest, words: m.metrics_count_free({ count: fmtNumber(rest) }) },
  ].filter((part) => part.count > 0);
}

function AllocationCells({ allocation }: { allocation: Allocation }) {
  return (
    <span className="flex flex-wrap gap-0.5">
      {allocationParts(allocation).map((part) => (
        <Tooltip key={part.words} content={part.words} className="flex shrink-0 gap-0.5">
          <span role="img" aria-label={part.words} className="flex gap-0.5">
            {Array.from({ length: part.count }, (_, i) => <span key={i} className={cn("h-4 w-2.5 rounded-xs border", cellTone(part.kind))} />)}
          </span>
        </Tooltip>
      ))}
    </span>
  );
}

function Spark({ series, className }: { series: string; className?: string }) {
  const width = 120;
  const height = 28;
  const points = history(series) ?? [];
  const now = Date.now();
  const x = (t: number) => Math.max(0, ((t - (now - WINDOW_MS)) / WINDOW_MS) * width);
  const y = (v: number) => height - 1 - (Math.max(0, Math.min(100, v)) / 100) * (height - 2);
  const runs: { t: number; v: number }[][] = [];
  for (const point of points) {
    const run = runs.at(-1);
    const last = run?.at(-1);
    if (run && last && point.t - last.t <= BREAK_MS) run.push(point);
    else runs.push([point]);
  }

  return (
    <svg viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" className={cn("h-7 w-full", className)} aria-hidden="true">
      <line x1={0} x2={width} y1={height - 0.5} y2={height - 0.5} stroke="currentColor" opacity={0.2} vectorEffect="non-scaling-stroke" />
      {runs.map((run) => {
        const drawn = run.length === 1 ? [run[0], { t: run[0].t + POINT_MS, v: run[0].v }] : run;
        const line = `M ${drawn.map((point) => `${x(point.t).toFixed(1)},${y(point.v).toFixed(1)}`).join(" L ")}`;
        const start = x(drawn[0].t).toFixed(1);
        const end = x(drawn[drawn.length - 1].t).toFixed(1);
        return (
          <g key={run[0].t}>
            <path d={`${line} L ${end},${height} L ${start},${height} Z`} fill="currentColor" opacity={0.12} />
            <path d={line} fill="none" stroke="currentColor" strokeWidth={1.25} vectorEffect="non-scaling-stroke" />
          </g>
        );
      })}
    </svg>
  );
}

const POINT_MS = 1_000;

function Stat({ label, value, sub, children }: { label: string; value: string; sub?: string; children?: ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col gap-1 rounded-lg border border-border-variant p-3">
      <span className="text-xs text-subtext">{label}</span>
      <span className="flex items-baseline gap-1.5">
        <span className="text-lg font-medium tabular-nums text-text">{value}</span>
        {sub && <span className="truncate text-xs text-subtext">{sub}</span>}
      </span>
      {children}
    </div>
  );
}

function MeterBar({ percent, gpu = false }: { percent: number; gpu?: boolean }) {
  const fill = gpu ? (percent >= 97 ? "bg-accent-red" : "bg-subtext") : pressure(percent);
  return (
    <span className="relative block h-1.5 w-full overflow-hidden rounded-full bg-border-variant">
      <span className={cn("absolute inset-y-0 start-0 rounded-full", fill)} style={{ width: `${Math.min(100, percent)}%` }} />
    </span>
  );
}

function HolderDot({ holder }: { holder: Holder }) {
  return <span className={cn("size-2 shrink-0 rounded-full", holder.kind === "run" ? "bg-accent-teal" : holder.kind === "user" || holder.kind === "shared" ? "bg-muted" : "border border-border-strong")} />;
}

function HolderLabel({ holder }: { holder: Holder }) {
  if (holder.kind === "run") return <span className="truncate text-sm text-text">{holder.name}</span>;
  if (holder.kind === "user") {
    return (
      <span className="flex min-w-0 flex-col">
        <span className="truncate text-sm text-subtext">{holder.user ?? m.metrics_other_process()}</span>
        {holder.command && <span className="truncate font-mono text-xs text-subtext" dir="ltr">{holder.command}</span>}
      </span>
    );
  }
  return <span className="text-sm text-subtext">{holderWords(holder)}</span>;
}

function GpuCard({ sample, gpu, owner = true }: { sample: MachineSample; gpu: GpuSample; owner?: boolean }) {
  const mem = gpuMemPercent(gpu);
  const stalled = gpu.holder.kind === "run" && gpu.idle;
  const memory = gpu.memUsed === null ? null
    : gpu.memTotal === null ? fmtBytes(gpu.memUsed)
      : m.metrics_of({ used: fmtBytes(gpu.memUsed), total: fmtBytes(gpu.memTotal) });
  const power = gpu.powerW === null ? null
    : gpu.powerCapW === null ? m.metrics_watts({ value: fmtNumber(Math.round(gpu.powerW)) })
      : m.metrics_watts_of({ value: fmtNumber(Math.round(gpu.powerW)), limit: fmtNumber(Math.round(gpu.powerCapW)) });
  const sensors = [gpu.tempC === null ? null : m.metrics_celsius({ value: fmtNumber(Math.round(gpu.tempC)) }), power].filter(Boolean).join(" · ");

  return (
    <div className="flex min-w-0 flex-col gap-2 rounded-lg border border-border-variant p-3">
      <span className="flex min-w-0 items-center gap-2 text-xs text-subtext">
        <HolderDot holder={gpu.holder} />
        <span className="shrink-0 tabular-nums">{m.metrics_gpu_index({ index: fmtNumber(gpu.index) })}</span>
        <span className="min-w-0 truncate">{gpu.model}</span>
        {sensors && <span className="ms-auto shrink-0 whitespace-nowrap tabular-nums">{sensors}</span>}
      </span>
      {owner && <HolderLabel holder={gpu.holder} />}
      <span className="flex items-baseline justify-between gap-2">
        <span className={cn("text-xs", stalled ? "text-accent-amber" : "text-subtext")}>{stalled ? m.metrics_idle_while_running() : m.metrics_busy()}</span>
        <span className="text-lg font-medium tabular-nums text-text">{gpu.util === null ? "—" : fmtPercent(gpu.util)}</span>
      </span>
      {gpu.util === null
        ? <span className="text-xs text-subtext">{m.metrics_not_reported()}</span>
        : <Spark series={`${sample.key}:gpu${gpu.index}`} className={cn("h-8", gpu.holder.kind === "run" ? "text-accent-teal" : "text-subtext")} />}
      {memory && (
        <span className="flex flex-col gap-1">
          <span className="flex items-baseline justify-between text-xs tabular-nums text-subtext">
            <span>{m.metrics_memory()}</span>
            <span className={cn(mem !== null && mem >= 97 ? "text-accent-red" : "text-text")}>{memory}</span>
          </span>
          {mem !== null && <MeterBar percent={mem} gpu />}
        </span>
      )}
    </div>
  );
}

function Gap({ text }: { text: string }) {
  return (
    <p className="m-0 flex items-start gap-2 rounded-lg bg-accent-amber-subtle px-3 py-2 text-sm text-text">
      <TriangleAlert size={14} className="mt-0.5 shrink-0 text-accent-amber" aria-hidden="true" />
      {text}
    </p>
  );
}

function Note({ text }: { text: string }) {
  return <p className="m-0 text-sm text-subtext">{text}</p>;
}

function Loading({ text = m.metrics_loading() }: { text?: string }) {
  return <span className="flex items-center gap-2 text-sm text-subtext"><Spinner />{text}</span>;
}

function gpuBreakdown(sample: MachineSample) {
  const counts = gpuCounts([sample]);
  return [
    counts.yours > 0 && m.metrics_count_yours({ count: fmtNumber(counts.yours) }),
    counts.others > 0 && m.metrics_count_others({ count: fmtNumber(counts.others) }),
    counts.free > 0 && m.metrics_count_free({ count: fmtNumber(counts.free) }),
    counts.unknown > 0 && m.metrics_count_not_visible({ count: fmtNumber(counts.unknown) }),
  ].filter(Boolean).join(" · ");
}

function SectionTitle({ title, detail, aside }: { title: string; detail?: string; aside?: ReactNode }) {
  return (
    <h3 className="m-0 mb-2 flex items-baseline gap-2 text-sm font-medium">
      {title}
      {detail && <span className="min-w-0 truncate text-xs font-normal text-subtext">{detail}</span>}
      {aside && <span className="ms-auto shrink-0 text-xs font-normal text-subtext">{aside}</span>}
    </h3>
  );
}

function GpuSection({ sample, owner = true }: { sample: MachineSample; owner?: boolean }) {
  if (sample.gpus.length > 0) {
    return (
      <section className="flex flex-col">
        <SectionTitle title={m.metrics_gpus()} detail={owner ? gpuBreakdown(sample) : undefined} aside={m.metrics_last_two_minutes()} />
        <div className={cn("grid gap-2", sample.gpus.length > 1 && "grid-cols-2")}>
          {sample.gpus.map((gpu) => <GpuCard key={gpu.index} sample={sample} gpu={gpu} owner={owner} />)}
        </div>
      </section>
    );
  }
  if (!sample.allocation) return null;

  return (
    <section className="flex flex-col gap-2">
      <SectionTitle title={m.metrics_gpus()} detail={gpuBreakdown(sample)} />
      <AllocationCells allocation={sample.allocation} />
      <Note text={m.metrics_allocation_only()} />
    </section>
  );
}

function SystemStats({ sample }: { sample: MachineSample }) {
  if (!sample.cpu) return null;

  const mem = memPercent(sample);
  return (
    <div className="grid grid-cols-3 gap-2">
      <Stat label={m.metrics_cpu()} value={fmtPercent(sample.cpu.percent)} sub={plural(sample.cpu.cores, m.metrics_cores_one, m.metrics_cores_other)}>
        <Spark series={`${sample.key}:cpu`} className="text-subtext" />
        {sample.cpu.perCore.length > 0 && (
          <span className="flex h-2 gap-px" aria-hidden="true">
            {sample.cpu.perCore.map((core, i) => (
              <span key={i} className="relative flex-1 overflow-hidden bg-border-variant">
                <span className="absolute inset-x-0 bottom-0 bg-subtext" style={{ height: `${Math.min(100, core)}%` }} />
              </span>
            ))}
          </span>
        )}
      </Stat>
      <Stat label={m.metrics_memory()} value={mem === null ? "—" : fmtPercent(mem)} sub={sample.mem ? m.metrics_of({ used: fmtBytes(sample.mem.used), total: fmtBytes(sample.mem.total) }) : undefined}>
        <Spark series={`${sample.key}:mem`} className="text-subtext" />
        {mem !== null && <MeterBar percent={mem} />}
      </Stat>
      <Stat label={m.metrics_disk()} value={sample.disk ? fmtPercent((sample.disk.used / sample.disk.total) * 100) : "—"} sub={sample.disk ? m.metrics_of({ used: fmtBytes(sample.disk.used), total: fmtBytes(sample.disk.total) }) : undefined}>
        <span className="h-7" />
        {sample.disk && <MeterBar percent={(sample.disk.used / sample.disk.total) * 100} />}
      </Stat>
    </div>
  );
}

function Processes({ sample }: { sample: MachineSample }) {
  const top = sample.processes.slice(0, 8);
  if (!top.length) return null;

  const row = "grid grid-cols-[minmax(0,1fr)_4rem_5.5rem] items-center gap-3";
  return (
    <section className="flex flex-col">
      <SectionTitle title={m.metrics_processes()} />
      <div className={cn(row, "pb-1 text-xs text-subtext")}>
        <span>{m.metrics_process()}</span>
        <span className="text-end">{m.metrics_cpu()}</span>
        <span className="text-end">{m.metrics_memory()}</span>
      </div>
      {top.map((process) => (
        <div key={process.pid} className={cn(row, "border-t border-border-variant py-1.5 text-sm")}>
          <span className="truncate font-mono text-xs text-text" dir="ltr">{process.name}</span>
          <span className="text-end tabular-nums text-subtext">{fmtPercent(process.cpuPercent)}</span>
          <span className="text-end tabular-nums text-subtext">{fmtBytes(process.memBytes)}</span>
        </div>
      ))}
    </section>
  );
}

function Header({ backend, title, detail, onBack, aside }: { backend: string; title: string; detail: string; onBack?: () => void; aside?: ReactNode }) {
  return (
    <header className="flex items-start gap-3">
      {onBack && <IconButton aria-label={m.metrics_back()} onClick={onBack} className="-ms-1.5"><ArrowLeft size={16} className="rtl:-scale-x-100" /></IconButton>}
      <span className="mt-1"><BackendLogo kind={`${backend}_job`} size={18} /></span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <h2 className="m-0 text-lg font-medium break-words" dir="auto">{title}</h2>
        <span className="text-sm text-subtext">{detail}</span>
      </span>
      {aside}
    </header>
  );
}

export function MachineDetail({ sample, backend, onBack }: { sample: MachineSample; backend: string; onBack?: () => void }) {
  return (
    <div className="flex flex-col gap-5">
      <Header backend={backend} title={sample.name} detail={sample.hardware} onBack={onBack} aside={<Freshness sample={sample} />} />
      {sample.gap && (sample.live ? <Gap text={sample.gap} /> : <Note text={sample.gap} />)}
      {sample.gaps.map((gap) => <Gap key={gap} text={gap} />)}
      {sample.live && (
        <>
          {sample.tpu && (
            <section>
              <SectionTitle title={`TPU · ${sample.tpu.topology}`} detail={m.metrics_busy()} />
              <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                {sample.tpu.devices.map((device) => (
                  <Stat key={device.index} label={`TPU ${device.index}`} value={device.dutyCycle == null ? "—" : fmtPercent(device.dutyCycle)}
                    sub={device.memoryUsedBytes != null && device.memoryTotalBytes
                      ? m.metrics_of({ used: fmtBytes(device.memoryUsedBytes), total: fmtBytes(device.memoryTotalBytes) }) : undefined}>
                    {device.dutyCycle != null && <MeterBar percent={device.dutyCycle} />}
                  </Stat>
                ))}
              </div>
            </section>
          )}
          <GpuSection sample={sample} owner={backend !== "kaggle"} />
          <SystemStats sample={sample} />
          <Processes sample={sample} />
        </>
      )}
    </div>
  );
}

function runDetail(entry: ActiveRun) {
  const started = entry.run.startedAt ?? null;
  return [
    entry.requested,
    entry.where,
    started && fmtDuration(Date.now() - started),
    entry.spend && entry.spend.micros > 0 && m.metrics_so_far({ cost: fmtMoney(entry.spend.micros, entry.spend.currency) }),
  ].filter(Boolean).join(" · ");
}

function PlaceSection({ entry, place, onOpenMachine }: { entry: ActiveRun; place: RunPlace; onOpenMachine: (key: string) => void }) {
  const { machine } = place;
  const open = machine && (
    <Button size="small" variant="ghost" className="-my-1" onClick={() => onOpenMachine(machine.key)}>{m.metrics_open_machine()}</Button>
  );
  const many = entry.places.length > 1;

  if (place.own) {
    return (
      <section className="flex flex-col gap-3">
        {(many || machine) && <SectionTitle title={place.name} aside={open} />}
        {place.gap && <Gap text={place.gap} />}
        {place.own.gaps.map((gap) => <Gap key={gap} text={gap} />)}
        <GpuSection sample={place.own} owner={false} />
        <SystemStats sample={place.own} />
        {!many && <Processes sample={place.own} />}
      </section>
    );
  }

  const held = place.held ? plural(place.held, m.metrics_holds_gpus_one, m.metrics_holds_gpus_other) : null;
  const scoped = machine && place.gpus.length ? { ...machine, gpus: place.gpus } : null;
  return (
    <section className="flex flex-col gap-3">
      <SectionTitle title={place.name} detail={held ?? undefined} aside={open} />
      {place.gap && <Gap text={place.gap} />}
      {machine && !machine.live && machine.gap && <Note text={machine.gap} />}
      {scoped ? <GpuSection sample={scoped} owner={false} />
        : machine?.allocation && place.held ? <Note text={m.metrics_allocation_only()} /> : null}
      {machine?.live && machine.cpu && (
        <span className="flex items-center gap-2 text-xs text-subtext">
          <span>{m.metrics_whole_machine()}</span>
          <UsageLine sample={machine} gpus={false} />
        </span>
      )}
    </section>
  );
}

function RunDetail({ entry, error, onOpenMachine }: { entry: ActiveRun; error: string | null; onOpenMachine: (key: string) => void }) {
  const fresh = entry.places.map((place) => place.own ?? place.machine).find((sample) => sample?.live) ?? null;
  return (
    <div className="flex flex-col gap-5">
      <Header backend={entry.backend} title={entry.name} detail={runDetail(entry)} aside={fresh && <Freshness sample={fresh} />} />
      {entry.note && <Note text={entry.note} />}
      {entry.places.map((place) => <PlaceSection key={place.key} entry={entry} place={place} onOpenMachine={onOpenMachine} />)}
      {entry.places.length === 0 && !entry.note && (
        error ? <Gap text={error} /> : <Loading text={entry.run.status === "starting" ? m.status_starting() : undefined} />
      )}
    </div>
  );
}

export function groupSummary(group: ComputeGroup) {
  const counts = gpuCounts(group.machines.filter((sample) => sample.live));
  if (!counts.total) return "";
  return [
    counts.yours > 0 && m.metrics_count_yours({ count: fmtNumber(counts.yours) }),
    counts.free > 0 && m.metrics_count_free({ count: fmtNumber(counts.free) }),
    plural(counts.total, m.metrics_gpu_count_one, m.metrics_gpu_count_other),
  ].filter(Boolean).join(" · ");
}

function nodeWords(sample: MachineSample) {
  if (!sample.live) return sample.gap ?? "";
  const runs = [...new Set([
    ...sample.gpus.flatMap((gpu) => gpu.holder.kind === "run" ? [gpu.holder.name] : []),
    ...(sample.gpus.length ? [] : sample.allocation?.runs.map((run) => run.name) ?? []),
  ])];
  return [...runs, gpuBreakdown(sample)].filter(Boolean).join(" · ");
}

function NodeRow({ sample, onOpen }: { sample: MachineSample; onOpen: () => void }) {
  return (
    <button type="button" onClick={onOpen} className="grid w-full grid-cols-[minmax(0,10rem)_8rem_minmax(7rem,auto)_minmax(0,1fr)] items-center gap-3 rounded-md px-2 py-1.5 text-start hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus">
      <span className="truncate text-sm text-text" dir="auto">{sample.name}</span>
      {sample.live && sample.cpu ? <UsageLine sample={sample} gpus={false} /> : <span />}
      {sample.live ? <MachineCells sample={sample} /> : <span />}
      <span className="truncate text-sm text-subtext">{nodeWords(sample)}</span>
    </button>
  );
}

export function GroupDetail({ group, onOpenMachine }: { group: ComputeGroup; onOpenMachine: (key: string) => void }) {
  return (
    <div className="flex flex-col gap-3">
      <Header backend={group.backend} title={group.name} detail={groupSummary(group)} />
      {group.gap && (group.machines.length === 0 ? <Gap text={group.gap} /> : <Note text={group.gap} />)}
      {group.pending && <Loading />}
      <div className="flex flex-col">
        {group.machines.map((sample) => <NodeRow key={sample.key} sample={sample} onOpen={() => onOpenMachine(sample.key)} />)}
      </div>
    </div>
  );
}

function FleetDialog({ target }: DialogContentProps<void> & { target: FleetTarget }) {
  const machine = useAgentMachines().all.find((entry) => entry.id === target.machine);
  if (!machine) return <DialogContent className="w-180"><Note text={m.metrics_not_connected()} /></DialogContent>;
  return <FleetDetails machine={machine} target={target} />;
}

function FleetDetails({ machine, target }: { machine: AgentMachine; target: FleetTarget }) {
  const own = useMachineSample(machine);
  const compute = useComputeGroups(machine, target.kind !== "machine" || target.key !== undefined);
  const list = useRunList(machine, target.kind === "run");
  const runs = useActiveRuns([machine], target.kind === "run");
  const [machineKey, setMachineKey] = useState<string | null>(target.kind === "machine" ? target.key ?? machine.id : null);
  const group = target.kind === "group" ? compute.groups.find((entry) => entry.key === target.group) ?? null : null;
  const run = target.kind === "run" ? runs.find((entry) => entry.run.id === target.runId) ?? null : null;
  const fromGroups = compute.groups.flatMap((entry) => entry.machines.map((sample) => ({ sample, backend: entry.backend }))).find((entry) => entry.sample.key === machineKey);
  const shown = machineKey === machine.id && own ? { sample: own, backend: machine.session ? "ssh" : "local" } : fromGroups;
  const back = group || run ? () => setMachineKey(null) : undefined;
  const loading = compute.loading || compute.groups.some((entry) => entry.pending) || (machineKey === machine.id && !own) || (target.kind === "run" && list.isPending);
  const error = compute.error ?? list.error?.message ?? null;

  return (
    <DialogContent className={cn("max-h-[85vh] overflow-y-auto", shown || run ? "w-240" : "w-180")}>
      {shown ? <MachineDetail sample={shown.sample} backend={shown.backend} onBack={back} />
        : run ? <RunDetail entry={run} error={compute.error} onOpenMachine={setMachineKey} />
          : group ? <GroupDetail group={group} onOpenMachine={setMachineKey} />
            : error ? <Gap text={error} />
              : loading ? <Loading />
                : <Note text={m.metrics_gone()} />}
    </DialogContent>
  );
}

export function showFleetDialog(dialogs: Dialogs, target: FleetTarget) {
  dialogs.showCustomDialog({
    component: FleetDialog,
    props: { target },
    onConfirm: () => {},
    onCancel: "close",
  });
}

export function ComputeFleetSection({ machine, dialogs }: { machine: AgentMachine; dialogs: Dialogs }) {
  const own = useMachineSample(machine);
  const compute = useComputeGroups(machine, true);
  return (
    <section className="mb-8">
      <h2 className="m-0 mb-3 text-lg">{m.metrics_machines()}</h2>
      <div className="flex flex-col gap-2">
        {own && (
          <button
            type="button"
            onClick={() => showFleetDialog(dialogs, { kind: "machine", machine: machine.id })}
            className="flex w-full items-center gap-3 rounded-lg border border-border px-3 py-2.5 text-start hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus"
          >
            <BackendLogo kind={machine.session ? "ssh_job" : "local_job"} size={18} />
            <span className="flex min-w-0 flex-1 flex-col">
              <span className="truncate text-base text-text" dir="auto">{own.name}</span>
              <span className="truncate text-sm text-subtext">{own.hardware}</span>
            </span>
            <UsageLine sample={own} />
          </button>
        )}
        {compute.error && !usageBlocked(machine) && <Gap text={compute.error} />}
        {compute.loading && <Loading />}
        {compute.groups.map((group) => {
          const [only] = group.machines;
          return (
            <div key={group.key} className="rounded-lg border border-border p-1">
              <button
                type="button"
                onClick={() => showFleetDialog(dialogs, group.machines.length === 1 ? { kind: "machine", machine: machine.id, key: only.key } : { kind: "group", machine: machine.id, group: group.key })}
                className="flex w-full items-center gap-3 rounded-md px-2 py-2 text-start hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus"
              >
                <BackendLogo kind={`${group.backend}_job`} size={18} />
                <span className="min-w-0 flex-1 truncate text-base text-text" dir="auto">{group.name}</span>
                <span className="shrink-0 text-sm tabular-nums text-subtext">{group.pending ? m.metrics_loading() : groupSummary(group)}</span>
              </button>
              {group.machines.length > 1 && (
                <div className="flex flex-col border-t border-border-variant pt-1">
                  {group.machines.map((sample) => <NodeRow key={sample.key} sample={sample} onOpen={() => showFleetDialog(dialogs, { kind: "machine", machine: machine.id, key: sample.key })} />)}
                </div>
              )}
              {group.machines.length === 1 && (
                <div className="flex items-center gap-3 border-t border-border-variant px-2 py-1.5">
                  <UsageLine sample={only} gpus={group.backend === "kaggle"} />
                  {group.backend === "kaggle" && only.hardware && <span className="min-w-0 flex-1 truncate text-xs text-subtext">{only.hardware}</span>}
                  {only.live && <MachineCells sample={only} />}
                </div>
              )}
              {group.gap && (
                <p className={cn("m-0 border-t border-border-variant px-2 py-1.5 text-sm", group.machines.length === 0 ? "text-accent-amber" : "text-subtext")}>{group.gap}</p>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}

function runLoad(entry: ActiveRun) {
  if (entry.busy !== null) return m.metrics_line_gpu({ percent: fmtPercent(entry.busy) });
  return entry.cpu === null ? null : m.metrics_line_cpu({ percent: fmtPercent(entry.cpu) });
}

function RunUsage({ entry }: { entry: ActiveRun }) {
  if (entry.stale) return <span className="shrink-0 text-xs text-subtext">{m.metrics_no_reading()}</span>;
  if (entry.idle) return <span className="shrink-0 text-xs text-accent-amber">{m.metrics_gpu_idle()}</span>;
  return <span className="shrink-0 text-xs tabular-nums text-subtext">{runLoad(entry)}</span>;
}

export function RunningMenuSection({ runs, dialogs, onOpen }: { runs: ActiveRun[]; dialogs: Dialogs; onOpen: () => void }) {
  if (runs.length === 0) return null;

  return (
    <>
      <div className="my-1 border-t border-border-variant" />
      <div role="group" aria-label={m.metrics_running_experiments()} className="flex flex-col gap-0.5">
        <span className="px-2 pt-1 pb-1 text-xs font-medium text-subtext">{m.metrics_running_experiments()}</span>
        <div className="flex max-h-60 flex-col gap-0.5 overflow-y-auto">
          {runs.map((entry) => (
            <button
              key={entry.run.id}
              type="button"
              onClick={() => {
                onOpen();
                showFleetDialog(dialogs, { kind: "run", machine: entry.agent.id, runId: entry.run.id });
              }}
              className="flex min-h-8 shrink-0 items-center gap-2 rounded-sm px-2 py-1 text-start hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus"
            >
              <BackendLogo kind={`${entry.backend}_job`} size={14} />
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate text-sm text-text" dir="auto">{entry.name}</span>
                <span className="truncate text-xs text-subtext">{[entry.where, entry.requested].filter(Boolean).join(" · ")}</span>
              </span>
              <RunUsage entry={entry} />
            </button>
          ))}
        </div>
      </div>
    </>
  );
}

export function RunUsagePeek({ entry, onOpen }: { entry: ActiveRun; onOpen: () => void }) {
  const gpus = entry.places.flatMap((place) => place.gpus);
  const held = entry.places.reduce((sum, place) => sum + (place.held ?? 0), 0);
  const machine = entry.places.length === 1 ? entry.places[0].machine : null;
  const shared = machine?.live && machine.cpu
    ? [m.metrics_whole_machine(), m.metrics_line_cpu({ percent: fmtPercent(machine.cpu.percent) })].join(" · ")
    : null;
  const load = runLoad(entry) ?? shared;
  if (!held && !load) return null;

  const allocation = gpus.length || !held ? null : { total: held, model: null, runs: [{ runId: entry.run.id, name: entry.name, count: held }], others: 0 };
  const words = [
    load,
    entry.requested,
    entry.spend && entry.spend.micros > 0 ? m.metrics_so_far({ cost: fmtMoney(entry.spend.micros, entry.spend.currency) }) : null,
  ].filter(Boolean).join(" · ");
  return (
    <button
      type="button"
      onClick={onOpen}
      className={cn("mt-1.5 flex w-full min-w-0 items-center gap-2 rounded-sm text-start text-xs text-ink-subtext hover:text-text focus-visible:outline-2 focus-visible:outline-focus-border", entry.stale && "opacity-60")}
    >
      <GpuCells name={entry.where} gpus={gpus} allocation={allocation} />
      <span className="min-w-0 truncate tabular-nums">{words}</span>
    </button>
  );
}
