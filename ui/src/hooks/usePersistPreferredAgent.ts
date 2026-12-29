import { useCallback } from "react";
import type { AgentSelection } from "@/api/api";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutUpdateUiState } from "@/queries/settings";

export function usePersistPreferredAgent() {
  const workspace = useWorkspace();
  return useCallback((selection: AgentSelection) => new Promise<void>((resolve) => {
    mutUpdateUiState.run(workspace, { preferredAgent: selection });
    resolve();
  }), [workspace]);
}
