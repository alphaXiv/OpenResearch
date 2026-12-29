import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { m } from "@/paraglide/messages.js";
import { mutSetChatConfiguration, mutPatchChatSession } from "@/mutations/chat";
import type { ComposerSettings } from "@/utils/chat/composerStash";
import type { ActiveChat } from "./useActiveChat";
import type { AgentSelectionState } from "./useAgentSelection";
import { useOnChatChange } from "./useOnChatChange";
import { useWorkspace } from "./useWorkspace";

export type PlanMode = ReturnType<typeof usePlanMode>;

export function usePlanMode({ chat, agent, setSettingsError, setRecoveryOverrides }: {
  chat: ActiveChat;
  agent: AgentSelectionState;
  setSettingsError: (error: string | null) => void;
  setRecoveryOverrides: Dispatch<SetStateAction<ComposerSettings>>;
}) {
  const workspace = useWorkspace();
  const { activeId, openSession, state, queued } = chat;
  const { composerSelection, acpMode, planActivation, pickedPlanMode, pick, setPermissionMode } = agent;
  const planMutationSeq = useRef(0);
  const [planModeOverride, setPlanModeOverride] = useState<boolean | null>(null);
  const planModeOverrideRef = useRef<boolean | null>(null);
  const queuedPlanOverrideSeen = useRef(false);
  const planActive = acpMode ? acpMode.currentValue === "plan" : composerSelection?.harness === "claude-code"
    ? composerSelection.permissionMode === "plan"
    : planActivation === "command"
      ? planModeOverride ?? pickedPlanMode ?? openSession?.planMode ?? false
      : false;
  useEffect(() => {
    if (planModeOverride === null || openSession?.planMode !== planModeOverride) return;
    planModeOverrideRef.current = null;
    setPlanModeOverride(null);
  }, [openSession?.planMode, planModeOverride]);

  async function setIndependentPlanMode(planMode: boolean) {
    if (!openSession) {
      pick({ planMode });
      return;
    }
    if (acpMode) {
      const next = planMode ? "plan" : acpMode.choices.find((choice) => choice.id !== "plan")?.id;
      if (!next) throw new Error(m.chat_toggle_plan_failed());
      await mutSetChatConfiguration.runAsHeadlessPromise(workspace, openSession, acpMode.id, next, {});
      return;
    }
    setRecoveryOverrides((current) => ({ ...current, planMode }));
    planModeOverrideRef.current = planMode;
    setPlanModeOverride(planMode);
    const mutation = ++planMutationSeq.current;
    setSettingsError(null);
    try {
      await mutPatchChatSession.runAsHeadlessPromise(workspace, openSession, { planMode }, {});
      if (planMutationSeq.current === mutation) {
        planModeOverrideRef.current = null;
        setPlanModeOverride(null);
        setSettingsError(null);
      }
    } catch (error) {
      if (planMutationSeq.current === mutation) {
        planModeOverrideRef.current = null;
        setPlanModeOverride(null);
      }
      throw error;
    }
  }

  async function exitPlanMode() {
    if (composerSelection?.harness === "claude-code") {
      setPermissionMode("auto");
      return;
    }
    try {
      await setIndependentPlanMode(false);
    } catch {
      setSettingsError(m.chat_exit_plan_failed());
    }
  }

  async function togglePlanMode() {
    const nextPlanMode = !planActive;
    try {
      if (composerSelection?.harness === "claude-code") {
        setPermissionMode(nextPlanMode ? "plan" : "auto");
      } else if (planActivation === "command") {
        await setIndependentPlanMode(nextPlanMode);
      } else {
        throw new Error(m.chat_selected_harness_unavailable());
      }
    } catch {
      setSettingsError(m.chat_toggle_plan_failed());
    }
  }

  useEffect(() => {
    const queuedMode = queued.reduce<boolean | undefined>(
      (mode, item) => item.planMode ?? mode,
      undefined,
    );
    if (queuedMode !== undefined) {
      queuedPlanOverrideSeen.current = true;
      planModeOverrideRef.current = queuedMode;
      setPlanModeOverride(queuedMode);
    } else if (queuedPlanOverrideSeen.current) {
      queuedPlanOverrideSeen.current = false;
      planModeOverrideRef.current = null;
      setPlanModeOverride(null);
    }
  }, [queued]);
  const queuedBySessionRef = useRef(state.queuedBySession);
  queuedBySessionRef.current = state.queuedBySession;
  useOnChatChange(activeId, () => {
    planMutationSeq.current += 1;
    const queuedMode = (activeId ? queuedBySessionRef.current[activeId] ?? [] : []).reduce<
      boolean | undefined
    >((mode, item) => item.planMode ?? mode, undefined);
    queuedPlanOverrideSeen.current = queuedMode !== undefined;
    planModeOverrideRef.current = queuedMode ?? null;
    setPlanModeOverride(queuedMode ?? null);
  });

  return { planActive, planModeOverride, setPlanModeOverride, planModeOverrideRef, planMutationSeq, setIndependentPlanMode, exitPlanMode, togglePlanMode };
}
