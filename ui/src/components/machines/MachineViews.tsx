import { useState, type ReactNode } from "react";
import { ArrowLeft, ChevronRight, TriangleAlert } from "lucide-react";
import type { createDialogs, DialogContentProps } from "../../dialog";
import { fmtBytes, fmtNumber, fmtPercent } from "../../i18n";
import { m } from "../../paraglide/messages.js";
import { getLocale } from "../../paraglide/runtime.js";
import { BackendLogo } from "../BackendLogos";
import { DialogContent, IconButton, Spinner, Tooltip } from "../ui";
import { cn } from "../ui/cn";
import { gpuCounts, history, useAgentMachine, useComputeGroups, type ActiveRun, type AgentMachine, type ComputeGroup, type FleetTarget, type GpuSample, type Holder, type MachineSample } from "./usage";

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
  }
}

function gpuTip(sample: MachineSample, gpu: GpuSample) {
  return [
    m.metrics_gpu_on_machine({ index: fmtNumber(gpu.index), machine: sample.name, model: gpu.model }),
    holderWords(gpu.holder),
    gpu.util === null ? m.metrics_not_reported() : m.metrics_busy_percent({ percent: fmtPercent(gpu.util) }),
    gpu.memUsed === null || gpu.memTotal === null ? null : m.metrics_memory_of({ used: fmtBytes(gpu.memUsed), total: fmtBytes(gpu.memTotal) }),
  ].filter(Boolean).join("\n");
}

