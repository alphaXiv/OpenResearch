import type { ChatSession } from "@/api/api";
import { RejectedResponseError, UnconfirmedSendError } from "@/api/apiErrors";
import type { TaskRoute } from "@/hooks/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutDeleteChatSession, mutPatchChatSession } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { LOCAL_PREFIX } from "@/queries/chatState";
import { EMPTY_COMPOSER_STASH } from "@/utils/chat/composerStash";
import { errorText } from "@/utils/errorText";
import { autoDir, ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";

export function useSideChats({ currentRef }: TaskRoute, focusSide: (sessionId: string | null) => void) {
  const workspace = useWorkspace();
  const {
    call,
    api: { awaitChatSubmission, sendChatMessage },
    queries: { listChatSessionsQuery, loadChatMessages, refreshChatMessages },
    chat: { dispatchChat },
    composers, workspaceScope, isCurrentScope, deletedSessionIds, setScopedQueryData,
  } = workspace;
  const renameSideChat = (session: ChatSession, title: string) => {
    mutPatchChatSession.run(workspace, session, { title });
  };
  const deleteSideChat = (session: ChatSession) => {
    workspace.dialogs.showConfirmDialog({
      title: m.side_chat_delete(),
      description: m.side_chat_delete_confirm({ title: autoDir(session.title?.trim() || m.side_chat_untitled()) }),
      confirmLabel: m.chat_delete_forever(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => mutDeleteChatSession.run(workspace, session),
    });
  };

  const startSideChat = async (parentSessionId: string, question: string) => {
    if (!question.trim()) {
      focusSide(null);
      return;
    }
    const scope = workspaceScope();
    const clientTurnId = `ct_${crypto.randomUUID()}`;
    composers.begin({
      id: clientTurnId,
      key: parentSessionId,
      sessionId: null,
      stash: { ...EMPTY_COMPOSER_STASH, draft: `/side ${question}` },
    }, { ...composers.stashOf(parentSessionId), draft: "" });
    let session;
    try {
      session = await call("chats.openSide", { id: parentSessionId }, {}).then((r) => r.session);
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
    if (currentRef.current.activeSessionId === parentSessionId) focusSide(sessionId);

    const messageId = `${LOCAL_PREFIX}${clientTurnId}`;
    try {
      await loadChatMessages(sessionId);
      if (!active()) return;
      dispatchChat(projectId, {
        type: "optimisticUser", sessionId, id: messageId, text: question, attachments: [], annotations: [],
      });
      const response = await sendChatMessage(sessionId, question, clientTurnId);
      composers.settle(clientTurnId);
      if (!active()) return;
      const refresh = "turn" in response && (response.turn.queued || response.turn.existing);
      dispatchChat(projectId, { type: refresh ? "removeLocal" : "confirmLocal", sessionId, messageId });
      if (refresh) await refreshChatMessages(sessionId).catch(() => {});
    } catch (error) {
      if (!active()) return;
      const unconfirmed = error instanceof UnconfirmedSendError;
      const accepted = unconfirmed && await awaitChatSubmission(sessionId, clientTurnId, active);
      if (accepted === undefined) return;
      if (accepted) {
        composers.settle(clientTurnId);
        dispatchChat(projectId, { type: "confirmLocal", sessionId, messageId });
        await refreshChatMessages(sessionId).catch(() => {});
        if (!active()) return;
      }
      dispatchChat(projectId, { type: "removeLocal", sessionId, messageId });
      if (accepted) return;

      if (composers.fail(clientTurnId, unconfirmed ? "unconfirmed" : "refused", ltr(errorText(error)))) {
        dispatchChat(projectId, { type: "localError", sessionId, text: m.chat_message_not_sent({ error: ltr(errorText(error)) }) });
      }
    }
  };

  return { startSideChat, renameSideChat, deleteSideChat };
}
