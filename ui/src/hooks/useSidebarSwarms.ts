import { useQueries } from "@tanstack/react-query";
import type { Project, Swarm } from "@/api/api";
import { machinePrefix, type SidebarMachine } from "@/utils/sidebarLayout";
import { useWorkspace } from "./useWorkspace";

export function useSidebarSwarms(sidebarProjects: Project[], reachableSidebarMachines: SidebarMachine[]) {
  const workspace = useWorkspace();
  const swarmSources = [
    ...sidebarProjects.map((project) => ({ machine: null, project })),
    ...reachableSidebarMachines.flatMap((machine) => machine.projects.map((project) => ({ machine, project }))),
  ];
  const projectSwarmsQueries = useQueries({
    queries: swarmSources.map(({ machine, project }) => (machine?.workspace ?? workspace).queries.listProjectSwarmsQuery(project.id)),
  });
  const swarmsBySession = new Map<string, Swarm>();
  const swarmCompanions = new Map<string, string>();
  projectSwarmsQueries.forEach((query, index) => {
    const prefix = machinePrefix(swarmSources[index].machine);
    for (const swarm of query.data ?? []) {
      swarmsBySession.set(`${prefix}${swarm.sessionId}`, swarm);
      if (swarm.companionSessionId) swarmCompanions.set(`${prefix}${swarm.companionSessionId}`, swarm.sessionId);
    }
  });
  return { swarmsBySession, swarmCompanions };
}
