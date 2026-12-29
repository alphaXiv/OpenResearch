import { useCallback, useEffect, useState } from "react";
import { RejectedResponseError, UnconfirmedSendError, type ChatSession } from "@/api/api";
import type { PaneNavigation } from "@/hooks/usePaneNavigation";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutPatchChatSession, mutDeleteChatSession } from "@/mutations/chat";
import { LOCAL_PREFIX } from "@/queries/chatState";
import { EMPTY_COMPOSER_STASH } from "@/utils/chat/composerStash";
import { errorText } from "@/utils/errorText";
import { autoDir, ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";
import type { SideChatViewDef } from "@/utils/workspaceTabs";

export function useSideChats({ projectId, activeSessionId, sessions, navigationRef, tabs, openSideTab, closeContentTab, onActiveSessionChange }: {
  projectId: string;
  activeSessionId: string | null;
  sessions: ChatSession[] | undefined;
  navigationRef: PaneNavigation["navigationRef"];
  tabs: RightPaneTabs;
  openSideTab: (sessionId: string | null) => void;
  closeContentTab: (tab: SideChatViewDef) => void;
  onActiveSessionChange: (sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => void;
}) {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const { openSideChat, sendChatMessage } = workspace.api;
  const { listChatSessionsQuery, loadChatMessages, refreshChatMessages } = workspace.queries;
  const { setScopedQueryData, queryClient, workspaceScope, isCurrentScope, deletedSessionIds } = workspace;
  const { sideTabs, setSideTabs, forgetRightTab } = tabs;
  const [sideComposerFocusNonce, setSideComposerFocusNonce] = useState(0);
  const focusSideTab = useCallback((sessionId: string | null) => {
    setSideComposerFocusNonce((nonce) => nonce + 1);
    openSideTab(sessionId);
  }, [openSideTab]);

  useEffect(() => {
    const live = sessions;
    if (!live) return;
    for (const tab of sideTabs) if (tab.sessionId !== null && !live.some((session) => session.id === tab.sessionId)) closeContentTab(tab);
  }, [sessions, sideTabs, closeContentTab]);

  const renameSideChat = useCallback((session: ChatSession, title: string) => {
    mutPatchChatSession.run(workspace, session, { title });
  }, [workspace]);
  const deleteSideChat = useCallback((session: ChatSession) => {
    showConfirmDialog({
      title: m.side_chat_delete(),
      description: m.side_chat_delete_confirm({ title: autoDir(session.title?.trim() || m.side_chat_untitled()) }),
      confirmLabel: m.chat_delete_forever(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => mutDeleteChatSession.run(workspace, session),
    });
  }, [showConfirmDialog, workspace]);

  const startSideChat = useCallback(async (parentSessionId: string, question: string) => {
    if (!question.trim()) {
      focusSideTab(null);
      return;
    }
    const scope = workspaceScope();
    const { composers } = workspace;
    const clientTurnId = `ct_${crypto.randomUUID()}`;
    composers.begin({
      id: clientTurnId,
      key: parentSessionId,
      sessionId: null,
      stash: { ...EMPTY_COMPOSER_STASH, draft: `/side ${question}` },
    }, { ...composers.stashOf(parentSessionId), draft: "" });
    let session;
    try {
      session = await openSideChat(parentSessionId);
    } catch (error) {
      const returned = composers.fail(clientTurnId, error instanceof RejectedResponseError ? "refused" : "unconfirmed", ltr(errorText(error)));
      if (returned) showAlert(m.side_chat_open_failed({ error: ltr(errorText(error)) }), "error");
      return;
    }
    const { id: sessionId, projectId } = session;
    const active = () => isCurrentScope(scope) && !deletedSessionIds.has(sessionId) && !deletedSessionIds.has(parentSessionId);
    if (!active()) return;
    composers.update(clientTurnId, {
      key: `side:${sessionId}`,
      sessionId,
      stash: { ...EMPTY_COMPOSER_STASH, draft: question },
    });
    setScopedQueryData(listChatSessionsQuery(projectId).queryKey, (current) =>
      current && [session, ...current.filter((row) => row.id !== sessionId)]);
    if (navigationRef.current.activeSessionId === parentSessionId) focusSideTab(sessionId);

    const messageId = `${LOCAL_PREFIX}${clientTurnId}`;
    try {
      await loadChatMessages(sessionId);
      if (!active()) return;
      workspace.chat.dispatchChat(projectId, {
        type: "optimisticUser", sessionId, id: messageId, text: question, attachments: [], annotations: [],
      });
      const response = await sendChatMessage(sessionId, question, clientTurnId);
      composers.settle(clientTurnId);
      if (!active()) return;
      const refresh = "turn" in response && (response.turn.queued || response.turn.existing);
      workspace.chat.dispatchChat(projectId, { type: refresh ? "removeLocal" : "confirmLocal", sessionId, messageId });
      if (refresh) await refreshChatMessages(sessionId).catch(() => {});
    } catch (error) {
      if (!active()) return;
      const unconfirmed = error instanceof UnconfirmedSendError;
      const accepted = unconfirmed && await workspace.api.awaitChatSubmission(sessionId, clientTurnId, active);
      if (accepted === undefined) return;
      if (accepted) {
        composers.settle(clientTurnId);
        workspace.chat.dispatchChat(projectId, { type: "confirmLocal", sessionId, messageId });
        await refreshChatMessages(sessionId).catch(() => {});
        if (!active()) return;
      }
      workspace.chat.dispatchChat(projectId, { type: "removeLocal", sessionId, messageId });
      if (accepted) return;

      if (composers.fail(clientTurnId, unconfirmed ? "unconfirmed" : "refused", ltr(errorText(error)))) {
        workspace.chat.dispatchChat(projectId, { type: "localError", sessionId, text: m.chat_message_not_sent({ error: ltr(errorText(error)) }) });
      }
    }
  }, [focusSideTab, navigationRef, workspaceScope, openSideChat, isCurrentScope, deletedSessionIds, setScopedQueryData, listChatSessionsQuery, loadChatMessages, sendChatMessage, workspace, refreshChatMessages]);

  const changeSideSession = (sideTab: SideChatViewDef, sessionId: string | null, options?: Parameters<typeof onActiveSessionChange>[1]) => {
    if (sideTab.sessionId === null && sessionId !== null) {
      const session = queryClient.getQueryData(listChatSessionsQuery(projectId).queryKey)
        ?.find((row) => row.id === sessionId);
      if (session?.sideParentSessionId !== activeSessionId) {
        onActiveSessionChange(sessionId, options);
        return;
      }
      const navigation = navigationRef.current;
      if (navigation.activeSessionId !== activeSessionId || navigation.pane?.kind !== "side" || navigation.pane.sessionId !== null) return;
      setSideTabs((current) => current.filter((tab) => tab.sessionId !== null));
      forgetRightTab(sideTab, false);
      openSideTab(sessionId);
      return;
    }
    const deleted = !queryClient.getQueryData(listChatSessionsQuery(projectId).queryKey)
      ?.some((session) => session.id === sideTab.sessionId);
    if (sessionId === null && deleted) closeContentTab(sideTab);
    else onActiveSessionChange(sessionId, options);
  };

  return { sideComposerFocusNonce, setSideComposerFocusNonce, focusSideTab, renameSideChat, deleteSideChat, startSideChat, changeSideSession };
}
