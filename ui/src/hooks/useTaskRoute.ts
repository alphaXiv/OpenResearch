import { useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { useRouterState } from "@tanstack/react-router";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mainChatId } from "@/utils/chat/delegates";
import { parseDestination } from "@/utils/workspaceState";

export function useTaskRoute(projectId: string) {
  const { listChatSessionsQuery } = useWorkspace().queries;
  const location = useRouterState({
    select: (state) => (state.matches.some((match) => match.status === "pending")
      ? state.location
      : (state.resolvedLocation ?? state.location)),
  });
  const destination = parseDestination(location.pathname);
  const mainView = destination?.kind === "skills" ? "agents" : destination?.kind === "settings" ? destination.section ?? "settings" : "chat";
  const rememberedSessionRef = useRef<string | null>(null);
  const rememberedProjectRef = useRef(projectId);
  if (rememberedProjectRef.current !== projectId) {
    rememberedProjectRef.current = projectId;
    rememberedSessionRef.current = null;
  }
  const routeSessionId = destination?.kind === "task" ? destination.sessionId ?? null : rememberedSessionRef.current;
  const sessionsQuery = useQuery(listChatSessionsQuery(projectId));
  const activeSessionId = routeSessionId && (mainChatId(sessionsQuery.data ?? [], routeSessionId) ?? routeSessionId);
  if (destination?.kind === "task") rememberedSessionRef.current = activeSessionId;
  return { location, destination, mainView, rememberedSessionRef, routeSessionId, sessionsQuery, activeSessionId } as const;
}
