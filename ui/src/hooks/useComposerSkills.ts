import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import type { SkillInfo } from "@/api/api";
import { commandsForHarness } from "@/utils/chat/composerCommands";
import type { AgentSelectionState } from "./useAgentSelection";
import { useWorkspace } from "./useWorkspace";

const EMPTY_SKILLS: SkillInfo[] = [];

export function useComposerSkills(projectId: string, agent: AgentSelectionState) {
  const { getSkillsQuery } = useWorkspace().queries;
  const { rawSelection, planActivation, activeHarness } = agent;
  const { data: skills = EMPTY_SKILLS } = useQuery(getSkillsQuery(rawSelection?.harness, projectId));
  const commands = useMemo(
    () => commandsForHarness(skills, planActivation, activeHarness?.supportsCompaction),
    [skills, planActivation, activeHarness?.supportsCompaction],
  );
  const transcriptSkills = useMemo(
    () => commands.filter((command) => command.source !== "command"),
    [commands],
  );
  return { commands, transcriptSkills };
}
