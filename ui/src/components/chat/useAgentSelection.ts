import { useCallback, useEffect, useRef, useState } from "react";
import { useMutate } from "@clo/react-mutation";
import { useQuery } from "@tanstack/react-query";
import type { AgentSelection, Harness } from "@/api/api";
import type { Chat } from "./useChat";
import type { Composer } from "./useComposer";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutPatchChatSession, mutSetChatConfiguration } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { nativeOptions, sessionAcpHarness } from "@/utils/chat/acp";
import { isTurnStatusPart, isUsageLimitPart } from "@/utils/chat/chatRendering";
import type { ComposerSettings } from "@/utils/chat/composerStash";
import { defaultSelection, deriveComposerSelection, keepsUnlistedModel, sameAgent, selectionHarness, skipTurnedOffAgent } from "@/utils/chat/modelSelection";
import { latestTurnIndex } from "@/utils/chat/turns";

const EMPTY_HARNESSES: Harness[] = [];
const EMPTY_RECOVERY_OVERRIDES: ComposerSettings = {};

export type AgentChoice = ReturnType<typeof useAgentSelection>;

export function useAgentSelection(
  { activeId, sideParentSessionId, openSession, messages, queued, busy, scopeRef }: Chat,
  { stashKey, attempts, edit, composerRef, setSettingsError, settings }: Composer,
  { preferredAgent, onPreferredAgentChange }: {
    preferredAgent: AgentSelection | null;
    onPreferredAgentChange: (selection: AgentSelection) => Promise<void>;
  },
) {
  const workspace = useWorkspace();
  const { composers, queries: { getHarnessesQuery, getUsageQuery }, setScopedQueryData } = workspace;
  const agentSwitch = useMutate(mutPatchChatSession);
  const switchingAgent = agentSwitch.isOptimisticData;
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(getHarnessesQuery());
  const usage = useQuery(getUsageQuery()).data;
  const [selection, setSelection] = useState<AgentSelection | null>(preferredAgent);
  const [permissionOverride, setPermissionOverride] = useState<string | null>(null);
  const [recoveryOverrides, setRecoveryOverrides] = useState(EMPTY_RECOVERY_OVERRIDES);
  const resetRecoveryOverrides = useCallback(() => setRecoveryOverrides(EMPTY_RECOVERY_OVERRIDES), []);
  const [modelPickerRequest, setModelPickerRequest] = useState(0);
  const settingsMutationSeq = useRef(0);
  useEffect(() => setSelection(preferredAgent), [preferredAgent]);
  const preferredAgentRef = useRef(preferredAgent);
  preferredAgentRef.current = preferredAgent;
  useEffect(() => { if (activeId === null) setSelection(preferredAgentRef.current); }, [activeId]);
  useEffect(() => {
    const focused = document.activeElement;
    if (switchingAgent
      && (focused === document.body || (focused instanceof HTMLButtonElement && focused.disabled))) {
      composerRef.current?.focus();
    }
  }, [switchingAgent, composerRef]);
  const overridesSession = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    if (overridesSession.current === activeId) return;
    overridesSession.current = activeId;
    resetRecoveryOverrides();
    settingsMutationSeq.current += 1;
    setPermissionOverride(null);
  }, [activeId, resetRecoveryOverrides]);

  const limitTimerStopped = openSession?.limitTimerStopped ?? false;
  const limitTurn = messages[latestTurnIndex(messages)]?.parts
    .find((part) => isTurnStatusPart(part) && isUsageLimitPart(part))?.state?.input;
  const limitFor = (target: Pick<AgentSelection, "harness" | "profile" | "model">) =>
    usage?.limits.find((limit) => sameAgent(limit, target) && (!limit.model || limit.model === target.model));
  const queueTarget = queued[0]?.dispatchState === "queued" ? queued[0].target : null;
  const waitingTarget = !busy && !limitTurn && queueTarget && (limitTimerStopped || limitFor(queueTarget)) ? queueTarget : null;

  const savedSelection = selection ?? defaultSelection(harnesses);
  const pickedFor = openSession ? `${openSession.harness}:${openSession.profile ?? ""}` : "new";
  const picks = () => [composers.stashOf(stashKey), attempts.filter((attempt) => attempt.status === "sending").at(-1)?.stash]
    .find((stash) => stash?.settings.pickedFor === pickedFor)?.settings;
  const { planMode: pickedPlanMode, pickedFor: _agent, ...sessionOverride }: ComposerSettings = picks() ?? {};
  const pendingAgent = openSession && sessionOverride.harness !== undefined
    && !sameAgent({ harness: sessionOverride.harness, profile: sessionOverride.profile }, openSession)
    ? {
      ...sessionOverride,
      harness: sessionOverride.harness,
      model: sessionOverride.model ?? null,
      permissionMode: sessionOverride.permissionMode ?? null,
      reasoningLevel: sessionOverride.reasoningLevel ?? null,
    }
    : null;
  const rawSelection: AgentSelection | null = pendingAgent ?? (openSession
    ? {
      harness: openSession.harness,
      profile: openSession.profile ?? null,
      model: sessionOverride.model !== undefined ? sessionOverride.model : openSession.model,
      serviceTier: sessionOverride.serviceTier !== undefined ? sessionOverride.serviceTier : openSession.serviceTier,
      permissionMode: permissionOverride ?? openSession.permissionMode,
      reasoningLevel: sessionOverride.reasoningLevel !== undefined ? sessionOverride.reasoningLevel : openSession.reasoningLevel,
      ...waitingTarget,
    }
    : savedSelection && skipTurnedOffAgent(harnesses, { ...savedSelection, ...sessionOverride }));
  const waitingForAgent = waitingTarget && (!openSession || !sameAgent(waitingTarget, openSession));
  const nativeSession = pendingAgent || waitingForAgent ? null : openSession;
  const activeHarness = sessionAcpHarness(nativeSession, selectionHarness(harnesses, rawSelection));
  const acpOptions = nativeOptions(nativeSession?.nativeConfiguration, { model: m.model_picker_model(), mode: m.model_picker_mode() });
  const acpModel = acpOptions.find((option) => option.category === "model");
  const acpEffort = acpOptions.find((option) => option.category === "thought_level" && option.choices.some((choice) => choice.id === option.currentValue));
  const acpMode = acpOptions.find((option) => option.category === "mode" && option.choices.some((choice) => choice.id === "plan"));
  const pendingAcpSetup = nativeSession?.harness.startsWith("acp:")
    && nativeSession.nativeModels != null && nativeSession.nativeConfiguration == null;
  const retryAcpPicks = pendingAcpSetup && settings.pickedFor === pickedFor ? settings : undefined;
  const selectionForModel = pendingAcpSetup
    ? rawSelection
    : deriveComposerSelection(acpModel && rawSelection ? { ...rawSelection, model: acpModel.currentValue } : rawSelection, activeHarness);
  const composerSelection = acpEffort && selectionForModel ? { ...selectionForModel, reasoningLevel: acpEffort.currentValue } : selectionForModel;
  const selectedModel = activeHarness?.models.find((model) => model.id === composerSelection?.model);
  const confirmedEmpty = !!activeHarness?.agentReady && activeHarness.models.length === 0 && Boolean(activeHarness.catalogEmpty) && !acpModel;
  const hasSelectedModel = !!selectedModel || (keepsUnlistedModel(activeHarness) && !!composerSelection?.model);

  const pick = (change: ComposerSettings, from = openSession ? picks() : { ...composerSelection, planMode: pickedPlanMode }) =>
    edit({ settings: { ...from, ...change, pickedFor } });
  const selectModel = (next: Partial<AgentSelection>) => {
    const otherAgent = next.harness !== undefined && !(openSession && sameAgent({ harness: next.harness, profile: next.profile }, openSession));
    const waitingModel = waitingTarget && next.model
      && (next.model !== waitingTarget.model || waitingForAgent);
    if (openSession && composerSelection && (otherAgent || waitingModel)) {
      const agent = { ...composerSelection, ...next };
      setSettingsError(null);
      setSelection(agent);
      void onPreferredAgentChange(agent).catch(() => {});
      if (busy) {
        pick(agent, {});
        return;
      }
      agentSwitch.runWithOptions(workspace, openSession, { agent }, {
        onSuccessData: () => {
          edit({ settings: {} });
          if (scopeRef.current.activeId !== openSession.id) return;
          setRecoveryOverrides({});
        },
        onError: (error) => {
          if (scopeRef.current.activeId === openSession.id) setSettingsError(error instanceof Error ? error.message : m.chat_switch_agent_failed());
        },
      });
      return;
    }
    if (openSession?.harness.startsWith("acp:") && acpModel && next.model) {
      mutSetChatConfiguration.run(workspace, openSession, acpModel.id, next.model);
      return;
    }
    if (!composerSelection) return;
    const merged = { ...composerSelection, ...next };
    const from = pendingAgent && next.harness && openSession ? openSession : composerSelection;
    const changed: Partial<AgentSelection> = {};
    if (next.model !== undefined && next.model !== from.model) changed.model = next.model;
    if (next.serviceTier !== undefined && next.serviceTier !== from.serviceTier) changed.serviceTier = next.serviceTier;
    if (next.permissionMode !== undefined && next.permissionMode !== from.permissionMode) changed.permissionMode = next.permissionMode;
    if (next.reasoningLevel !== undefined && next.reasoningLevel !== from.reasoningLevel) changed.reasoningLevel = next.reasoningLevel;
    setRecoveryOverrides((current) => ({ ...current, ...changed }));
    setSelection(merged);
    void onPreferredAgentChange(merged).catch(() => {});
    if (openSession) {
      const { permissionMode: _saved, ...picked } = changed;
      if (pendingAgent && next.harness) pick(picked, {});
      else pick(picked);
    } else pick(merged);
  };
  const selectReasoning = (id: string) => {
    if (nativeSession && acpEffort) {
      mutSetChatConfiguration.run(workspace, nativeSession, acpEffort.id, id);
      return;
    }
    selectModel({ reasoningLevel: id });
  };
  const withFullAccess = (bypass: boolean, then: () => void, cancel?: () => void) => {
    if (!bypass || activeHarness?.id !== "claude-code" || !activeHarness.fullAccessNeedsRootConsent) { then(); return; }
    workspace.dialogs.showConfirmDialog({
      title: m.chat_root_bypass_title(),
      description: m.chat_root_bypass_description(),
      confirmLabel: m.chat_root_bypass_confirm(),
      destructive: true,
      onCancel: () => cancel?.(),
      onConfirm: async () => {
        await workspace.call("harnesses.claude.allowRootFullAccess", null, null);
        setScopedQueryData(getHarnessesQuery().queryKey, (current) =>
          current?.map((harness) => harness.id === "claude-code" ? { ...harness, fullAccessNeedsRootConsent: false } : harness));
        then();
      },
    });
  };
  const setPermissionMode = (id: string) => withFullAccess(id === "bypassPermissions", () => {
    if (pendingAgent) {
      pick({ permissionMode: id });
      return;
    }
    if (id === "plan" && activeHarness?.id === "claude-code") {
      setRecoveryOverrides((current) => ({ ...current, permissionMode: id }));
      if (!openSession) pick({ permissionMode: id });
    } else {
      selectModel({ permissionMode: id });
    }
    if (!openSession) return;
    setPermissionOverride(id);
    const mutation = ++settingsMutationSeq.current;
    setSettingsError(null);
    void mutPatchChatSession.runAsHeadlessPromise(workspace, openSession, { permissionMode: id }, {})
      .then(() => {
        if (settingsMutationSeq.current === mutation) setPermissionOverride(null);
      })
      .catch(() => {
        if (settingsMutationSeq.current !== mutation) return;
        setPermissionOverride(null);
        setSettingsError(m.chat_update_permissions_failed());
      });
  });

  return {
    harnesses, activeHarness, nativeSession, acpOptions, acpMode, acpEffort, composerSelection, selectedModel, pendingAgent, pickedPlanMode, pick, picks,
    planActivation: acpMode ? "command" as const : activeHarness?.options?.planActivation,
    confirmedEmpty, canRun: !!activeHarness?.agentReady && !confirmedEmpty && (!!activeId || !!sideParentSessionId || hasSelectedModel),
    agentSwitch, switchingAgent, selectModel, selectReasoning, setPermissionMode, withFullAccess,
    modelPickerRequest, openModelPicker: () => setModelPickerRequest((request) => request + 1),
    recoveryOverrides, retryAcpPicks, setRecoveryOverrides, resetRecoveryOverrides,
    usage, limitTurn, limitTimerStopped, usageLimit: composerSelection && limitFor(composerSelection),
  };
}
