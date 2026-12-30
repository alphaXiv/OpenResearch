import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { SwarmDetail, SwarmMember } from "@/api/api";
import type { FocusedMessage } from "@/components/chat/Transcript";
import type { SwarmPostJumpTarget } from "@/components/swarm/SwarmBoardContext";
import type { SwarmLaunchRequest } from "@/components/swarm/SwarmProposalDock";
import { SWARM_BOARD_TAB, type RightPaneTabs } from "@/hooks/useRightPaneTabs";
import { useStableCallback } from "@/hooks/useStableCallback";
import type { TaskRoute } from "@/hooks/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { findSwarmPostInTranscript } from "@/utils/chat/findSwarmPostInTranscript";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";

export type Swarms = ReturnType<typeof useSwarms>;

export function useTaskSwarm({ projectId, activeSessionId, sessionsQuery }: TaskRoute) {
  const { getSessionSwarmQuery, listProjectSwarmsQuery } = useWorkspace().queries;
  const projectSwarmsQuery = useQuery(listProjectSwarmsQuery(projectId));
  const routeSwarmId = sessionsQuery.data?.find((session) => session.id === activeSessionId)?.swarmId;
  const swarm = activeSessionId
    ? (projectSwarmsQuery.data?.find((item) => item.sessionId === activeSessionId || item.companionSessionId === activeSessionId || item.id === routeSwarmId) ?? null)
    : null;
  const swarmQuery = useQuery({ ...getSessionSwarmQuery(swarm?.sessionId ?? ""), enabled: Boolean(swarm) });
  const detail = swarm ? (swarmQuery.data ?? null) : null;
  const [pending, setPending] = useState<{ detail: SwarmDetail; sourceSessionId: string | null } | null>(null);
  return {
    swarm,
    detail,
    loading: Boolean(activeSessionId) && (projectSwarmsQuery.isPending || sessionsQuery.isPending || Boolean(swarm && !swarm.companionSessionId)),
    pending,
    setPending,
    shown: pending?.detail ?? detail,
  };
}

