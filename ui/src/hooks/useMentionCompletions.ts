import { useEffect, useMemo, useState, type Dispatch, type RefObject, type SetStateAction } from "react";
import { useQuery } from "@tanstack/react-query";
import { matchesKeyboardEvent } from "@tanstack/react-hotkeys";
import type { ChatSession } from "@/api/api";
import type { ChatLinks } from "@/components/chat/ChatLinks";
import type { ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import type { MentionMatch } from "@/components/chat/MentionMenu";
import { m } from "@/paraglide/messages.js";
import {
  fileMentionContext,
  insertFileMention,
  insertMentionToken,
  matchFileMentions,
  mentionCandidates,
  paperToken,
} from "@/utils/chat/fileMentions";
import { useDebouncedValue } from "./useDebouncedValue";
import { useMachines } from "./useMachines";
import { useWorkspace } from "./useWorkspace";

export type MentionCompletions = ReturnType<typeof useMentionCompletions>;

export function useMentionCompletions({
  draft, composerCursor, bashMode, skillMenuDismissed, setSkillMenuDismissed, projectId, activeId, sessions, chatInfo, composerRef,
}: {
  draft: string;
  composerCursor: number;
  bashMode: boolean;
  skillMenuDismissed: boolean;
  setSkillMenuDismissed: Dispatch<SetStateAction<boolean>>;
  projectId: string;
  activeId: string | null;
  sessions: ChatSession[];
  chatInfo?: ChatLinks["chat"];
  composerRef: RefObject<ComposerEditorHandle | null>;
}) {
  const { getCodeTreeQuery } = useWorkspace().queries;
  const { owner } = useMachines();
  const [mentionIdx, setMentionIdx] = useState(0);
  const mentionContext = bashMode ? null : fileMentionContext(draft, composerCursor);
  const mentionQuery = mentionContext?.end === composerCursor ? mentionContext.query : null;
  const mentionTree = useQuery({
    ...getCodeTreeQuery(projectId, activeId ? { sessionId: activeId } : {}),
    enabled: mentionQuery !== null || /(^|\s)@\S/.test(draft),
  });
  const mentionEntries = mentionTree.data?.entries;
  const mentionPool = useMemo(() => mentionCandidates(mentionEntries ?? []), [mentionEntries]);
  const libraryUserId = owner.queries.useOpenResearchAccount().data?.user?.id;
  const searchesBeyondFiles = mentionQuery !== null && !mentionQuery.includes("/");
  const paperSearch = useDebouncedValue(mentionQuery ?? "", 200);
  const mentionPapers = useQuery({
    queryKey: owner.workspaceKey("mentionPapers", libraryUserId, paperSearch),
    queryFn: ({ signal }) => owner.api.getAlphaXivPapers(null, null, paperSearch || undefined, signal),
    enabled: Boolean(libraryUserId) && searchesBeyondFiles,
    staleTime: 60_000,
    retry: false,
  }, owner.queryClient);
  const mentionMatches = useMemo((): MentionMatch[] => {
    if (mentionQuery === null || skillMenuDismissed) return [];
    const files = matchFileMentions(mentionPool, mentionQuery).map((match) => ({ kind: "file" as const, ...match }));
    if (!searchesBeyondFiles) return files;

    const needle = mentionQuery.toLowerCase();
    const papers = (mentionPapers.data?.papers ?? [])
      .slice(0, 3)
      .map((paper) => ({ kind: "paper" as const, paper }));
    const chats = sessions
      .filter((session) => session.id !== activeId && !session.archived)
      .map((session) => ({
        kind: "chat" as const,
        id: session.id,
        title: chatInfo?.(session.id)?.title ?? session.title ?? m.chat_untitled(),
        harness: session.harness,
      }))
      .filter((chat) => chat.title.toLowerCase().includes(needle))
      .slice(0, 3);
    return [...files.slice(0, papers.length + chats.length > 0 ? 4 : undefined), ...papers, ...chats];
  }, [mentionPool, mentionQuery, skillMenuDismissed, searchesBeyondFiles, mentionPapers.data, sessions, activeId, chatInfo]);
  const mentionMenuOpen = mentionMatches.length > 0;
  const mentionPaths = useMemo(() => new Set(mentionPool.map((candidate) => candidate.path)), [mentionPool]);
  const activeMentionIdx = Math.min(mentionIdx, Math.max(0, mentionMatches.length - 1));
  useEffect(() => setMentionIdx(0), [mentionQuery]);

  function pickMention(match: MentionMatch) {
    if (!mentionContext) return;
    const next = match.kind === "file"
      ? insertFileMention(draft, mentionContext, match)
      : insertMentionToken(draft, mentionContext, match.kind === "paper" ? paperToken(match.paper) : match.id);
    composerRef.current?.setText(next.text, next.cursor);
  }

  function onMentionMenuKeyDown(e: KeyboardEvent) {
    if (mentionMenuOpen) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const delta = e.key === "ArrowDown" ? 1 : -1;
        setMentionIdx(
          (activeMentionIdx + delta + mentionMatches.length) % mentionMatches.length,
        );
        return;
      }
      if (
        e.key === "Tab"
        || (mentionQuery !== "" && matchesKeyboardEvent(e, "Enter"))
      ) {
        e.preventDefault();
        pickMention(mentionMatches[activeMentionIdx]);
        return;
      }
      if (e.key === "Escape") {
        e.stopPropagation();
        e.preventDefault();
        setSkillMenuDismissed(true);
        return;
      }
    }
  }

  return { mentionMatches, mentionMenuOpen, mentionPaths, activeMentionIdx, setMentionIdx, pickMention, onMentionMenuKeyDown };
}
