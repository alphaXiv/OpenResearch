import { useMutation } from "@tanstack/react-query";
import { useId } from "react";
import type { HarnessId } from "@/api/api";
import { useWorkspace } from "@/hooks/useWorkspace";

export function useAgentRefresh(harness?: HarnessId, step?: string) {
  const { queries: { refreshHarnesses, refreshHarness }, queryClient, workspaceKey } = useWorkspace();
  const mutationKey = workspaceKey("refreshAgents", useId(), step);
  const refresh = useMutation({ mutationKey, mutationFn: () => harness ? refreshHarness(harness) : refreshHarnesses(true, true) });
  const start = () => {
    if (queryClient.isMutating({ mutationKey }) === 0) refresh.mutate();
  };
  return { ...refresh, start };
}
