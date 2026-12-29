import { useQuery } from "@tanstack/react-query";
import { getLocale } from "@/paraglide/runtime.js";
import type { AgentSelectionState } from "./useAgentSelection";
import { useWorkspace } from "./useWorkspace";

export function useStarterPrompts(projectId: string, agent: AgentSelectionState, starterVisible: boolean) {
  const { getProjectStarterPromptsQuery } = useWorkspace().queries;
  const { composerSelection } = agent;
  const starterHarness = composerSelection?.harness ?? null;
  const starterModel = composerSelection?.model ?? null;
  const starterQuery = useQuery({
    ...getProjectStarterPromptsQuery(projectId, starterHarness ?? "claude-code", starterModel, getLocale(), composerSelection?.profile ?? null),
    enabled: starterVisible && starterHarness !== null,
    subscribed: starterVisible && starterHarness !== null,
  });
  const starterLoading = starterVisible && starterHarness !== null && starterQuery.isPending;
  return { starters: starterVisible ? starterQuery.data : undefined, starterLoading };
}
