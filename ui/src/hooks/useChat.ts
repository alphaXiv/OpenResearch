import { useCallback, useEffect, useMemo, useRef, type SetStateAction } from "react";
import { useQuery } from "@tanstack/react-query";
import { DEMO_FIGURE_SESSION_ID, DEMO_LITERATURE_SESSION_ID, DEMO_PROJECT_ID, type ChatMessage, type ChatSession } from "@/api/api";
import type { ShownRun } from "@/api/runMonitorTypes";
import { useFollowOpenChat } from "@/hooks/useFollowOpenChat";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutSelectChatBranch } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { syncChatSessions } from "@/queries/chat";
import { LOCAL_UPLOAD_PREFIX } from "@/queries/chatState";
import { markLiveUpdate } from "@/queries/live";
import { delegatesOf, delegateStatus, type DelegateRow } from "@/utils/chat/delegates";
import { loadReadDemoSessions } from "@/utils/chat/demoSessionState";
import { pendingPrompts } from "@/utils/chat/pendingPrompts";
import { activePath } from "@/utils/chat/transcriptTree";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";

const NO_MESSAGES: ChatMessage[] = [];
const EMPTY_SESSIONS: ChatSession[] = [];
const EMPTY_RUNS: ShownRun[] = [];
const EMPTY_DELEGATES: DelegateRow[] = [];

export type Chat = ReturnType<typeof useChat>;

export function useChat({ projectId, activeId, mainView, embedded, sideParentSessionId, onActiveSessionChange }: {
  projectId: string;
  activeId: string | null;
  mainView: string;
  embedded: boolean;
  sideParentSessionId?: string;
  onActiveSessionChange: (sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => void;
}) {
  const workspace = useWorkspace();
  const {
    queries: { listChatSessionsQuery, listSidebarChatSessionsQuery, listChatShownRunsQuery, getChatMessagesQuery },
    chat: { useChatState }, setScopedQueryData, queryClient, isCurrentScope,
  } = workspace;
  const sessionsOptions = useMemo(() => listChatSessionsQuery(projectId), [listChatSessionsQuery, projectId]);
  const { data: sessions = EMPTY_SESSIONS, isSuccess: sessionsLoaded } = useQuery(sessionsOptions);
  const setSessions = useCallback((value: SetStateAction<ChatSession[]>) => {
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
  const delegatesRef = useRef<DelegateRow[]>(EMPTY_DELEGATES);
  const delegates = useMemo(() => {
    const next = activeId
      ? delegatesOf(sessions, activeId).map((session) => ({ session, status: delegateStatus(session, sessions) }))
      : EMPTY_DELEGATES;
    const previous = delegatesRef.current;
    const changed = next.length !== previous.length
      || next.some((row, index) => row.session !== previous[index].session || row.status !== previous[index].status);
    if (changed) delegatesRef.current = next;
    return delegatesRef.current;
  }, [sessions, activeId]);

  const onActiveSessionChangeRef = useRef(onActiveSessionChange);
  onActiveSessionChangeRef.current = onActiveSessionChange;
  const projectVisitRef = useRef({ projectId });
  if (projectVisitRef.current.projectId !== projectId) projectVisitRef.current = { projectId };
  const scopeRef = useRef({ projectId, activeId, mainView });
  if (scopeRef.current.projectId !== projectId || scopeRef.current.activeId !== activeId || scopeRef.current.mainView !== mainView) {
    scopeRef.current = { projectId, activeId, mainView };
  }

  const shownRuns = useQuery(listChatShownRunsQuery()).data?.runs ?? EMPTY_RUNS;
  const shownRunIds = useRef(new Set<string>());
  useEffect(() => {
    const ids = new Set(shownRuns.map((item) => `${item.sessionId} ${item.run.id}`));
    const left = [...shownRunIds.current].some((id) => !ids.has(id));
    shownRunIds.current = ids;
    if (left) void queryClient.invalidateQueries({ queryKey: listSidebarChatSessionsQuery("active").queryKey });
  }, [shownRuns, queryClient, listSidebarChatSessionsQuery]);

  const [state, dispatch, historyQuery] = useChatState(projectId, mainView === "chat" ? activeId : null);
  const openSession = sessions.find((session) => session.id === activeId);
  const allMessages = activeId ? (state.messagesBySession[activeId] ?? NO_MESSAGES) : NO_MESSAGES;
  const activeLeafId = activeId ? (state.activeLeafBySession[activeId] ?? null) : null;
  const messages = useMemo(() => {
    const path = activePath(allMessages, activeLeafId);
    const pathIds = new Set(path.map((message) => message.id));
    const pendingUploads = allMessages.filter((message) => message.id.startsWith(LOCAL_UPLOAD_PREFIX) && !pathIds.has(message.id));
    return pendingUploads.length ? [...path, ...pendingUploads] : path;
  }, [allMessages, activeLeafId]);
  const queueItems = activeId ? state.queuedBySession[activeId] : undefined;
  const queued = useMemo(() => (queueItems ?? []).filter((item) => item.dispatchState !== "steering"), [queueItems]);
  const steers = (queueItems ?? []).filter((item) => item.dispatchState === "steering");
  const serverBusy = activeId ? state.busySessions.has(activeId) : false;
  const busy = serverBusy || messages.some((message) => message.id.startsWith(LOCAL_UPLOAD_PREFIX));
  const prompts = useMemo(() => pendingPrompts(messages, busy), [messages, busy]);

  const selectBranch = useCallback((leafId: string) => {
    if (!activeId || busy) return;
    mutSelectChatBranch.runWithOptions(workspace, activeId, leafId, {
      onError: (error) => dispatch({ type: "localError", sessionId: activeId, text: m.chat_switch_fork_failed({ error: ltr(errorText(error)) }) }),
    });
  }, [workspace, activeId, busy, dispatch]);
  const reseedSession = useCallback(async (sessionId: string) => {
    if (projectVisitRef.current.projectId !== projectId || !isCurrentScope(sessionsOptions.queryKey)) return;
    await Promise.all([
      queryClient.query({ ...getChatMessagesQuery(sessionId), staleTime: 0 }),
      syncChatSessions(workspace, projectId, true),
    ]).catch(() => {});
  }, [projectId, isCurrentScope, sessionsOptions.queryKey, queryClient, getChatMessagesQuery, workspace]);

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
  useFollowOpenChat(projectId, scopeRef, onActiveSessionChangeRef);
  const viewedSessionId = mainView === "chat" ? activeId : null;
  useEffect(() => {
    if (embedded) return undefined;
    workspace.unread.view(viewedSessionId);
    return () => workspace.unread.view(null);
  }, [embedded, viewedSessionId, workspace.unread]);

  return {
    projectId, activeId, mainView, embedded, sideParentSessionId,
    sessionsOptions, sessions, sessionsLoaded, setSessions, reseedSession, delegates,
    onActiveSessionChangeRef, projectVisitRef, scopeRef,
    state, dispatch, historyQuery, historyLoading: !!activeId && historyQuery.isPending,
    openSession, allMessages, activeLeafId, messages, prompts, selectBranch, queueItems, queued,
    unreadSteers: steers.filter(({ id, text }) =>
      !messages.some(({ parts }) => parts.some((part) => part.id.startsWith(`steer-${id}-`) && part.text === text))),
    serverBusy, busy, paused: !busy && Boolean(openSession?.paused),
  };
}
