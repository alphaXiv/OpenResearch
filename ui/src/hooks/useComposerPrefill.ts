import { useEffect, useRef, type Dispatch, type SetStateAction } from "react";
import { DEMO_PROJECT_ID, DEMO_RUN_EXPERIMENT_PROMPT, DEMO_SEEDED_LEAF_IDS } from "@/api/api";
import type { ProjectSessions } from "./useProjectSessions";
import { useWorkspace } from "./useWorkspace";

export function useComposerPrefill({ projectId, activeId, embedded, stashKey, projectSessions, setSkillMenuDismissed, setComposerCursor }: {
  projectId: string;
  activeId: string | null;
  embedded: boolean;
  stashKey: string;
  projectSessions: ProjectSessions;
  setSkillMenuDismissed: Dispatch<SetStateAction<boolean>>;
  setComposerCursor: Dispatch<SetStateAction<number>>;
}) {
  const { composers, deletedSessionIds } = useWorkspace();
  const { sessions, sessionsLoaded } = projectSessions;
  const seededPrompt = !embedded && sessionsLoaded && sessions.length === 0 ? composers.composerSeed(projectId) : null;
  const composerPrefillOffer =
    projectId === DEMO_PROJECT_ID && !embedded &&
      sessions.length > 0 &&
      sessions.every((session) => session.sideParentSessionId || DEMO_SEEDED_LEAF_IDS[session.id] === session.activeLeafId)
      ? DEMO_RUN_EXPERIMENT_PROMPT
      : seededPrompt;
  const prefillScopesRef = useRef(new Map<string, string>());
  const canAnchorPrefill = activeId !== null || seededPrompt !== null;
  const prefillAnchor = prefillScopesRef.current.get(projectId);
  if (composerPrefillOffer !== null && (prefillAnchor === undefined || deletedSessionIds.has(prefillAnchor)) && canAnchorPrefill) {
    prefillScopesRef.current.set(projectId, stashKey);
  }
  useEffect(() => {
    if (sessions.length > 0) composers.forgetComposerSeed(projectId);
  }, [composers, projectId, sessions.length]);
  const composerPrefill = stashKey === prefillScopesRef.current.get(projectId) ? composerPrefillOffer : null;
  useEffect(() => {
    if (!composerPrefill) return undefined;
    if (!composers.stashOf(stashKey).draft) composers.edit(stashKey, { draft: composerPrefill });
    setSkillMenuDismissed(false);
    setComposerCursor(composerPrefill.length);
    return () => {
      if (composers.stashOf(stashKey).draft === composerPrefill) composers.edit(stashKey, { draft: "" });
    };
  }, [composers, stashKey, composerPrefill, setSkillMenuDismissed, setComposerCursor]);
}
