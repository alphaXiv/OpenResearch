import { useEffect, useState, type Dispatch, type RefObject, type SetStateAction } from "react";
import type { SkillInfo } from "@/api/api";
import type { ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import { bashCommand } from "@/utils/chat/bashCommand";
import {
  commandMatchesQuery,
  insertSlashCommand,
  isComposerCommand,
  resolveComposerCommand,
  slashCommandContext,
  takesArgument,
  type ComposerCommandName,
  type SlashCommandContext,
} from "@/utils/chat/composerCommands";
import type { ComposerStash } from "@/utils/chat/composerStash";

export type CommandCompletions = ReturnType<typeof useCommandCompletions>;

export function useCommandCompletions({
  draft, edit, composerCursor, setComposerCursor, bashMode, commands, skillMenuDismissed, setSkillMenuDismissed, composerRef, activateComposerCommand,
}: {
  draft: string;
  edit: (change: Partial<ComposerStash>) => void;
  composerCursor: number;
  setComposerCursor: Dispatch<SetStateAction<number>>;
  bashMode: boolean;
  commands: SkillInfo[];
  skillMenuDismissed: boolean;
  setSkillMenuDismissed: Dispatch<SetStateAction<boolean>>;
  composerRef: RefObject<ComposerEditorHandle | null>;
  activateComposerCommand: (name: ComposerCommandName, text: string, context: SlashCommandContext) => void;
}) {
  const [skillIdx, setSkillIdx] = useState(0);
  const slashContext = slashCommandContext(draft, composerCursor);
  const slashToken = slashContext?.query ?? null;
  const completions =
    slashToken === null
      ? []
      : commands.filter((command) => commandMatchesQuery(command, slashToken));
  const typingCommand =
    !bashMode &&
    slashToken !== null &&
    slashContext?.end === composerCursor &&
    completions.length > 0;
  const skillMatches =
    typingCommand && !skillMenuDismissed ? completions : [];
  const skillMenuOpen = skillMatches.length > 0;
  const selectableSkillIndices = skillMatches.flatMap((skill, index) => skill.disabled ? [] : [index]);
  const activeSkillIdx = selectableSkillIndices.includes(skillIdx) ? skillIdx : selectableSkillIndices[0] ?? -1;
  useEffect(() => setSkillIdx(0), [slashToken]);

  function pickSkill(skill: SkillInfo) {
    if (!slashContext || skill.disabled) return;
    if (
      skill.source === "command" && isComposerCommand(skill.name)
    ) {
      activateComposerCommand(skill.name, draft, slashContext);
      return;
    }
    const next = insertSlashCommand(draft, slashContext, skill.name.replace(/@u$/, "^").replace(/@p$/, "~"));
    composerRef.current?.setText(next.text, next.cursor);
  }

  function onDraftChange(v: string, cursor: number, typed: boolean) {
    setComposerCursor(cursor);
    if (v === draft) return;
    const completedCommand =
      typed && cursor > 0 && /\s/.test(v[cursor - 1]) && bashCommand(v) === null
        ? slashCommandContext(v, cursor - 1)
        : null;
    const completedName = completedCommand && resolveComposerCommand(completedCommand.query);
    const restOfDraft = completedCommand
      ? (v.slice(0, completedCommand.start) + v.slice(completedCommand.end)).trim()
      : "";
    if (
      completedCommand && completedName
      && (completedName === "plan" || completedName === "goal" || (!takesArgument(completedName) && !restOfDraft))
      && commands.some((command) => command.name === completedName)
    ) {
      activateComposerCommand(completedName, v, completedCommand);
      return;
    }
    edit({ draft: v });
    setSkillMenuDismissed(false);
  }

  function onSkillMenuKeyDown(e: KeyboardEvent): boolean {
    if (skillMenuOpen) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const delta = e.key === "ArrowDown" ? 1 : -1;
        if (activeSkillIdx >= 0) {
          const index = selectableSkillIndices.indexOf(activeSkillIdx);
          setSkillIdx(selectableSkillIndices[(index + delta + selectableSkillIndices.length) % selectableSkillIndices.length]);
        }
        return true;
      }
      if ((e.key === "Tab" || e.key === "Enter") && activeSkillIdx >= 0) {
        e.preventDefault();
        pickSkill(skillMatches[activeSkillIdx]);
        return true;
      }
      if (e.key === "Escape") {
        e.stopPropagation();
        e.preventDefault();
        setSkillMenuDismissed(true);
        return true;
      }
    }
    return false;
  }

  return { skillMatches, skillMenuOpen, activeSkillIdx, setSkillIdx, pickSkill, onDraftChange, onSkillMenuKeyDown };
}
