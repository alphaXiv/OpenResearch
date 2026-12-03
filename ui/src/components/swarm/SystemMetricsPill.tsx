import { Popover } from "@base-ui/react/popover";
import { useQuery } from "@tanstack/react-query";
import { Cpu, HardDrive, MemoryStick } from "lucide-react";
import { useContext, useEffect, useId, useMemo, useState } from "react";
import type { SystemMetrics } from "../../api";
import { m } from "../../paraglide/messages.js";
import { useWorkspace } from "../../workspace";
import { WorkspaceDomContext } from "../../WorkspaceDom";
import { Button } from "../ui";
import { cn } from "../ui/cn";

const HISTORY_LEN = 60;
const POLL_MS = 2_500;

function formatGiB(bytes: number): string {
  const gib = bytes / (1024 ** 3);
  return gib >= 100 ? `${Math.round(gib)}` : gib.toFixed(1);
}

function formatMemCompact(bytes: number): string {
  const mib = bytes / (1024 ** 2);
  if (mib >= 1024) return `${(mib / 1024).toFixed(1)}G`;
  return `${Math.round(mib)}M`;
}

function formatRate(bytesPerSec: number): string {
  if (bytesPerSec < 1024) return `${Math.round(bytesPerSec)} B/s`;
  const kib = bytesPerSec / 1024;
  if (kib < 1024) return `${Math.round(kib)} KB/s`;
  const mib = kib / 1024;
  return `${mib >= 10 ? mib.toFixed(0) : mib.toFixed(1)} MB/s`;
}

function pressureColor(percent: number): string {
  if (percent >= 90) return "text-accent-red";
  if (percent >= 75) return "text-accent-amber";
  return "text-text";
}

function pressureAccent(percent: number): string {
  if (percent >= 90) return "text-accent-red";
  if (percent >= 75) return "text-accent-amber";
  return "text-accent-teal";
}

function pressureBarColor(percent: number): string {
  if (percent >= 90) return "bg-accent-red";
  if (percent >= 75) return "bg-accent-amber";
  return "bg-accent-teal";
}

function isAgentOrOrxProcess(name: string): boolean {
  const lower = name.toLowerCase();
  return (
    lower === "orx"
    || lower.includes("claude")
    || lower.includes("codex")
    || lower.includes("opencode")
    || lower.includes("gemini")
    || lower.includes("node")
    || lower.includes("python")
  );
}

function graphPaths(samples: number[], width: number, height: number, maxValue: number, pad: number) {
  const ceiling = Math.max(1, maxValue);
  const values = samples.length >= 2 ? samples : [samples[0] ?? 0, samples[0] ?? 0];
  const step = width / (values.length - 1);
  const points = values.map((value, idx) => {
    const frac = Math.max(0, Math.min(ceiling, value)) / ceiling;
    return `${(idx * step).toFixed(1)},${(height - pad - frac * (height - 2 * pad)).toFixed(1)}`;
  });
  const line = `M ${points.join(" L ")}`;
  return { line, area: `${line} L ${width},${height} L 0,${height} Z` };
}

function Sparkline({ samples, percent }: { samples: number[]; percent: number }) {
  const width = 24;
  const height = 14;
  const { line, area } = graphPaths(samples, width, height, 100, 2);
  return (
    <svg
      viewBox={`0 0 ${width} ${height}`}
      width={width + 2}
      height={height + 2}
      className={cn("shrink-0 border border-border-variant bg-background", pressureAccent(percent))}
      aria-hidden="true"
    >
      <path d={area} fill="currentColor" fillOpacity="0.22" />
      <path d={line} fill="none" stroke="currentColor" strokeWidth="1.25" />
    </svg>
  );
}

