import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { DEMO_PROJECT_ID, DEMO_RUN_EXPERIMENT_PROMPT, DEMO_SEEDED_LEAF_IDS } from "@/api/api";
import type { ComposerEditorHandle } from "./ComposerEditor";
import type { Chat } from "./useChat";
import { useWorkspace } from "@/hooks/useWorkspace";
import { bashCommand } from "@/utils/chat/bashCommand";
import { slashCommandContext } from "@/utils/chat/composerCommands";
import type { ComposerStash } from "@/utils/chat/composerStash";
import { fileMentionContext } from "@/utils/chat/fileMentions";

export type Composer = ReturnType<typeof useComposer>;

export function useComposer({ projectId, activeId, embedded, sideParentSessionId, sessions, sessionsLoaded }: Chat, sharedDraftKey?: string) {
  const { composers, deletedSessionIds } = useWorkspace();
  const composerRef = useRef<ComposerEditorHandle>(null);
  const mountedRef = useRef(false);
  useLayoutEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);
  const stashKey = sharedDraftKey ?? (embedded
    ? activeId ? `side:${activeId}` : `${projectId}:side:${sideParentSessionId ?? "new"}`
    : activeId ?? `${projectId}:new`);
  const stash = useSyncExternalStore(composers.subscribe, () => composers.stashOf(stashKey));
  const { draft } = stash;
  const edit = useCallback((change: Partial<ComposerStash>) => composers.edit(stashKey, change), [composers, stashKey]);
  const setNewProject = useCallback(
    (name: string | null, target = projectId) => composers.edit(`${target}:new`, { newProject: name }),
    [composers, projectId],
  );
  const allAttempts = useSyncExternalStore(composers.subscribe, composers.attempts);

  const [menuDismissed, setMenuDismissed] = useState(false);
  const [cursor, setCursor] = useState(0);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const erredSession = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    if (erredSession.current === activeId) return;
    erredSession.current = activeId;
    setSettingsError(null);
  }, [activeId]);

  const seededPrompt = !embedded && sessionsLoaded && sessions.length === 0 ? composers.composerSeed(projectId) : null;
  const prefillOffer = projectId === DEMO_PROJECT_ID && !embedded && sessions.length > 0
    && sessions.every((session) => session.sideParentSessionId || DEMO_SEEDED_LEAF_IDS[session.id] === session.activeLeafId)
    ? DEMO_RUN_EXPERIMENT_PROMPT
    : seededPrompt;
  const prefillScopesRef = useRef(new Map<string, string>());
  const canAnchorPrefill = activeId !== null || seededPrompt !== null;
  const prefillAnchor = prefillScopesRef.current.get(projectId);
  if (prefillOffer !== null && (prefillAnchor === undefined || deletedSessionIds.has(prefillAnchor)) && canAnchorPrefill) {
    prefillScopesRef.current.set(projectId, stashKey);
  }
  const prefill = stashKey === prefillScopesRef.current.get(projectId) ? prefillOffer : null;
  useEffect(() => {
    if (sessions.length > 0) composers.forgetComposerSeed(projectId);
  }, [composers, projectId, sessions.length]);
  useEffect(() => {
    if (!prefill) return undefined;
    if (!composers.stashOf(stashKey).draft) composers.edit(stashKey, { draft: prefill });
    setMenuDismissed(false);
    setCursor(prefill.length);
    return () => {
      if (composers.stashOf(stashKey).draft === prefill) composers.edit(stashKey, { draft: "" });
    };
  }, [composers, stashKey, prefill]);
  useEffect(() => {
    if (sharedDraftKey) return undefined;
    return () => composers.leave(stashKey);
  }, [composers, stashKey, sharedDraftKey]);

  const shellCommand = bashCommand(draft);
  const bashMode = shellCommand !== null;
  const mentionContext = bashMode ? null : fileMentionContext(draft, cursor);
  return {
    ...stash, stashKey, edit, setNewProject, composerRef, mountedRef,
    attempts: allAttempts.filter((attempt) => attempt.key === stashKey || (activeId !== null && attempt.sessionId === activeId)),
    menuDismissed, setMenuDismissed, cursor, setCursor, settingsError, setSettingsError,
    shellCommand, bashMode, slashContext: slashCommandContext(draft, cursor),
    mentionContext, mentionQuery: mentionContext?.end === cursor ? mentionContext.query : null,
    bareLitReview: /^\s*\/lit-review\s*$/i.test(draft),
  };
}
