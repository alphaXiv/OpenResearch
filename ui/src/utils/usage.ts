import { queryOptions, useQueries, useQuery, type UseQueryResult } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { backendKind, type ChatActiveRun, type ComputeUsage, type Cost, type GpuUsage, type MachineUsage, type ProcessUsage, type Run, type UsageMachine } from "@/api/api";
import type { RemoteSessionInfo } from "@/api/api.gen";
import { fmtBytes, fmtNumber } from "./i18n";
import { useMachines } from "@/hooks/useMachines";
import { backendName } from "./computeTargets";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import type { Workspace } from "@/hooks/useWorkspace";

const POLL_MS = 2_000;
const RUNS_POLL_MS = 5_000;
const STALE_MS = 20_000;
const IDLE_MS = 30_000;
const IDLE_PERCENT = 3;
export const WINDOW_MS = 120_000;
export const BREAK_MS = 20_000;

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
  runIds: string[];
  idle: boolean;
}

export interface Allocation {
  total: number | null;
  model: string | null;
  runs: { runId: string; name: string; count: number }[];
  others: number | null;
}

export interface MachineSample {
  key: string;
  name: string;
  hardware: string;
  tpu?: UsageMachine["tpu"];
  live: boolean;
  stale: boolean;
  readAt: number | null;
  gap: string | null;
  cpu: { percent: number; cores: number; perCore: number[] } | null;
  mem: { used: number; total: number } | null;
  disk: { used: number; total: number } | null;
  gpus: GpuSample[];
  allocation: Allocation | null;
  processes: ProcessUsage[];
  gaps: string[];
}

export interface ComputeGroup {
  key: string;
  backend: string;
  pending: boolean;
  name: string;
  gap: string | null;
  machines: MachineSample[];
}

export interface RunPlace {
  key: string;
  name: string;
  target: string | null;
  machine: MachineSample | null;
  own: MachineSample | null;
  gpus: GpuSample[];
  held: number | null;
  gap: string | null;
}

export interface ActiveRun {
  run: Run;
  name: string;
  backend: string;
  agent: AgentMachine;
  requested: string;
  spend: Cost | null;
  places: RunPlace[];
  note: string | null;
  where: string;
  busy: number | null;
  cpu: number | null;
  idle: boolean;
  stale: boolean;
}

export type FleetTarget =
  | { kind: "machine"; machine: string; key?: string }
  | { kind: "group"; machine: string; group: string }
  | { kind: "run"; machine: string; runId: string };

export interface AgentMachine {
  id: string;
  name: string;
  workspace: Workspace;
  session: RemoteSessionInfo | null;
}

type RunNames = Map<string, string>;
type Point = { t: number; v: number };

const histories = new Map<string, Point[]>();

function record(key: string, at: number, value: number | null) {
  if (value === null) return;
  const series = histories.get(key) ?? [];
  const last = series.at(-1);
  if (last && at - last.t < 1_000) return;
  series.push({ t: at, v: value });
  while (series.length && series[0].t < at - WINDOW_MS) series.shift();
  histories.set(key, series);
}

export function average(values: (number | null)[]) {
  const seen = values.filter((value): value is number => value !== null);
  return seen.length ? seen.reduce((sum, value) => sum + value, 0) / seen.length : null;
}

function recordGpus(key: string, at: number, gpus: GpuUsage[]) {
  record(`${key}:gpu`, at, average(gpus.map((gpu) => gpu.utilization)));
  for (const gpu of gpus) record(`${key}:gpu${gpu.index}`, at, gpu.utilization);
}

function recordUsage(key: string, usage: MachineUsage) {
  const at = usage.sampledAt;
  record(`${key}:cpu`, at, usage.cpuPercent);
  record(`${key}:mem`, at, usage.memTotalBytes > 0 ? (usage.memUsedBytes / usage.memTotalBytes) * 100 : null);
  recordGpus(key, at, usage.gpus ?? []);
}

