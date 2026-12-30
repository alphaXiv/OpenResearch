import { useCallback, useEffect, useRef, useState } from "react";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutPatchChatSession, mutSetChatConfiguration } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { effectiveCommandPlanMode } from "@/utils/chat/composerCommands";

export type PlanMode = ReturnType<typeof usePlanMode>;

const queuedPlanMode = (queue: { planMode?: boolean | null }[]) =>
  queue.reduce<boolean | undefined>((mode, item) => item.planMode ?? mode, undefined);

export function usePlanMode(
  { activeId, openSession, queued, state: { queuedBySession } }: Chat,
  { setSettingsError }: Composer,
  { composerSelection, acpMode, planActivation, pickedPlanMode, pick, setPermissionMode, setRecoveryOverrides }: AgentChoice,
) {
  const workspace = useWorkspace();
  const planMutationSeq = useRef(0);
  const [planOverride, setPlanOverrideState] = useState<boolean | null>(null);
  const planOverrideRef = useRef<boolean | null>(null);
  const setPlanOverride = useCallback((mode: boolean | null) => {
    planOverrideRef.current = mode;
    setPlanOverrideState(mode);
  }, []);
  const queuedPlanOverrideSeen = useRef(false);
  const usesPermissionMode = composerSelection?.harness === "claude-code";
  const planActive = acpMode ? acpMode.currentValue === "plan"
    : usesPermissionMode ? composerSelection.permissionMode === "plan"
    : planActivation === "command" && (planOverride ?? pickedPlanMode ?? openSession?.planMode ?? false);
  useEffect(() => {
    if (planOverride === null || openSession?.planMode !== planOverride) return;
    setPlanOverride(null);
  }, [openSession?.planMode, planOverride, setPlanOverride]);
  useEffect(() => {
    const queuedMode = queuedPlanMode(queued);
    if (queuedMode !== undefined) {
      queuedPlanOverrideSeen.current = true;
      setPlanOverride(queuedMode);
    } else if (queuedPlanOverrideSeen.current) {
      queuedPlanOverrideSeen.current = false;
      setPlanOverride(null);
    }
  }, [queued, setPlanOverride]);
  const overridesSession = useRef<string | null | undefined>(undefined);
  const queuedBySessionRef = useRef(queuedBySession);
  queuedBySessionRef.current = queuedBySession;
  useEffect(() => {
    if (overridesSession.current === activeId) return;
    overridesSession.current = activeId;
    planMutationSeq.current += 1;
    const queuedMode = queuedPlanMode(activeId ? queuedBySessionRef.current[activeId] ?? [] : []);
    queuedPlanOverrideSeen.current = queuedMode !== undefined;
    setPlanOverride(queuedMode ?? null);
  }, [activeId, setPlanOverride]);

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
    setPlanOverride(planMode);
    const mutation = ++planMutationSeq.current;
    setSettingsError(null);
    try {
      await mutPatchChatSession.runAsHeadlessPromise(workspace, openSession, { planMode }, {});
      if (planMutationSeq.current === mutation) setSettingsError(null);
    } finally {
      if (planMutationSeq.current === mutation) setPlanOverride(null);
    }
  }

  async function exitPlanMode() {
    if (usesPermissionMode) {
      setPermissionMode("auto");
      return;
    }
    try {
      await setIndependentPlanMode(false);
    } catch {
      setSettingsError(m.chat_exit_plan_failed());
    }
  }

  async function togglePlanMode(canReport = () => true) {
    try {
      if (usesPermissionMode) setPermissionMode(planActive ? "auto" : "plan");
      else if (planActivation === "command") await setIndependentPlanMode(!planActive);
      else throw new Error(m.chat_selected_harness_unavailable());
      return true;
    } catch {
      if (canReport()) setSettingsError(m.chat_toggle_plan_failed());
      return false;
    }
  }

  function showRequestedPlan() {
    const mutation = ++planMutationSeq.current;
    const previous = planOverrideRef.current;
    setPlanOverride(true);
    return () => {
      if (planMutationSeq.current === mutation) setPlanOverride(previous);
    };
  }

  const planModeForTurn = (requested = false) =>
    effectiveCommandPlanMode(acpMode ? undefined : planActivation, requested || pickedPlanMode, planOverrideRef.current);

  return { planActive, planOverride, planModeForTurn, setIndependentPlanMode, exitPlanMode, togglePlanMode, showRequestedPlan };
}
