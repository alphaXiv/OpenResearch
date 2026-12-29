import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { ChatSession, SwarmDetail, SwarmMember } from "@/api/api";
import { useWorkspace } from "@/hooks/useWorkspace";

export type SwarmTab = { key: string; swarmId: string; member: SwarmMember | null };
export const SWARM_BOARD_TAB = "swarm:board";

export function useSwarmTabs({ projectId, activeSessionId, sessions, sessionsPending }: {
  projectId: string;
  activeSessionId: string | null;
  sessions: ChatSession[] | undefined;
  sessionsPending: boolean;
}) {
  const { getSessionSwarmQuery, listProjectSwarmsQuery } = useWorkspace().queries;
  const projectSwarmsQuery = useQuery(listProjectSwarmsQuery(projectId));
  const routeSwarmId = sessions?.find((session) => session.id === activeSessionId)?.swarmId;
  const routeSwarm = activeSessionId
    ? (projectSwarmsQuery.data?.find((swarm) => swarm.sessionId === activeSessionId || swarm.companionSessionId === activeSessionId || swarm.id === routeSwarmId) ?? null)
    : null;
  const chatSessionId = routeSwarm?.companionSessionId ?? activeSessionId;
  const routeSwarmQuery = useQuery({ ...getSessionSwarmQuery(routeSwarm?.sessionId ?? ""), enabled: Boolean(routeSwarm) });
  const activeSwarmDetail = routeSwarm ? (routeSwarmQuery.data ?? null) : null;
  const directorSessionId = activeSwarmDetail?.swarm.companionSessionId ?? null;
  const swarmRouteLoading = Boolean(activeSessionId) && (projectSwarmsQuery.isPending || sessionsPending || Boolean(routeSwarm && !routeSwarm.companionSessionId));
  const [pendingSwarm, setPendingSwarm] = useState<{ detail: SwarmDetail; sourceSessionId: string | null } | null>(null);
  const shownSwarm = pendingSwarm
    ? { detail: pendingSwarm.detail, starting: true }
    : activeSwarmDetail ? { detail: activeSwarmDetail, starting: false } : null;
  const [swarmTabs, setSwarmTabs] = useState<SwarmTab[]>([]);
  const [activeSwarmTabKey, setActiveSwarmTabKey] = useState<string | null>(null);
  const shownSwarmTabs = swarmTabs.filter((tab) => tab.swarmId === shownSwarm?.detail.swarm.id);
  const activeSwarmTab = shownSwarmTabs.find((tab) => tab.key === activeSwarmTabKey) ?? null;
  return {
    routeSwarm,
    chatSessionId,
    activeSwarmDetail,
    directorSessionId,
    swarmRouteLoading,
    pendingSwarm,
    setPendingSwarm,
    shownSwarm,
    setSwarmTabs,
    setActiveSwarmTabKey,
    shownSwarmTabs,
    activeSwarmTab,
  };
}
