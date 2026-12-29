import { useState } from "react";
import { m } from "@/paraglide/messages.js";
import { mutStopResearch, mutResumeChat, mutInterruptChat } from "@/mutations/chat";
import { autoDir, ltr } from "@/utils/i18n";
import type { ActiveChat } from "./useActiveChat";
import type { AgentSelectionState } from "./useAgentSelection";
import type { PlanMode } from "./usePlanMode";
import { useWorkspace } from "./useWorkspace";

export type TurnControls = ReturnType<typeof useTurnControls>;

export function useTurnControls({ chat, agent, plan, confirmStop, reseedSession, setSettingsError }: {
  chat: ActiveChat;
  agent: AgentSelectionState;
  plan: PlanMode;
  confirmStop: boolean;
  reseedSession: (sessionId: string) => Promise<void>;
  setSettingsError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const { composers, dialogs: { showConfirmDialog } } = workspace;
  const { activeId, openSession, busy, serverBusy } = chat;
  const { composerSelection, pendingAgent, planActivation } = agent;
  const { planModeOverride } = plan;
  const [resumingSessionId, setResumingSessionId] = useState<string | null>(null);
  const resuming = resumingSessionId !== null && resumingSessionId === activeId;

  function stop() {
    if (!activeId) return;
    const { cancelled, allIdle } = composers.cancelPendingSends(activeId);
    if (cancelled && (allIdle || !serverBusy)) return;
    mutInterruptChat.runWithOptions(workspace, activeId, {
      onError: (error) => setSettingsError(m.chat_stop_failed({ error: ltr(error instanceof Error ? error.message : String(error)) })),
    });
  }

  function confirmThenStop() {
    const name = openSession?.title?.trim() || "agent";
    showConfirmDialog({
      title: m.swarm_member_stop_confirm_title({ name: autoDir(name) }),
      description: m.swarm_member_stop_confirm_description(),
      confirmLabel: m.swarm_member_stop_confirm_action(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => stop(),
    });
  }

  function stopTurnOrResearch() {
    if (!busy) {
      if (activeId) mutStopResearch.run(workspace, activeId);
      return;
    }
    if (!confirmStop) {
      stop();
      return;
    }
    confirmThenStop();
  }

  async function resume() {
    if (!activeId || resuming) return;
    const sessionId = activeId;
    setSettingsError(null);
    setResumingSessionId(sessionId);
    try {
      const turnOpts = composerSelection && !pendingAgent ? {
        model: composerSelection.model,
        serviceTier: composerSelection.serviceTier,
        permissionMode: composerSelection.permissionMode,
        planMode: planActivation === "command" ? (planModeOverride ?? openSession?.planMode) : undefined,
        reasoningLevel: composerSelection.reasoningLevel,
      } : {};
      const response = await mutResumeChat.runAsHeadlessPromise(workspace, sessionId, turnOpts, {});
      if (response.turn?.existing) await reseedSession(sessionId);
    } catch (error) {
      setSettingsError(m.chat_resume_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }));
    } finally {
      setResumingSessionId((current) => current === sessionId ? null : current);
    }
  }

  return { stop, confirmThenStop, stopTurnOrResearch, resume, resuming };
}
