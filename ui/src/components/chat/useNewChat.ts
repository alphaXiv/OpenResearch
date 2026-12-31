import { useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { flushSync } from "react-dom";
import type { AgentSelection, ChatMessage } from "@/api/api";
import type { Chat } from "./useChat";
import type { ComposerEditorHandle } from "./ComposerEditor";
import type { Composer } from "./useComposer";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutCreateChatSession, mutOpenSideChat } from "@/mutations/chat";
import { mutCreateScratchProject, mutUpdateProject } from "@/mutations/projects";
import { mutSetChatLitSources } from "@/mutations/settings";
import { syncChatSessions } from "@/queries/chat";
import { EMPTY_COMPOSER_STASH } from "@/utils/chat/composerStash";
import { errorText } from "@/utils/errorText";
import { showAlert } from "@/utils/showAlert";

function useComposerFocus(
  composerRef: RefObject<ComposerEditorHandle | null>,
  nonce: number,
  ready: boolean,
  projectId: string,
  activeId: string | null,
): (projectId: string) => void {
  const [newChatProject, setNewChatProject] = useState<string | null>(null);
  const focusedNonce = useRef(0);
  useEffect(() => {
    const newChatPending = newChatProject === projectId && activeId === null;
    const composerPending = nonce !== 0 && nonce !== focusedNonce.current;
    if ((!newChatPending && !composerPending) || !ready) return undefined;
    // The welcome dialog restores its previous focus on unmount; run after that.
    const frame = window.requestAnimationFrame(() => {
      if (document.activeElement?.closest("[role=search]")) {
        focusedNonce.current = nonce;
        if (newChatPending) setNewChatProject(null);
        return;
      }
      const composer = composerRef.current;
      if (!composer?.dom) return;
      composer.focus();
      if (!composer.dom.contains(document.activeElement)) return;
      focusedNonce.current = nonce;
      if (newChatPending) setNewChatProject(null);
      composer.focus("end");
      composer.dom.scrollIntoView({ block: "nearest" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [composerRef, nonce, newChatProject, projectId, activeId, ready]);
  return setNewChatProject;
}

export type NewChat = ReturnType<typeof useNewChat>;

export function useNewChat(
  { projectId, activeId, mainView, embedded, sideParentSessionId, sessionsOptions, setSessions, projectVisitRef, scopeRef, onActiveSessionChangeRef }: Chat,
  { stashKey, newProject, setNewProject, composerRef }: Composer,
  { focusNonce, focusable }: { focusNonce: number; focusable: boolean },
) {
  const workspace = useWorkspace();
  const { composers, queryClient, isCurrentScope, call, queries: { listProjectsQuery }, requests: { newChat } } = workspace;
  const [litDraft, setLitDraft] = useState<{ projectId: string; disabled: string[] | null }>({ projectId, disabled: null });
  const draftLitSources = litDraft.projectId === projectId ? litDraft.disabled : null;

  const [launch, setLaunch] = useState<{ projectId: string; sessionId: string | null; reached?: boolean; left?: boolean; message: ChatMessage } | null>(null);
  const launchHere = mainView === "chat" && launch?.projectId === projectId
    && (activeId === launch.sessionId || (activeId === null && !launch.reached));
  if (launch && !launch.left && !launchHere) setLaunch({ ...launch, left: true });
  else if (launch?.sessionId && !launch.reached && activeId === launch.sessionId) setLaunch({ ...launch, reached: true });
  const launchingMessage = launch && !launch.left && launchHere ? launch.message : null;

  const requestFocus = useComposerFocus(composerRef, focusNonce, focusable, projectId, activeId);
  useEffect(() => {
    if (embedded) return undefined;
    const take = () => {
      const request = newChat.peek();
      if (request?.projectId !== projectId) return;
      newChat.take();
      scopeRef.current = { ...scopeRef.current };
      setNewProject(request.newProject ? "" : null);
      requestFocus(projectId);
    };
    take();
    return newChat.onSent(take);
  }, [embedded, projectId, newChat, scopeRef, setNewProject, requestFocus]);

  const startNewProject = () => {
    scopeRef.current = { ...scopeRef.current };
    setNewProject("");
    requestFocus(projectId);
    onActiveSessionChangeRef.current(null);
  };
  const startChatIn = (target: string) => {
    if (queryClient.getQueryData(listProjectsQuery().queryKey)?.find((project) => project.id === target)?.unnamed) {
      startNewProject();
      return;
    }
    scopeRef.current = { ...scopeRef.current };
    setNewProject(null, target);
    requestFocus(target);
    onActiveSessionChangeRef.current(null, { projectId: target });
  };

  async function openNewSession(selection: AgentSelection, planMode: boolean | undefined, launchMessage?: ChatMessage) {
    if (launchMessage) setLaunch({ projectId, sessionId: null, message: launchMessage });
    const scope = scopeRef.current;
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
    const session = sideParentSessionId && planMode ? await call("chats.update", { id: opened.id }, { planMode }).then((r) => r.session) : opened;
    const name = newProject?.trim();
    if (created && name) {
      await mutUpdateProject.runAsHeadlessPromise(workspace, session.projectId, { name }, {})
        .catch((error: unknown) => showAlert(errorText(error), "error"));
    }
    setLitDraft({ projectId, disabled: null });
    if (sideParentSessionId && draftLitSources !== null) {
      await mutSetChatLitSources.runAsHeadlessPromise(workspace, session.id, draftLitSources, {});
    }
    const visiting = isCurrentScope(sessionsOptions.queryKey) && projectVisitRef.current === visit;
    if (visiting && session.projectId === projectId) {
      setSessions((current) => [session, ...current.filter((row) => row.id !== session.id)]);
      if (!queryClient.getQueryData(sessionsOptions.queryKey)) void syncChatSessions(workspace, projectId, true);
    }
    if (visiting && scopeRef.current === scope) {
      const typed = composers.stashOf(stashKey);
      composers.edit(stashKey, EMPTY_COMPOSER_STASH);
      composers.edit(`${embedded ? "side:" : ""}${session.id}`, { ...typed, settings: {}, newProject: null });
      if (launchMessage) flushSync(() => setLaunch((current) => current?.message === launchMessage ? { ...current, sessionId: session.id } : current));
      onActiveSessionChangeRef.current(session.id, { replace: true, projectId: session.projectId, launching: Boolean(launchMessage) });
      scopeRef.current = { ...scope, activeId: session.id };
    }
    return session;
  }

  return {
    draftLitSources, setDraftLitSources: (disabled: string[] | null) => setLitDraft({ projectId, disabled }),
    launchMessages: useMemo(() => launchingMessage && [launchingMessage], [launchingMessage]),
    endLaunch: () => setLaunch(null),
    startNewProject, startChatIn, openNewSession,
  };
}
