import type { Dispatch, SetStateAction } from "react";
import { RejectedResponseError } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { mutRunShellCommand } from "@/mutations/chat";
import { LOCAL_PREFIX } from "@/queries/chatState";
import { effectiveCommandPlanMode } from "@/utils/chat/composerCommands";
import { EMPTY_COMPOSER_STASH } from "@/utils/chat/composerStash";
import { ltr } from "@/utils/i18n";
import type { ActiveChat } from "./useActiveChat";
import type { AgentSelectionState } from "./useAgentSelection";
import type { ComposerDraft } from "./useComposerDraft";
import type { OpenNewSession } from "./useOpenNewSession";
import type { PlanMode } from "./usePlanMode";
import { useWorkspace } from "./useWorkspace";

export function useShellCommand({
  shellCommand, embedded, chat, composer, agent, plan, openNewSession, pinTranscriptToBottom, setSkillMenuDismissed, setSettingsError,
}: {
  shellCommand: string | null;
  embedded: boolean;
  chat: ActiveChat;
  composer: ComposerDraft;
  agent: AgentSelectionState;
  plan: PlanMode;
  openNewSession: OpenNewSession;
  pinTranscriptToBottom: () => void;
  setSkillMenuDismissed: Dispatch<SetStateAction<boolean>>;
  setSettingsError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const { composers } = workspace;
  const { activeId, busy, dispatch } = chat;
  const { stashKey, draft, newProject, settings, composerScopeRef } = composer;
  const { switchingAgent, canRun, composerSelection, planActivation, pickedPlanMode } = agent;
  const { planModeOverrideRef } = plan;

  async function runShell() {
    if (switchingAgent) return;
    const command = shellCommand;
    if (!command) return;
    setSettingsError(null);
    if (busy) {
      setSettingsError(m.chat_bash_busy());
      return;
    }
    let sid = activeId;
    if (!sid && (!canRun || !composerSelection)) {
      setSettingsError(m.chat_selected_harness_unavailable());
      return;
    }
    const sourceScope = composerScopeRef.current;
    const inSourceScope = () => {
      const { current } = composerScopeRef;
      return current.projectId === sourceScope.projectId
        && current.activeId === sid
        && current.mainView === sourceScope.mainView;
    };
    const attemptId = `sh_${crypto.randomUUID()}`;
    const stash = { ...EMPTY_COMPOSER_STASH, draft, newProject };
    composers.begin({ id: attemptId, key: stashKey, sessionId: sid, stash: { ...stash, settings: sid ? {} : settings } }, { ...composers.stashOf(stashKey), draft: "", newProject: null, settings: sid ? settings : {} });
    setSkillMenuDismissed(false);
    if (!sid) {
      try {
        const planMode = effectiveCommandPlanMode(
          planActivation,
          pickedPlanMode,
          planModeOverrideRef.current,
        );
        if (!composerSelection) throw new Error(m.chat_selected_harness_unavailable());
        sid = (await openNewSession(composerSelection, planMode)).id;
        composers.update(attemptId, { key: `${embedded ? "side:" : ""}${sid}`, sessionId: sid, stash });
      } catch (err) {
        const detail = err instanceof Error ? err.message : String(err);
        const returned = composers.fail(attemptId, err instanceof RejectedResponseError ? "refused" : "unconfirmed", detail);
        if (returned && inSourceScope()) setSettingsError(m.chat_bash_failed({ error: ltr(detail) }));
        return;
      }
    }
    const localId = `${LOCAL_PREFIX}shell-${Date.now()}`;
    dispatch({ type: "localShell", sessionId: sid, id: localId, command });
    if (inSourceScope()) pinTranscriptToBottom();
    try {
      const { message } = await mutRunShellCommand.runAsHeadlessPromise(workspace, sid, command, {});
      composers.settle(attemptId);
      dispatch({ type: "upsertMessage", sessionId: sid, message });
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      if (!(err instanceof RejectedResponseError)) {
        composers.fail(attemptId, "unconfirmed", detail);
        dispatch({ type: "removeLocal", sessionId: sid, messageId: localId });
        return;
      }
      composers.settle(attemptId);
      dispatch({
        type: "localShell",
        sessionId: sid,
        id: localId,
        command,
        error: m.chat_bash_failed({ error: ltr(detail) }),
      });
    }
  }

  return runShell;
}
