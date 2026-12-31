import { Popover } from "@base-ui/react/popover";
import { useQuery } from "@tanstack/react-query";
import { useContext, useMemo, useState } from "react";
import type { ComputeUsage, GpuUsage, MachineUsage, SwarmMember, SwarmShownRun, UsageMachine } from "@/api/api";
import { autoDir, fmtBytes, ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { useWorkspace } from "@/hooks/useWorkspace";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { BackendLogo } from "@/components/settings/BackendLogos";
import { backendName } from "@/utils/computeTargets";
import { Button, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { backendFamily, usageQuery, useAgentMachines } from "@/utils/usage";
import { AgentShapeMark } from "./AgentShapeMark";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";

const GPU_POLL_MS = 5_000;

type Hold = { running: number; starting: number; queued: number };

type Holder = "swarm" | "other" | "free" | "unknown";

type Cell = { holder: Holder; gpu: GpuUsage | null; member: SwarmMember | null };

type Report = { machines: UsageMachine[]; gaps: string[]; flavors: Record<string, string>; pending?: boolean };

function reportOf(usage: ComputeUsage | null): Report | null {
  if (!usage) return null;
  const { targets, runs } = usage;
  const sandboxes = runs.flatMap((run) => run.places.flatMap((place): UsageMachine[] => place.target === null && place.usage ? [{
    name: place.name,
    usage: { ...place.usage, gpus: place.usage.gpus?.map((gpu) => ({ ...gpu, processes: [{ pid: null, user: null, command: null, runId: run.runId, memoryBytes: null }] })) },
    allocation: null,
    gap: place.gap,
  }] : []));
  return {
    machines: [...targets.flatMap((target) => target.machines), ...sandboxes],
    gaps: [...new Set([
      ...targets.flatMap((target) => [target.gap, ...target.machines.flatMap((machine) => [machine.gap, ...machine.usage?.gaps ?? []])]),
      ...runs.flatMap((run) => [run.note, ...run.places.flatMap((place) => [place.gap, ...place.usage?.gaps ?? []])]),
    ])].filter((gap): gap is string => Boolean(gap)),
    flavors: Object.fromEntries(runs.flatMap((run) => run.requested ? [[run.runId, run.requested]] : [])),
    pending: targets.some((target) => target.sampledAt === null),
  };
}

function localReport(metrics: MachineUsage): Report {
  return {
    machines: [{ name: metrics.hostname ?? m.machine_this_computer(), usage: metrics, allocation: null, gap: null }],
    gaps: metrics.gaps ?? [],
    flavors: {},
  };
}

function devicesOf(machine: UsageMachine) {
  return machine.usage?.gpus ?? machine.gpus ?? [];
}

function machineModel(machine: UsageMachine) {
  return devicesOf(machine).at(0)?.name ?? machine.allocation?.model ?? null;
}

function machineMemory(machine: UsageMachine) {
  return devicesOf(machine).at(0)?.memoryTotalBytes ?? machine.allocation?.memoryBytes ?? null;
}

function machineTotal(machine: UsageMachine) {
  return devicesOf(machine).length || (machine.allocation?.gpus ?? null);
}

function holdOf({ run }: SwarmShownRun): keyof Hold | null {
  if (run.status === "running") return "running";
  if (run.status !== "submitting" && run.status !== "starting") return null;
  return run.waitingReason ? "queued" : "starting";
}

function holdWords(hold: Hold, withRunning: boolean): string {
  return [
    withRunning && hold.running > 0 ? m.run_summary_running({ count: hold.running }) : null,
    hold.starting > 0 ? m.run_summary_starting({ count: hold.starting }) : null,
    hold.queued > 0 ? m.swarm_compute_queued({ count: hold.queued }) : null,
  ].filter(Boolean).join(" · ");
}

function machineCells(machine: UsageMachine, owners: Map<string, SwarmMember | null>): Cell[] {
  const gpus = devicesOf(machine);
  if (gpus.length > 0) {
    return gpus.map((gpu) => {
      const ours = gpu.processes?.flatMap((process) => process.runId ?? []).find((runId) => owners.has(runId));
      const member = ours ? owners.get(ours) : undefined;
      const holder: Holder = member !== undefined ? "swarm"
        : gpu.processes === null ? "unknown"
        : gpu.processes.length > 0 ? "other"
        : "free";
      return { holder, gpu, member: member ?? null };
    });
  }

  const { allocation } = machine;
  if (!allocation) return [];
  let swarm = 0;
  let other = allocation.others ?? 0;
  for (const [runId, count] of Object.entries(allocation.runs)) {
    if (owners.has(runId)) swarm += count;
    else other += count;
  }
  const rest = allocation.gpus === null ? 0 : Math.max(0, allocation.gpus - swarm - other);
  const cell = (holder: Holder): Cell => ({ holder, gpu: null, member: null });
  return [
    ...Array.from({ length: swarm }, () => cell("swarm")),
    ...Array.from({ length: other }, () => cell("other")),
    ...Array.from({ length: rest }, () => cell(allocation.others === null ? "unknown" : "free")),
  ];
}

function modelName(model: string): string {
  return model.replace(/^NVIDIA\s+/i, "");
}

function cellWords(cell: Cell, machine: string): string {
  const { gpu } = cell;
  const state = cell.holder === "swarm"
    ? cell.member ? `@${cell.member.name}` : m.swarm_gpu_swarm_state()
    : cell.holder === "other" ? m.swarm_gpu_other_state()
    : cell.holder === "unknown" ? m.swarm_gpu_unknown_state()
    : (gpu?.utilization ?? 0) > 0 ? m.swarm_gpu_unallocated_state()
    : m.swarm_gpu_free_state();
  if (!gpu) return [ltr(machine), state].join("\n");

  const vitals = [
    gpu.temperatureC === null ? null : m.swarm_gpu_temperature({ value: Math.round(gpu.temperatureC) }),
    gpu.powerWatts === null ? null : m.swarm_gpu_power({ value: Math.round(gpu.powerWatts) }),
  ].filter(Boolean).join(" · ");
  return [
    m.swarm_gpu_name({ index: gpu.index, machine: ltr(machine) }),
    state,
    gpu.utilization === null ? null : m.swarm_gpu_busy({ percent: Math.round(gpu.utilization) }),
    gpu.memoryUsedBytes === null || gpu.memoryTotalBytes === null
      ? null
      : m.swarm_gpu_memory({ used: fmtBytes(gpu.memoryUsedBytes), total: fmtBytes(gpu.memoryTotalBytes) }),
    vitals,
  ].filter(Boolean).join("\n");
}

const HOLDER_STYLE: Record<Holder, string> = {
  swarm: "border-accent-teal-border bg-accent-teal-subtle",
  other: "border-border-strong bg-hover-muted",
  free: "border-border-variant bg-background",
  unknown: "border-dashed border-border-strong bg-background",
};

function GpuCell({ cell, machine, inControl = false }: { cell: Cell; machine: string; inControl?: boolean }) {
  const level = cell.gpu?.utilization ?? null;
  return (
    <Tooltip interactive={inControl} className="rounded-none" content={cellWords(cell, machine)}>
      <span className={cn("relative flex h-4 w-2.5 shrink-0 overflow-hidden border", HOLDER_STYLE[cell.holder])}>
        {level !== null && level > 0 && (
          <span
            className={cn("absolute inset-x-0 bottom-0", cell.holder === "swarm" ? "bg-accent-teal" : "bg-muted")}
            style={{ height: `${Math.min(100, level)}%` }}
          />
        )}
      </span>
    </Tooltip>
  );
}

function GpuSection({
  report,
  owners,
  runs,
}: {
  report: Report;
  owners: Map<string, SwarmMember | null>;
  runs: SwarmShownRun[];
}) {
  const machines = report.machines.filter((machine) => machine.allocation || devicesOf(machine).length > 0);
  const cells = machines.map((machine) => machineCells(machine, owners));
  const count = (holder: Holder) => cells.flat().filter((cell) => cell.holder === holder).length;
  const complete = count("unknown") === 0 && machines.every((machine) => machineTotal(machine) !== null);
  const legend = machines.length === 0 ? [] : [
    { holder: "swarm" as const, words: m.swarm_gpu_this_swarm({ count: count("swarm") }) },
    ...complete
      ? [
        { holder: "other" as const, words: m.swarm_gpu_other({ count: count("other") }) },
        { holder: "free" as const, words: m.swarm_gpu_free({ count: count("free") }) },
      ]
      : [],
  ];

  const models = new Set(machines.map(machineModel));
  const memories = new Set(machines.map(machineMemory));
  const model = models.size === 1 ? [...models][0] : null;
  const memory = memories.size === 1 ? [...memories][0] : null;
  const total = machines.every((machine) => machineTotal(machine) !== null)
    ? machines.reduce((sum, machine) => sum + (machineTotal(machine) ?? 0), 0)
    : null;

  const flavors = new Map<string, number>();
  for (const item of runs) {
    const flavor = report.flavors[item.run.id];
    if (flavor && holdOf(item) === "running") flavors.set(flavor, (flavors.get(flavor) ?? 0) + 1);
  }

  const summary = model
    ? [
      total === null ? modelName(model) : m.swarm_gpu_of_model({ count: total, model: modelName(model) }),
      memory === null ? null : fmtBytes(memory),
    ].filter(Boolean).join(" · ")
    : [...flavors].map(([flavor, n]) => m.swarm_gpu_of_model({ count: n, model: ltr(flavor) })).join(" · ");

  if (!summary && machines.length === 0 && report.gaps.length === 0) return null;
  return (
    <div className="mt-1.5 flex flex-col gap-1.5 border-t border-border-variant px-1.5 pt-2 pb-0.5">
      {summary && <span className="truncate text-xs font-medium text-text">{summary}</span>}
      {legend.length > 0 && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-2xs tabular-nums text-subtext">
          {legend.map(({ holder, words }) => (
            <span key={holder} className="inline-flex items-center gap-1">
              <span className={cn("h-2.5 w-1.5 border", HOLDER_STYLE[holder])} aria-hidden="true" />
              {words}
            </span>
          ))}
        </div>
      )}
      {machines.length > 0 && (
        <div className="flex max-h-40 flex-col gap-1 overflow-y-auto">
          {machines.map((machine, idx) => (
            <div key={machine.name} className="flex items-center gap-2">
              <span className="w-28 shrink-0 truncate font-mono text-2xs text-muted">{ltr(machine.name)}</span>
              <div className="flex min-w-0 flex-wrap gap-0.5">
                {cells[idx].map((cell, position) => (
                  <GpuCell key={cell.gpu?.index ?? `count-${position}`} cell={cell} machine={machine.name} />
                ))}
              </div>
            </div>
          ))}
        </div>
      )}
      {report.gaps.map((gap) => (
        <p key={gap} className="m-0 text-2xs text-muted">{gap}</p>
      ))}
    </div>
  );
}

export function SwarmComputePill({
  backend,
  limit,
  runs,
  members,
  onInspectMember,
}: {
  backend: string;
  limit: number | null;
  runs: SwarmShownRun[];
  members: SwarmMember[];
  onInspectMember: (member: SwarmMember) => void;
}) {
  const workspace = useWorkspace();
  const agent = useAgentMachines().of(workspace);
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [open, setOpen] = useState(false);

  const family = backendFamily(backend);
  const local = family === "local";
  const localQuery = useQuery({ ...usageQuery(agent, open && local), select: localReport });
  const computeQuery = useQuery({
    queryKey: [...workspace.workspaceScope(), "computeUsage", family],
    queryFn: async ({ signal }) => reportOf(await workspace.api.getComputeUsage(signal, family)) ?? { machines: [], gaps: [m.metrics_update_to_see()], flavors: {} },
    enabled: open && !local,
    refetchInterval: GPU_POLL_MS,
    staleTime: 3_000,
  });
  const gpuQuery = local ? localQuery : computeQuery;

  const { total, holders, owners } = useMemo(() => {
    const empty = (): Hold => ({ running: 0, starting: 0, queued: 0 });
    const sum = empty();
    const bySession = new Map<string, Hold>();
    for (const item of runs) {
      const hold = holdOf(item);
      if (!hold) continue;
      sum[hold] += 1;
      const own = bySession.get(item.sessionId) ?? empty();
      own[hold] += 1;
      bySession.set(item.sessionId, own);
    }
    const membersBySession = new Map(members.map((member) => [member.sessionId, member]));
    const rows = members
      .flatMap((member) => {
        const hold = bySession.get(member.sessionId);
        return hold ? [{ member, hold }] : [];
      })
      .sort((a, b) => b.hold.running - a.hold.running || b.hold.starting + b.hold.queued - a.hold.starting - a.hold.queued);
    return {
      total: sum,
      holders: rows,
      owners: new Map(runs.map((item) => [item.run.id, membersBySession.get(item.sessionId) ?? null])),
    };
  }, [runs, members]);

  const gpusOf = useMemo(() => {
    const byMember = new Map<string, { cell: Cell; machine: string }[]>();
    for (const machine of gpuQuery.data?.machines ?? []) {
      for (const cell of machineCells(machine, owners)) {
        if (!cell.member || !cell.gpu) continue;
        byMember.set(cell.member.id, [...(byMember.get(cell.member.id) ?? []), { cell, machine: machine.name }]);
      }
    }
    return byMember;
  }, [gpuQuery.data, owners]);

  if (!limit && total.running + total.starting + total.queued === 0) return null;

  const name = backendName(backend);
  const waiting = holdWords(total, false);

  return (
    <Popover.Root modal={false} open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        render={
          <Button
            type="button"
            size="small"
            variant="ghost"
            aria-label={m.swarm_compute_agents_aria({ backend: name })}
            className="h-7 gap-1.5 px-2 font-mono text-xs text-subtext tabular-nums [&:hover:not(:disabled)]:bg-hover-muted"
          />
        }
      >
        <BackendLogo kind={backend} size={12} />
        <span className="font-medium text-text">{limit ? `${total.running}/${limit}` : total.running}</span>
      </Popover.Trigger>

      <Popover.Portal container={portalContainer}>
        <Popover.Positioner className="z-70" positionMethod="fixed" side="top" align="start" sideOffset={6} collisionPadding={8}>
          <Popover.Popup className="w-96 max-w-[calc(100vw-2rem)] rounded-xl border border-border bg-background p-2 shadow-menu outline-none">
            <div className="flex flex-col gap-2 px-1.5 py-1">
              <div className="flex items-center justify-between gap-2 text-xs">
                <span className="inline-flex min-w-0 items-center gap-1.5 font-medium text-text">
                  <BackendLogo kind={backend} size={13} />
                  <span className="truncate">{name}</span>
                </span>
                <span className="shrink-0 tabular-nums text-subtext">
                  {limit
                    ? m.swarm_compute_agents_running_of({ running: total.running, limit })
                    : m.swarm_compute_agents_running({ count: total.running })}
                </span>
              </div>

              {limit && (
                <div className="flex gap-0.5" aria-hidden="true">
                  {Array.from({ length: limit }, (_, idx) => (
                    <span
                      key={idx}
                      className={cn("h-2 flex-1", idx < total.running ? "bg-accent-teal" : "bg-border-variant")}
                    />
                  ))}
                </div>
              )}

              {waiting && (
                <span className="inline-flex items-center gap-2 text-xs text-subtext">
                  <span className="size-1.5 rounded-full bg-accent-amber" aria-hidden="true" />
                  {waiting}
                </span>
              )}
            </div>

            {gpuQuery.isPending || gpuQuery.data?.pending ? (
              <p className="m-0 mt-1.5 border-t border-border-variant px-1.5 pt-2 text-xs text-muted">
                {m.swarm_gpu_reading()}
              </p>
            ) : gpuQuery.isError ? (
              <p className="m-0 mt-1.5 border-t border-border-variant px-1.5 pt-2 text-xs text-accent-red">
                {m.swarm_gpu_failed({ error: gpuQuery.error.message })}
              </p>
            ) : (
              <GpuSection report={gpuQuery.data} owners={owners} runs={runs} />
            )}

            {holders.length > 0 && (
              <div className="mt-1.5 flex max-h-72 flex-col gap-0.5 overflow-y-auto border-t border-border-variant pt-1.5">
                {holders.map(({ member, hold }) => {
                  const tones = memberToneClasses(member.tone);
                  const gpus = gpusOf.get(member.id) ?? [];
                  return (
                    <button
                      key={member.id}
                      type="button"
                      onClick={() => {
                        setOpen(false);
                        onInspectMember(member);
                      }}
                      className="flex cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs transition-colors duration-120 ease-standard hover:bg-surface focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
                    >
                      <AgentShapeMark shape={asAgentShape(member.shape)} size={13} className={tones.toneClass} />
                      <span className={cn("min-w-0 flex-1 truncate font-medium", tones.toneClass)}>
                        @{autoDir(member.name)}
                      </span>
                      {gpus.length > 0 && (
                        <span className="flex shrink-0 gap-0.5">
                          {gpus.map(({ cell, machine }) => (
                            <GpuCell key={`${machine}-${cell.gpu?.index}`} cell={cell} machine={machine} inControl />
                          ))}
                        </span>
                      )}
                      <span className="shrink-0 tabular-nums text-subtext">{holdWords(hold, true)}</span>
                    </button>
                  );
                })}
              </div>
            )}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
