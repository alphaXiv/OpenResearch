import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import type { SwarmDetail, SwarmMember } from "@/api/api";
import type { FocusedMessage } from "@/components/chat/Transcript";
import type { SwarmPostJumpTarget } from "@/components/swarm/SwarmBoardContext";
import type { SwarmLaunchRequest } from "@/components/swarm/SwarmProposalDock";
import type { PaneNavigation } from "@/hooks/usePaneNavigation";
import { SWARM_BOARD_TAB, type useSwarmTabs } from "@/hooks/useSwarmTabs";
import { useWorkspace } from "@/hooks/useWorkspace";
import { findSwarmPostInTranscript } from "@/utils/chat/findSwarmPostInTranscript";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";
import { sideChatPanelWidth } from "@/utils/panelLayout";
import { showAlert } from "@/utils/showAlert";

export function useSwarmActions({ swarm: swarmTabs, isTask, activeSessionId, navigationRef, setPanelMax, setPanelWidth, setRequestedFocus, onActiveSessionChange }: {
  swarm: ReturnType<typeof useSwarmTabs>;
  isTask: boolean;
  activeSessionId: string | null;
  navigationRef: PaneNavigation["navigationRef"];
  setPanelMax: (max: boolean) => void;
  setPanelWidth: Dispatch<SetStateAction<number>>;
  setRequestedFocus: (message: FocusedMessage) => void;
  onActiveSessionChange: (sessionId: string | null, options?: { replace?: boolean }) => void;
}) {
  const { createSwarm, controlSwarmCheckin } = useWorkspace().api;
  const { listChatSessionsQuery, getChatMessagesQuery, getSessionSwarmQuery, listProjectSwarmsQuery } = useWorkspace().queries;
  const { queryClient, workspaceScope, isCurrentScope } = useWorkspace();
  const { routeSwarm, activeSwarmDetail, setPendingSwarm, setSwarmTabs, setActiveSwarmTabKey } = swarmTabs;
  const [focusedSwarmPost, setFocusedSwarmPost] = useState<{ postId: number; nonce: number } | null>(null);
  const swarmFocusNonceRef = useRef(0);
  const nextSwarmFocusNonce = () => {
    const nonce = Math.max(Date.now(), swarmFocusNonceRef.current + 1);
    swarmFocusNonceRef.current = nonce;
    return nonce;
  };

  const openSwarmTab = useCallback((swarmId: string, member: SwarmMember | null = null) => {
    const key = member ? `swarm:member:${member.sessionId}` : SWARM_BOARD_TAB;
    const tab = { key, swarmId, member };

    setSwarmTabs((prev) => {
      const rest = prev.filter((item) => item.swarmId !== swarmId || item.key !== key);
      return member ? [...rest, tab] : [tab, ...rest];
    });
    setActiveSwarmTabKey(key);
    setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
  }, [setActiveSwarmTabKey, setPanelWidth, setSwarmTabs]);

  const closeSwarmTab = useCallback((swarmId: string, key: string) => {
    setSwarmTabs((prev) => prev.filter((tab) => tab.swarmId !== swarmId || tab.key !== key));

    const { activeSwarmTab, pane } = navigationRef.current;
    if (activeSwarmTab?.swarmId !== swarmId || activeSwarmTab.key !== key) return;
    setActiveSwarmTabKey(null);
    if (!pane) setPanelMax(false);
  }, [navigationRef, setActiveSwarmTabKey, setPanelMax, setSwarmTabs]);

  const jumpToSwarmBoardPost = useCallback((swarmId: string, postId: number) => {
    setPanelMax(false);
    openSwarmTab(swarmId);
    setFocusedSwarmPost({ postId, nonce: nextSwarmFocusNonce() });
  }, [openSwarmTab, setPanelMax]);

  const focusSwarmPostInSession = useCallback(
    async (sessionId: string, target: SwarmPostJumpTarget) => {
      try {
        const transcript = await queryClient.query(getChatMessagesQuery(sessionId));
        const match = findSwarmPostInTranscript(transcript.messages, target);
        if (!match) return;
        setRequestedFocus({ sessionId, messageId: match.messageId, partId: match.partId, nonce: nextSwarmFocusNonce() });
      } catch {
      }
    },
    [getChatMessagesQuery, queryClient, setRequestedFocus],
  );

  const openSwarmMember = useCallback((member: SwarmMember, target?: SwarmPostJumpTarget) => {
    openSwarmTab(member.swarmId, member);
    if (target) void focusSwarmPostInSession(member.sessionId, target);
  }, [focusSwarmPostInSession, openSwarmTab]);

  useEffect(() => {
    if (!routeSwarm || routeSwarm.companionSessionId) return;
    const scope = workspaceScope();
    controlSwarmCheckin(routeSwarm.id, "ensure").then(
      () => { if (isCurrentScope(scope)) void queryClient.invalidateQueries({ queryKey: listProjectSwarmsQuery(routeSwarm.projectId).queryKey }); },
      (error: unknown) => showAlert(ltr(errorText(error)), "error"),
    );
  }, [routeSwarm, controlSwarmCheckin, isCurrentScope, listProjectSwarmsQuery, queryClient, workspaceScope]);

  useEffect(() => {
    if (!isTask || !routeSwarm?.companionSessionId || activeSessionId === routeSwarm.companionSessionId) return;
    const member = activeSwarmDetail?.members.find((item) => item.sessionId === activeSessionId);
    if (activeSessionId !== routeSwarm.sessionId && !member) return;
    onActiveSessionChange(routeSwarm.companionSessionId, { replace: true });
    if (member) openSwarmMember(member);
  }, [isTask, routeSwarm, activeSessionId, activeSwarmDetail, onActiveSessionChange, openSwarmMember]);

  const openStartedSwarm = useCallback((detail: SwarmDetail) => {
    const scope = workspaceScope();
    const { swarm } = detail;
    queryClient.setQueryData(getSessionSwarmQuery(swarm.sessionId).queryKey, detail);
    queryClient.setQueryData(listProjectSwarmsQuery(swarm.projectId).queryKey, (prev) => [swarm, ...(prev ?? []).filter((item) => item.id !== swarm.id)]);
    void queryClient.invalidateQueries({ queryKey: listChatSessionsQuery(swarm.projectId).queryKey });
    openSwarmTab(swarm.id);
    if (!isCurrentScope(scope) || swarm.companionSessionId === activeSessionId) return;
    onActiveSessionChange(swarm.companionSessionId ?? swarm.sessionId);
  }, [activeSessionId, getSessionSwarmQuery, isCurrentScope, listChatSessionsQuery, listProjectSwarmsQuery, onActiveSessionChange, openSwarmTab, queryClient, workspaceScope]);

  const launchSwarm = useCallback((request: SwarmLaunchRequest) => {
    const scope = workspaceScope();
    const pendingId = request.optimistic.swarm.id;
    setPendingSwarm({ detail: request.optimistic, sourceSessionId: request.sourceSessionId });
    openSwarmTab(pendingId);
    void createSwarm(request.projectId, {
      ...(request.sourceSessionId ? { sourceSessionId: request.sourceSessionId } : {}),
      title: request.title,
      goal: request.goal,
      config: request.config,
    }).then((detail) => {
      request.onCreated?.(detail);
      if (!isCurrentScope(scope)) return;
      openStartedSwarm(detail);
      setSwarmTabs((prev) => prev.filter((tab) => tab.swarmId !== pendingId));
      setPendingSwarm(null);
    }).catch((err: unknown) => {
      if (!isCurrentScope(scope)) return;
      setPendingSwarm(null);
      closeSwarmTab(pendingId, SWARM_BOARD_TAB);
      showAlert(ltr(errorText(err)), "error");
    });
  }, [closeSwarmTab, createSwarm, isCurrentScope, openStartedSwarm, openSwarmTab, setPendingSwarm, setSwarmTabs, workspaceScope]);
  return { focusedSwarmPost, openSwarmTab, closeSwarmTab, jumpToSwarmBoardPost, focusSwarmPostInSession, openSwarmMember, openStartedSwarm, launchSwarm };
}
