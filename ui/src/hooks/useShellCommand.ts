import { RejectedResponseError } from "@/api/api";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import type { NewChat } from "@/hooks/useNewChat";
import type { PlanMode } from "@/hooks/usePlanMode";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutRunShellCommand } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { LOCAL_PREFIX } from "@/queries/chatState";
import { effectiveCommandPlanMode } from "@/utils/chat/composerCommands";
import { EMPTY_COMPOSER_STASH } from "@/utils/chat/composerStash";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";

export function useShellCommand(
  { activeId, embedded, busy, dispatch, scopeRef }: Chat,
  { stashKey, draft, newProject, settings, shellCommand: command, setMenuDismissed, setSettingsError }: Composer,
  { switchingAgent, canRun, composerSelection, planActivation, pickedPlanMode }: AgentChoice,
  { planOverrideRef }: PlanMode,
  { openNewSession }: NewChat,
  pinToBottom: () => void,
) {
  const workspace = useWorkspace();
  const { composers } = workspace;

  return async function runShell() {
    if (switchingAgent || !command) return;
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
    const sourceScope = scopeRef.current;
    const inSourceScope = () => {
      const { current } = scopeRef;
      return current.projectId === sourceScope.projectId
        && current.activeId === sid
        && current.mainView === sourceScope.mainView;
    };
    const attemptId = `sh_${crypto.randomUUID()}`;
    const stash = { ...EMPTY_COMPOSER_STASH, draft, newProject };
    composers.begin({ id: attemptId, key: stashKey, sessionId: sid, stash: { ...stash, settings: sid ? {} : settings } }, { ...composers.stashOf(stashKey), draft: "", newProject: null, settings: sid ? settings : {} });
    setMenuDismissed(false);
    if (!sid) {
      try {
        const planMode = effectiveCommandPlanMode(planActivation, pickedPlanMode, planOverrideRef.current);
        if (!composerSelection) throw new Error(m.chat_selected_harness_unavailable());
        sid = (await openNewSession(composerSelection, planMode)).id;
        composers.update(attemptId, { key: `${embedded ? "side:" : ""}${sid}`, sessionId: sid, stash });
      } catch (error) {
        const detail = errorText(error);
        const returned = composers.fail(attemptId, error instanceof RejectedResponseError ? "refused" : "unconfirmed", detail);
        if (returned && inSourceScope()) setSettingsError(m.chat_bash_failed({ error: ltr(detail) }));
        return;
      }
    }
    const localId = `${LOCAL_PREFIX}shell-${Date.now()}`;
    dispatch({ type: "localShell", sessionId: sid, id: localId, command });
    if (inSourceScope()) pinToBottom();
    try {
      const { message } = await mutRunShellCommand.runAsHeadlessPromise(workspace, sid, command, {});
      composers.settle(attemptId);
      dispatch({ type: "upsertMessage", sessionId: sid, message });
    } catch (error) {
      const detail = errorText(error);
      if (!(error instanceof RejectedResponseError)) {
        composers.fail(attemptId, "unconfirmed", detail);
        dispatch({ type: "removeLocal", sessionId: sid, messageId: localId });
        return;
      }
      composers.settle(attemptId);
      dispatch({ type: "localShell", sessionId: sid, id: localId, command, error: m.chat_bash_failed({ error: ltr(detail) }) });
    }
  };
}
