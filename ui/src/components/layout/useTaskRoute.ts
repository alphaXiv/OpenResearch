import { useCallback, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { useRouter, useRouterState } from "@tanstack/react-router";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mainChatId } from "@/utils/chat/delegates";
import { parseDestination, taskLocation, type Pane } from "@/utils/workspaceState";

export type TaskRoute = ReturnType<typeof useTaskRoute>;

export function useTaskRoute(projectId: string, pane: Pane | undefined) {
  const router = useRouter();
  const location = useRouterState({
    select: (state) => (state.matches.some((match) => match.status === "pending")
      ? state.location
      : (state.resolvedLocation ?? state.location)),
  });
  const destination = parseDestination(location.pathname);
  const isTask = destination?.kind === "task";
  const rememberedSessionRef = useRef<string | null>(null);
  const rememberedProjectRef = useRef(projectId);
  if (rememberedProjectRef.current !== projectId) {
    rememberedProjectRef.current = projectId;
    rememberedSessionRef.current = null;
  }
  const routeSessionId = isTask ? destination.sessionId ?? null : rememberedSessionRef.current;
  const sessionsQuery = useQuery(useWorkspace().queries.listChatSessionsQuery(projectId));
  const activeSessionId = routeSessionId && (mainChatId(sessionsQuery.data ?? [], routeSessionId) ?? routeSessionId);
  if (isTask) rememberedSessionRef.current = activeSessionId;
  const currentRef = useRef({ projectId, activeSessionId, pane });
  currentRef.current = { projectId, activeSessionId, pane };
  const navigatePane = useCallback((next: Pane | undefined, replace = false) => {
    const { current } = currentRef;
    void router.navigate({ href: taskLocation(current.projectId, current.activeSessionId, next), replace });
  }, [router]);

  return {
    projectId,
    pane,
    href: location.href,
    destination,
    isTask,
    mainView: destination?.kind === "skills" ? "agents" : destination?.kind === "settings" ? destination.section ?? "settings" : "chat",
    routeSessionId,
    activeSessionId,
    rememberedSessionRef,
    sessionsQuery,
    currentRef,
    navigatePane,
  } as const;
}
