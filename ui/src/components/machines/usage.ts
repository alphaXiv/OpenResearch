import { queryOptions, useQueries, useQuery } from "@tanstack/react-query";
import { backendDetail, backendKind, type ChatActiveRun, type GpuUsage, type MachineUsage, type ProcessUsage, type Run, type UsageMachine, type UsageTarget } from "../../api";
import type { RemoteSessionInfo } from "../../api.gen";
import { fmtBytes, fmtNumber } from "../../i18n";
import { m } from "../../paraglide/messages.js";
import type { Workspace } from "../../workspace";

const POLL_MS = 2_000;
const RUNS_POLL_MS = 5_000;
const HISTORY = 60;

export type Holder =
  | { kind: "run"; runId: string; name: string }
  | { kind: "user"; user: string | null; command: string | null }
  | { kind: "shared" }
  | { kind: "free" }
  | { kind: "unknown" };

export interface GpuSample {
  index: number;
  model: string;
  util: number | null;
  memUsed: number | null;
  memTotal: number | null;
  tempC: number | null;
  powerW: number | null;
  powerCapW: number | null;
  holder: Holder;
}

export interface MachineSample {
  key: string;
  name: string;
  hardware: string;
  live: boolean;
  gap: string | null;
  cpu: { percent: number; cores: number; perCore: number[] } | null;
  mem: { used: number; total: number } | null;
  disk: { used: number; total: number } | null;
  gpus: GpuSample[];
  processes: ProcessUsage[];
  gaps: string[];
}

export interface ComputeGroup {
  key: string;
  backend: string;
  state: UsageTarget["state"];
  name: string;
  gap: string | null;
  machines: MachineSample[];
  runs: { runId: string; name: string; gpu: string }[];
}

export interface ActiveRun {
  run: Run;
  name: string;
  where: string;
  backend: string;
  gpuLabel: string;
  busy: number | null;
  unseen: boolean;
  target: FleetTarget;
}

export type FleetTarget =
  | { kind: "machine"; machine: AgentMachine; key?: string }
  | { kind: "group"; machine: AgentMachine; group: string };

export interface AgentMachine {
  id: string;
  name: string;
  workspace: Workspace;
  session: RemoteSessionInfo | null;
}

type RunNames = Map<string, string>;

const histories = new Map<string, number[]>();

function record(key: string, value: number | null) {
  if (value === null) return;
  const series = histories.get(key) ?? [];
  series.push(value);
  if (series.length > HISTORY) series.shift();
  histories.set(key, series);
}

function recordUsage(key: string, usage: MachineUsage) {
  const gpus = usage.gpus ?? [];
  const seen = gpus.flatMap((gpu) => gpu.utilization === null ? [] : [gpu.utilization]);
  record(`${key}:cpu`, usage.cpuPercent);
  record(`${key}:mem`, usage.memTotalBytes > 0 ? (usage.memUsedBytes / usage.memTotalBytes) * 100 : null);
  record(`${key}:gpu`, seen.length ? seen.reduce((sum, util) => sum + util, 0) / seen.length : null);
  for (const gpu of gpus) record(`${key}:gpu${gpu.index}`, gpu.utilization);
}

function targetKey(prefix: string, target: UsageTarget) {
  return `${prefix}/${target.backend}/${target.target}`;
}

export function history(key: string) {
  return histories.get(key);
}

export function backendFamily(kind: string) {
  return kind.replace(/_job$/, "");
}

function holderOf(gpu: GpuUsage, names: RunNames): Holder {
  if (gpu.processes === null) return gpu.sharedMemory ? { kind: "shared" } : { kind: "unknown" };

  const owned = gpu.processes.find((process) => process.runId !== null && names.has(process.runId));
  if (owned?.runId) return { kind: "run", runId: owned.runId, name: names.get(owned.runId) ?? owned.runId };

  if (gpu.processes.length === 0) return { kind: "free" };
  const [other] = gpu.processes;
  return { kind: "user", user: other.user, command: other.command };
}

function gpuSummary(gpus: { name: string; sharedMemory?: boolean }[]) {
  const counts = new Map<string, number>();
  for (const gpu of gpus) {
    if (gpu.sharedMemory) continue;
    counts.set(gpu.name, (counts.get(gpu.name) ?? 0) + 1);
  }
  return [...counts].map(([name, count]) => `${fmtNumber(count)}× ${name}`);
}

