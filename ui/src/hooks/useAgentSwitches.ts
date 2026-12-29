import { useQuery } from "@tanstack/react-query";
import type { FoundProvider } from "@/api/api";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutUpdateUiState } from "@/mutations/settings";

export function useAgentSwitches({ agents, found, onFreeModelsBack }: {
  agents: { key: string; provider?: string }[];
  found: FoundProvider[];
  onFreeModelsBack: () => void;
}) {
  const workspace = useWorkspace();
  const { queryClient } = workspace;
  const { getHarnessesQuery, getUiStateQuery } = workspace.queries;
  const { data: uiState } = useQuery(getUiStateQuery());

  const hidden = uiState?.hiddenAgents ?? [];
  const legacyFound = hidden.includes("opencode") ? found.map((provider) => `opencode:${provider.id}`) : [];
  const turnedOff = new Set([...hidden, ...legacyFound]);
  const othersOn = (turningOff?: string) =>
    agents.some((agent) => agent.provider !== "opencode" && agent.key !== turningOff && !turnedOff.has(agent.key));
  const switchAgent = (key: string, on: boolean) => {
    if (!uiState) return;
    const current = [...hidden.filter((id) => id !== "opencode" || !key.startsWith("opencode:")), ...(key.startsWith("opencode:") ? legacyFound : [])];
    const hiddenAgents = on ? current.filter((id) => id !== key) : [...new Set([...current, key])];

    const freeModelsBack = !on && !othersOn(key) && !uiState.opencodeFreeModels;
    const reload = freeModelsBack ? onFreeModelsBack : () => void queryClient.invalidateQueries({ queryKey: getHarnessesQuery().queryKey });
    mutUpdateUiState.runWithOptions(workspace, { hiddenAgents, ...(freeModelsBack ? { opencodeFreeModels: true } : {}) }, { onSuccessData: reload });
  };

  return { ready: Boolean(uiState), isOff: (key: string) => turnedOff.has(key), switchAgent, freeModelsLocked: !othersOn() };
}
