import { useCallback, useEffect } from "react";
import type { Project } from "@/api/api";
import type { ComposerDraft } from "./useComposerDraft";
import { useWorkspace } from "./useWorkspace";

export function useStartChat({ projectId, embedded, composer, sidebarProjects, requestNewChatFocus, onActiveSessionChange }: {
  projectId: string;
  embedded: boolean;
  composer: ComposerDraft;
  sidebarProjects: Project[];
  requestNewChatFocus: (projectId: string) => void;
  onActiveSessionChange: (sessionId: string | null, options?: { projectId?: string }) => void;
}) {
  const workspace = useWorkspace();
  const { composerScopeRef, setNewProject } = composer;
  useEffect(() => {
    if (embedded) return undefined;
    const { newChat } = workspace.requests;
    const take = () => {
      const request = newChat.peek();
      if (request?.projectId !== projectId) return;
      newChat.take();
      composerScopeRef.current = { ...composerScopeRef.current };
      setNewProject(request.newProject ? "" : null);
      requestNewChatFocus(projectId);
    };
    take();
    return newChat.onSent(take);
  }, [embedded, projectId, composerScopeRef, workspace.requests, setNewProject, requestNewChatFocus]);
  const startNewProject = useCallback(() => {
    composerScopeRef.current = { ...composerScopeRef.current };
    setNewProject("");
    requestNewChatFocus(projectId);
    onActiveSessionChange(null);
  }, [onActiveSessionChange, projectId, composerScopeRef, setNewProject, requestNewChatFocus]);
  const startChatIn = useCallback((target: string) => {
    if (sidebarProjects.find((project) => project.id === target)?.unnamed) {
      startNewProject();
      return;
    }
    composerScopeRef.current = { ...composerScopeRef.current };
    setNewProject(null, target);
    requestNewChatFocus(target);
    onActiveSessionChange(null, { projectId: target });
  }, [onActiveSessionChange, sidebarProjects, composerScopeRef, startNewProject, setNewProject, requestNewChatFocus]);
  return { startNewProject, startChatIn };
}
