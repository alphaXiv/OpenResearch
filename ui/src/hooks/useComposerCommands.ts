import type { NativeChat } from "@/api/api";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import type { NewChat } from "@/hooks/useNewChat";
import type { PlanMode } from "@/hooks/usePlanMode";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutCompactChatSession, mutImportNativeChat, mutPatchChatSession } from "@/mutations/chat";
import { m } from "@/paraglide/messages.js";
import { lastResponseText, transcriptFileName, transcriptMarkdown } from "@/utils/chat/chatRendering";
import { parseComposerCommand, removeSlashCommand, takesArgument, type ComposerCommandName, type SlashCommandContext } from "@/utils/chat/composerCommands";
import { copyToClipboard } from "@/utils/clipboard";
import { downloadFile } from "@/utils/download";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";

export type ComposerParts = { chat: Chat; composer: Composer; agent: AgentChoice; plan: PlanMode; newChat: NewChat };
export type ComposerCommands = ReturnType<typeof useComposerCommands>;

export function useComposerCommands({
  chat: {
    projectId, activeId, embedded, sideParentSessionId, openSession, messages, busy, dispatch, setSessions,
    projectVisitRef, scopeRef, onActiveSessionChangeRef,
  },
  composer: { draft, goal, edit, composerRef, setMenuDismissed, setSettingsError },
  agent: { composerSelection, activeHarness, planActivation, canRun, openModelPicker },
  plan: { planModeForTurn, togglePlanMode },
  newChat: { startChatIn, openNewSession },
  assistantLabel, onOpenSideChat, showResumeDialog,
}: ComposerParts & {
  assistantLabel: string;
  onOpenSideChat?: (parentSessionId: string, question: string) => void;
  showResumeDialog: (onImport: (chat: NativeChat) => void) => void;
}) {
  const workspace = useWorkspace();

  function runDraftCommand(): boolean {
    const text = draft.trim();
    const command = parseComposerCommand(text, planActivation);
    const goalCommand = command?.name === "goal";
    if (goalCommand && !command.prompt) {
      edit({ draft: "", goal: true });
      setMenuDismissed(false);
      return true;
    }
    if ((goalCommand || goal) && /^(clear|none|off)$/i.test(goalCommand ? command.prompt : text)) {
      edit({ draft: "", goal: false });
      void clearGoal();
      return true;
    }
    if (!command || command.name === "plan" || goalCommand) return false;
    if (command.name !== "side" || !command.prompt) edit({ draft: takesArgument(command.name) ? "" : command.prompt });
    setMenuDismissed(false);
    runComposerCommand(command.name, command.prompt);
    return true;
  }

  function runComposerCommand(name: ComposerCommandName, argument = ""): boolean {
    switch (name) {
      case "plan":
        void togglePlanMode();
        return false;
      case "new":
        if (embedded) {
          const parent = openSession?.id ?? sideParentSessionId;
          if (parent) onOpenSideChat?.(parent, "");
        } else startChatIn(projectId);
        return false;
      case "resume":
        showResumeDialog((chat) => void importChat(chat));
        return true;
      case "model":
        openModelPicker();
        return true;
      case "compact":
        void compactSession();
        return false;
      case "goal":
        edit({ goal: true });
        return false;
      case "side":
        if (embedded) showAlert(m.side_chat_main_only(), "info");
        else if (!openSession || !onOpenSideChat) showAlert(m.side_chat_needs_a_chat(), "info");
        else onOpenSideChat(openSession.id, argument);
        return false;
      case "copy": {
        const tail = messages.at(-1);
        const streamingTail = busy && tail?.role === "assistant" && !tail.completedAt;
        const text = lastResponseText(streamingTail ? messages.slice(0, -1) : messages);
        if (text) void copyToClipboard(text);
        else showAlert(m.chat_nothing_to_copy(), "info");
        return false;
      }
      case "export": {
        const title = openSession?.title?.trim() || m.chat_untitled();
        const markdown = openSession && transcriptMarkdown(title, messages, { user: m.chat_export_you(), assistant: assistantLabel });
        if (markdown) downloadFile(transcriptFileName(title), new Blob([markdown], { type: "text/markdown;charset=utf-8" }));
        else showAlert(m.chat_nothing_to_export(), "info");
        return false;
      }
      default:
        return name satisfies never;
    }
  }

  async function importChat(chat: NativeChat) {
    setSettingsError(null);
    const visit = projectVisitRef.current;
    const openChat = onActiveSessionChangeRef.current;
    try {
      const session = await mutImportNativeChat.runAsHeadlessPromise(workspace, projectId, chat, {});
      if (projectVisitRef.current !== visit) return;
      setSessions((current) => [session, ...current.filter((row) => row.id !== session.id)]);
      openChat(session.id, { projectId: session.projectId });
    } catch (error) {
      if (projectVisitRef.current !== visit) return;
      setSettingsError(m.chat_import_failed({ error: ltr(errorText(error)) }));
    }
  }

  async function clearGoal() {
    const sourceScope = scopeRef.current;
    setSettingsError(null);
    let sessionId = activeId;
    if (!sessionId) {
      if (!canRun || !composerSelection) {
        setSettingsError(m.chat_selected_harness_unavailable());
        return;
      }
      try {
        sessionId = (await openNewSession(composerSelection, planModeForTurn())).id;
      } catch (error) {
        setSettingsError(m.chat_goal_failed({ error: ltr(errorText(error)) }));
        return;
      }
    }
    try {
      await mutPatchChatSession.runAsHeadlessPromise(workspace, { id: sessionId, projectId }, { goal: null }, {});
      showAlert(m.chat_goal_cleared(), "success");
    } catch (error) {
      if (scopeRef.current.activeId !== sourceScope.activeId) return;
      setSettingsError(m.chat_goal_failed({ error: ltr(errorText(error)) }));
    }
  }

  async function compactSession() {
    if (!activeHarness?.supportsCompaction) return;
    const sessionId = activeId;
    if (!sessionId) {
      showAlert(m.chat_nothing_to_compact(), "info");
      return;
    }
    if (busy) {
      setSettingsError(m.chat_compact_busy());
      return;
    }
    setSettingsError(null);
    const sourceScope = scopeRef.current;
    try {
      // SSE may deliver the final result before this initial progress response.
      const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, sessionId, {});
      dispatch({ type: "upsertMessage", sessionId, message, onlyIfMissing: true });
    } catch (error) {
      if (scopeRef.current.activeId !== sourceScope.activeId) return;
      setSettingsError(m.chat_compact_failed({ error: ltr(errorText(error)) }));
    }
  }

  function activateComposerCommand(name: ComposerCommandName, text: string, context: SlashCommandContext) {
    const next = removeSlashCommand(text, context);
    edit({ draft: next.text });
    setMenuDismissed(true);
    if (runComposerCommand(name)) return;
    composerRef.current?.setText(next.text, next.cursor);
  }

  return { runDraftCommand, activateComposerCommand, clearGoal, compactSession };
}
