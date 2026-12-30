import { useCallback, useMemo, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { useLocale } from "@/utils/locale";

function useNameLookup(next: Map<string, string>) {
  const current = useRef(next);
  const unchanged = current.current.size === next.size
    && [...next].every(([key, value]) => current.current.get(key) === value);
  if (!unchanged) current.current = next;
  const names = current.current;
  return useCallback((idOrPrefix: string) => {
    const exact = names.get(idOrPrefix);
    if (exact) return exact;
    const matches = [...names].filter(([id]) => id.startsWith(idOrPrefix));
    return matches.length === 1 ? matches[0][1] : "";
  }, [names]);
}

export function useExperimentNames(projectId: string) {
  const { listExperimentsQuery, listRunsQuery } = useWorkspace().queries;
  const { data: experiments } = useQuery(listExperimentsQuery(projectId));
  const { data: runs } = useQuery(listRunsQuery(projectId));
  const locale = useLocale();
  const [experimentNames, runNames] = useMemo(() => {
    const unnamed = m.tree_experiment({}, { locale });
    const names = new Map(experiments?.map((experiment) => [experiment.id, experiment.title?.trim() || experiment.slug || unnamed]));
    return [names, new Map(runs?.map((run) => [run.id, names.get(run.experimentId) ?? unnamed]))];
  }, [experiments, runs, locale]);
  return { experimentName: useNameLookup(experimentNames), runExperimentName: useNameLookup(runNames) };
}
