import type { Dispatch, RefObject, SetStateAction } from "react";
import type { NativeChat } from "@/api/api";
import type { ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import { m } from "@/paraglide/messages.js";
import { mutPatchChatSession, mutImportNativeChat, mutCompactChatSession } from "@/mutations/chat";
import { lastResponseText, transcriptFileName, transcriptMarkdown } from "@/utils/chat/chatRendering";
import {
  effectiveCommandPlanMode,
  removeSlashCommand,
  type ComposerCommandName,
  type SlashCommandContext,
} from "@/utils/chat/composerCommands";
import { copyToClipboard } from "@/utils/clipboard";
import { downloadFile } from "@/utils/download";
import { autoDir, ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";
import type { ActiveChat } from "./useActiveChat";
import type { AgentSelectionState } from "./useAgentSelection";
import type { ComposerDraft } from "./useComposerDraft";
import type { OpenNewSession } from "./useOpenNewSession";
import type { PlanMode } from "./usePlanMode";
import type { ProjectSessions } from "./useProjectSessions";
import { useWorkspace } from "./useWorkspace";

export type ComposerCommands = ReturnType<typeof useComposerCommands>;

export function useComposerCommands({
  projectId, embedded, sideParentSessionId, chat, composer, composerRef, agent, plan, projectSessions, assistantLabel, openNewSession,
  startChatIn, onOpenSideChat, showResumeDialog, onActiveSessionChange, openModelPicker, setSkillMenuDismissed, setSettingsError,
}: {
  projectId: string;
  embedded: boolean;
  sideParentSessionId?: string;
  chat: ActiveChat;
  composer: ComposerDraft;
  composerRef: RefObject<ComposerEditorHandle | null>;
  agent: AgentSelectionState;
  plan: PlanMode;
  projectSessions: ProjectSessions;
  assistantLabel: string;
  openNewSession: OpenNewSession;
  startChatIn: (projectId: string) => void;
  onOpenSideChat?: (parentSessionId: string, question: string) => void;
  showResumeDialog: (onImport: (chat: NativeChat) => void) => void;
  onActiveSessionChange: (sessionId: string, options: { projectId: string }) => void;
  openModelPicker: () => void;
  setSkillMenuDismissed: Dispatch<SetStateAction<boolean>>;
  setSettingsError: (error: string | null) => void;
}) {
  const workspace = useWorkspace();
  const { activeId, openSession, messages, busy, dispatch } = chat;
  const { edit, composerScopeRef } = composer;
  const { composerSelection, activeHarness, planActivation, pickedPlanMode, canRun } = agent;
  const { planModeOverrideRef, togglePlanMode } = plan;
  const { setSessions, projectVisitRef } = projectSessions;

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
        showResumeDialog((chat) => { void importChat(chat); });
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
        openSide(argument);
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
        const markdown = openSession
          ? transcriptMarkdown(title, messages, {
            user: m.chat_export_you(),
            assistant: assistantLabel,
          })
          : null;
        if (markdown) downloadFile(transcriptFileName(title), new Blob([markdown], { type: "text/markdown;charset=utf-8" }));
        else showAlert(m.chat_nothing_to_export(), "info");
        return false;
      }
      default:
        return name satisfies never;
    }
  }

  function openSide(question: string) {
    if (embedded) showAlert(m.side_chat_main_only(), "info");
    else if (!openSession || !onOpenSideChat) showAlert(m.side_chat_needs_a_chat(), "info");
    else onOpenSideChat(openSession.id, question);
  }

  async function importChat(chat: NativeChat) {
    setSettingsError(null);
    const visit = projectVisitRef.current;
    try {
      const session = await mutImportNativeChat.runAsHeadlessPromise(workspace, projectId, chat, {});
      if (projectVisitRef.current !== visit) return;
      setSessions((current) => [session, ...current.filter((row) => row.id !== session.id)]);
      onActiveSessionChange(session.id, { projectId: session.projectId });
    } catch (err) {
      if (projectVisitRef.current !== visit) return;
      setSettingsError(m.chat_import_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  async function setGoal(argument: string) {
    const wanted = argument.trim();
    if (!wanted) {
      const goal = openSession?.goal?.trim();
      showAlert(goal ? m.chat_goal_current({ goal: autoDir(goal) }) : m.chat_goal_none(), "info");
      return;
    }
    const sourceScope = composerScopeRef.current;
    const inSourceScope = () => composerScopeRef.current.activeId === sourceScope.activeId;
    setSettingsError(null);
    let sessionId = activeId;
    if (!sessionId) {
      if (!canRun || !composerSelection) {
        setSettingsError(m.chat_selected_harness_unavailable());
        return;
      }
      try {
        sessionId = (await openNewSession(
          composerSelection,
          effectiveCommandPlanMode(planActivation, pickedPlanMode, planModeOverrideRef.current),
        )).id;
      } catch (err) {
        setSettingsError(m.chat_goal_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
        return;
      }
    }
    const clearing = /^(clear|none|off)$/i.test(wanted);
    try {
      await mutPatchChatSession.runAsHeadlessPromise(workspace, { id: sessionId, projectId }, { goal: clearing ? null : wanted }, {});
      showAlert(clearing ? m.chat_goal_cleared() : m.chat_goal_set(), "success");
    } catch (err) {
      if (!inSourceScope()) return;
      setSettingsError(m.chat_goal_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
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
    const sourceScope = composerScopeRef.current;
    try {
      // SSE may deliver the final result before this initial progress response.
      const { message } = await mutCompactChatSession.runAsHeadlessPromise(workspace, sessionId, {});
      dispatch({ type: "upsertMessage", sessionId, message, onlyIfMissing: true });
    } catch (err) {
      if (composerScopeRef.current.activeId !== sourceScope.activeId) return;
      setSettingsError(m.chat_compact_failed({ error: ltr(err instanceof Error ? err.message : String(err)) }));
    }
  }

  function activateComposerCommand(name: ComposerCommandName, text: string, context: SlashCommandContext) {
    const next = removeSlashCommand(text, context);
    edit({ draft: next.text });
    setSkillMenuDismissed(true);
    if (runComposerCommand(name)) return;
    composerRef.current?.setText(next.text, next.cursor);
  }

  return { setGoal, compactSession, runComposerCommand, activateComposerCommand };
}