function AreaGraph({
  samples,
  secondarySamples,
  maxValue = 100,
  height = 68,
  toneClass,
  secondaryToneClass = "text-accent-blue-strong",
}: {
  samples: number[];
  secondarySamples?: number[];
  maxValue?: number;
  height?: number;
  toneClass: string;
  secondaryToneClass?: string;
}) {
  const gradId = useId();
  const width = 260;
  const pad = 3;
  const primary = graphPaths(samples, width, height, maxValue, pad);
  const secondary = secondarySamples && secondarySamples.length >= 2
    ? graphPaths(secondarySamples, width, height, maxValue, pad)
    : null;

  return (
    <svg
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      className={cn("w-full overflow-hidden rounded-lg border border-border-variant bg-surface", toneClass)}
      style={{ height }}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={gradId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="currentColor" stopOpacity="0.32" />
          <stop offset="100%" stopColor="currentColor" stopOpacity="0.03" />
        </linearGradient>
      </defs>
      {[0.25, 0.5, 0.75].map((frac) => {
        const y = height - pad - frac * (height - 2 * pad);
        return (
          <line
            key={frac}
            x1={0}
            y1={y}
            x2={width}
            y2={y}
            stroke="currentColor"
            strokeOpacity="0.14"
            strokeDasharray="2 3"
            strokeWidth="1"
          />
        );
      })}
      <path d={primary.area} fill={`url(#${gradId})`} />
      <path d={primary.line} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
      {secondary && (
        <path
          d={secondary.line}
          fill="none"
          stroke="currentColor"
          strokeWidth="1.25"
          strokeDasharray="3 2"
          strokeOpacity="0.7"
          className={secondaryToneClass}
        />
      )}
    </svg>
  );
}

function SegmentedMeter({ percent, segments = 12 }: { percent: number; segments?: number }) {
  const filled = Math.round((Math.max(0, Math.min(100, percent)) / 100) * segments);
  return (
    <div className="flex items-center gap-[2px]" aria-hidden="true">
      {Array.from({ length: segments }).map((_, idx) => {
        const active = idx < filled;
        const frac = (idx + 1) / segments;
        const color = !active
          ? "bg-border-variant/70"
          : frac > 0.85
            ? "bg-accent-red"
            : frac > 0.65
              ? "bg-accent-amber"
              : "bg-accent-teal";
        return <span key={idx} className={cn("h-2 flex-1 rounded-[1.5px]", color)} />;
      })}
    </div>
  );
}

export function SystemMetricsPill() {
  const workspace = useWorkspace();
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [open, setOpen] = useState(false);
  const [sortBy, setSortBy] = useState<"cpu" | "mem">("cpu");
  const [visible, setVisible] = useState(() =>
    typeof document === "undefined" ? true : document.visibilityState === "visible",
  );
  const [cpuHistory, setCpuHistory] = useState<number[]>([]);
  const [memHistory, setMemHistory] = useState<number[]>([]);
  const [diskReadHistory, setDiskReadHistory] = useState<number[]>([]);
  const [diskWriteHistory, setDiskWriteHistory] = useState<number[]>([]);

  useEffect(() => {
    const onVis = () => setVisible(document.visibilityState === "visible");
    document.addEventListener("visibilitychange", onVis);
    return () => document.removeEventListener("visibilitychange", onVis);
  }, []);

  const query = useQuery<SystemMetrics>({
    queryKey: [...workspace.workspaceScope(), "systemMetrics"],
    queryFn: () => workspace.api.getSystemMetrics(),
    refetchInterval: visible ? POLL_MS : false,
    retry: false,
    staleTime: 1_500,
  });

  const { data } = query;
  const sampledAt = data?.sampledAt;
  const cpuPercent = data?.cpuPercent;
  const memPercent = data?.memPercent;
  const diskReadBytesPerSec = data?.diskReadBytesPerSec;
  const diskWriteBytesPerSec = data?.diskWriteBytesPerSec;
  useEffect(() => {
    if (sampledAt === undefined || cpuPercent === undefined || memPercent === undefined) return;
    setCpuHistory((prev) => [...prev.slice(-(HISTORY_LEN - 1)), cpuPercent]);
    setMemHistory((prev) => [...prev.slice(-(HISTORY_LEN - 1)), memPercent]);
    if (typeof diskReadBytesPerSec === "number") {
      setDiskReadHistory((prev) => [...prev.slice(-(HISTORY_LEN - 1)), diskReadBytesPerSec / (1024 * 1024)]);
    }
    if (typeof diskWriteBytesPerSec === "number") {
      setDiskWriteHistory((prev) => [...prev.slice(-(HISTORY_LEN - 1)), diskWriteBytesPerSec / (1024 * 1024)]);
    }
  }, [sampledAt, cpuPercent, memPercent, diskReadBytesPerSec, diskWriteBytesPerSec]);

  const sortedProcesses = useMemo(() => {
    if (!data) return [];
    return [...data.processes].sort((a, b) =>
      sortBy === "mem"
        ? b.memBytes - a.memBytes || b.cpuPercent - a.cpuPercent
        : b.cpuPercent - a.cpuPercent || b.memBytes - a.memBytes,
    );
  }, [data, sortBy]);

  if (!data) return null;

  const cpuRounded = Math.round(data.cpuPercent);
  const memUsedG = formatGiB(data.memUsedBytes);
  const memTotalG = formatGiB(data.memTotalBytes);
  const cpuPeak = cpuHistory.length > 0 ? Math.round(Math.max(...cpuHistory)) : cpuRounded;
  const memPeak = memHistory.length > 0 ? Math.round(Math.max(...memHistory)) : Math.round(data.memPercent);
  const diskPeakMb = Math.max(
    1,
    ...(diskReadHistory.length ? diskReadHistory : [0]),
    ...(diskWriteHistory.length ? diskWriteHistory : [0]),
  );
  const disk = data.diskUsedBytes != null && data.diskTotalBytes
    ? { used: data.diskUsedBytes, total: data.diskTotalBytes, percent: (data.diskUsedBytes / data.diskTotalBytes) * 100 }
    : null;
  const swapPct = data.swapUsedBytes != null && data.swapTotalBytes && data.swapTotalBytes > 0
    ? (data.swapUsedBytes / data.swapTotalBytes) * 100
    : null;

  return (
    <Popover.Root modal={false} open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        render={
          <Button
            type="button"
            size="small"
            variant="ghost"
            aria-label={m.swarm_metrics_aria()}
            className="h-7 gap-1.5 px-2 font-mono text-xs text-subtext tabular-nums [&:hover:not(:disabled)]:bg-hover-muted"
          />
        }
      >
        <Sparkline samples={cpuHistory} percent={data.cpuPercent} />
        <span className={cn("font-medium", pressureColor(data.cpuPercent))}>{cpuRounded}%</span>
        <Sparkline samples={memHistory} percent={data.memPercent} />
        <span className={pressureColor(data.memPercent)}>{memUsedG} GiB</span>
      </Popover.Trigger>

      <Popover.Portal container={portalContainer}>
        <Popover.Positioner
          className="z-70"
          positionMethod="fixed"
          side="top"
          align="start"
          sideOffset={6}
          collisionPadding={8}
        >
          <Popover.Popup className="w-[540px] max-w-[calc(100vw-2rem)] rounded-2xl border border-border bg-background p-3.5 shadow-menu outline-none">
            <div className="flex flex-col gap-3">
              <div className="rounded-xl border border-border-variant bg-surface/40 p-2.5">
                <div className="mb-2 flex items-baseline justify-between gap-2 text-xs">
                  <span className="inline-flex items-center gap-1.5 font-medium text-text">
                    <Cpu size={13} className="text-accent-teal" aria-hidden="true" />
                    <span>{data.cpuBrand ? `${data.cpuBrand} · ${data.cpuCores}c` : `${m.swarm_metrics_cpu()} · ${data.cpuCores}c`}</span>
                  </span>
                  <span className="flex items-center gap-2 font-mono tabular-nums">
                    <span className="text-2xs text-muted">max {cpuPeak}%</span>
                    <span className={cn("font-semibold", pressureColor(data.cpuPercent))}>
                      {data.cpuPercent.toFixed(0)}%
                    </span>
                  </span>
                </div>

                <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-[1.35fr_1fr]">
                  <div className="flex flex-col justify-between gap-1.5">
                    <AreaGraph
                      samples={cpuHistory}
                      height={76}
                      toneClass={pressureAccent(data.cpuPercent)}
                    />
                    {data.loadAvg && (
                      <div className="flex items-center justify-between text-2xs text-muted">
                        <span>{m.swarm_metrics_load()}</span>
                        <span className="font-mono tabular-nums text-subtext">
                          {data.loadAvg.map((v) => v.toFixed(2)).join(" · ")}
                        </span>
                      </div>
                    )}
                  </div>

                  {data.perCoreCpu && data.perCoreCpu.length > 0 ? (
                    <div
                      className={cn(
                        "grid content-start gap-x-2.5 gap-y-0.5 font-mono text-2xs tabular-nums",
                        data.perCoreCpu.length > 16 ? "grid-cols-3" : "grid-cols-2",
                      )}
                    >
                      {data.perCoreCpu.map((pct, idx) => (
                        <div key={idx} className="grid grid-cols-[1.5rem_1fr_2rem] items-center gap-1.5">
                          <span className="text-muted">C{idx}</span>
                          <SegmentedMeter percent={pct} segments={8} />
                          <span className="text-end text-subtext">{Math.round(pct)}%</span>
                        </div>
                      ))}
                    </div>
                  ) : data.loadAvg ? (
                    <div className="flex flex-col justify-center gap-2 font-mono text-2xs tabular-nums">
                      {(["1m", "5m", "15m"] as const).map((label, idx) => {
                        const val = data.loadAvg?.[idx] ?? 0;
                        const pct = Math.min(100, (val / Math.max(1, data.cpuCores)) * 100);
                        return (
                          <div key={label} className="grid grid-cols-[2rem_1fr_2.5rem] items-center gap-2">
                            <span className="text-muted">{label}</span>
                            <SegmentedMeter percent={pct} segments={10} />
                            <span className="text-end text-subtext">{val.toFixed(2)}</span>
                          </div>
                        );
                      })}
                    </div>
                  ) : null}
                </div>
              </div>

              <div className={cn("grid grid-cols-1 gap-2.5", disk && "sm:grid-cols-2")}>
                <div className="flex flex-col gap-2 rounded-xl border border-border-variant bg-surface/40 p-2.5">
                  <div className="flex items-baseline justify-between gap-2 text-xs">
                    <span className="inline-flex items-center gap-1.5 font-medium text-text">
                      <MemoryStick size={13} className="text-accent-teal" aria-hidden="true" />
                      <span>{m.swarm_metrics_memory()}</span>
                    </span>
                    <span className="font-mono text-2xs tabular-nums text-subtext">
                      {memUsedG} / {memTotalG} GiB ({Math.round(data.memPercent)}%)
                    </span>
                  </div>
                  <AreaGraph
                    samples={memHistory}
                    height={56}
                    toneClass={pressureAccent(data.memPercent)}
                  />
                  <div className="grid grid-cols-2 gap-x-3 gap-y-1 font-mono text-2xs tabular-nums">
                    <div className="flex items-center justify-between">
                      <span className="text-muted">{m.swarm_metrics_peak()}</span>
                      <span className="text-subtext">{memPeak}%</span>
                    </div>
                    {data.memAvailableBytes != null ? (
                      <div className="flex items-center justify-between">
                        <span className="text-muted">{m.swarm_metrics_available()}</span>
                        <span className="text-subtext">{formatGiB(data.memAvailableBytes)}G</span>
                      </div>
                    ) : (
                      <div className="flex items-center justify-between">
                        <span className="text-muted">{m.swarm_metrics_available()}</span>
                        <span className="text-subtext">
                          {formatGiB(Math.max(0, data.memTotalBytes - data.memUsedBytes))}G
                        </span>
                      </div>
                    )}
                    {data.memCachedBytes != null && (
                      <div className="flex items-center justify-between">
                        <span className="text-muted">{m.swarm_metrics_cached()}</span>
                        <span className="text-subtext">{formatGiB(data.memCachedBytes)}G</span>
                      </div>
                    )}
                    {swapPct != null && data.swapUsedBytes != null && data.swapTotalBytes != null && (
                      <div className="flex items-center justify-between">
                        <span className="text-muted">{m.swarm_metrics_swap()}</span>
                        <span className="text-subtext">
                          {formatGiB(data.swapUsedBytes)}/{formatGiB(data.swapTotalBytes)}G
                        </span>
                      </div>
                    )}
                  </div>
                </div>

                {disk && (
                  <div className="flex flex-col gap-2 rounded-xl border border-border-variant bg-surface/40 p-2.5">
                    <div className="flex items-baseline justify-between gap-2 text-xs">
                      <span className="inline-flex items-center gap-1.5 font-medium text-text">
                        <HardDrive size={13} className="text-accent-blue-strong" aria-hidden="true" />
                        <span>{m.swarm_metrics_disk()}</span>
                      </span>
                      <span className="font-mono text-2xs tabular-nums text-subtext">
                        {formatGiB(disk.used)} / {formatGiB(disk.total)}G ({Math.round(disk.percent)}%)
                      </span>
                    </div>
                    {diskReadHistory.length >= 2 || diskWriteHistory.length >= 2 ? (
                      <AreaGraph
                        samples={diskReadHistory.length >= 2 ? diskReadHistory : diskWriteHistory}
                        secondarySamples={diskWriteHistory.length >= 2 ? diskWriteHistory : undefined}
                        maxValue={diskPeakMb}
                        height={56}
                        toneClass="text-accent-blue-strong"
                        secondaryToneClass="text-accent-amber"
                      />
                    ) : (
                      <div className="h-2 w-full overflow-hidden rounded-full bg-surface">
                        <div
                          className={cn("h-full rounded-full", pressureBarColor(disk.percent))}
                          style={{ width: `${Math.min(100, Math.max(0, disk.percent))}%` }}
                        />
                      </div>
                    )}
                    {(data.diskReadBytesPerSec != null || data.diskWriteBytesPerSec != null) && (
                      <div className="flex items-center justify-between font-mono text-2xs tabular-nums text-subtext">
                        <span>R {formatRate(data.diskReadBytesPerSec ?? 0)}</span>
                        <span>W {formatRate(data.diskWriteBytesPerSec ?? 0)}</span>
                      </div>
                    )}
                  </div>
                )}
              </div>

              {sortedProcesses.length > 0 && (
                <div className="flex flex-col gap-1.5 rounded-xl border border-border-variant bg-surface/40 p-2.5">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-2xs font-medium uppercase tracking-wide text-muted">
                      {m.swarm_metrics_processes()}
                    </span>
                    <div className="inline-flex items-center rounded-md border border-border bg-background p-0.5 font-mono text-2xs">
                      {(["cpu", "mem"] as const).map((key) => (
                        <button
                          key={key}
                          type="button"
                          onClick={() => setSortBy(key)}
                          className={cn(
                            "cursor-pointer rounded-sm px-1.5 py-0.5 font-medium transition-colors duration-100",
                            sortBy === key
                              ? "bg-accent-teal-subtle text-ink-teal"
                              : "text-subtext hover:text-text",
                          )}
                        >
                          {key === "cpu" ? m.swarm_metrics_sort_cpu() : m.swarm_metrics_sort_mem()}
                        </button>
                      ))}
                    </div>
                  </div>
                  <div className="flex max-h-48 flex-col gap-0.5 overflow-y-auto">
                    {sortedProcesses.slice(0, 10).map((proc) => {
                      const normCpu = proc.cpuPercent / Math.max(1, data.cpuCores);
                      const memPct = data.memTotalBytes > 0 ? (proc.memBytes / data.memTotalBytes) * 100 : 0;
                      const barPct = sortBy === "mem" ? Math.min(100, memPct * 2) : Math.min(100, normCpu * 2);
                      return (
                        <div
                          key={proc.pid}
                          className="relative grid grid-cols-[3.5rem_1fr_3.25rem_3.25rem] items-center gap-2 overflow-hidden rounded-md px-1.5 py-0.5 text-xs hover:bg-surface"
                          title={`${proc.name} (PID ${proc.pid}) · ${proc.cpuPercent.toFixed(1)}% raw (${normCpu.toFixed(1)}% total) · ${formatMemCompact(proc.memBytes)}`}
                        >
                          <span
                            aria-hidden="true"
                            className="pointer-events-none absolute inset-y-0 start-0 bg-accent-teal-subtle opacity-60"
                            style={{ width: `${barPct}%` }}
                          />
                          <span className="relative font-mono text-2xs tabular-nums text-muted">
                            {proc.pid}
                          </span>
                          <span
                            className={cn(
                              "relative min-w-0 truncate font-mono",
                              isAgentOrOrxProcess(proc.name) ? "font-medium text-text" : "text-subtext",
                            )}
                          >
                            {proc.name}
                          </span>
                          <span
                            className={cn(
                              "relative text-end font-mono text-2xs tabular-nums",
                              sortBy === "mem" && memPct >= 5 ? "font-medium text-text" : "text-subtext",
                            )}
                          >
                            {formatMemCompact(proc.memBytes)}
                          </span>
                          <span
                            className={cn(
                              "relative text-end font-mono text-2xs tabular-nums",
                              normCpu >= 15 ? "font-medium text-accent-amber" : "text-subtext",
                            )}
                          >
                            {normCpu.toFixed(1)}%
                          </span>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