export function UsageLine({ sample, gpus = true }: { sample: MachineSample; gpus?: boolean }) {
  if (!sample.live) return <span className="min-w-0 truncate text-xs text-subtext">{sample.gap}</span>;

  const mem = memPercent(sample);
  const counts = gpuCounts([sample]);
  const [onlyGpu] = sample.gpus;
  const used = counts.total - counts.free;
  return (
    <span className="flex min-w-0 items-center gap-1.5 text-xs whitespace-nowrap tabular-nums text-subtext">
      {sample.cpu && <span>{m.metrics_line_cpu({ percent: fmtPercent(sample.cpu.percent) })}</span>}
      {mem !== null && <span className={memTone(mem)}>{m.metrics_line_mem({ percent: fmtPercent(mem) })}</span>}
      {gpus && sample.gpus.length === 1 && onlyGpu.util !== null && <span>{m.metrics_line_gpu({ percent: fmtPercent(onlyGpu.util) })}</span>}
      {gpus && sample.gpus.length > 1 && counts.unknown === 0 && (
        <Tooltip content={m.metrics_gpus_in_use({ used: fmtNumber(used), total: fmtNumber(counts.total) })}>
          <span>{m.metrics_line_gpus({ used: fmtNumber(used), total: fmtNumber(counts.total) })}</span>
        </Tooltip>
      )}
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
  const counts = gpuCounts([sample]);
  const gpuSeries = history(`${sample.key}:gpu`);
  const gpuNow = gpuSeries?.at(-1);
  return (
    <span className="flex w-full flex-col gap-2.5">
      <span className="flex items-center gap-2 text-xs text-subtext">
        <span className="min-w-0 flex-1 truncate">{sample.hardware}</span>
        <ChevronRight size={14} className="shrink-0 rtl:-scale-x-100" aria-hidden="true" />
      </span>
      {sample.cpu && (
        <GlanceMetric label={m.metrics_cpu()} value={fmtPercent(sample.cpu.percent)}>
          <Spark series={history(`${sample.key}:cpu`)} className="h-6 text-subtext" />
        </GlanceMetric>
      )}
      {mem !== null && (
        <GlanceMetric label={m.metrics_memory()} value={fmtPercent(mem)} tone={memTone(mem)}>
          <Spark series={history(`${sample.key}:mem`)} className="h-6 text-subtext" />
        </GlanceMetric>
      )}
      {sample.gpus.length > 0 && gpuNow !== undefined && (
        <GlanceMetric
          label={sample.gpus.length === 1 ? m.metrics_gpu() : m.metrics_glance_gpus({ used: fmtNumber(counts.total - counts.free), total: fmtNumber(counts.total) })}
          value={fmtPercent(gpuNow)}
        >
          <Spark series={gpuSeries} className="h-6 text-accent-teal" />
          {sample.gpus.length > 1 && <GpuCells sample={sample} />}
        </GlanceMetric>
      )}
    </span>
  );
}

export function GpuCells({ sample }: { sample: MachineSample }) {
  return (
    <span className="flex flex-wrap gap-0.5">
      {sample.gpus.map((gpu) => {
        const mem = gpuMemPercent(gpu);
        const nearFull = mem !== null && mem >= 97;
        return (
          <Tooltip key={gpu.index} content={gpuTip(sample, gpu)} className="shrink-0">
            <span
              aria-label={gpuTip(sample, gpu)}
              className={cn(
                "relative flex h-4 w-2.5 overflow-hidden rounded-xs border",
                gpu.holder.kind === "run" ? "border-accent-teal-border bg-accent-teal-subtle"
                  : gpu.holder.kind === "user" || gpu.holder.kind === "shared" ? "border-border-strong bg-border-strong"
                    : gpu.holder.kind === "free" ? "border-border-strong bg-transparent"
                      : "border-dashed border-border-strong bg-background",
                nearFull && "border-accent-red",
              )}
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

function Spark({ series, className }: { series: number[] | undefined; className?: string }) {
  const width = 120;
  const height = 28;
  const values = series && series.length >= 2 ? series : [series?.[0] ?? 0, series?.[0] ?? 0];
  const step = width / (values.length - 1);
  const points = values.map((value, i) => `${(i * step).toFixed(1)},${(height - 1 - (Math.max(0, Math.min(100, value)) / 100) * (height - 2)).toFixed(1)}`);
  const line = `M ${points.join(" L ")}`;
  return (
    <svg viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" className={cn("h-7 w-full", className)} aria-hidden="true">
      <path d={`${line} L ${width},${height} L 0,${height} Z`} fill="currentColor" opacity={0.12} />
      <path d={line} fill="none" stroke="currentColor" strokeWidth={1.25} vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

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
  return <span className={cn("size-2 rounded-full", holder.kind === "run" ? "bg-accent-teal" : holder.kind === "user" || holder.kind === "shared" ? "bg-muted" : "border border-border-strong")} />;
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

function GpuRow({ sample, gpu }: { sample: MachineSample; gpu: GpuSample }) {
  const mem = gpuMemPercent(gpu);
  const sensors = sample.gpus.some((each) => each.tempC !== null || each.powerW !== null);
  const memoryShown = gpu.memUsed !== null || gpu.memTotal !== null;
  const gpuMemory = gpu.memUsed === null
    ? "—"
    : gpu.memTotal === null
      ? fmtBytes(gpu.memUsed)
      : `${fmtBytes(gpu.memUsed)} / ${fmtBytes(gpu.memTotal)}`;
  const power = gpu.powerW === null
    ? "—"
    : gpu.powerCapW === null
      ? m.metrics_watts({ value: fmtNumber(Math.round(gpu.powerW)) })
      : m.metrics_watts_of({ value: fmtNumber(Math.round(gpu.powerW)), limit: fmtNumber(Math.round(gpu.powerCapW)) });
  const stalled = gpu.holder.kind === "run" && gpu.util === 0;
  if (gpu.util === null && gpu.memUsed === null) {
    return (
      <div className="grid grid-cols-[2.5rem_minmax(0,1.4fr)_minmax(0,2fr)] items-center gap-3 border-t border-border-variant py-2 first:border-t-0">
        <span className="flex items-center gap-1.5 text-sm tabular-nums text-subtext"><HolderDot holder={gpu.holder} />{fmtNumber(gpu.index)}</span>
        <HolderLabel holder={gpu.holder} />
        <span className="text-sm text-subtext">{m.metrics_not_reported()}</span>
      </div>
    );
  }

  return (
    <div className={cn("grid items-center gap-3 border-t border-border-variant py-2 first:border-t-0", sensors ? "grid-cols-[2.5rem_minmax(0,1.4fr)_minmax(0,1fr)_minmax(0,1fr)_3.5rem_6.5rem]" : "grid-cols-[2.5rem_minmax(0,1.4fr)_minmax(0,1fr)_minmax(0,1fr)]")}>
      <span className="flex items-center gap-1.5 text-sm tabular-nums text-subtext"><HolderDot holder={gpu.holder} />{fmtNumber(gpu.index)}</span>
      <HolderLabel holder={gpu.holder} />
      <span className="flex min-w-0 flex-col">
        <span className={cn("flex items-baseline justify-between text-xs tabular-nums", stalled ? "text-accent-amber" : "text-subtext")}>
          <span>{stalled ? m.metrics_idle_while_running() : m.metrics_busy()}</span>
          <span className="text-text">{gpu.util === null ? "—" : fmtPercent(gpu.util)}</span>
        </span>
        <Spark series={history(`${sample.key}:gpu${gpu.index}`)} className={gpu.holder.kind === "run" ? "text-accent-teal" : "text-subtext"} />
      </span>
      {memoryShown ? (
        <span className="flex min-w-0 flex-col gap-1">
          <span className="flex items-baseline justify-between text-xs tabular-nums text-subtext">
            <span>{m.metrics_memory()}</span>
            <span className={cn(mem !== null && mem >= 97 ? "text-accent-red" : "text-text")}>
              {gpuMemory}
            </span>
          </span>
          {mem !== null && <MeterBar percent={mem} gpu />}
        </span>
      ) : <span />}
      {sensors && (
        <>
          <span className="text-end text-sm tabular-nums text-subtext">{gpu.tempC === null ? "—" : m.metrics_celsius({ value: fmtNumber(Math.round(gpu.tempC)) })}</span>
          <span className="text-end text-sm whitespace-nowrap tabular-nums text-subtext">{power}</span>
        </>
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

function gpuBreakdown(sample: MachineSample) {
  const counts = gpuCounts([sample]);
  return [
    counts.yours > 0 && m.metrics_count_yours({ count: fmtNumber(counts.yours) }),
    counts.others > 0 && m.metrics_count_others({ count: fmtNumber(counts.others) }),
    counts.free > 0 && m.metrics_count_free({ count: fmtNumber(counts.free) }),
    counts.unknown > 0 && m.metrics_count_not_visible({ count: fmtNumber(counts.unknown) }),
  ].filter(Boolean).join(" · ");
}

export function MachineDetail({ sample, backend, onBack }: { sample: MachineSample; backend: string; onBack?: () => void }) {
  const mem = memPercent(sample);
  const top = sample.processes.slice(0, 8);
  return (
    <div className="flex flex-col gap-4">
      <header className="flex items-start gap-3">
        {onBack && <IconButton aria-label={m.metrics_back()} onClick={onBack} className="-ms-1.5"><ArrowLeft size={16} className="rtl:-scale-x-100" /></IconButton>}
        <span className="mt-1"><BackendLogo kind={`${backend}_job`} size={18} /></span>
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <h2 className="m-0 text-lg font-medium" dir="auto">{sample.name}</h2>
          <span className="text-sm text-subtext">{sample.hardware}</span>
        </span>
        {sample.live && (
          <span className="flex items-center gap-1.5 text-xs text-subtext"><span className="size-1.5 rounded-full bg-accent-green motion-safe:animate-pulse" />{m.metrics_live()}</span>
        )}
      </header>
      {sample.gap && <Gap text={sample.gap} />}
      {sample.gaps.map((gap) => <Gap key={gap} text={gap} />)}
      {sample.live && (
        <>
          {sample.cpu && (
            <div className="grid grid-cols-3 gap-2">
              <Stat label={m.metrics_cpu()} value={fmtPercent(sample.cpu.percent)} sub={m.metrics_cores({ count: fmtNumber(sample.cpu.cores) })}>
                <Spark series={history(`${sample.key}:cpu`)} className="text-subtext" />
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
                <Spark series={history(`${sample.key}:mem`)} className="text-subtext" />
                {mem !== null && <MeterBar percent={mem} />}
              </Stat>
              <Stat label={m.metrics_disk()} value={sample.disk ? fmtPercent((sample.disk.used / sample.disk.total) * 100) : "—"} sub={sample.disk ? m.metrics_of({ used: fmtBytes(sample.disk.used), total: fmtBytes(sample.disk.total) }) : undefined}>
                <span className="h-7" />
                {sample.disk && <MeterBar percent={(sample.disk.used / sample.disk.total) * 100} />}
              </Stat>
            </div>
          )}
          {sample.gpus.length > 0 && (
            <section className="flex flex-col">
              <h3 className="m-0 mb-1 flex items-baseline gap-2 text-sm font-medium">
                {m.metrics_gpus()}
                <span className="text-xs font-normal text-subtext">{gpuBreakdown(sample)}</span>
              </h3>
              {sample.gpus.map((gpu) => <GpuRow key={gpu.index} sample={sample} gpu={gpu} />)}
            </section>
          )}
          {top.length > 0 && (
            <section className="flex flex-col">
              <h3 className="m-0 mb-1 text-sm font-medium">{m.metrics_processes()}</h3>
              {top.map((process) => (
                <div key={process.pid} className="grid grid-cols-[minmax(0,1fr)_4rem_5.5rem] items-center gap-3 border-t border-border-variant py-1.5 text-sm first:border-t-0">
                  <span className="truncate font-mono text-xs text-text" dir="ltr">{process.name}</span>
                  <span className="text-end tabular-nums text-subtext">{fmtPercent(process.cpuPercent)}</span>
                  <span className="text-end tabular-nums text-subtext">{fmtBytes(process.memBytes)}</span>
                </div>
              ))}
            </section>
          )}
        </>
      )}
    </div>
  );
}

export function groupSummary(group: ComputeGroup) {
  if (group.machines.length === 0) {
    if (group.state === "unreachable") return "";
    return group.runs.length ? m.metrics_count_running({ count: fmtNumber(group.runs.length) }) : m.metrics_nothing_running();
  }

  const counts = gpuCounts(group.machines.filter((sample) => sample.live));
  if (!counts.total) return "";
  return [
    counts.yours > 0 && m.metrics_count_yours({ count: fmtNumber(counts.yours) }),
    counts.free > 0 && m.metrics_count_free({ count: fmtNumber(counts.free) }),
    (new Intl.PluralRules(getLocale()).select(counts.total) === "one" ? m.metrics_gpu_count_one : m.metrics_gpu_count_other)({ count: fmtNumber(counts.total) }),
  ].filter(Boolean).join(" · ");
}

function nodeWords(sample: MachineSample) {
  if (!sample.live) return sample.gap ?? "";
  const runs = [...new Set(sample.gpus.flatMap((gpu) => gpu.holder.kind === "run" ? [gpu.holder.name] : []))];
  const counts = gpuCounts([sample]);
  return [
    ...runs,
    counts.others > 0 && m.metrics_count_others({ count: fmtNumber(counts.others) }),
    counts.free > 0 && m.metrics_count_free({ count: fmtNumber(counts.free) }),
    counts.unknown > 0 && m.metrics_count_not_visible({ count: fmtNumber(counts.unknown) }),
  ].filter(Boolean).join(" · ");
}

function NodeRow({ sample, onOpen }: { sample: MachineSample; onOpen: () => void }) {
  return (
    <button type="button" onClick={onOpen} className="grid w-full grid-cols-[minmax(0,10rem)_8rem_minmax(7rem,auto)_minmax(0,1fr)] items-center gap-3 rounded-md px-2 py-1.5 text-start hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus">
      <span className="truncate text-sm text-text" dir="auto">{sample.name}</span>
      {sample.live && sample.cpu ? <UsageLine sample={sample} gpus={false} /> : <span />}
      {sample.live ? <GpuCells sample={sample} /> : <span />}
      <span className="truncate text-sm text-subtext">{nodeWords(sample)}</span>
    </button>
  );
}

export function GroupDetail({ group, onOpenMachine }: { group: ComputeGroup; onOpenMachine: (key: string) => void }) {
  return (
    <div className="flex flex-col gap-3">
      <header className="flex items-start gap-3">
        <span className="mt-1"><BackendLogo kind={`${group.backend}_job`} size={18} /></span>
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <h2 className="m-0 text-lg font-medium" dir="auto">{group.name}</h2>
          <span className="text-sm text-subtext">{groupSummary(group)}</span>
        </span>
      </header>
      {group.gap && <Gap text={group.gap} />}
      {group.machines.length > 0 && (
        <div className="flex flex-col">
          {group.machines.map((sample) => <NodeRow key={sample.key} sample={sample} onOpen={() => onOpenMachine(sample.key)} />)}
        </div>
      )}
      {group.runs.length > 0 && (
        <div className="flex flex-col">
          {group.runs.map((entry) => (
            <div key={entry.runId} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-3 border-t border-border-variant py-2 first:border-t-0">
              <span className="truncate text-sm text-text">{entry.name}</span>
              <span className="text-sm text-subtext">{entry.gpu}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function FleetDialog({ target }: DialogContentProps<void> & { target: FleetTarget }) {
  const own = useAgentMachine(target.machine);
  const compute = useComputeGroups(target.machine, target.kind === "group" || target.key !== undefined);
  const [machineKey, setMachineKey] = useState<string | null>(target.kind === "machine" ? target.key ?? target.machine.id : null);
  const group = target.kind === "group" ? compute.groups.find((entry) => entry.key === target.group) ?? null : null;
  const fromGroups = compute.groups.flatMap((entry) => entry.machines.map((sample) => ({ sample, backend: entry.backend }))).find((entry) => entry.sample.key === machineKey);
  const shown = machineKey === target.machine.id && own ? { sample: own, backend: target.machine.session ? "ssh" : "local" } : fromGroups;
  const loading = compute.loading || (machineKey === target.machine.id && !own);

  return (
    <DialogContent className={cn("max-h-[85vh] overflow-y-auto", shown ? "w-240" : "w-180")}>
      {shown
        ? <MachineDetail sample={shown.sample} backend={shown.backend} onBack={group ? () => setMachineKey(null) : undefined} />
        : group
          ? <GroupDetail group={group} onOpenMachine={setMachineKey} />
          : compute.error
            ? <Gap text={compute.error} />
            : loading
              ? <span className="flex items-center gap-2 text-sm text-subtext"><Spinner />{m.metrics_loading()}</span>
              : <Gap text={m.metrics_gone()} />}
    </DialogContent>
  );
}

export function showFleetDialog(dialogs: ReturnType<typeof createDialogs>, target: FleetTarget) {
  dialogs.showCustomDialog({
    component: FleetDialog,
    props: { target },
    onConfirm: () => {},
    onCancel: "close",
  });
}

export function ComputeFleetSection({ machine, dialogs }: { machine: AgentMachine; dialogs: ReturnType<typeof createDialogs> }) {
  const own = useAgentMachine(machine);
  const compute = useComputeGroups(machine, true);
  return (
    <section className="mb-8">
      <h2 className="m-0 mb-3 text-lg">{m.metrics_machines()}</h2>
      <div className="flex flex-col gap-2">
        {own && (
          <button
            type="button"
            onClick={() => showFleetDialog(dialogs, { kind: "machine", machine })}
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
        {compute.error && <Gap text={compute.error} />}
        {compute.loading && <span className="flex items-center gap-2 px-1 text-sm text-subtext"><Spinner />{m.metrics_loading()}</span>}
        {compute.groups.map((group) => (
          <div key={group.key} className="rounded-lg border border-border p-1">
            <button
              type="button"
              onClick={() => showFleetDialog(dialogs, group.machines.length === 1 ? { kind: "machine", machine, key: group.machines[0].key } : { kind: "group", machine, group: group.key })}
              className="flex w-full items-center gap-3 rounded-md px-2 py-2 text-start hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus"
            >
              <BackendLogo kind={`${group.backend}_job`} size={18} />
              <span className="min-w-0 flex-1 truncate text-base text-text" dir="auto">{group.name}</span>
              <span className="shrink-0 text-sm tabular-nums text-subtext">{groupSummary(group)}</span>
            </button>
            {group.machines.length > 1 && (
              <div className="flex flex-col border-t border-border-variant pt-1">
                {group.machines.map((sample) => <NodeRow key={sample.key} sample={sample} onOpen={() => showFleetDialog(dialogs, { kind: "machine", machine, key: sample.key })} />)}
              </div>
            )}
            {group.machines.length === 1 && (
              <div className="flex items-center gap-3 border-t border-border-variant px-2 py-1.5">
                <UsageLine sample={group.machines[0]} gpus={false} />
                {group.machines[0].live && <GpuCells sample={group.machines[0]} />}
              </div>
            )}
            {group.machines.length === 0 && group.gap && (
              <p className="m-0 border-t border-border-variant px-2 py-1.5 text-sm text-subtext">{group.gap}</p>
            )}
          </div>
        ))}
      </div>
    </section>
  );
}

function RunUsage({ entry }: { entry: ActiveRun }) {
  if (entry.busy === null) return entry.unseen ? <span className="shrink-0 text-xs text-subtext">{m.metrics_not_reported()}</span> : null;
  if (entry.busy < 3) return <span className="shrink-0 text-xs text-accent-amber">{m.metrics_gpu_idle()}</span>;
  return <span className="shrink-0 text-xs tabular-nums text-subtext">{m.metrics_line_gpu({ percent: fmtPercent(entry.busy) })}</span>;
}

export function RunningMenuSection({ runs, dialogs, onOpen }: { runs: ActiveRun[]; dialogs: ReturnType<typeof createDialogs>; onOpen: () => void }) {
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
                showFleetDialog(dialogs, entry.target);
              }}
              className="flex min-h-8 shrink-0 items-center gap-2 rounded-sm px-2 py-1 text-start hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus"
            >
              <BackendLogo kind={`${entry.backend}_job`} size={14} />
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate text-sm text-text" dir="auto">{entry.name}</span>
                <span className="truncate text-xs text-subtext">{[entry.where, entry.gpuLabel].filter(Boolean).join(" · ")}</span>
              </span>
              <RunUsage entry={entry} />
            </button>
          ))}
        </div>
      </div>
    </>
  );
}
