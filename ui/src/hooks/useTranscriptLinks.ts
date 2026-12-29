import { useCallback, useMemo } from "react";
import type { ChatLinks } from "@/components/chat/ChatLinks";
import { errorText } from "@/utils/errorText";
import { showAlert } from "@/utils/showAlert";
import type { TabOpenIntent } from "@/utils/tabPreview";
import type { ComposerDraft } from "./useComposerDraft";
import type { ProjectSessions } from "./useProjectSessions";
import { useWorkspace } from "./useWorkspace";

export function useTranscriptLinks({
  activeId, projectVisitRef, composerScopeRef, chatInfo, onOpenMessage, onOpenDelegate, onOpenPlan, onOpenSubagent, onOpenFile,
}: {
  activeId: string | null;
  projectVisitRef: ProjectSessions["projectVisitRef"];
  composerScopeRef: ComposerDraft["composerScopeRef"];
  chatInfo?: ChatLinks["chat"];
  onOpenMessage?: (cited: string) => void;
  onOpenDelegate?: (sessionId: string, projectId?: string) => void;
  onOpenPlan?: (
    plan: string,
    sessionId: string,
    promptId: string,
    intent: TabOpenIntent,
  ) => void;
  onOpenSubagent?: (
    sessionId: string,
    spawnPartId: string,
    label: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  onOpenFile?: (
    path: string,
    sessionId: string | undefined,
    line: number | undefined,
    exp: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
}) {
  const { getChatSession } = useWorkspace().api;
  const chatLinks = useMemo<ChatLinks | null>(
    () => (chatInfo && onOpenDelegate && onOpenMessage ? { chat: chatInfo, onOpenChat: onOpenDelegate, onOpenMessage } : null),
    [chatInfo, onOpenDelegate, onOpenMessage],
  );
  const openPlan = useMemo(
    () =>
      onOpenPlan && activeId
        ? (plan: string, promptId: string, intent: TabOpenIntent) =>
          onOpenPlan(plan, activeId, promptId, intent)
        : undefined,
    [onOpenPlan, activeId],
  );

  const openSubagent = useMemo(
    () =>
      onOpenSubagent && activeId
        ? (spawnPartId: string, label: string | undefined, intent: TabOpenIntent) =>
          onOpenSubagent(activeId, spawnPartId, label, intent)
        : undefined,
    [onOpenSubagent, activeId],
  );

  const openFileInSession = useMemo(
    () =>
      onOpenFile &&
      ((
        path: string,
        line: number | undefined,
        exp: string | undefined,
        ref: string | undefined,
        intent: TabOpenIntent,
      ) => onOpenFile(path, activeId ?? undefined, line, exp, ref, intent)),
    [onOpenFile, activeId],
  );

  const openSpawnedSession = useCallback(
    async (sessionId: string) => {
      const visit = projectVisitRef.current;
      const scope = composerScopeRef.current;
      try {
        const session = await getChatSession(sessionId);
        if (projectVisitRef.current !== visit || composerScopeRef.current !== scope) return;
        onOpenDelegate?.(sessionId, session.projectId);
      } catch (error) {
        if (projectVisitRef.current !== visit || composerScopeRef.current !== scope) return;
        showAlert(errorText(error), "error");
      }
    },
    [onOpenDelegate, getChatSession, projectVisitRef, composerScopeRef],
  );
  const openSpawnedSessionInBackground = useCallback((sessionId: string) => { void openSpawnedSession(sessionId); }, [openSpawnedSession]);

  return { chatLinks, openPlan, openSubagent, openFileInSession, openSpawnedSessionInBackground };
}
