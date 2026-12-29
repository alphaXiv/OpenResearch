import { useCallback, useEffect, useRef } from "react";
import { useRouter } from "@tanstack/react-router";
import type { SwarmTab } from "@/hooks/useSwarmTabs";
import { taskLocation, type Pane } from "@/utils/workspaceState";
import { tabPane, type RightTab } from "@/utils/workspaceTabs";

export function usePaneNavigation(navigation: {
  projectId: string;
  activeSessionId: string | null;
  pane: Pane | undefined;
  activeSwarmTab: SwarmTab | null;
  isTask: boolean;
}, { routeSessionId, setActiveSwarmTabKey }: {
  routeSessionId: string | null;
  setActiveSwarmTabKey: (key: string | null) => void;
}) {
  const router = useRouter();
  const { activeSessionId, pane, isTask } = navigation;
  const navigationRef = useRef(navigation);
  navigationRef.current = navigation;
  const navigatePane = useCallback((next: Pane | undefined, replace = false) => {
    const { current } = navigationRef;
    if (current.projectId) void router.navigate({ href: taskLocation(current.projectId, current.activeSessionId, next), replace });
  }, [router]);
  useEffect(() => {
    if (!isTask || !routeSessionId || routeSessionId === activeSessionId) return;
    setActiveSwarmTabKey(null);
    navigatePane(pane ?? { kind: "side", sessionId: routeSessionId }, true);
  }, [isTask, routeSessionId, activeSessionId, pane, navigatePane, setActiveSwarmTabKey]);
  const setRightTab = useCallback((tab: RightTab) => {
    const next = tabPane(tab);
    navigatePane(next.kind === "file" ? { ...next, line: undefined } : next);
  }, [navigatePane]);
  const closePanel = useCallback(() => navigatePane(undefined), [navigatePane]);
  const setSelectedRunId = useCallback((runId: string | null) => {
    if (pane?.kind === "experiment") navigatePane({ ...pane, runId: runId ?? undefined });
  }, [pane, navigatePane]);
  return { navigationRef, navigatePane, setRightTab, closePanel, setSelectedRunId };
}

export type PaneNavigation = ReturnType<typeof usePaneNavigation>;