function idleLately(key: string) {
  const points = histories.get(key) ?? [];
  const last = points.at(-1);
  if (!last || last.t - points[0].t < IDLE_MS) return false;
  return points.every((point) => last.t - point.t > IDLE_MS || point.v < IDLE_PERCENT);
}

export function history(key: string) {
  return histories.get(key);
}

export function backendFamily(kind: string) {
  return kind.replace(/_job$/, "");
}

function holderOf(gpu: GpuUsage, names: RunNames, owner: string | null): Holder {
  if (owner) return { kind: "run", runId: owner, name: names.get(owner) ?? owner };
  if (gpu.processes === null) return gpu.sharedMemory ? { kind: "shared" } : { kind: "unknown" };

  const owned = gpu.processes.find((process) => process.runId !== null && names.has(process.runId));
  if (owned?.runId) return { kind: "run", runId: owned.runId, name: names.get(owned.runId) ?? owned.runId };

  if (gpu.processes.length === 0) return { kind: "free" };
  const [other] = gpu.processes;
  return { kind: "user", user: other.user, command: other.command };
}

export function plural(count: number, one: (inputs: { count: string }) => string, other: (inputs: { count: string }) => string) {
  return (new Intl.PluralRules(getLocale()).select(count) === "one" ? one : other)({ count: fmtNumber(count) });
}

function gpuSummary(gpus: GpuSample[]) {
  const counts = new Map<string, number>();
  for (const gpu of gpus) {
    if (gpu.holder.kind !== "shared") counts.set(gpu.model, (counts.get(gpu.model) ?? 0) + 1);
  }
  return [...counts].map(([name, count]) => `${fmtNumber(count)}× ${name}`);
}

function gpuSample(key: string, gpu: GpuUsage, names: RunNames, owner: string | null): GpuSample {
  return {
    index: gpu.index,
    model: gpu.name || m.metrics_gpu(),
    util: gpu.utilization,
    memUsed: gpu.memoryUsedBytes,
    memTotal: gpu.memoryTotalBytes,
    tempC: gpu.temperatureC,
    powerW: gpu.powerWatts,
    powerCapW: gpu.powerLimitWatts,
    holder: holderOf(gpu, names, owner),
    runIds: owner ? [owner] : gpu.processes?.flatMap((process) => process.runId ?? []) ?? [],
    idle: idleLately(`${key}:gpu${gpu.index}`),
  };
}

function unavailable(key: string, name: string, gap: string | null): MachineSample {
  return { key, name, hardware: "", live: false, stale: false, readAt: null, gap, cpu: null, mem: null, disk: null, gpus: [], allocation: null, processes: [], gaps: [] };
}

function fromUsage(key: string, name: string, usage: MachineUsage, names: RunNames, owner: string | null = null): MachineSample {
  const gpus = (usage.gpus ?? []).map((gpu) => gpuSample(key, gpu, names, owner));
  const cores = usage.cpuLimit ?? usage.cpuCores;
  return {
    ...unavailable(key, name, null),
    hardware: [
      ...gpuSummary(gpus),
      usage.cpuBrand,
      plural(cores, m.metrics_cores_one, m.metrics_cores_other),
      usage.memTotalBytes > 0 ? fmtBytes(usage.memTotalBytes) : null,
    ].filter(Boolean).join(" · "),
    live: true,
    readAt: usage.sampledAt,
    cpu: { percent: usage.cpuPercent, cores, perCore: usage.perCoreCpu ?? [] },
    mem: usage.memTotalBytes > 0 ? { used: usage.memUsedBytes, total: usage.memTotalBytes } : null,
    disk: usage.diskUsedBytes != null && usage.diskTotalBytes ? { used: usage.diskUsedBytes, total: usage.diskTotalBytes } : null,
    gpus,
    processes: usage.processes,
    gaps: usage.gaps ?? [],
  };
}

