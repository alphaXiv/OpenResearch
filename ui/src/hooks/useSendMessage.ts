import { useRef, type RefObject } from "react";
import { DEMO_PROJECT_ID, RejectedResponseError, UnconfirmedSendError } from "@/api/api";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import type { ComposerAttachments } from "@/hooks/useComposerAttachments";
import type { ComposerCommands } from "@/hooks/useComposerCommands";
import type { NewChat } from "@/hooks/useNewChat";
import type { PlanMode } from "@/hooks/usePlanMode";
import type { TranscriptScroll } from "@/hooks/useTranscriptScroll";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutCompactChatSession } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { LOCAL_PREFIX, LOCAL_UPLOAD_PREFIX, optimisticUserMessage } from "@/queries/chatState";
import { effectiveCommandPlanMode, parseComposerCommand, takesArgument } from "@/utils/chat/composerCommands";
import { citedAttachments, EMPTY_COMPOSER_STASH, PendingSendCancelled } from "@/utils/chat/composerStash";
import { harnessDisplayName, sameAgent, selectionHarness } from "@/utils/chat/modelSelection";
import { riseSentMessage, riseSteeredMessage } from "@/utils/chat/riseIntoPlace";
import { errorText } from "@/utils/errorText";
import { autoDir, ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";

export function useSendMessage(
  {
    projectId, activeId, mainView, embedded, sideParentSessionId, sessionsOptions, openSession, queued, busy, paused,
    dispatch, setSessions, reseedSession, scopeRef,
  }: Chat,
  { stashKey, draft, attachments, annotations, goal, edit, mountedRef, setMenuDismissed }: Composer,
  { clearErrors, imageInputBlocked }: ComposerAttachments,
  {
    harnesses, activeHarness, composerSelection, pendingAgent, pickedPlanMode, picks, planActivation, acpMode, confirmedEmpty, canRun,
    switchingAgent, setPermissionMode, openModelPicker, usageLimit,
  }: AgentChoice,
  { planOverrideRef, setIndependentPlanMode, togglePlanMode, showRequestedPlan }: PlanMode,
  { openNewSession, startLaunch, endLaunch }: NewChat,
  { runComposerCommand, setGoal }: ComposerCommands,
  { threadRef, threadInnerRef, pinToBottom }: TranscriptScroll,
  { statusLineRef, canSteerTurn, compacts, onSent }: {
    statusLineRef: RefObject<HTMLElement | null>;
    canSteerTurn: boolean;
    compacts: boolean;
    onSent: () => void;
  },
) {
  const workspace = useWorkspace();
  const {
    api: { captureUiEvent, sendChatMessage, uploadChatAttachment, awaitChatSubmission, patchChatSession },
    queries: { loadChatMessages }, composers, isCurrentScope, deletedSessionIds,
  } = workspace;
  const preparingSend = useRef(false);

  return async function send({ queue = false, starter, takeoverConfirmed = false, answeringKey }: {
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
    const composerCommand = starter === undefined ? parseComposerCommand(originalText, planActivation) : null;
    const goalCommand = composerCommand?.name === "goal";
    if (goalCommand && !composerCommand.prompt) {
      edit({ draft: "", goal: true });
      setMenuDismissed(false);
      return;
    }
    const goalRequested = !answeringKey && (goalCommand || goal);
    if (goalRequested && /^(clear|none|off)$/i.test(goalCommand ? composerCommand.prompt : originalText)) {
      edit({ draft: "", goal: false });
      await setGoal("clear");
      return;
    }
    if (composerCommand && composerCommand.name !== "plan" && !goalCommand) {
      if (composerCommand.name !== "side" || !composerCommand.prompt) edit({ draft: takesArgument(composerCommand.name) ? "" : composerCommand.prompt });
      setMenuDismissed(false);
      runComposerCommand(composerCommand.name, composerCommand.prompt);
      return;
    }
    if (!answeringKey && imageInputBlocked) return;
    if (starter === undefined) {
      captureUiEvent({ name: "first_action", surface: projectId === DEMO_PROJECT_ID ? "demo" : "project", action: "typed_prompt" });
    }
    if (preparingSend.current) return;
    if (busy && openSession && pendingAgent && !takeoverConfirmed) {
      const running = selectionHarness(harnesses, openSession);
      const runningName = running ? harnessDisplayName(running) : openSession.harnessName ?? openSession.harness;
      const nextName = activeHarness ? harnessDisplayName(activeHarness) : pendingAgent.harness;
      workspace.dialogs.showConfirmDialog({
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
    const independentPlanMode = effectiveCommandPlanMode(
      acpMode ? undefined : planActivation,
      planRequested || pickedPlanMode,
      planOverrideRef.current,
    );
    const planPermissionMode = planRequested && activeHarness?.id === "claude-code" ? "plan" : undefined;
    const { text, attachments: pending } = answeringKey
      ? { text: originalText, attachments: [] }
      : citedAttachments(composerCommand ? composerCommand.prompt : originalText, attachments, composers.uploads.get);
    const uploadIds = pending.map((a) => a.id);
    const pendingAnnotations = answeringKey ? [] : annotations;
    const empty = !text && pending.length === 0 && pendingAnnotations.length === 0;
    let sid = activeId;
    const active = () => isCurrentScope(sessionsOptions.queryKey) && (!sid || !deletedSessionIds.has(sid))
      && (!sideParentSessionId || !deletedSessionIds.has(sideParentSessionId));
    const inSourceScope = () => {
      const { current } = scopeRef;
      return mountedRef.current && active() && current.projectId === projectId
        && current.activeId === sid && current.mainView === mainView;
    };

    if (planRequested && empty) {
      edit({ draft: "" });
      setMenuDismissed(false);
      if (!await togglePlanMode(inSourceScope) && active() && !composers.stashOf(stashKey).draft) edit({ draft });
      return;
    }
    const effective = composerSelection && {
      ...composerSelection,
      ...(planPermissionMode ? { permissionMode: planPermissionMode } : {}),
    };
    const undoRequestedPlan = planRequested && !acpMode && planActivation === "command" ? showRequestedPlan() : undefined;
    const clearFailedPlanCommand = () => {
      if (inSourceScope()) undoRequestedPlan?.();
    };
    if (empty || (goalRequested && !text)) return;
    const clientTurnId = `ct_${crypto.randomUUID()}`;
    const takeover = openSession && effective && !sameAgent(effective, openSession) ? effective : undefined;
    const steerable = !queue && !takeover && !planRequested && !goalRequested;
    const mode = queue && (busy || paused) && !takeover ? "queue" : busy && canSteerTurn && steerable ? "steer" : null;
    const compactFirst = compacts && !takeover;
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
      if (inSourceScope()) onSent();
    };
    const assertNotCancelled = (signal: AbortSignal) => {
      if (signal.aborted) throw new PendingSendCancelled();
    };
    const awaitPendingUploads = async (signal: AbortSignal) => {
      const aborted = new Promise<never>((_, reject) => {
        signal.addEventListener("abort", () => reject(new PendingSendCancelled()), { once: true });
      });
      const uploads = Promise.all(pending.map((a) => composers.uploads.awaitUpload(a.id, uploadChatAttachment)));
      return (await Promise.race([uploads, aborted])).map(({ fileName, displayName }) => ({ fileName, displayName }));
    };
    const busySend = busy || (paused && mode === "queue") || !!takeover || compactFirst;
    if (busySend) {
      if (!activeId || !activeHarness?.agentReady || confirmedEmpty) {
        clearFailedPlanCommand();
        return;
      }
      if (mode === "steer") riseSteeredMessage(threadRef, threadInnerRef);
    } else if (!canRun || !effective) {
      clearFailedPlanCommand();
      if (!canRun && activeHarness?.agentReady) openModelPicker();
      return;
    }

    const showIdle = !busySend && !usageLimit && (!queued.length || paused) && mode === null;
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
      clearErrors();

      if (!busySend) {
        preparingSend.current = true;
        try {
          if (!sid && effective) {
            riseSentMessage(threadRef, threadInnerRef, statusLineRef);
            const launchMessage = optimisticUserMessage(local, null);
            startLaunch(launchMessage);
            const session = await openNewSession(effective, independentPlanMode, launchMessage);
            sid = session.id;
            composers.update(clientTurnId, { key: `${embedded ? "side:" : ""}${sid}`, sessionId: sid, stash: { ...stash, settings: {} } });
          }
          if (!active()) return;
          if (!sid) throw new Error(m.chat_session_not_created());
          await loadChatMessages(sid);
        } finally {
          preparingSend.current = false;
          endLaunch();
        }
      }
      if (!sid || !active()) return;
      if (showIdle || showUpload) {
        if (showIdle && activeId !== null && inSourceScope()) riseSentMessage(threadRef, threadInnerRef, statusLineRef);
        dispatch({ type: "optimisticUser", sessionId: sid, ...local });
        if (showIdle) dispatch({ type: "busy", sessionId: sid, busy: true });
      }
      if (inSourceScope() && (!busySend || showUpload)) pinToBottom();

      const targetSessionId = sid;
      const response = await composers.runPendingSend(targetSessionId, !busySend, async (signal, markSubmitted) => {
        const attachmentRefs = await awaitPendingUploads(signal);
        assertNotCancelled(signal);
        if (acpMode && planRequested) await setIndependentPlanMode(true);
        return workspace.chat.serialize(async () => {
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
            pendingAnnotations.map((annotation) => ({ text: annotation.text })),
            mode ?? (!busy && steerable ? "steer" : undefined),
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
    } catch (error) {
      if (!active()) return;
      const rejected = error instanceof RejectedResponseError;
      const unconfirmed = error instanceof UnconfirmedSendError || (!sid && !rejected);
      if (sid && unconfirmed) {
        if (!showIdle && !showUpload) {
          dispatch({ type: "optimisticUser", sessionId: sid, ...local });
          dispatch({ type: "submitLocal", sessionId: sid, messageId: local.id });
          if (inSourceScope()) pinToBottom();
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
      const cancelled = error instanceof PendingSendCancelled;
      const detail = errorText(error);
      const returned = composers.fail(
        clientTurnId, unconfirmed ? "unconfirmed" : "refused", cancelled ? undefined : detail, !unconfirmed && !answeringKey,
      );
      if (sid && (unconfirmed || rejected)) void reseedSession(sid);
      if (!returned || cancelled) return;
      if (!sid) showAlert(m.chat_message_not_sent({ error: ltr(detail) }), "error");
      else dispatch({ type: "localError", sessionId: sid, text: m.chat_message_not_sent({ error: ltr(detail) }) });
    }
  };
}
