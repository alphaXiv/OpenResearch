import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { useQuery } from "@tanstack/react-query";
import { useMutate } from "@clo/react-mutation";
import type { AgentSelection as ModelSelection, Harness } from "@/api/api";
import type { QueuedMessage } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { mutSetChatConfiguration, mutPatchChatSession } from "@/mutations/chat";
import { nativeOptions, sessionAcpHarness } from "@/utils/chat/acp";
import type { ComposerSettings } from "@/utils/chat/composerStash";
import { deriveComposerSelection, keepsUnlistedModel, selectionHarness } from "@/utils/chat/modelSelection";
import type { ActiveChat } from "./useActiveChat";
import type { ComposerDraft } from "./useComposerDraft";
import { useOnChatChange } from "./useOnChatChange";
import { useWorkspace } from "./useWorkspace";

const EMPTY_HARNESSES: Harness[] = [];

export type AgentSelectionState = ReturnType<typeof useAgentSelection>;

export function useAgentSelection({
  chat, composer, sideParentSessionId, defaultSelection, preferredAgent, onPreferredAgentChange, waitingTarget, setSettingsError, setRecoveryOverrides,
}: {
  chat: ActiveChat;
  composer: ComposerDraft;
  sideParentSessionId?: string;
  defaultSelection: (harnesses: Harness[]) => ModelSelection | null;
  preferredAgent: ModelSelection | null;
  onPreferredAgentChange: (selection: ModelSelection) => Promise<void>;
  waitingTarget: QueuedMessage["target"];
  setSettingsError: (error: string | null) => void;
  setRecoveryOverrides: Dispatch<SetStateAction<ComposerSettings>>;
}) {
  const workspace = useWorkspace();
  const { composers, setScopedQueryData } = workspace;
  const { getHarnessesQuery } = workspace.queries;
  const { activeId, openSession, busy } = chat;
  const { stashKey, attempts, edit, composerScopeRef } = composer;
  const agentSwitch = useMutate(mutPatchChatSession);
  const switchingAgent = agentSwitch.isOptimisticData;
  const settingsMutationSeq = useRef(0);
  const [permissionOverride, setPermissionOverride] = useState<string | null>(null);
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(getHarnessesQuery());
  const [selection, setSelection] = useState<ModelSelection | null>(preferredAgent);
  useEffect(() => setSelection(preferredAgent), [preferredAgent]);
  const preferredAgentRef = useRef(preferredAgent);
  preferredAgentRef.current = preferredAgent;
  useEffect(() => { if (activeId === null) setSelection(preferredAgentRef.current); }, [activeId]);
  const savedSelection = selection ?? defaultSelection(harnesses);
  const pickedFor = openSession ? `${openSession.harness}:${openSession.profile ?? ""}` : "new";
  const picks = () => [composers.stashOf(stashKey), attempts.filter((attempt) => attempt.status === "sending").at(-1)?.stash]
    .find((stash) => stash?.settings.pickedFor === pickedFor)?.settings;
  const { planMode: pickedPlanMode, pickedFor: _agent, ...sessionOverride }: ComposerSettings = picks() ?? {};
  const pendingAgent = openSession && sessionOverride.harness !== undefined
    && (sessionOverride.harness !== openSession.harness || (sessionOverride.profile ?? null) !== (openSession.profile ?? null))
    ? {
      ...sessionOverride,
      harness: sessionOverride.harness,
      model: sessionOverride.model ?? null,
      permissionMode: sessionOverride.permissionMode ?? null,
      reasoningLevel: sessionOverride.reasoningLevel ?? null,
    }
    : null;
  const rawSelection: ModelSelection | null = pendingAgent ?? (openSession
    ? {
      harness: openSession.harness,
      profile: openSession.profile ?? null,
      model: sessionOverride.model !== undefined ? sessionOverride.model : openSession.model,
      serviceTier: sessionOverride.serviceTier !== undefined ? sessionOverride.serviceTier : openSession.serviceTier,
      permissionMode: permissionOverride ?? openSession.permissionMode,
      reasoningLevel: sessionOverride.reasoningLevel ?? openSession.reasoningLevel,
      ...waitingTarget,
    }
    : savedSelection
      ? { ...savedSelection, ...sessionOverride }
      : null);
  const catalogHarness = selectionHarness(harnesses, rawSelection);
  const nativeSession = pendingAgent ? null : openSession;
  const activeHarness = sessionAcpHarness(nativeSession, catalogHarness);
  const acpOptions = nativeOptions(nativeSession?.nativeConfiguration, { model: m.model_picker_model(), mode: m.model_picker_mode() });
  const acpModel = acpOptions.find((option) => option.category === "model");
  const acpMode = acpOptions.find((option) => option.category === "mode" && option.choices.some((choice) => choice.id === "plan"));
  const opts = activeHarness?.options;
  const planActivation = acpMode ? "command" : opts?.planActivation;
  const composerSelection = deriveComposerSelection(acpModel && rawSelection ? { ...rawSelection, model: acpModel.currentValue } : rawSelection, activeHarness);
  const selectedModel = activeHarness?.models.find((model) => model.id === composerSelection?.model);
  const confirmedEmpty = !!activeHarness?.agentReady
    && activeHarness.models.length === 0
    && Boolean(activeHarness.catalogEmpty)
    && !acpModel;
  const hasSelectedModel = !!selectedModel || (keepsUnlistedModel(activeHarness) && !!composerSelection?.model);
  const canRun = !!activeHarness?.agentReady && !confirmedEmpty && (!!activeId || !!sideParentSessionId || hasSelectedModel);

  const pick = (change: ComposerSettings, from = openSession ? picks() : { ...composerSelection, planMode: pickedPlanMode }) =>
    edit({ settings: { ...from, ...change, pickedFor } });
  const selectModel = (next: Partial<ModelSelection>) => {
    const otherAgent = next.harness !== undefined && (next.harness !== openSession?.harness || (next.profile ?? null) !== (openSession.profile ?? null));
    const waitingModel = waitingTarget && next.model
      && (next.model !== waitingTarget.model || waitingTarget.harness !== openSession?.harness
        || waitingTarget.profile !== (openSession.profile ?? null));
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
          if (composerScopeRef.current.activeId !== openSession.id) return;
          setRecoveryOverrides({});
        },
        onError: (error) => {
          if (composerScopeRef.current.activeId === openSession.id) setSettingsError(error instanceof Error ? error.message : m.chat_switch_agent_failed());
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
    const changed: Partial<ModelSelection> = {};
    if (next.model !== undefined && next.model !== from.model) changed.model = next.model;
    if (
      next.serviceTier !== undefined &&
      next.serviceTier !== from.serviceTier
    )
      changed.serviceTier = next.serviceTier;
    if (
      next.permissionMode !== undefined &&
      next.permissionMode !== from.permissionMode
    )
      changed.permissionMode = next.permissionMode;
    if (
      next.reasoningLevel !== undefined &&
      next.reasoningLevel !== from.reasoningLevel
    )
      changed.reasoningLevel = next.reasoningLevel;
    setRecoveryOverrides((current) => ({ ...current, ...changed }));
    setSelection(merged);
    void onPreferredAgentChange(merged).catch(() => {});
    if (openSession) {
      const { permissionMode: _saved, ...picked } = changed;
      if (pendingAgent && next.harness) pick(picked, {});
      else pick(picked);
    } else pick(merged);
  };
  const setPermissionMode = (id: string) => withFullAccess(id === "bypassPermissions", () => applyPermissionMode(id));
  const applyPermissionMode = (id: string) => {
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
    const clearOverride = () => setPermissionOverride(null);
    setSettingsError(null);
    void mutPatchChatSession.runAsHeadlessPromise(workspace, openSession, { permissionMode: id }, {})
      .then(() => {
        if (settingsMutationSeq.current === mutation) clearOverride();
      })
      .catch(() => {
        if (settingsMutationSeq.current !== mutation) return;
        clearOverride();
        setSettingsError(m.chat_update_permissions_failed());
      });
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
        await workspace.api.allowClaudeRootFullAccess();
        setScopedQueryData(getHarnessesQuery().queryKey, (current) =>
          current?.map((harness) => harness.id === "claude-code" ? { ...harness, fullAccessNeedsRootConsent: false } : harness));
        then();
      },
    });
  };
  useOnChatChange(activeId, () => {
    settingsMutationSeq.current += 1;
    setPermissionOverride(null);
  });

  return {
    harnesses, composerSelection, pendingAgent, pickedPlanMode, picks, pick, selectModel, setPermissionMode, withFullAccess,
    rawSelection, activeHarness, opts, nativeSession, acpOptions, acpModel, acpMode, planActivation, selectedModel, confirmedEmpty, canRun,
    agentSwitch, switchingAgent,
  };
}