function fromComputeMachine(key: string, machine: UsageMachine, names: RunNames, sampledAt: number | null): MachineSample {
  const allocation: Allocation | null = machine.allocation && {
    total: machine.allocation.gpus,
    model: machine.allocation.model,
    runs: Object.entries(machine.allocation.runs).map(([runId, count]) => ({ runId, name: names.get(runId) ?? runId, count })),
    others: machine.allocation.others,
  };
  if (machine.usage) {
    const sample = fromUsage(key, machine.name, machine.usage, names);
    const hardware = machine.tpu ? `TPU ${machine.tpu.topology} · ${sample.hardware}` : sample.hardware;
    return { ...sample, hardware, tpu: machine.tpu, allocation, gap: machine.gap };
  }

  const gpus = (machine.gpus ?? []).map((gpu) => gpuSample(key, gpu, names, null));
  if (!allocation && gpus.length === 0) return unavailable(key, machine.name, machine.gap ?? m.metrics_not_reported());
  return {
    ...unavailable(key, machine.name, machine.gap),
    hardware: gpus.length ? gpuSummary(gpus).join(" · ") : allocation?.total ? `${fmtNumber(allocation.total)}× ${allocation.model ?? m.metrics_gpu()}` : "",
    live: true,
    readAt: sampledAt,
    gpus,
    allocation,
  };
}

function runName(entry: ChatActiveRun) {
  return entry.experimentName ?? entry.run.command ?? entry.run.id;
}

function runsQuery(machine: AgentMachine, enabled: boolean) {
  return queryOptions({
    queryKey: [...machine.workspace.workspaceScope(), "machineActiveRuns"],
    queryFn: async ({ signal }) => {
      const entries = await machine.workspace.api.listChatActiveRuns(signal);
      return [...new Map(entries.map((entry) => [entry.run.id, entry])).values()];
    },
    enabled: enabled && !usageBlocked(machine),
    refetchInterval: RUNS_POLL_MS,
  });
}

export function usageQuery(machine: AgentMachine, enabled: boolean) {
  return queryOptions({
    queryKey: [...machine.workspace.workspaceScope(), "machineUsage"],
    queryFn: async ({ signal }) => {
      const usage = { ...await machine.workspace.call("system.metrics", null, null, signal), sampledAt: Date.now() };
      recordUsage(machine.id, usage);
      return usage;
    },
    enabled: enabled && !usageBlocked(machine),
    refetchInterval: POLL_MS,
    staleTime: POLL_MS,
  });
}

function computeQuery(machine: AgentMachine, enabled: boolean) {
  return queryOptions({
    queryKey: [...machine.workspace.workspaceScope(), "machineComputeUsage"],
    queryFn: async ({ signal }) => {
      const usage = await machine.workspace.api.getComputeUsage(signal);
      if (!usage) return null;

      const skew = Date.now() - usage.sampledAt;
      const local = <T extends MachineUsage | null>(read: T): T => read && { ...read, sampledAt: read.sampledAt + skew };
      const targets = usage.targets.map((target) => ({
        ...target,
        sampledAt: target.sampledAt === null ? null : target.sampledAt + skew,
        machines: target.machines.map((item) => ({ ...item, usage: local(item.usage) })),
      }));
      const runs = usage.runs.map((run) => ({ ...run, places: run.places.map((place) => ({ ...place, usage: local(place.usage) })) }));

      for (const target of targets) {
        for (const item of target.machines) {
          const key = `${targetKey(machine.id, target.backend, target.target)}/${item.name}`;
          if (item.usage) recordUsage(key, item.usage);
          else if (item.gpus && target.sampledAt !== null) recordGpus(key, target.sampledAt, item.gpus);
        }
      }
      for (const run of runs) {
        for (const [i, place] of run.places.entries()) {
          if (place.usage) recordUsage(placeKey(machine.id, run.runId, i), place.usage);
        }
      }
      return { targets, runs };
    },
    enabled: enabled && !usageBlocked(machine),
    refetchInterval: POLL_MS,
  });
}

function targetKey(prefix: string, backend: string, target: string) {
  return `${prefix}/${backend}/${target}`;
}

function placeKey(prefix: string, runId: string, place: number) {
  return `${prefix}/run/${runId}/${place}`;
}

