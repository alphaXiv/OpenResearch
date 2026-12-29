import { useRef, type Dispatch, type SetStateAction } from "react";
import { RejectedResponseError, UnconfirmedSendError, type FirstActionSurface } from "@/api/api";
import type { AttachmentRef } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { mutCompactChatSession } from "@/mutations/chat";
import { LOCAL_PREFIX, LOCAL_UPLOAD_PREFIX, optimisticUserMessage } from "@/queries/chatState";
import { effectiveCommandPlanMode, parseComposerCommand, takesArgument } from "@/utils/chat/composerCommands";
import { citedAttachments, EMPTY_COMPOSER_STASH, PendingSendCancelled } from "@/utils/chat/composerStash";
import { harnessDisplayName, selectionHarness } from "@/utils/chat/modelSelection";
import { errorText } from "@/utils/errorText";
import { autoDir, ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";
import type { ActiveChat } from "./useActiveChat";
import type { AgentSelectionState } from "./useAgentSelection";
import type { ChatLaunch } from "./useChatLaunch";
import type { ComposerAttachments } from "./useComposerAttachments";
import type { ComposerCommands } from "./useComposerCommands";
import type { ComposerDraft } from "./useComposerDraft";
import type { MessageRise } from "./useMessageRise";
import type { OpenNewSession } from "./useOpenNewSession";
import type { PlanMode } from "./usePlanMode";
import type { ProjectSessions } from "./useProjectSessions";
import { useWorkspace } from "./useWorkspace";

export type SendMessage = ReturnType<typeof useSendMessage>;

export function useSendMessage({
  projectId, mainView, embedded, sideParentSessionId, chat, composer, attachmentState, agent, plan, commands, projectSessions,
  openNewSession, setLaunch, rise, pinTranscriptToBottom, canSteerTurn, compactsFirst, usageLimited, telemetrySurface,
  onSent, openModelPicker, setSkillMenuDismissed, setSettingsError,
}: {
  projectId: string;
  mainView: string;
  embedded: boolean;
  sideParentSessionId?: string;
  chat: ActiveChat;
  composer: ComposerDraft;
  attachmentState: ComposerAttachments;
  agent: AgentSelectionState;
  plan: PlanMode;
  commands: ComposerCommands;
  projectSessions: ProjectSessions;
  openNewSession: OpenNewSession;
  setLaunch: Dispatch<SetStateAction<ChatLaunch | null>>;
  rise: MessageRise;
  pinTranscriptToBottom: () => void;
  canSteerTurn: boolean;
  compactsFirst: boolean;
  usageLimited: boolean;
  telemetrySurface: FirstActionSurface;
  onSent: () => void;
  openModelPicker: () => void;
  setSkillMenuDismissed: Dispatch<SetStateAction<boolean>>;
  setSettingsError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const { composers, isCurrentScope, deletedSessionIds } = workspace;
  const { showConfirmDialog } = workspace.dialogs;
  const { captureUiEvent, sendChatMessage, uploadChatAttachment, awaitChatSubmission, patchChatSession } = workspace.api;
  const { loadChatMessages } = workspace.queries;
  const { serialize: queueSessionMutation } = workspace.chat;
  const { activeId, openSession, busy, paused, queued, dispatch } = chat;
  const { stashKey, draft, attachments, annotations, goalArmed, edit, composerScopeRef, composerMountedRef } = composer;
  const { imageInputBlocked, clearAttachmentErrors } = attachmentState;
  const {
    harnesses, switchingAgent, composerSelection, pendingAgent, pickedPlanMode, picks, setPermissionMode,
    activeHarness, acpMode, planActivation, confirmedEmpty, canRun,
  } = agent;
  const { planActive, planModeOverrideRef, planMutationSeq, setPlanModeOverride, setIndependentPlanMode } = plan;
  const { setGoal, runComposerCommand } = commands;
  const { sessionsOptions, setSessions, reseedSession } = projectSessions;
  const preparingSend = useRef(false);

  async function send({
    queue = false,
    starter,
    takeoverConfirmed = false,
    answeringKey,
  }: {
    queue?: boolean;
    starter?: string;
    takeoverConfirmed?: boolean;
    answeringKey?: string;
  } = {}) {
    if (switchingAgent) return;
    const fromKey = answeringKey ?? stashKey;
    const source = composers.stashOf(fromKey);
    const originalText = (starter ?? draft).trim();
    if (starter === undefined && /^\s*\/lit-review\s*$/i.test(originalText) && annotations.length === 0) return;
    const composerCommand = starter === undefined
      ? parseComposerCommand(originalText, planActivation)
      : null;
    const goalCommand = composerCommand?.name === "goal";
    if (goalCommand && !composerCommand.prompt) {
      edit({ draft: "", goal: true });
      setSkillMenuDismissed(false);
      return;
    }
    if (!answeringKey && (goalCommand || goalArmed)
      && /^(clear|none|off)$/i.test(goalCommand ? composerCommand.prompt : originalText)) {
      edit({ draft: "", goal: false });
      await setGoal("clear");
      return;
    }
    if (composerCommand && composerCommand.name !== "plan" && !goalCommand) {
      if (composerCommand.name !== "side" || !composerCommand.prompt) edit({ draft: takesArgument(composerCommand.name) ? "" : composerCommand.prompt });
      setSkillMenuDismissed(false);
      runComposerCommand(composerCommand.name, composerCommand.prompt);
      return;
    }
    if (!answeringKey && imageInputBlocked) return;
    if (starter === undefined) {
      captureUiEvent({
        name: "first_action",
        surface: telemetrySurface,
        action: "typed_prompt",
      });
    }
    if (preparingSend.current) return;
    if (busy && openSession && pendingAgent && !takeoverConfirmed
      && (pendingAgent.harness !== openSession.harness || (pendingAgent.profile ?? null) !== (openSession.profile ?? null))) {
      const running = selectionHarness(harnesses, openSession);
      const runningName = running ? harnessDisplayName(running) : openSession.harnessName ?? openSession.harness;
      const nextName = activeHarness ? harnessDisplayName(activeHarness) : pendingAgent.harness;
      showConfirmDialog({
        title: m.chat_takeover_title({ agent: autoDir(runningName) }),
        description: m.chat_takeover_description({ agent: autoDir(nextName) }),
        confirmLabel: m.chat_takeover_confirm(),
        destructive: true,
        onCancel: "close",
        onConfirm: () => void send({ queue, starter, takeoverConfirmed: true, answeringKey }),
      });
      return;
    }
    const planRequested = composerCommand?.name === "plan";
    const goalRequested = !answeringKey && (goalCommand || goalArmed);
    const independentPlanMode = effectiveCommandPlanMode(
      acpMode ? undefined : planActivation,
      planRequested || pickedPlanMode,
      planModeOverrideRef.current,
    );
    const planPermissionMode = planRequested && activeHarness?.id === "claude-code" ? "plan" : undefined;
    const { text, attachments: pending } = answeringKey
      ? { text: originalText, attachments: [] }
      : citedAttachments(composerCommand ? composerCommand.prompt : originalText, attachments, composers.uploads.get);
    const uploadIds = pending.map((a) => a.id);
    const pendingAnnotations = answeringKey ? [] : annotations;
    const wireAnnotations = pendingAnnotations.map(({ text }) => ({ text }));
    let sid = activeId;
    const active = () => isCurrentScope(sessionsOptions.queryKey) && (!sid || !deletedSessionIds.has(sid))
      && (!sideParentSessionId || !deletedSessionIds.has(sideParentSessionId));
    const inSourceScope = () => {
      const { current } = composerScopeRef;
      return composerMountedRef.current && active() && current.projectId === projectId
        && current.activeId === sid && current.mainView === mainView;
    };

    if (planRequested && !text && pending.length === 0 && pendingAnnotations.length === 0) {
      edit({ draft: "" });
      setSkillMenuDismissed(false);
      try {
        if (activeHarness?.id === "claude-code") {
          setPermissionMode(planActive ? "auto" : "plan");
        } else if (planActivation === "command") {
          await setIndependentPlanMode(!planActive);
        } else {
          throw new Error(m.chat_selected_harness_unavailable());
        }
      } catch {
        if (inSourceScope()) setSettingsError(m.chat_toggle_plan_failed());
        if (active() && !composers.stashOf(stashKey).draft) edit({ draft });
      }
      return;
    }
    const effective = composerSelection
      ? {
        ...composerSelection,
        ...(planPermissionMode ? { permissionMode: planPermissionMode } : {}),
      }
      : null;
    let planCommandMutation: number | null = null;
    const previousPlanModeOverride = planModeOverrideRef.current;
    if (planRequested && !acpMode && planActivation === "command") {
      planCommandMutation = ++planMutationSeq.current;
      planModeOverrideRef.current = true;
      setPlanModeOverride(true);
    }
    const clearFailedPlanCommand = () => {
      if (!inSourceScope() || planCommandMutation === null
        || planMutationSeq.current !== planCommandMutation) return;
      planModeOverrideRef.current = previousPlanModeOverride;
      setPlanModeOverride(previousPlanModeOverride);
    };
    if ((!text && pending.length === 0 && pendingAnnotations.length === 0) || (goalRequested && !text)) return;
    const clientTurnId = `ct_${crypto.randomUUID()}`;
    const takeover = openSession && effective && (effective.harness !== openSession.harness
      || (effective.profile ?? null) !== (openSession.profile ?? null)) ? effective : undefined;
    const mode = queue && (busy || paused) && !takeover
      ? "queue"
      : busy && canSteerTurn && !queue && !takeover && !planRequested && !goalRequested
        ? "steer"
        : null;
    const steersIfRunning = !busy && !queue && !takeover && !planRequested && !goalRequested;
    const compactFirst = compactsFirst && !takeover;
    const turnOpts = effective ? {
      agent: takeover,
      model: effective.model,
      serviceTier: effective.serviceTier,
      permissionMode: effective.permissionMode,
      planMode: busy && planActivation === "command" ? (independentPlanMode ?? openSession?.planMode) : independentPlanMode,
      reasoningLevel: effective.reasoningLevel,
    } : {};
    const finishSentMessage = () => {
      composers.settle(clientTurnId);
      if (inSourceScope()) {
        onSent();
      }
    };
    const assertNotCancelled = (signal: AbortSignal) => {
      if (signal.aborted) throw new PendingSendCancelled();
    };
    const awaitPendingUploads = (signal: AbortSignal): Promise<AttachmentRef[]> => {
      if (!pending.length) return Promise.resolve([]);
      return new Promise<AttachmentRef[]>((resolve, reject) => {
        const onAbort = () => reject(new PendingSendCancelled());
        if (signal.aborted) {
          onAbort();
          return;
        }
        signal.addEventListener("abort", onAbort, { once: true });
        void Promise.all(pending.map((a) => composers.uploads.awaitUpload(a.id, uploadChatAttachment))).then(
          (uploaded) => {
            signal.removeEventListener("abort", onAbort);
            resolve(uploaded.map((u) => ({ fileName: u.fileName, displayName: u.displayName })));
          },
          (error: unknown) => {
            signal.removeEventListener("abort", onAbort);
            reject(error instanceof Error ? error : new Error(String(error)));
          },
        );
      });
    };
    const busySend = busy || (paused && mode === "queue") || !!turnOpts.agent || compactFirst;
    if (busySend) {
      if (!activeId || !activeHarness?.agentReady || confirmedEmpty) {
        clearFailedPlanCommand();
        return;
      }
      if (mode === "steer") {
        rise.riseSteer();
      }
    } else if (!canRun || !effective) {
      clearFailedPlanCommand();
      if (!canRun && activeHarness?.agentReady) openModelPicker();
      return;
    }

    const showIdle = !busySend && !usageLimited && (!queued.length || paused) && mode === null;
    const uploading = composers.uploads.needsUpload(uploadIds);
    const showUpload = busySend && uploading;
    const local = {
      id: `${showIdle && !uploading ? LOCAL_PREFIX : LOCAL_UPLOAD_PREFIX}${clientTurnId}`,
      text: text || (pendingAnnotations.length ? m.chat_asked_about_selection() : ""),
      attachments: pending.map((a) => ({ url: a.previewUrl, mediaType: a.mediaType, name: a.name })),
      annotations: pendingAnnotations,
      uploadIds,
    };
    try {
      const stash = { ...source, draft: starter ?? source.draft, attachments: pending, annotations: pendingAnnotations, settings: picks() ?? {} };
      composers.begin({ id: clientTurnId, key: fromKey, sessionId: sid, stash }, answeringKey ? { ...source, draft: "" } : EMPTY_COMPOSER_STASH);
      if (answeringKey) edit({ settings: {} });
      if (planPermissionMode && openSession && !takeover) setPermissionMode(planPermissionMode);
      clearAttachmentErrors();

      if (!busySend) {
        preparingSend.current = true;
        try {
          if (!sid && effective) {
            rise.riseSentMessage();
            const launchMessage = optimisticUserMessage(local, null);
            setLaunch({ projectId, sessionId: null, message: launchMessage });
            const session = await openNewSession(effective, independentPlanMode, launchMessage);
            sid = session.id;
            composers.update(clientTurnId, { key: `${embedded ? "side:" : ""}${sid}`, sessionId: sid, stash: { ...stash, settings: {} } });
          }
          if (!active()) return;
          if (!sid) throw new Error(m.chat_session_not_created());
          await loadChatMessages(sid);
        } finally {
          preparingSend.current = false;
          setLaunch(null);
        }
      }
      if (!sid || !active()) return;
      if (showIdle || showUpload) {
        if (showIdle && activeId !== null && inSourceScope()) rise.riseSentMessage();
        dispatch({ type: "optimisticUser", sessionId: sid, ...local });
        if (showIdle) dispatch({ type: "busy", sessionId: sid, busy: true });
      }
      if (inSourceScope() && (!busySend || showUpload)) pinTranscriptToBottom();

      const targetSessionId = sid;
      const response = await composers.runPendingSend(targetSessionId, !busySend, async (signal, markSubmitted) => {
        const attachmentRefs = await awaitPendingUploads(signal);
        assertNotCancelled(signal);
        if (acpMode && planRequested) await setIndependentPlanMode(true);
        return queueSessionMutation(async () => {
          assertNotCancelled(signal);
          if (compactFirst) {
            const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, targetSessionId, {});
            dispatch({ type: "upsertMessage", sessionId: targetSessionId, message, onlyIfMissing: true });
          }
          if (goalRequested) {
            const session = await patchChatSession(targetSessionId, { goal: text });
            setSessions((current) => current.map((candidate) => candidate.id === session.id ? session : candidate));
          }
          assertNotCancelled(signal);
          markSubmitted();
          if (uploading) dispatch({ type: "submitLocal", sessionId: targetSessionId, messageId: local.id });
          return sendChatMessage(
            targetSessionId,
            text,
            clientTurnId,
            turnOpts,
            attachmentRefs.length ? attachmentRefs : undefined,
            wireAnnotations,
            mode ?? (steersIfRunning ? "steer" : undefined),
          );
        });
      });
      finishSentMessage();
      const refresh = "turn" in response
        ? response.turn.existing || (!busySend && response.turn.queued)
        : !busySend;
      if (showIdle || showUpload) {
        dispatch({ type: showUpload || refresh ? "removeLocal" : "confirmLocal", sessionId: sid, messageId: local.id });
      }
      if (refresh) await reseedSession(sid);
    } catch (err) {
      if (!active()) return;
      const rejected = err instanceof RejectedResponseError;
      const unconfirmed = err instanceof UnconfirmedSendError || (!sid && !rejected);
      if (sid && unconfirmed) {
        if (!showIdle && !showUpload) {
          dispatch({ type: "optimisticUser", sessionId: sid, ...local });
          dispatch({ type: "submitLocal", sessionId: sid, messageId: local.id });
          if (inSourceScope()) pinTranscriptToBottom();
        }
        const accepted = await awaitChatSubmission(sid, clientTurnId, active);
        if (accepted === undefined) return;
        if (accepted) {
          finishSentMessage();
          dispatch({ type: "confirmLocal", sessionId: sid, messageId: local.id });
          await reseedSession(sid);
          dispatch({ type: "removeLocal", sessionId: sid, messageId: local.id });
          return;
        }
      }
      if (sid) {
        dispatch({ type: "removeLocal", sessionId: sid, messageId: local.id });
        if (showIdle) dispatch({ type: "busy", sessionId: sid, busy: false });
      }
      if (rejected) composers.uploads.invalidate(uploadIds);
      clearFailedPlanCommand();
      const cancelled = err instanceof PendingSendCancelled;
      const msg = errorText(err);
      const returned = composers.fail(
        clientTurnId, unconfirmed ? "unconfirmed" : "refused", cancelled ? undefined : msg, !unconfirmed && !answeringKey,
      );
      if (sid && (unconfirmed || rejected)) void reseedSession(sid);
      if (!returned || cancelled) return;
      if (!sid) {
        showAlert(m.chat_message_not_sent({ error: ltr(msg) }), "error");
      } else {
        dispatch({ type: "localError", sessionId: sid, text: m.chat_message_not_sent({ error: ltr(msg) }) });
      }
    }
  }

  return send;
}
