import { useCallback, useRef, useState } from "react";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import type { PlanMode } from "@/hooks/usePlanMode";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutForkChatTurn, mutInterruptChat, mutRecoverChatTurn, mutResumeChat, mutSelectChatBranch } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { recoveryTurnOptions } from "@/utils/chat/chatRecovery";
import { errorText } from "@/utils/errorText";
import { autoDir, ltr } from "@/utils/i18n";

export type TurnControls = ReturnType<typeof useTurnControls>;

export function useTurnControls(
  { projectId, activeId, openSession, busy, serverBusy, dispatch, reseedSession }: Chat,
  { setSettingsError }: Composer,
  { composerSelection, activeHarness, pendingAgent, planActivation, recoveryOverrides, resetRecoveryOverrides }: AgentChoice,
  { planOverride }: PlanMode,
  pinToBottom: () => void,
) {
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
    void mutRecoverChatTurn.runAsHeadlessPromise(workspace, activeId, turnId, action, recoveryTurnOptions(recoveryOverrides), {})
      .then(async (response) => {
        if (response.turn.existing) await reseedSession(activeId);
        resetRecoveryOverrides();
      })
      .catch((error: unknown) => setSettingsError(m.chat_recover_failed({ error: ltr(errorText(error)) })))
      .finally(() => {
        recoveringTurnRef.current = false;
        setRecoveringTurnId(null);
      });
  }, [workspace, activeId, recoveryOverrides, reseedSession, resetRecoveryOverrides, setSettingsError]);

  const agentReady = activeHarness?.agentReady;
  const forkTurn = useCallback((messageId: string, text: string) => {
    if (!activeId || busy || !agentReady) return;
    pinToBottom();
    mutForkChatTurn.runWithOptions(workspace, { id: activeId, projectId }, messageId, text, {
      onError: (error) => dispatch({ type: "localError", sessionId: activeId, text: m.chat_resend_failed({ error: ltr(errorText(error)) }) }),
    });
  }, [workspace, activeId, projectId, busy, agentReady, pinToBottom, dispatch]);

  const selectBranch = useCallback((leafId: string) => {
    if (!activeId || busy) return;
    mutSelectChatBranch.runWithOptions(workspace, activeId, leafId, {
      onError: (error) => dispatch({ type: "localError", sessionId: activeId, text: m.chat_switch_fork_failed({ error: ltr(errorText(error)) }) }),
    });
  }, [workspace, activeId, busy, dispatch]);

  return { stop, confirmStop, resume, resuming, recoverTurn, recoveringTurnId, forkTurn, selectBranch };
}
