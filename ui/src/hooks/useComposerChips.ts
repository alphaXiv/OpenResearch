import { useCallback, useMemo } from "react";
import { useQueries } from "@tanstack/react-query";
import type { CitedMessage, SkillInfo } from "@/api/api";
import type { ChatLinks } from "@/components/chat/ChatLinks";
import type { ChipSource } from "@/components/chat/ComposerEditor";
import { CITED_ID } from "@/utils/chat/agentMessages";
import { canonicalSkillName, resolveComposerCommand, takesArgument } from "@/utils/chat/composerCommands";
import type { ComposerAttachment } from "@/utils/chat/composerStash";
import { useWorkspace } from "./useWorkspace";

export function useComposerChips({ draft, bashMode, commands, mentionPaths, attachments, chatInfo }: {
  draft: string;
  bashMode: boolean;
  commands: SkillInfo[];
  mentionPaths: ReadonlySet<string>;
  attachments: ComposerAttachment[];
  chatInfo?: ChatLinks["chat"];
}): ChipSource {
  const { composers, queries: { citedMessageQuery } } = useWorkspace();
  const knownCommand = useCallback((name: string) => {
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

  return useMemo<ChipSource>(() => ({
    isCommand: knownCommand,
    message: (ref) => citedInDraft.get(ref),
    chat: (id) => chatInfo?.(id),
    skill: (name) => commands.find((command) => command.name === canonicalSkillName(name) && command.source !== "command"),
    isPath: (path) => !bashMode && mentionPaths.has(path),
    attachment: (id) => attachments.find((attachment) => attachment.id === id) ?? composers.uploads.get(id),
    uploads: composers.uploads,
  }), [knownCommand, commands, bashMode, mentionPaths, attachments, citedInDraft, chatInfo, composers.uploads]);
}
