import type { Experiment, Run } from "./api";
import { runActive } from "./runDisplay.ts";

export function activeWorkspaceRuns(experiments: Experiment[], runs: Run[]) {
  return runs.flatMap((run) => {
    const newest = !runs.some((other) => other.experimentId === run.experimentId && other.createdAt > run.createdAt);
    if (!runActive(run.status) && !(run.monitor?.flag && newest)) return [];
    const experiment = experiments.find((item) => item.id === run.experimentId);
    return experiment ? [{ experiment, run }] : [];
  });
}
