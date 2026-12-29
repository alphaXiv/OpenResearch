import { useEffect, useRef } from "react";
import type { UiState } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import { safeLocation } from "@/utils/workspaceState";

export function useSaveLastLocation(href: string, uiState: UiState | null, workspaceReady: boolean) {
  const { globalWorkspaceWriter } = useWorkspace().persistence;
  const lastGlobalLocation = useRef<string | null>(null);
  useEffect(() => {
    const savedLocation = safeLocation(href);
    if (!uiState || !workspaceReady || !savedLocation) return;
    globalWorkspaceWriter.save({ lastLocation: savedLocation }, lastGlobalLocation.current === savedLocation ? 250 : 0);
    lastGlobalLocation.current = savedLocation;
  }, [href, uiState, workspaceReady, globalWorkspaceWriter]);
}
