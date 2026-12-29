import { useCallback, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { citedAttachments, type ComposerStash } from "@/utils/chat/composerStash";
import { useWorkspace } from "./useWorkspace";

export type ComposerDraft = ReturnType<typeof useComposerDraft>;

export function useComposerDraft({ projectId, activeId, mainView, embedded, sideParentSessionId }: {
  projectId: string;
  activeId: string | null;
  mainView: string;
  embedded: boolean;
  sideParentSessionId?: string;
}) {
  const { composers } = useWorkspace();
  const stashKey = embedded
    ? activeId ? `side:${activeId}` : `${projectId}:side:${sideParentSessionId ?? "new"}`
    : activeId ?? `${projectId}:new`;
  const { draft, attachments, annotations, missing, goal: goalArmed, settings, newProject } = useSyncExternalStore(composers.subscribe, () => composers.stashOf(stashKey));
  const edit = useCallback((change: Partial<ComposerStash>) => composers.edit(stashKey, change), [composers, stashKey]);
  const allAttempts = useSyncExternalStore(composers.subscribe, composers.attempts);
  const attempts = allAttempts.filter((attempt) => attempt.key === stashKey || (activeId !== null && attempt.sessionId === activeId));
  const composerScopeRef = useRef({ projectId, activeId, mainView });
  const composerMountedRef = useRef(false);
  useLayoutEffect(() => {
    composerMountedRef.current = true;
    return () => { composerMountedRef.current = false; };
  }, []);
  if (composerScopeRef.current.projectId !== projectId
    || composerScopeRef.current.activeId !== activeId
    || composerScopeRef.current.mainView !== mainView) {
    composerScopeRef.current = { projectId, activeId, mainView };
  }
  const cited = citedAttachments(draft, attachments, composers.uploads.get);
  const setNewProject = useCallback(
    (name: string | null, target = projectId) => composers.edit(`${target}:new`, { newProject: name }),
    [composers, projectId],
  );
  return {
    stashKey, draft, attachments, annotations, missing, goalArmed, settings, newProject, cited,
    edit, setNewProject, attempts, composerScopeRef, composerMountedRef,
  };
}