function namesOf(runs: ChatActiveRun[] | undefined): RunNames {
  return new Map(runs?.map((entry) => [entry.run.id, runName(entry)]));
}

function useTick() {
  const [, setTick] = useState(0);
  useEffect(() => {
    const timer = window.setInterval(() => setTick((tick) => tick + 1), POLL_MS);
    return () => window.clearInterval(timer);
  }, []);
}

function aged(sample: MachineSample, query: UseQueryResult<unknown>): MachineSample {
  const failed = query.errorUpdatedAt > query.dataUpdatedAt;
  const old = sample.readAt !== null && Date.now() - sample.readAt > STALE_MS;
  return { ...sample, stale: failed || old };
}

function ownSample(machine: AgentMachine, query: UseQueryResult<MachineUsage>, names: RunNames) {
  const blocked = usageBlocked(machine);
  if (blocked) return unavailable(machine.id, machine.name, blocked);
  if (query.data) return aged(fromUsage(machine.id, machine.name, query.data, names), query);
  if (query.error) return unavailable(machine.id, machine.name, m.metrics_read_failed({ error: query.error.message }));
  return null;
}

export function usageBlocked(machine: AgentMachine): string | null {
  if (!machine.session) return null;
  if (machine.session.status !== "connected") return m.metrics_not_connected();
  return null;
}

export function useAgentMachines() {
  const machines = useMachines();
  const { data: runtime } = useQuery({ ...machines.owner.queries.getRuntimeQuery(), enabled: false });
  const ownSession = runtime?.kind === "ssh" ? runtime.session : null;
  const all = machines.machines.map((entry): AgentMachine => {
    const session = entry.id === "local" ? ownSession : entry.session;
    return { id: entry.id, name: machines.machineName(session?.host ?? "local"), workspace: entry.workspace, session };
  });
  const local: AgentMachine = all.find((entry) => entry.id === "local")
    ?? { id: "local", name: machines.machineName("local"), workspace: machines.owner, session: null };
  return {
    all: [local, ...all.filter((entry) => entry.id !== "local")],
    of: (workspace: Workspace) => all.find((entry) => entry.workspace.identity === workspace.identity) ?? local,
  };
}

export function useMachineSample(machine: AgentMachine, enabled = true) {
  useTick();
  const runs = useQuery(runsQuery(machine, enabled));
  const usage = useQuery(usageQuery(machine, enabled));
  return ownSample(machine, usage, namesOf(runs.data));
}

type ComputeRead = Pick<ComputeUsage, "targets" | "runs">;

function groupsOf(prefix: string, query: UseQueryResult<ComputeRead | null>, names: RunNames): ComputeGroup[] {
  return query.data?.targets.map((target) => {
    const key = targetKey(prefix, target.backend, target.target);
    return {
      key,
      backend: target.backend,
      pending: target.sampledAt === null,
      name: target.name,
      gap: target.gap,
      machines: target.machines.map((item) => aged(fromComputeMachine(`${key}/${item.name}`, item, names, target.sampledAt), query)),
    };
  }) ?? [];
}

export function useComputeGroups(machine: AgentMachine, enabled: boolean) {
  useTick();
  const runs = useQuery(runsQuery(machine, enabled));
  const query = useQuery(computeQuery(machine, enabled));
  const blocked = usageBlocked(machine);
  const groups = blocked ? [] : groupsOf(machine.id, query, namesOf(runs.data));
  const outdated = query.data === null ? m.metrics_update_to_see() : null;
  return { groups, error: blocked ?? outdated ?? query.error?.message ?? null, loading: !blocked && query.isPending };
}

export function useRunList(machine: AgentMachine, enabled: boolean) {
  return useQuery(runsQuery(machine, enabled));
}

