import { useCallback, useEffect, type RefObject } from "react";
import { useRouter } from "@tanstack/react-router";
import { isDemoProjectId } from "@/api/api";
import type { SettingsTab } from "@/components/settings/SettingsPage";
import { useMachines } from "@/hooks/useMachines";
import type { PaneNavigation } from "@/hooks/usePaneNavigation";
import type { useTaskRoute } from "@/hooks/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { getTaskWorkspace, taskLocation, type ProjectWorkspace } from "@/utils/workspaceState";
import { defaultTaskWorkspace } from "@/utils/workspaceTabs";

export function useSessionNavigation({ projectId, route, sessions, navigationRef, workspaceReady, workspaceRef, captureWorkspace, ownMachine, tourCompletedRef, setMetadataRevision }: {
  projectId: string;
  route: ReturnType<typeof useTaskRoute>;
  sessions: string[] | null;
  navigationRef: PaneNavigation["navigationRef"];
  workspaceReady: boolean;
  workspaceRef: RefObject<ProjectWorkspace>;
  captureWorkspace: () => void;
  ownMachine: string | null;
  tourCompletedRef: RefObject<boolean | undefined>;
  setMetadataRevision: (update: (value: number) => number) => void;
}) {
  const router = useRouter();
  const { openMachineSettings, oneMachine } = useMachines();
  const { inheritNewTaskWorkspace, getCachedProjectWorkspace } = useWorkspace().projects;
  const { destination, rememberedSessionRef, activeSessionId } = route;
  const inSettings = destination?.kind === "settings" && destination.section !== "project";
  const selectMainView = useCallback((view: "chat" | SettingsTab) => {
    if (!projectId) return;
    if (view === "chat") {
      const id = rememberedSessionRef.current;
      void router.navigate({ href: taskLocation(projectId, id, getTaskWorkspace(workspaceRef.current, id ?? "new")?.active) });
    } else if (ownMachine && !oneMachine && view !== "project" && !inSettings) openMachineSettings(ownMachine, view);
    else void router.navigate({ href: `/projects/${encodeURIComponent(projectId)}/settings/${view}` });
  }, [router, projectId, rememberedSessionRef, workspaceRef, ownMachine, oneMachine, openMachineSettings, inSettings]);
  const onActiveSessionChange = useCallback((sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => {
    const target = options?.projectId ?? projectId;
    if (!target) return;
    const sameProject = target === projectId;
    if (sessionId && sameProject) {
      if (options?.replace && activeSessionId === null) {
        captureWorkspace();
        inheritNewTaskWorkspace(target, sessionId);
      }
    }
    const saved = getTaskWorkspace(getCachedProjectWorkspace(target), sessionId ?? "new");
    const remembered = saved ? saved.active : (isDemoProjectId(target) ? defaultTaskWorkspace(sessionId ?? undefined, tourCompletedRef.current === false)?.active : undefined);
    const nextPane = sameProject && options?.replace && sessionId && activeSessionId === null ? navigationRef.current.pane : remembered;
    void router.navigate({
      href: taskLocation(target, sessionId, nextPane),
      replace: sameProject && options?.replace,
      state: options?.launching ? { launching: true } : undefined,
    });
  }, [router, projectId, navigationRef, tourCompletedRef, activeSessionId, captureWorkspace, inheritNewTaskWorkspace, getCachedProjectWorkspace]);
  useEffect(() => {
    if (workspaceReady && destination?.kind !== "task" && !rememberedSessionRef.current && workspaceRef.current.lastTaskId && sessions?.includes(workspaceRef.current.lastTaskId)) {
      rememberedSessionRef.current = workspaceRef.current.lastTaskId;
      setMetadataRevision((value) => value + 1);
    }
  }, [workspaceReady, destination?.kind, rememberedSessionRef, setMetadataRevision, workspaceRef, sessions]);
  useEffect(() => {
    if (sessions && rememberedSessionRef.current && !sessions.includes(rememberedSessionRef.current)) rememberedSessionRef.current = null;
  }, [rememberedSessionRef, sessions]);
  return { selectMainView, onActiveSessionChange };
}
