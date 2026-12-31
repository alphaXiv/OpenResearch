import { useEffect, useMemo, useState, type RefObject } from "react";
import type { SwarmMember } from "@/api/api";
import type { ComposerEditorHandle } from "@/components/chat/ComposerEditor";

export interface MentionOption {
  handle: string;
  member?: SwarmMember;
  modelName?: string;
}

function findActiveMention(text: string, cursor: number): { start: number; end: number; query: string } | null {
  const clamped = Math.max(0, Math.min(cursor, text.length));
  const before = text.slice(0, clamped);
  const match = /(?:^|[\s([{"'])@([A-Za-z0-9_.-]*)$/.exec(before);
  if (!match) return null;
  const query = match[1];
  const start = clamped - query.length - 1;
  return { start, end: clamped, query };
}

export function useSwarmMentionCompletion({
  draft, setDraft, members, prettyModelByMember, composerRef,
}: {
  draft: string;
  setDraft: (draft: string) => void;
  members: SwarmMember[];
  prettyModelByMember: Map<string, string>;
  composerRef: RefObject<ComposerEditorHandle | null>;
}) {
  const [draftCursor, setDraftCursor] = useState(0);
  const [mentionDismissedAt, setMentionDismissedAt] = useState<number | null>(null);
  const [mentionIndex, setMentionIndex] = useState(0);

  const activeMention = useMemo(() => {
    const match = findActiveMention(draft, draftCursor);
    if (!match || mentionDismissedAt === match.start) return null;
    return match;
  }, [draft, draftCursor, mentionDismissedAt]);

  const mentionOptions = useMemo<MentionOption[]>(() => {
    if (!activeMention) return [];
    const q = activeMention.query.toLowerCase();
    const all: MentionOption[] = [
      { handle: "all" },
      ...members.map((member) => ({ handle: member.name, member, modelName: prettyModelByMember.get(member.id) })),
    ];
    const startsWithQuery = (option: MentionOption) => option.handle.toLowerCase().startsWith(q);
    const containsQuery = ({ handle, modelName }: MentionOption) =>
      handle.toLowerCase().includes(q) || modelName?.toLowerCase().includes(q);
    return [
      ...all.filter(startsWithQuery),
      ...all.filter((option) => !startsWithQuery(option) && containsQuery(option)),
    ];
  }, [activeMention, members, prettyModelByMember]);

  useEffect(() => {
    setMentionIndex(0);
  }, [activeMention?.start, activeMention?.query]);

  function applyMentionOption(option: MentionOption) {
    if (!activeMention) return;
    const inserted = `@${option.handle} `;
    const next = `${draft.slice(0, activeMention.start)}${inserted}${draft.slice(activeMention.end)}`;
    const nextCursor = activeMention.start + inserted.length;
    setDraft(next);
    setDraftCursor(nextCursor);
    setMentionDismissedAt(null);
    composerRef.current?.setText(next, nextCursor);
    window.requestAnimationFrame(() => composerRef.current?.focus());
  }

  function handleComposerKeyDown(event: KeyboardEvent) {
    if (!activeMention || mentionOptions.length === 0) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      setMentionIndex((idx) => (idx + step + mentionOptions.length) % mentionOptions.length);
      return;
    }
    if (event.key === "Enter" || event.key === "Tab") {
      event.preventDefault();
      const chosen = mentionOptions.at(mentionIndex) ?? mentionOptions.at(0);
      if (chosen) applyMentionOption(chosen);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      setMentionDismissedAt(activeMention.start);
    }
  }

  function updateDraft(value: string, cursor: number) {
    setDraft(value);
    setDraftCursor(cursor);
    if (mentionDismissedAt !== null && findActiveMention(value, cursor)?.start !== mentionDismissedAt) {
      setMentionDismissedAt(null);
    }
  }

  return { mentionOptions, mentionIndex, setMentionIndex, applyMentionOption, handleComposerKeyDown, updateDraft };
}
