import { useMemo, type ComponentProps } from "react";
import type { ChatSession, SwarmDetail, SwarmMember } from "@/api/api";
import { SwarmBoardContext, type SwarmBoardContextValue } from "@/components/swarm/SwarmBoardContext";
import { SwarmMentions } from "@/components/swarm/MentionChip";
import { m } from "@/paraglide/messages.js";
import type { SideChatViewDef } from "@/utils/workspaceTabs";
import { ChatPanel } from "./ChatPanel";

type ChatPanelProps = ComponentProps<typeof ChatPanel>;

export type ProjectChatProps = Pick<ChatPanelProps,
  "projectId" | "projectName" | "runtime" | "onSelectMainView" | "runExperimentName" | "chatInfo" | "onOpenMessage" | "focusedMessage"
  | "onOpenSearchHit" | "onClearSearch" | "experimentName" | "onOpenSideChat" | "onOpenDelegate" | "onPreferredAgentChange">
  & Required<Pick<ChatPanelProps, "onOpenFile" | "onOpenRun" | "onOpenRunPage" | "onOpenExperiment" | "onOpenPlan" | "onOpenSubagent">>;

export function SwarmMemberChat({ member, activeSwarmDetail, jumpToSwarmBoardPost, chatProps, ...panelProps }: {
  member: SwarmMember;
  activeSwarmDetail: SwarmDetail | null;
  jumpToSwarmBoardPost: (swarmId: string, postId: number) => void;
  chatProps: ProjectChatProps;
} & Pick<ChatPanelProps, "composerFocusNonce" | "onActiveSessionChange" | "preferredAgent">) {
  const activeSwarmMemberCtx = useMemo<SwarmBoardContextValue | null>(
    () =>
      activeSwarmDetail
        ? {
          detail: activeSwarmDetail,
          viewerSessionId: member.sessionId,
          onJumpToBoardPost: (postId) => jumpToSwarmBoardPost(activeSwarmDetail.swarm.id, postId),
        }
        : null,
    [activeSwarmDetail, member, jumpToSwarmBoardPost],
  );
  return (
    <div className="flex min-h-0 flex-1">
      <SwarmBoardContext value={activeSwarmMemberCtx}>
      <SwarmMentions members={activeSwarmMemberCtx?.detail.members}>
      <ChatPanel
        key={member.sessionId}
        embedded
        lockAgentSettings
        hidePermissions
        hideDelete
        confirmStop
        mainView="chat"
        activeSessionId={member.sessionId}
        {...chatProps}
        {...panelProps}
      />
      </SwarmMentions>
      </SwarmBoardContext>
    </div>
  );
}

export function SideChat({ sideTab, sideSession, sideParentSession, activeSwarmDetail, jumpToSwarmBoardPost, chatProps, openFromSideTab, preferredAgent, ...panelProps }: {
  sideTab: SideChatViewDef;
  sideSession: ChatSession | undefined;
  sideParentSession: ChatSession | undefined;
  activeSwarmDetail: SwarmDetail | null;
  jumpToSwarmBoardPost: (swarmId: string, postId: number) => void;
  chatProps: ProjectChatProps;
  openFromSideTab: (open: () => void) => void;
} & Pick<ChatPanelProps, "composerFocusNonce" | "sideParentSessionId" | "onLaunchSwarm" | "onSwarmStarted" | "pendingSwarmSourceSessionId" | "onActiveSessionChange" | "preferredAgent">) {
  const activeSwarmSideCtx = useMemo<SwarmBoardContextValue | null>(
    () =>
      activeSwarmDetail && sideTab.sessionId
        ? {
          detail: activeSwarmDetail,
          viewerSessionId: sideTab.sessionId,
          onJumpToBoardPost: (postId) => jumpToSwarmBoardPost(activeSwarmDetail.swarm.id, postId),
        }
        : null,
    [activeSwarmDetail, sideTab.sessionId, jumpToSwarmBoardPost],
  );
  const sideDraftAgent = useMemo(() => sideParentSession?.harness ? {
    harness: sideParentSession.harness,
    profile: sideParentSession.profile ?? null,
    model: sideParentSession.model,
    serviceTier: sideParentSession.serviceTier,
    permissionMode: sideParentSession.permissionMode === "plan" ? null : sideParentSession.permissionMode,
    reasoningLevel: sideParentSession.reasoningLevel,
  } : null, [sideParentSession?.harness, sideParentSession?.profile, sideParentSession?.model,
    sideParentSession?.serviceTier, sideParentSession?.permissionMode,
    sideParentSession?.reasoningLevel]);
  return sideSession || sideTab.sessionId === null ? (
    <div className="flex min-h-0 flex-1">
      <SwarmBoardContext value={activeSwarmSideCtx}>
      <SwarmMentions members={activeSwarmSideCtx?.detail.members}>
      <ChatPanel
        embedded
        mainView="chat"
        activeSessionId={sideTab.sessionId}
        {...chatProps}
        {...panelProps}
        onOpenFile={(path, sessionId, line, exp, ref, intent) =>
          openFromSideTab(() => chatProps.onOpenFile(path, sessionId, line, exp, ref, intent))
        }
        onOpenRun={(runId, intent, seek) => openFromSideTab(() => chatProps.onOpenRun(runId, intent, seek))}
        onOpenRunPage={(run, intent) => openFromSideTab(() => chatProps.onOpenRunPage(run, intent))}
        onOpenExperiment={(experimentId, intent) =>
          openFromSideTab(() => chatProps.onOpenExperiment(experimentId, intent))
        }
        onOpenPlan={(plan, sessionId, promptId, intent) =>
          openFromSideTab(() => chatProps.onOpenPlan(plan, sessionId, promptId, intent))
        }
        onOpenSubagent={(sessionId, spawnPartId, label, intent) =>
          openFromSideTab(() => chatProps.onOpenSubagent(sessionId, spawnPartId, label, intent))
        }
        preferredAgent={sideTab.sessionId === null ? sideDraftAgent : preferredAgent}
      />
      </SwarmMentions>
      </SwarmBoardContext>
    </div>
  ) : (
    <div className="p-6 text-sm text-muted">
      {m.subagent_tab_loading()}
    </div>
  );
}
