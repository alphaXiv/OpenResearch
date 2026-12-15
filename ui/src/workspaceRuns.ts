import type { Run } from "./api";
import type { LocalExperiment } from "./api.gen";
import { runActive } from "./runDisplay.ts";

export function activeWorkspaceRuns(experiments: LocalExperiment[], runs: Run[], sessionId: string | null) {
  if (!sessionId) return [];
  return runs.flatMap((run) => {
    const newest = !runs.some((other) => other.experimentId === run.experimentId && other.createdAt > run.createdAt);
    if (!runActive(run.status) && !(run.monitor?.flag && newest)) return [];
    const experiment = experiments.find((item) => item.id === run.experimentId && item.chatSessionId === sessionId);
    return experiment ? [{ experiment, run }] : [];
  });
}
