import { useRef } from "react";
import { DEMO_PROJECT_ID } from "@/api/api";
import { RejectedResponseError, UnconfirmedSendError } from "@/api/apiErrors";
import type { AutoCompact } from "@/hooks/useAutoCompact";
import type { ComposerAttachments } from "@/hooks/useComposerAttachments";
import type { ComposerParts } from "@/hooks/useComposerCommands";
import type { TranscriptScroll } from "@/hooks/useTranscriptScroll";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutCompactChatSession } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { LOCAL_PREFIX, LOCAL_UPLOAD_PREFIX, optimisticUserMessage } from "@/queries/chatState";
import { parseComposerCommand } from "@/utils/chat/composerCommands";
import { citedAttachments, EMPTY_COMPOSER_STASH, PendingSendCancelled } from "@/utils/chat/composerStash";
import { harnessDisplayName, sameAgent, selectionHarness } from "@/utils/chat/modelSelection";
import { errorText } from "@/utils/errorText";
import { autoDir, ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";

function assertNotCancelled(signal: AbortSignal) {
  if (signal.aborted) throw new PendingSendCancelled();
}

export function useSendMessage({
  chat: {
    projectId, activeId, mainView, embedded, sideParentSessionId, sessionsOptions, openSession, queued, busy, paused, prompts,
    dispatch, setSessions, reseedSession, scopeRef,
  },
  composer: { stashKey, draft, attachments, annotations, goal, edit, mountedRef, setMenuDismissed },
  attachments: { clearErrors, imageInputBlocked },
  agent: {
    harnesses, activeHarness, composerSelection, pendingAgent, picks, planActivation, acpMode, confirmedEmpty, canRun,
    switchingAgent, setPermissionMode, openModelPicker, resetRecoveryOverrides, usageLimit,
  },
  plan: { planModeForTurn, setIndependentPlanMode, togglePlanMode, showRequestedPlan },
  newChat: { openNewSession, endLaunch },
  scroll: { pinToBottom, riseSentMessage, riseSteeredMessage },
  autoCompact: { compactsNextTurn, setFullContext },
}: ComposerParts & {
  attachments: ComposerAttachments;
  scroll: TranscriptScroll;
  autoCompact: AutoCompact;
}) {
  const workspace = useWorkspace();
  const {
    api: { captureUiEvent, sendChatMessage, uploadChatAttachment, awaitChatSubmission },
    queries: { loadChatMessages }, call, composers, isCurrentScope, deletedSessionIds,
  } = workspace;
  const preparingSend = useRef(false);

  async function awaitUploads(uploadIds: number[], signal: AbortSignal) {
    const aborted = new Promise<never>((_, reject) => {
      signal.addEventListener("abort", () => reject(new PendingSendCancelled()), { once: true });
    });
    const uploads = Promise.all(uploadIds.map((id) => composers.uploads.awaitUpload(id, uploadChatAttachment)));
    return (await Promise.race([uploads, aborted])).map(({ fileName, displayName }) => ({ fileName, displayName }));
  }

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
    const goalRequested = !answeringKey && (composerCommand?.name === "goal" || goal);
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
    const independentPlanMode = planModeForTurn(planRequested);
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
    const effective = composerSelection && { ...composerSelection, ...(planPermissionMode && { permissionMode: planPermissionMode }) };
    const undoRequestedPlan = planRequested && !acpMode && planActivation === "command" ? showRequestedPlan() : undefined;
    const clearFailedPlanCommand = () => {
      if (inSourceScope()) undoRequestedPlan?.();
    };
    if (empty || (goalRequested && !text)) return;
    const clientTurnId = `ct_${crypto.randomUUID()}`;
    const takeover = openSession && effective && !sameAgent(effective, openSession) ? effective : undefined;
    const steerable = !queue && !takeover && !planRequested && !goalRequested;
    const mode = queue && (busy || paused) && !takeover ? "queue" : busy && prompts.canSteerTurn && steerable ? "steer" : null;
    const compactFirst = compactsNextTurn && !takeover;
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
      if (!inSourceScope()) return;
      resetRecoveryOverrides();
      setFullContext(false);
    };
    const busySend = busy || (paused && mode === "queue") || !!takeover || compactFirst;
    if (busySend) {
      if (!activeId || !activeHarness?.agentReady || confirmedEmpty) {
        clearFailedPlanCommand();
        return;
      }
      if (mode === "steer") riseSteeredMessage();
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
            riseSentMessage();
            const launchMessage = optimisticUserMessage(local, null);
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
        if (showIdle && activeId !== null && inSourceScope()) riseSentMessage();
        dispatch({ type: "optimisticUser", sessionId: sid, ...local });
        if (showIdle) dispatch({ type: "busy", sessionId: sid, busy: true });
      }
      if (inSourceScope() && (!busySend || showUpload)) pinToBottom();

      const targetSessionId = sid;
      const response = await composers.runPendingSend(targetSessionId, !busySend, async (signal, markSubmitted) => {
        const attachmentRefs = await awaitUploads(uploadIds, signal);
        assertNotCancelled(signal);
        if (acpMode && planRequested) await setIndependentPlanMode(true);
        return workspace.chat.serialize(async () => {
          assertNotCancelled(signal);
          if (compactFirst) {
            const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, targetSessionId, {});
            dispatch({ type: "upsertMessage", sessionId: targetSessionId, message, onlyIfMissing: true });
          }
          if (goalRequested) {
            const { session } = await call("chats.update", { id: targetSessionId }, { goal: text });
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
