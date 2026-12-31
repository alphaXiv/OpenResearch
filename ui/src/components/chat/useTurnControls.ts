import { useCallback, useRef, useState } from "react";
import type { AgentChoice } from "./useAgentSelection";
import type { Chat } from "./useChat";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutForkChatTurn, mutInterruptChat, mutRecoverChatTurn, mutResumeChat } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { recoveryTurnOptions } from "@/utils/chat/chatRecovery";
import { errorText } from "@/utils/errorText";
import { autoDir, ltr } from "@/utils/i18n";

export type TurnControls = ReturnType<typeof useTurnControls>;

export function useTurnControls({
  chat: { projectId, activeId, openSession, busy, serverBusy, dispatch, reseedSession },
  agent: { composerSelection, activeHarness, pendingAgent, planActivation, recoveryOverrides, retryAcpPicks, resetRecoveryOverrides },
  setSettingsError, planOverride, pinToBottom,
}: {
  chat: Chat;
  agent: AgentChoice;
  setSettingsError: (error: string | null) => void;
  planOverride: boolean | null;
  pinToBottom: () => void;
}) {
  const workspace = useWorkspace();
  const [resumingSessionId, setResumingSessionId] = useState<string | null>(null);
  const resuming = resumingSessionId !== null && resumingSessionId === activeId;
  const [recoveringTurnId, setRecoveringTurnId] = useState<string | null>(null);
  const recoveringTurnRef = useRef(false);

  function stop() {
    if (!activeId) return;
    const { cancelled, allIdle } = workspace.composers.cancelPendingSends(activeId);
    if (cancelled && (allIdle || !serverBusy)) return;
    mutInterruptChat.runWithOptions(workspace, activeId, {
      onError: (error) => setSettingsError(m.chat_stop_failed({ error: ltr(errorText(error)) })),
    });
  }

  function confirmStop() {
    workspace.dialogs.showConfirmDialog({
      title: m.swarm_member_stop_confirm_title({ name: autoDir(openSession?.title?.trim() || "agent") }),
      description: m.swarm_member_stop_confirm_description(),
      confirmLabel: m.swarm_member_stop_confirm_action(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => stop(),
    });
  }

  async function resume() {
    if (!activeId || resuming) return;
    setSettingsError(null);
    setResumingSessionId(activeId);
    try {
      const turnOpts = composerSelection && !pendingAgent ? {
        model: composerSelection.model,
        serviceTier: composerSelection.serviceTier,
        permissionMode: composerSelection.permissionMode,
        planMode: planActivation === "command" ? (planOverride ?? openSession?.planMode) : undefined,
        reasoningLevel: composerSelection.reasoningLevel,
      } : {};
      const response = await mutResumeChat.runAsHeadlessPromise(workspace, activeId, turnOpts, {});
      if (response.turn?.existing) await reseedSession(activeId);
    } catch (error) {
      setSettingsError(m.chat_resume_failed({ error: ltr(errorText(error)) }));
    } finally {
      setResumingSessionId((current) => current === activeId ? null : current);
    }
  }

  const recoverTurn = useCallback((turnId: string, action: "retry" | "continue") => {
    if (!activeId || recoveringTurnRef.current) return;
    recoveringTurnRef.current = true;
    setSettingsError(null);
    setRecoveringTurnId(turnId);
    const picked = action === "retry" ? retryAcpPicks : undefined;
    const options = recoveryTurnOptions({
      ...recoveryOverrides,
      model: picked?.model !== undefined ? picked.model : recoveryOverrides.model,
      reasoningLevel: picked?.reasoningLevel !== undefined ? picked.reasoningLevel : recoveryOverrides.reasoningLevel,
    });
    void mutRecoverChatTurn.runAsHeadlessPromise(workspace, activeId, turnId, action, options, {})
      .then(async (response) => {
        if (response.turn.existing) await reseedSession(activeId);
        resetRecoveryOverrides();
      })
      .catch((error: unknown) => setSettingsError(m.chat_recover_failed({ error: ltr(errorText(error)) })))
      .finally(() => {
        recoveringTurnRef.current = false;
        setRecoveringTurnId(null);
      });
  }, [workspace, activeId, recoveryOverrides, retryAcpPicks, reseedSession, resetRecoveryOverrides, setSettingsError]);

  const agentReady = activeHarness?.agentReady;
  const forkTurn = useCallback((messageId: string, text: string) => {
    if (!activeId || busy || !agentReady) return;
    pinToBottom();
    mutForkChatTurn.runWithOptions(workspace, { id: activeId, projectId }, messageId, text, {
      onError: (error) => dispatch({ type: "localError", sessionId: activeId, text: m.chat_resend_failed({ error: ltr(errorText(error)) }) }),
    });
  }, [workspace, activeId, projectId, busy, agentReady, pinToBottom, dispatch]);

  return { stop, confirmStop, resume, resuming, recoverTurn, recoveringTurnId, forkTurn };
}
