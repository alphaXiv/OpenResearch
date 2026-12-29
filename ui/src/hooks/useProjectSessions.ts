import { useCallback, useEffect, useMemo, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { DEMO_FIGURE_SESSION_ID, DEMO_LITERATURE_SESSION_ID, DEMO_PROJECT_ID, type ChatSession } from "@/api/api";
import { markLiveUpdate } from "@/queries/live";
import { syncChatSessions } from "@/queries/chat";
import { loadReadDemoSessions } from "@/utils/chat/demoSessionState";
import { useWorkspace } from "./useWorkspace";

const EMPTY_SESSIONS: ChatSession[] = [];

export type ProjectSessions = ReturnType<typeof useProjectSessions>;

export function useProjectSessions(projectId: string) {
  const workspace = useWorkspace();
  const { setScopedQueryData, queryClient, isCurrentScope } = workspace;
  const { listChatSessionsQuery, getChatMessagesQuery } = workspace.queries;
  const sessionsOptions = useMemo(() => listChatSessionsQuery(projectId), [listChatSessionsQuery, projectId]);
  const { data: sessions = EMPTY_SESSIONS, isSuccess: sessionsLoaded } = useQuery(sessionsOptions);
  const setSessions = useCallback((value: React.SetStateAction<ChatSession[]>) => {
    setScopedQueryData(sessionsOptions.queryKey, (current) => {
      if (!current) return undefined;
      const next = typeof value === "function" ? value(current) : value;
      const previous = new Map(current.map((row) => [row.id, row]));
      for (const row of next) {
        if (previous.get(row.id) !== row) markLiveUpdate(queryClient, sessionsOptions.queryKey, row.id);
        previous.delete(row.id);
      }
      for (const id of previous.keys()) markLiveUpdate(queryClient, sessionsOptions.queryKey, id);
      return next;
    });
  }, [setScopedQueryData, queryClient, sessionsOptions]);
  const projectVisitRef = useRef({ projectId });
  if (projectVisitRef.current.projectId !== projectId) projectVisitRef.current = { projectId };
  const reseedSession = useCallback(
    async (sessionId: string) => {
      if (projectVisitRef.current.projectId !== projectId || !isCurrentScope(sessionsOptions.queryKey)) return;
      await Promise.all([
        queryClient.query({ ...getChatMessagesQuery(sessionId), staleTime: 0 }),
        syncChatSessions(workspace, projectId, true),
      ]).catch(() => {});
    },
    [projectId, isCurrentScope, sessionsOptions.queryKey, queryClient, getChatMessagesQuery, workspace],
  );

  useEffect(() => {
    if (projectId === DEMO_PROJECT_ID) {
      const readDemoSessions = loadReadDemoSessions();
      workspace.unread.mark([DEMO_FIGURE_SESSION_ID, DEMO_LITERATURE_SESSION_ID].filter((sessionId) => !readDemoSessions.has(sessionId)));
    }
    void syncChatSessions(workspace, projectId);
    const visit = projectVisitRef.current;
    return () => {
      if (projectVisitRef.current === visit) projectVisitRef.current = { projectId };
    };
  }, [projectId, workspace]);

  return { sessions, sessionsLoaded, sessionsOptions, setSessions, projectVisitRef, reseedSession };
}