export function useSwarms(
  { isTask, activeSessionId }: TaskRoute,
  taskSwarm: ReturnType<typeof useTaskSwarm>,
  { openSwarmTab, closeSwarmTab, setSwarmTabs, setPanelMax }: RightPaneTabs,
  { onActiveSessionChange, onFocusMessage, onFocusComposer }: {
    onActiveSessionChange: (sessionId: string | null, options?: { replace?: boolean; projectId?: string }) => void;
    onFocusMessage: (message: FocusedMessage) => void;
    onFocusComposer: () => void;
  },
) {
  const { swarm, detail, shown, setPending } = taskSwarm;
  const {
    api: { controlSwarmCheckin, createSwarm },
    queries: { getChatMessagesQuery, getSessionSwarmQuery, listChatSessionsQuery, listProjectSwarmsQuery },
    queryClient, workspaceScope, isCurrentScope,
  } = useWorkspace();
  const [focusedPost, setFocusedPost] = useState<{ postId: number; nonce: number } | null>(null);
  const focusNonceRef = useRef(0);
  const nextFocusNonce = () => {
    focusNonceRef.current = Math.max(Date.now(), focusNonceRef.current + 1);
    return focusNonceRef.current;
  };

  const shownId = shown?.swarm.id ?? null;
  const [questionsState, setQuestionsState] = useState<{ swarmId: string; hidden: boolean; focusId: string | null; focusNonce: number } | null>(null);
  const questions = questionsState?.swarmId === shownId ? questionsState : null;
  const setQuestionsHidden = (hidden: boolean) => {
    if (shownId) setQuestionsState(questions ? { ...questions, hidden } : { swarmId: shownId, hidden, focusId: null, focusNonce: 0 });
  };
  const focusQuestion = (focusId: string) => {
    if (shownId) setQuestionsState((prev) => ({ swarmId: shownId, hidden: false, focusId, focusNonce: (prev?.focusNonce ?? 0) + 1 }));
  };

  const jumpToPost = useStableCallback((swarmId: string, postId: number) => {
    setPanelMax(false);
    openSwarmTab(swarmId);
    setFocusedPost({ postId, nonce: nextFocusNonce() });
  });
  const focusPostInSession = async (sessionId: string, target: SwarmPostJumpTarget) => {
    try {
      const transcript = await queryClient.query(getChatMessagesQuery(sessionId));
      const match = findSwarmPostInTranscript(transcript.messages, target);
      if (match) onFocusMessage({ sessionId, ...match, nonce: nextFocusNonce() });
    } catch {
    }
  };
  const openMember = useStableCallback((member: SwarmMember, target?: SwarmPostJumpTarget) => {
    openSwarmTab(member.swarmId, member);
    if (target) void focusPostInSession(member.sessionId, target);
  });
  const focusDirectorPost = (target?: SwarmPostJumpTarget) => {
    const directorSessionId = detail?.swarm.companionSessionId;
    if (target && directorSessionId) void focusPostInSession(directorSessionId, target);
    else onFocusComposer();
  };

  useEffect(() => {
    if (!swarm || swarm.companionSessionId) return;
    const scope = workspaceScope();
    controlSwarmCheckin(swarm.id, "ensure").then(
      () => { if (isCurrentScope(scope)) void queryClient.invalidateQueries({ queryKey: listProjectSwarmsQuery(swarm.projectId).queryKey }); },
      (error: unknown) => showAlert(ltr(errorText(error)), "error"),
    );
  }, [swarm, controlSwarmCheckin, isCurrentScope, listProjectSwarmsQuery, queryClient, workspaceScope]);

  useEffect(() => {
    if (!isTask || !swarm?.companionSessionId || activeSessionId === swarm.companionSessionId) return;
    const member = detail?.members.find((item) => item.sessionId === activeSessionId);
    if (activeSessionId !== swarm.sessionId && !member) return;
    onActiveSessionChange(swarm.companionSessionId, { replace: true });
    if (member) openMember(member);
  }, [isTask, swarm, activeSessionId, detail, onActiveSessionChange, openMember]);

  const openStarted = useStableCallback((started: SwarmDetail) => {
    const scope = workspaceScope();
    const { swarm: created } = started;
    queryClient.setQueryData(getSessionSwarmQuery(created.sessionId).queryKey, started);
    queryClient.setQueryData(listProjectSwarmsQuery(created.projectId).queryKey, (prev) => [created, ...(prev ?? []).filter((item) => item.id !== created.id)]);
    void queryClient.invalidateQueries({ queryKey: listChatSessionsQuery(created.projectId).queryKey });
    openSwarmTab(created.id);
    if (!isCurrentScope(scope) || created.companionSessionId === activeSessionId) return;
    onActiveSessionChange(created.companionSessionId ?? created.sessionId, { projectId: created.projectId });
  });
  const launch = useStableCallback(({ projectId, sourceSessionId, title, goal, config, optimistic, onCreated }: SwarmLaunchRequest) => {
    const scope = workspaceScope();
    const pendingId = optimistic.swarm.id;
    setPending({ detail: optimistic, sourceSessionId });
    openSwarmTab(pendingId);
    void createSwarm(projectId, { ...(sourceSessionId ? { sourceSessionId } : {}), title, goal, config }).then((created) => {
      onCreated?.(created);
      if (!isCurrentScope(scope)) return;
      openStarted(created);
      setSwarmTabs((prev) => prev.filter((tab) => tab.swarmId !== pendingId));
      setPending(null);
    }).catch((err: unknown) => {
      if (!isCurrentScope(scope)) return;
      setPending(null);
      closeSwarmTab(pendingId, SWARM_BOARD_TAB);
      showAlert(ltr(errorText(err)), "error");
    });
  });

  return { ...taskSwarm, focusedPost, questions, setQuestionsHidden, focusQuestion, jumpToPost, openMember, focusDirectorPost, openStarted, launch };
}
