import { useMemo } from "react";
import type { ChatSession, Run } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import { mainChatId } from "@/utils/chat/delegates";

export function useScopedExperiments({ activeSessionId, sessions, experiments, runs, scope, showArchivedExperiments }: {
  activeSessionId: string | null;
  sessions: ChatSession[] | undefined;
  experiments: LocalExperiment[];
  runs: Run[];
  scope: "agent" | "project";
  showArchivedExperiments: boolean;
}) {
  const allExperimentsAttributed = experiments.every((experiment) => experiment.chatSessionId);
  const effectiveScope = activeSessionId && allExperimentsAttributed ? scope : "project";
  const scopedExperiments = useMemo(() => {
    if (effectiveScope !== "agent") return experiments;
    return experiments.filter(({ chatSessionId: owner }) => owner && (mainChatId(sessions ?? [], owner) ?? owner) === activeSessionId);
  }, [experiments, effectiveScope, sessions, activeSessionId]);
  const visibleScopedExperiments = useMemo(
    () => scopedExperiments.filter((experiment) => showArchivedExperiments || !experiment.archived),
    [scopedExperiments, showArchivedExperiments],
  );
  const scopedRuns = useMemo(() => {
    if (effectiveScope !== "agent") return runs;
    const mine = new Set(scopedExperiments.map((experiment) => experiment.id));
    return runs.filter((r) => mine.has(r.experimentId));
  }, [runs, scopedExperiments, effectiveScope]);
  return { allExperimentsAttributed, effectiveScope, scopedExperiments, visibleScopedExperiments, scopedRuns };
}
