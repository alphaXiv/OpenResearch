import { useCallback, useMemo, useRef } from "react";
import type { Run } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { useLocale } from "@/utils/locale";

function useStableStringMap(next: Map<string, string>): Map<string, string> {
  const current = useRef(next);
  const unchanged = current.current.size === next.size
    && [...next].every(([key, value]) => current.current.get(key) === value);
  if (!unchanged) current.current = next;
  return current.current;
}

export function useExperimentNames(experiments: LocalExperiment[], runs: Run[]) {
  const locale = useLocale();
  const nextExperimentNames = useMemo(
    () => new Map(experiments.map((experiment) => [experiment.id, experiment.title?.trim() || experiment.slug || m.tree_experiment({}, { locale })])),
    [experiments, locale],
  );
  const experimentNames = useStableStringMap(nextExperimentNames);
  const nextRunExperimentNames = useMemo(() => {
    const names = new Map<string, string>();
    for (const run of runs) {
      names.set(run.id, experimentNames.get(run.experimentId) ?? m.tree_experiment({}, { locale }));
    }
    return names;
  }, [experimentNames, runs, locale]);
  const runExperimentNames = useStableStringMap(nextRunExperimentNames);

  const runExperimentName = useCallback((runId: string) => {
    const exact = runExperimentNames.get(runId);
    if (exact) return exact;
    const matches = [...runExperimentNames].filter(([id]) => id.startsWith(runId));
    return matches.length === 1 ? matches[0][1] : "";
  }, [runExperimentNames]);

  const experimentName = useCallback((experimentId: string) => {
    const exact = experimentNames.get(experimentId);
    if (exact) return exact;
    const matches = [...experimentNames].filter(([id]) => id.startsWith(experimentId));
    return matches.length === 1 ? matches[0][1] : "";
  }, [experimentNames]);
  return { runExperimentName, experimentName };
}
