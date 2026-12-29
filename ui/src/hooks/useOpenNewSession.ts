import type { Dispatch, RefObject, SetStateAction } from "react";
import { flushSync } from "react-dom";
import type { AgentSelection as ModelSelection, ChatMessage, ChatSession } from "@/api/api";
import { syncChatSessions } from "@/queries/chat";
import { mutOpenSideChat, mutCreateChatSession } from "@/mutations/chat";
import { mutUpdateProject, mutCreateScratchProject } from "@/mutations/projects";
import { mutSetChatLitSources } from "@/mutations/settings";
import { EMPTY_COMPOSER_STASH } from "@/utils/chat/composerStash";
import { errorText } from "@/utils/errorText";
import { showAlert } from "@/utils/showAlert";
import type { ChatLaunch } from "./useChatLaunch";
import type { ComposerDraft } from "./useComposerDraft";
import type { ProjectSessions } from "./useProjectSessions";
import { useWorkspace } from "./useWorkspace";

export type OpenNewSession = (selection: ModelSelection, planMode: boolean | undefined, launchMessage?: ChatMessage) => Promise<ChatSession>;

export function useOpenNewSession({
  projectId, embedded, sideParentSessionId, composer, projectSessions, draftLitSources, setLitDraft, setLaunch, onActiveSessionChangeRef,
}: {
  projectId: string;
  embedded: boolean;
  sideParentSessionId?: string;
  composer: ComposerDraft;
  projectSessions: ProjectSessions;
  draftLitSources: string[] | null;
  setLitDraft: (draft: { projectId: string; disabled: string[] | null }) => void;
  setLaunch: Dispatch<SetStateAction<ChatLaunch | null>>;
  onActiveSessionChangeRef: RefObject<(sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => void>;
}): OpenNewSession {
  const workspace = useWorkspace();
  const { composers, queryClient, isCurrentScope, api: { patchChatSession } } = workspace;
  const { stashKey, newProject, composerScopeRef } = composer;
  const { sessionsOptions, setSessions, projectVisitRef } = projectSessions;

  async function openNewSession(selection: ModelSelection, planMode: boolean | undefined, launchMessage?: ChatMessage) {
    const scope = composerScopeRef.current;
    const visit = projectVisitRef.current;
    const created = newProject !== null ? await mutCreateScratchProject.runAsHeadlessPromise(workspace, {}) : null;
    const opened = sideParentSessionId
      ? await mutOpenSideChat.runAsHeadlessPromise(workspace, sideParentSessionId, selection, {})
      : await mutCreateChatSession.runAsHeadlessPromise(workspace, created?.id ?? projectId, selection.harness, {
        profile: selection.profile,
        model: selection.model,
        serviceTier: selection.serviceTier,
        permissionMode: selection.permissionMode,
        planMode,
        reasoningLevel: selection.reasoningLevel,
        disabledLitSources: draftLitSources ?? undefined,
      }, {});
    const session = sideParentSessionId && planMode ? await patchChatSession(opened.id, { planMode }) : opened;
    const name = newProject?.trim();
    if (created && name) {
      await mutUpdateProject.runAsHeadlessPromise(workspace, session.projectId, { name }, {})
        .catch((error: unknown) => showAlert(errorText(error), "error"));
    }
    setLitDraft({ projectId, disabled: null });
    if (sideParentSessionId && draftLitSources !== null) {
      await mutSetChatLitSources.runAsHeadlessPromise(workspace, session.id, draftLitSources, {});
    }
    const here = session.projectId === projectId;
    if (here && isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit) {
      setSessions((cur) => [session, ...cur.filter((row) => row.id !== session.id)]);
      if (!queryClient.getQueryData(sessionsOptions.queryKey)) void syncChatSessions(workspace, projectId, true);
    }
    if (isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit && composerScopeRef.current === scope) {
      const typed = composers.stashOf(stashKey);
      composers.edit(stashKey, EMPTY_COMPOSER_STASH);
      composers.edit(`${embedded ? "side:" : ""}${session.id}`, { ...typed, settings: {}, newProject: null });
      if (launchMessage) flushSync(() => setLaunch((current) => current?.message === launchMessage ? { ...current, sessionId: session.id } : current));
      onActiveSessionChangeRef.current(session.id, { replace: true, projectId: session.projectId, launching: Boolean(launchMessage) });
      composerScopeRef.current = { ...scope, activeId: session.id };
    }
    return session;
  }

  return openNewSession;
}