export function useActiveRuns(machines: AgentMachine[], enabled: boolean): ActiveRun[] {
  useTick();
  const runs = useQueries({ queries: machines.map((machine) => runsQuery(machine, enabled)) });
  const running = (i: number) => enabled && (runs[i].data?.length ?? 0) > 0;
  const usage = useQueries({ queries: machines.map((machine, i) => usageQuery(machine, running(i))) });
  const compute = useQueries({ queries: machines.map((machine, i) => computeQuery(machine, running(i))) });

  return machines.flatMap((machine, i) => {
    if (usageBlocked(machine)) return [];
    const names = namesOf(runs[i].data);
    const own = ownSample(machine, usage[i], names);
    const groups = groupsOf(machine.id, compute[i], names);
    return (runs[i].data ?? []).map((entry) => activeRun(machine, entry, compute[i], own, groups, names));
  });
}

function activeRun(agent: AgentMachine, entry: ChatActiveRun, query: UseQueryResult<ComputeRead | null>, own: MachineSample | null, groups: ComputeGroup[], names: RunNames): ActiveRun {
  const runId = entry.run.id;
  const usage = query.data?.runs.find((run) => run.runId === runId);
  const backend = usage?.backend ?? backendFamily(backendKind(entry.run.backend));
  const places = (usage?.places ?? []).map((place, i): RunPlace => {
    const shared = place.target === null ? null
      : backend === "local" ? own
        : groups.find((group) => group.key === targetKey(agent.id, backend, place.target ?? ""))?.machines.find((machine) => machine.name === place.name) ?? null;
    const scoped = place.usage ? aged(fromUsage(placeKey(agent.id, runId, i), place.name, place.usage, names, runId), query) : null;
    const held = scoped?.gpus ?? shared?.gpus.filter((gpu) => gpu.runIds.includes(runId)) ?? [];
    return { key: `${runId}/${i}`, name: place.name, target: place.target, machine: shared, own: scoped, gpus: held, held: place.gpus ?? (held.length || null), gap: place.gap };
  });
  const gpus = places.flatMap((place) => place.gpus);
  const [first] = places;
  const cluster = places.length > 1 ? groups.find((group) => group.machines.some((machine) => machine === first.machine))?.name : null;
  return {
    run: entry.run,
    name: runName(entry),
    backend,
    agent,
    requested: usage?.requested ?? "",
    spend: usage?.spend ?? null,
    places,
    note: usage?.note ?? null,
    where: backend === "local" ? agent.name
      : places.length === 1 && first.target !== null ? first.name
        : cluster ? m.metrics_nodes_on({ count: fmtNumber(places.length), cluster })
          : entry.run.host ?? backendName(`${backend}_job`),
    busy: average(gpus.map((gpu) => gpu.util)),
    cpu: average(places.map((place) => place.own?.cpu?.percent ?? null)),
    idle: gpus.length > 0 && gpus.every((gpu) => gpu.idle),
    stale: places.some((place) => (place.own ?? place.machine)?.stale),
  };
}

function heldCount(allocation: Allocation) {
  return allocation.runs.reduce((sum, run) => sum + run.count, 0);
}

export function restOf(allocation: Allocation) {
  return allocation.total === null ? 0 : Math.max(0, allocation.total - heldCount(allocation) - (allocation.others ?? 0));
}

export function gpuCounts(samples: MachineSample[]) {
  const scheduled = (sample: MachineSample) => sample.allocation !== null && (sample.allocation.total !== null || !sample.gpus.length);
  const gpus = samples.flatMap((sample) => scheduled(sample) ? [] : sample.gpus);
  const allocations = samples.flatMap((sample) => sample.allocation && scheduled(sample) ? [sample.allocation] : []);
  const sum = (count: (allocation: Allocation) => number) => allocations.reduce((total, allocation) => total + count(allocation), 0);
  const devices = (kind: Holder["kind"]) => gpus.filter((gpu) => gpu.holder.kind === kind).length;
  return {
    total: gpus.length + sum((allocation) => allocation.total ?? 0),
    yours: devices("run") + sum(heldCount),
    others: devices("user") + sum((allocation) => allocation.others ?? 0),
    free: devices("free") + sum((allocation) => allocation.others === null ? 0 : restOf(allocation)),
    unknown: devices("unknown") + sum((allocation) => allocation.others === null ? restOf(allocation) : 0),
  };
}
