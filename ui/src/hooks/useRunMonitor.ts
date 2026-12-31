import { useQueries } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import type { Run } from "@/api/api";
import { monitorBehind } from "@/queries/runMonitorRevision";
import { useWorkspace } from "./useWorkspace";
import type { StripMonitor } from "@/components/runs/RunStrip";

const CATCH_UP_MS = 2_000;

export function useRunMonitors(runs: Run[], reads: (run: Run) => boolean): StripMonitor[] {
  const workspace = useWorkspace();
  const { getRunMonitorQuery } = workspace.queries;
  const queries = useQueries({ queries: runs.map((run) => ({ ...getRunMonitorQuery(run.id), enabled: !!run.monitor && reads(run) })) });

  const behind = runs.flatMap((run, index) => {
    const { data } = queries[index];
    if (!data || !run.monitor || !reads(run) || !monitorBehind(run.monitor, data)) return [];
    const regenerated = run.monitor.generation !== data.generation;
    return [{ index, runId: run.id, regenerated, key: `${run.id}:${data.generation}:${data.rev}:${regenerated}` }];
  });

  const timers = useRef(new Map<string, number>());
  const behindKey = behind.map((entry) => entry.key).join(" ");
  const behindRef = useRef(behind);
  behindRef.current = behind;
  useEffect(() => {
    const behind = behindRef.current;
    for (const [key, timer] of timers.current) {
      if (behind.some((entry) => entry.key === key)) continue;
      window.clearTimeout(timer);
      timers.current.delete(key);
    }
    for (const { key, runId, regenerated } of behind) {
      if (timers.current.has(key)) continue;
      timers.current.set(key, window.setTimeout(() => {
        void workspace.queryClient.refetchQueries({ queryKey: getRunMonitorQuery(runId).queryKey, exact: true });
      }, regenerated ? 0 : CATCH_UP_MS));
    }
  }, [behindKey, workspace.queryClient, getRunMonitorQuery]);
  useEffect(() => () => timers.current.forEach((timer) => window.clearTimeout(timer)), []);

  return runs.map((run, index) => {
    if (!run.monitor) return null;
    const query = queries[index];
    const regenerated = behind.some((entry) => entry.index === index && entry.regenerated);
    const current = query.data && !regenerated ? query.data : null;
    if (query.isError) return { status: "error", retry: () => void query.refetch(), data: current };
    return current ? { status: "ready", data: current } : { status: "loading" };
  });
}

export const useRunMonitor = (run: Run): StripMonitor => useRunMonitors([run], () => true)[0];