function fromUsage(key: string, name: string, usage: MachineUsage, names: RunNames): MachineSample {
  const gpus = usage.gpus ?? [];
  return {
    key,
    name,
    hardware: [
      ...gpuSummary(gpus),
      usage.cpuBrand,
      m.metrics_cores({ count: fmtNumber(usage.cpuCores) }),
      fmtBytes(usage.memTotalBytes),
    ].filter(Boolean).join(" · "),
    live: true,
    gap: null,
    cpu: { percent: usage.cpuPercent, cores: usage.cpuCores, perCore: usage.perCoreCpu ?? [] },
    mem: usage.memTotalBytes > 0 ? { used: usage.memUsedBytes, total: usage.memTotalBytes } : null,
    disk: usage.diskUsedBytes != null && usage.diskTotalBytes ? { used: usage.diskUsedBytes, total: usage.diskTotalBytes } : null,
    gpus: gpus.map((gpu) => ({
      index: gpu.index,
      model: gpu.name,
      util: gpu.utilization,
      memUsed: gpu.memoryUsedBytes,
      memTotal: gpu.memoryTotalBytes,
      tempC: gpu.temperatureC,
      powerW: gpu.powerWatts,
      powerCapW: gpu.powerLimitWatts,
      holder: holderOf(gpu, names),
    })),
    processes: usage.processes,
    gaps: usage.gaps ?? [],
  };
}

function unavailable(key: string, name: string, gap: string): MachineSample {
  return { key, name, hardware: "", live: false, gap, cpu: null, mem: null, disk: null, gpus: [], processes: [], gaps: [] };
}

function fromComputeMachine(key: string, machine: UsageMachine, names: RunNames, gap: string | null): MachineSample {
  if (machine.usage) return fromUsage(key, machine.name, machine.usage, names);

  const { allocation } = machine;
  const readings = machine.gpus ?? [];
  const count = Math.max(allocation?.gpus ?? 0, readings.length);
  if (count === 0) return unavailable(key, machine.name, machine.gap ?? gap ?? m.metrics_not_reported());

  const allocated: Holder[] = allocation ? [
    ...Object.entries(allocation.runs).flatMap(([runId, held]) => Array.from({ length: held }, (): Holder => ({ kind: "run", runId, name: names.get(runId) ?? runId }))),
    ...Array.from({ length: allocation.others ?? 0 }, (): Holder => ({ kind: "user", user: null, command: null })),
  ] : [];
  const gpus = Array.from({ length: count }, (_, index): GpuSample => {
    const reading = readings.find((gpu) => gpu.index === index);
    const fallback: Holder = allocated[index] ?? (allocation?.others === null ? { kind: "unknown" } : { kind: "free" });
    return {
      index,
      model: reading?.name ?? allocation?.model ?? m.metrics_gpu(),
      util: reading?.utilization ?? null,
      memUsed: reading?.memoryUsedBytes ?? null,
      memTotal: reading?.memoryTotalBytes ?? allocation?.memoryBytes ?? null,
      tempC: reading?.temperatureC ?? null,
      powerW: reading?.powerWatts ?? null,
      powerCapW: reading?.powerLimitWatts ?? null,
      holder: reading?.processes ? holderOf(reading, names) : fallback,
    };
  });
  return {
    ...unavailable(key, machine.name, ""),
    hardware: gpuSummary(gpus.map((gpu) => ({ name: gpu.model }))).join(" · "),
    live: true,
    gap: machine.gap,
    gpus,
  };
}

function runName(entry: ChatActiveRun) {
  return entry.experimentName ?? entry.run.command ?? entry.run.id;
}

function runsQuery(machine: AgentMachine, enabled: boolean) {
  return queryOptions({
    queryKey: ["machine-active-runs", machine.id],
    queryFn: ({ signal }) => machine.workspace.api.listChatActiveRuns(signal),
    enabled: enabled && !usageBlocked(machine),
    refetchInterval: RUNS_POLL_MS,
  });
}

function usageQuery(machine: AgentMachine, enabled: boolean, interval = POLL_MS) {
  return queryOptions({
    queryKey: ["machine-usage", machine.id],
    queryFn: async ({ signal }) => {
      const usage = await machine.workspace.api.getSystemMetrics(signal);
      recordUsage(machine.id, usage);
      return usage;
    },
    enabled: enabled && !usageBlocked(machine),
    refetchInterval: interval,
  });
}

function computeQuery(machine: AgentMachine, enabled: boolean) {
  return queryOptions({
    queryKey: ["compute-usage", machine.id],
    queryFn: async ({ signal }) => {
      const usage = await machine.workspace.api.getComputeUsage(signal);
      for (const target of usage?.targets ?? []) {
        for (const item of target.machines) {
          if (item.usage) recordUsage(`${targetKey(machine.id, target)}/${item.name}`, item.usage);
        }
      }
      return usage;
    },
    enabled: enabled && !usageBlocked(machine),
    refetchInterval: POLL_MS,
  });
}

function namesOf(runs: ChatActiveRun[] | undefined): RunNames {
  return new Map(runs?.map((entry) => [entry.run.id, runName(entry)]));
}

function ownSample(machine: AgentMachine, usage: { data?: MachineUsage; error: Error | null }, names: RunNames) {
  const blocked = usageBlocked(machine);
  if (blocked) return unavailable(machine.id, machine.name, blocked);
  if (usage.data) return fromUsage(machine.id, machine.name, usage.data, names);
  if (usage.error) return unavailable(machine.id, machine.name, m.metrics_read_failed({ error: usage.error.message }));
  return null;
}

