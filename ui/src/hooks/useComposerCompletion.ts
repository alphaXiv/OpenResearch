import { useCallback, useEffect, useMemo, useState } from "react";
import { useQueries, useQuery } from "@tanstack/react-query";
import { matchesKeyboardEvent } from "@tanstack/react-hotkeys";
import type { CitedMessage, SkillInfo } from "@/api/api";
import type { ChatLinks } from "@/components/chat/ChatLinks";
import type { ChipSource } from "@/components/chat/ComposerEditor";
import type { MentionMatch } from "@/components/chat/MentionMenu";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import type { ComposerCommands } from "@/hooks/useComposerCommands";
import { useMachines } from "@/hooks/useMachines";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { CITED_ID } from "@/utils/chat/agentMessages";
import { bashCommand } from "@/utils/chat/bashCommand";
import {
  canonicalSkillName, commandMatchesQuery, commandsForHarness, insertSlashCommand, isComposerCommand, resolveComposerCommand, slashCommandContext, takesArgument,
} from "@/utils/chat/composerCommands";
import { insertFileMention, insertMentionToken, matchFileMentions, mentionCandidates, paperToken } from "@/utils/chat/fileMentions";

const EMPTY_SKILLS: SkillInfo[] = [];

export function useComposerCompletion(
  { projectId, activeId, sessions }: Chat,
  { draft, attachments, edit, composerRef, cursor, setCursor, menuDismissed, setMenuDismissed, bashMode, slashContext, mentionContext, mentionQuery }: Composer,
  { composerSelection, activeHarness, planActivation }: AgentChoice,
  { activateComposerCommand }: ComposerCommands,
  { paperSearch, chatInfo }: { paperSearch: string; chatInfo?: ChatLinks["chat"] },
) {
  const { composers, queries: { getSkillsQuery, getCodeTreeQuery, citedMessageQuery } } = useWorkspace();
  const { owner } = useMachines();
  const { data: skills = EMPTY_SKILLS } = useQuery(getSkillsQuery(composerSelection?.harness, projectId));
  const commands = useMemo(
    () => commandsForHarness(skills, planActivation, activeHarness?.supportsCompaction),
    [skills, planActivation, activeHarness?.supportsCompaction],
  );
  const slashToken = slashContext?.query ?? null;
  const typingCommand = !bashMode && slashToken !== null && slashContext?.end === cursor;
  const skillMatches = typingCommand && !menuDismissed ? commands.filter((command) => commandMatchesQuery(command, slashToken)) : [];
  const [skillIdx, setSkillIdx] = useState(0);
  useEffect(() => setSkillIdx(0), [slashToken]);
  const selectableSkillIndices = skillMatches.flatMap((skill, index) => skill.disabled ? [] : [index]);
  const activeSkillIdx = selectableSkillIndices.includes(skillIdx) ? skillIdx : selectableSkillIndices[0] ?? -1;

  const mentionTree = useQuery({
    ...getCodeTreeQuery(projectId, activeId ? { sessionId: activeId } : {}),
    enabled: mentionQuery !== null || /(^|\s)@\S/.test(draft),
  });
  const mentionEntries = mentionTree.data?.entries;
  const mentionPool = useMemo(() => mentionCandidates(mentionEntries ?? []), [mentionEntries]);
  const libraryUserId = owner.queries.useOpenResearchAccount().data?.user?.id;
  const searchesBeyondFiles = mentionQuery !== null && !mentionQuery.includes("/");
  const mentionPapers = useQuery({
    queryKey: owner.workspaceKey("mentionPapers", libraryUserId, paperSearch),
    queryFn: ({ signal }) => owner.api.getAlphaXivPapers(null, null, paperSearch || undefined, signal),
    enabled: Boolean(libraryUserId) && searchesBeyondFiles,
    staleTime: 60_000,
    retry: false,
  }, owner.queryClient);
  const mentionMatches = useMemo((): MentionMatch[] => {
    if (mentionQuery === null || menuDismissed) return [];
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
  }, [mentionPool, mentionQuery, menuDismissed, searchesBeyondFiles, mentionPapers.data, sessions, activeId, chatInfo]);
  const mentionPaths = useMemo(() => new Set(mentionPool.map((candidate) => candidate.path)), [mentionPool]);
  const [mentionIdx, setMentionIdx] = useState(0);
  useEffect(() => setMentionIdx(0), [mentionQuery]);
  const activeMentionIdx = Math.min(mentionIdx, Math.max(0, mentionMatches.length - 1));

  function pickSkill(skill: SkillInfo) {
    if (!slashContext || skill.disabled) return;
    if (skill.source === "command" && isComposerCommand(skill.name)) {
      activateComposerCommand(skill.name, draft, slashContext);
      return;
    }
    const next = insertSlashCommand(draft, slashContext, skill.name.replace(/@u$/, "^").replace(/@p$/, "~"));
    composerRef.current?.setText(next.text, next.cursor);
  }

  function pickMention(match: MentionMatch) {
    if (!mentionContext) return;
    const next = match.kind === "file"
      ? insertFileMention(draft, mentionContext, match)
      : insertMentionToken(draft, mentionContext, match.kind === "paper" ? paperToken(match.paper) : match.id);
    composerRef.current?.setText(next.text, next.cursor);
  }

  function onDraftChange(text: string, nextCursor: number, typed: boolean) {
    setCursor(nextCursor);
    if (text === draft) return;
    const completed = typed && nextCursor > 0 && /\s/.test(text[nextCursor - 1]) && bashCommand(text) === null
      ? slashCommandContext(text, nextCursor - 1)
      : null;
    const name = completed && resolveComposerCommand(completed.query);
    const restOfDraft = completed ? (text.slice(0, completed.start) + text.slice(completed.end)).trim() : "";
    if (
      completed && name
      && (name === "plan" || name === "goal" || (!takesArgument(name) && !restOfDraft))
      && commands.some((command) => command.name === name)
    ) {
      activateComposerCommand(name, text, completed);
      return;
    }
    edit({ draft: text });
    setMenuDismissed(false);
  }

  function onMenuKeyDown(event: KeyboardEvent) {
    const skillMenuOpen = skillMatches.length > 0;
    if (!skillMenuOpen && !mentionMatches.length) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const delta = event.key === "ArrowDown" ? 1 : -1;
      if (!skillMenuOpen) setMentionIdx((activeMentionIdx + delta + mentionMatches.length) % mentionMatches.length);
      else if (activeSkillIdx >= 0) {
        const index = selectableSkillIndices.indexOf(activeSkillIdx);
        setSkillIdx(selectableSkillIndices[(index + delta + selectableSkillIndices.length) % selectableSkillIndices.length]);
      }
    } else if (event.key === "Escape") {
      event.stopPropagation();
      event.preventDefault();
      setMenuDismissed(true);
    } else if (skillMenuOpen) {
      if ((event.key !== "Tab" && event.key !== "Enter") || activeSkillIdx < 0) return;
      event.preventDefault();
      pickSkill(skillMatches[activeSkillIdx]);
    } else if (event.key === "Tab" || (mentionQuery !== "" && matchesKeyboardEvent(event, "Enter"))) {
      event.preventDefault();
      pickMention(mentionMatches[activeMentionIdx]);
    }
  }

  const isCommand = useCallback((name: string) => {
    if (bashMode) return false;
    const resolved = resolveComposerCommand(name);
    const command = commands.find((candidate) => candidate.name === canonicalSkillName(resolved ?? name));
    if (command?.source !== "command") return !!command;
    if (resolved && takesArgument(resolved)) {
      return resolved === "plan" || draft.trim().toLowerCase().startsWith(`/${name}`);
    }
    return draft.trim().toLowerCase() === `/${name}`;
  }, [bashMode, commands, draft]);
  const draftRefs = useMemo(
    () => [...new Set(Array.from(draft.matchAll(CITED_ID), ([cited]) => cited).filter((cited) => cited.startsWith("msg_")))],
    [draft],
  );
  const combineCited = useCallback(
    (results: { data?: CitedMessage }[]) => new Map(results.flatMap((result, i) => (result.data ? [[draftRefs[i], result.data] as const] : []))),
    [draftRefs],
  );
  const citedInDraft = useQueries({ queries: draftRefs.map(citedMessageQuery), combine: combineCited });
  const chipSource = useMemo<ChipSource>(() => ({
    isCommand,
    message: (ref) => citedInDraft.get(ref),
    chat: (id) => chatInfo?.(id),
    skill: (name) => commands.find((command) => command.name === canonicalSkillName(name) && command.source !== "command"),
    isPath: (path) => !bashMode && mentionPaths.has(path),
    attachment: (id) => attachments.find((attachment) => attachment.id === id) ?? composers.uploads.get(id),
    uploads: composers.uploads,
  }), [isCommand, commands, bashMode, mentionPaths, attachments, citedInDraft, chatInfo, composers.uploads]);

  return {
    skills: useMemo(() => commands.filter((command) => command.source !== "command"), [commands]),
    skillMatches, activeSkillIdx, setSkillIdx, pickSkill,
    mentionMatches, activeMentionIdx, setMentionIdx, pickMention,
    onDraftChange, onMenuKeyDown, chipSource, open: skillMatches.length > 0 || mentionMatches.length > 0,
  };
}
