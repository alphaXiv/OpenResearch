import { useMemo, type ComponentProps } from "react";
import { SwarmScope } from "@/components/swarm/SwarmScope";
import type { RightPaneTabs } from "@/components/layout/useRightPaneTabs";
import type { Swarms } from "@/components/layout/useSwarms";
import type { TaskRoute } from "@/components/layout/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import type { SideChatViewDef } from "@/utils/workspaceTabs";
import { ChatPanel } from "./ChatPanel";

type ChatPanelProps = ComponentProps<typeof ChatPanel>;

export function SideChat({ tab, tabs, route: { projectId, activeSessionId, sessionsQuery, currentRef }, swarm, onActiveSessionChange, ...chat }: {
  tab: SideChatViewDef;
  tabs: RightPaneTabs;
  route: TaskRoute;
  swarm: Swarms;
} & Omit<ChatPanelProps, "activeSessionId">) {
  const { queryClient, queries: { listChatSessionsQuery } } = useWorkspace();
  const parent = sessionsQuery.data?.find((session) => session.id === activeSessionId);
  const draftAgent = useMemo(() => parent?.harness ? {
    harness: parent.harness,
    profile: parent.profile ?? null,
    model: parent.model,
    serviceTier: parent.serviceTier,
    permissionMode: parent.permissionMode === "plan" ? null : parent.permissionMode,
    reasoningLevel: parent.reasoningLevel,
  } : null, [parent?.harness, parent?.profile, parent?.model, parent?.serviceTier, parent?.permissionMode, parent?.reasoningLevel]);
  const keepOpenAnd = tabs.keepingOpen(tab);
  const changeSession: ChatPanelProps["onActiveSessionChange"] = (sessionId, options) => {
    const sessions = queryClient.getQueryData(listChatSessionsQuery(projectId).queryKey);
    if (tab.sessionId !== null || sessionId === null) {
      if (sessionId === null && !sessions?.some((session) => session.id === tab.sessionId)) void tabs.closeTab(tab);
      else onActiveSessionChange(sessionId, options);
      return;
    }
    if (sessions?.find((session) => session.id === sessionId)?.sideParentSessionId !== activeSessionId) {
      onActiveSessionChange(sessionId, options);
      return;
    }
    const { current } = currentRef;
    if (current.activeSessionId !== activeSessionId || current.pane?.kind !== "side" || current.pane.sessionId !== null) return;
    tabs.forgetTab(tab);
    tabs.openSide(sessionId);
  };
  return (
    <div className="flex min-h-0 flex-1">
      <SwarmScope detail={swarm.detail} sessionId={tab.sessionId} onJumpToPost={swarm.jumpToPost}>
        <ChatPanel
          {...chat}
          embedded
          composerFocusNonce={tabs.sideComposerFocusNonce}
          onOpenFile={keepOpenAnd(tabs.openChatFile)}
          onOpenRun={keepOpenAnd(tabs.openRunLogs)}
          onOpenRunPage={keepOpenAnd(tabs.openRunPage)}
          onOpenExperiment={keepOpenAnd(tabs.openExperimentNotes)}
          onOpenPlan={keepOpenAnd(tabs.openPlan)}
          onOpenSubagent={keepOpenAnd(tabs.openSubagent)}
          activeSessionId={tab.sessionId}
          sideParentSessionId={tab.sessionId === null ? activeSessionId ?? undefined : undefined}
          onActiveSessionChange={changeSession}
          onLaunchSwarm={swarm.launch}
          onSwarmStarted={swarm.openStarted}
          pendingSwarmSourceSessionId={swarm.pending?.sourceSessionId ?? null}
          preferredAgent={tab.sessionId === null ? draftAgent : chat.preferredAgent}
        />
      </SwarmScope>
    </div>
  );
}