export function usageBlocked(machine: AgentMachine): string | null {
  if (!machine.session) return null;
  if (machine.session.status !== "connected") return m.metrics_not_connected();
  return null;
}

export function useAgentMachine(machine: AgentMachine, { enabled = true, interval = POLL_MS }: { enabled?: boolean; interval?: number } = {}) {
  const runs = useQuery(runsQuery(machine, enabled));
  const usage = useQuery(usageQuery(machine, enabled, interval));
  return ownSample(machine, usage, namesOf(runs.data));
}

export function useComputeGroups(machine: AgentMachine, enabled: boolean) {
  const runs = useQuery(runsQuery(machine, enabled));
  const query = useQuery(computeQuery(machine, enabled));
  const blocked = usageBlocked(machine);
  const names = namesOf(runs.data);
  const groups = query.data?.targets.map((target) => groupOf(machine.id, target, names)) ?? [];
  const outdated = query.data === null ? m.metrics_update_to_see() : null;
  return { groups, error: blocked ?? outdated ?? query.error?.message ?? null, loading: !blocked && query.isPending };
}

export function useRunningEverywhere(machines: AgentMachine[], enabled: boolean): ActiveRun[] {
  const runs = useQueries({ queries: machines.map((machine) => runsQuery(machine, enabled)) });
  const usage = useQueries({ queries: machines.map((machine) => usageQuery(machine, enabled)) });
  const compute = useQueries({ queries: machines.map((machine, i) => computeQuery(machine, enabled && (runs[i].data?.length ?? 0) > 0)) });

  return machines.flatMap((machine, i) => {
    const names = namesOf(runs[i].data);
    const groups = compute[i].data?.targets.map((target) => groupOf(machine.id, target, names)) ?? [];
    return activeRuns(machine, ownSample(machine, usage[i], names), groups, runs[i].data ?? []);
  });
}

function groupOf(prefix: string, target: UsageTarget, names: RunNames): ComputeGroup {
  const key = targetKey(prefix, target);
  const gap = target.state === "live" ? target.gap : target.gap ?? m.metrics_not_reported();
  return {
    key,
    backend: target.backend,
    state: target.state,
    name: target.name,
    gap,
    machines: target.machines.map((machine) => fromComputeMachine(`${key}/${machine.name}`, machine, names, target.gap)),
    runs: target.runs.map((run) => ({ runId: run.runId, name: names.get(run.runId) ?? run.runId, gpu: run.flavor ?? "" })),
  };
}

function gpusOf(samples: MachineSample[], runId: string) {
  for (const sample of samples) {
    const gpus = sample.gpus.filter((gpu) => gpu.holder.kind === "run" && gpu.holder.runId === runId);
    if (gpus.length) return { sample, gpus };
  }
  return null;
}

export function activeRuns(machine: AgentMachine, own: MachineSample | null, groups: ComputeGroup[], runs: ChatActiveRun[]): ActiveRun[] {
  return runs.map((entry) => {
    const kind = backendFamily(backendKind(entry.run.backend));
    const group = groups.find((item) => item.runs.some((run) => run.runId === entry.run.id))
      ?? groups.find((item) => item.machines.some((sample) => gpusOf([sample], entry.run.id)));
    const held = gpusOf([...(own ? [own] : []), ...groups.flatMap((item) => item.machines)], entry.run.id);
    const seen = held?.gpus.flatMap((gpu) => gpu.util === null ? [] : [gpu.util]) ?? [];
    const target: FleetTarget = held
      ? { kind: "machine", machine, key: held.sample.key }
      : group ? { kind: "group", machine, group: group.key } : { kind: "machine", machine };
    return {
      run: entry.run,
      name: runName(entry),
      where: held?.sample.name ?? entry.run.host ?? group?.name ?? (kind === "local" ? machine.name : kind),
      backend: kind,
      gpuLabel: held ? gpuSummary(held.gpus.map((gpu) => ({ name: gpu.model }))).join(", ") : backendDetail(entry.run.backend),
      busy: seen.length ? seen.reduce((sum, util) => sum + util, 0) / seen.length : null,
      unseen: !held && !(kind === "local" ? own?.live : group?.machines.some((sample) => sample.live)),
      target,
    };
  });
}

export function gpuCounts(samples: MachineSample[]) {
  const gpus = samples.flatMap((sample) => sample.gpus);
  return {
    total: gpus.length,
    yours: gpus.filter((gpu) => gpu.holder.kind === "run").length,
    others: gpus.filter((gpu) => gpu.holder.kind === "user").length,
    free: gpus.filter((gpu) => gpu.holder.kind === "free").length,
    unknown: gpus.filter((gpu) => gpu.holder.kind === "unknown").length,
  };
}
