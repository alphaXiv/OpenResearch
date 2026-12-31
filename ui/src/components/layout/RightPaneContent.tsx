import type { ComponentProps } from "react";
import { useQuery } from "@tanstack/react-query";
import type { Project } from "@/api/api";
import { ChatPanel } from "@/components/chat/ChatPanel";
import { PlanTab } from "@/components/chat/PlanTab";
import { SideChat } from "@/components/chat/SideChat";
import { SubagentTab } from "@/components/chat/SubagentTab";
import { ArtifactsTab } from "@/components/files/ArtifactsTab";
import { CodeTab } from "@/components/files/CodeTab";
import { FileViewer } from "@/components/files/FileViewer";
import { WorktreeTab } from "@/components/files/WorktreeTab";
import { DetailDrawer } from "@/components/runs/DetailDrawer";
import { ExperimentsTab, type ExperimentsViewState } from "@/components/runs/ExperimentsTab";
import { SwarmBoardView } from "@/components/swarm/SwarmBoardView";
import { SwarmScope } from "@/components/swarm/SwarmScope";
import { Spinner } from "@/components/ui";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import type { Swarms } from "@/hooks/useSwarms";
import type { TaskRoute } from "@/hooks/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { findArtifactEntry } from "@/utils/files/findArtifactEntry";
import { fileScrollKey, rightTabKey } from "@/utils/workspaceTabs";

export function RightPaneContent({ project, route, tabs, swarm, chat, ready, artifacts, experimentsView, onRevealMainChat }: {
  project: Project;
  route: TaskRoute;
  tabs: RightPaneTabs;
  swarm: Swarms;
  chat: Omit<ComponentProps<typeof ChatPanel>, "activeSessionId">;
  ready: boolean;
  artifacts: ComponentProps<typeof ArtifactsTab>["artifacts"];
  experimentsView: ExperimentsViewState;
  onRevealMainChat: () => void;
}) {
  const { projectId, activeSessionId, pane, sessionsQuery } = route;
  const { rightTab, activeSwarmTab, files, selectedRunId, openFile, openRunLogs, openExperiment, openExperimentNotes } = tabs;
  const { runExperimentName, experimentName, focusedMessage } = chat;
  const { listExperimentsQuery, listRunsQuery } = useWorkspace().queries;
  const { data: experiments = [], isPending: experimentsPending } = useQuery(listExperimentsQuery(projectId));
  const { data: runs = [], isPending: runsPending } = useQuery(listRunsQuery(projectId));
  const remote = chat.runtime.kind === "ssh";
  const keepOpenAnd = tabs.keepingOpen(rightTab);
  const unavailable = <div className="p-6 text-subtext">{m.model_picker_unavailable()}</div>;

  if (activeSwarmTab?.member) {
    const { sessionId } = activeSwarmTab.member;
    return (
      <div className="flex min-h-0 flex-1">
        <SwarmScope detail={swarm.detail} sessionId={sessionId} onJumpToPost={swarm.jumpToPost}>
          <ChatPanel
            {...chat}
            key={sessionId}
            embedded
            lockAgentSettings
            hidePermissions
            hideDelete
            confirmStop
            composerFocusNonce={tabs.sideComposerFocusNonce}
            activeSessionId={sessionId}
          />
        </SwarmScope>
      </div>
    );
  }
  if (activeSwarmTab && swarm.shown) {
    const { swarm: { id, sessionId } } = swarm.shown;
    return (
      <SwarmBoardView
        key={id}
        detail={swarm.shown}
        starting={swarm.pending !== null}
        focusedPost={swarm.focusedPost}
        onInspectMember={swarm.openMember}
        onOpenExperiment={(experimentId, runId) => openExperiment(experimentId, "overview", "preview", runId)}
        onOpenFile={(path, line, exp, ref, intent) => openFile(path, sessionId, line, exp, ref, intent)}
        onOpenRun={openRunLogs}
        onOpenDirector={swarm.focusDirectorPost}
        onOpenQuestion={(questionId) => {
          onRevealMainChat();
          swarm.focusQuestion(questionId);
        }}
      />
    );
  }
  if (!pane || !ready || ((pane.kind === "experiment" || pane.kind === "code") && experimentsPending) || (pane.kind === "experiment" && pane.runId && runsPending)) return <Spinner />;
  if ("sessionId" in pane && pane.sessionId && !sessionsQuery.data?.some((session) => session.id === pane.sessionId)) return unavailable;
  if (rightTab === "experiments") return <ExperimentsTab route={route} tabs={tabs} viewState={experimentsView} />;
  if (rightTab === "artifacts") {
    return (
      <ArtifactsTab
        key={projectId}
        project={project}
        artifacts={artifacts}
        onOpenFile={tabs.openArtifact}
        remote={remote}
        canRenameFile={(path) => files.canRename({ path, source: "artifacts" })}
      />
    );
  }
  if (rightTab === "files") {
    return (
      <WorktreeTab
        key={`files:${activeSessionId ?? `project:${projectId}`}`}
        sessionId={activeSessionId ?? undefined}
        project={project}
        view={tabs.filesView}
        toggled={tabs.filesToggled}
        onViewChange={(filesView) => tabs.update({ filesView })}
        onToggledChange={(filesToggled) => tabs.update({ filesToggled })}
        remote={remote}
        canRenameFile={(path) => files.canRename({ path, source: "repo", sessionId: activeSessionId ?? undefined })}
        onOpenFile={(path, sessionId, ref, intent) => openFile(path, sessionId, undefined, undefined, ref, intent)}
      />
    );
  }
  if (rightTab === "terminal") return null;
  if ("path" in rightTab) {
    const inArtifacts = rightTab.source === "artifacts";
    const entry = inArtifacts && artifacts ? findArtifactEntry(artifacts.entries, rightTab.path) : null;
    return (
      <FileViewer
        {...files.viewerProps(rightTab)}
        key={fileScrollKey(projectId, activeSessionId, rightTab)}
        remote={remote}
        projectId={projectId}
        path={rightTab.path}
        source={rightTab.source ?? undefined}
        sessionId={inArtifacts ? activeSessionId ?? undefined : rightTab.sessionId ?? undefined}
        gitRef={rightTab.ref ?? undefined}
        line={rightTab.line ?? undefined}
        branchLabel={inArtifacts || rightTab.source === "abs" ? undefined : rightTab.ref ?? rightTab.branchLabel ?? project.baselineBranch}
        artifactVersion={entry ? `${entry.modifiedAt}:${entry.size}` : null}
        artifactEntries={inArtifacts ? artifacts?.entries : undefined}
        onOpenFile={keepOpenAnd((path, sessionId, ref, intent) => openFile(path, sessionId, undefined, undefined, ref, intent))}
        lineScrollRequest={rightTab.lineScrollRequest}
        onLineScrollRequestHandled={() => {
          if (rightTab.lineScrollRequest !== undefined) tabs.setConsumedLine(rightTab.lineScrollRequest);
        }}
        onEdit={() => tabs.promoteTab(rightTab)}
      />
    );
  }
  if ("code" in rightTab) {
    const tab = tabs.codeTabs.find((item) => rightTabKey(item) === rightTabKey(rightTab));
    const experiment = tab && experiments.find((item) => item.id === tab.experimentId && item.branchName === tab.branch);
    if (!experiment) return unavailable;
    return (
      <CodeTab
        key={`code:${tab.branch}`}
        projectId={projectId}
        project={project}
        experiment={experiment}
        view={tab.view}
        toggled={tab.toggled}
        onViewChange={(view) => tabs.updateCode(tab, { view })}
        onToggledChange={(toggled) => tabs.updateCode(tab, { toggled })}
        onOpenFile={keepOpenAnd((path, sessionId, ref, intent) => openFile(path, sessionId, undefined, undefined, ref, intent, tab.branch))}
      />
    );
  }
  if ("id" in rightTab) {
    const experiment = experiments.find((item) => item.id === rightTab.id);
    if (!experiment || (selectedRunId && !runs.some((run) => run.id === selectedRunId && run.experimentId === experiment.id))) return unavailable;
    return (
      <DetailDrawer
        key={`${rightTab.id}:${rightTab.view}`}
        experiment={experiment}
        experiments={experiments}
        onOpenExperiment={keepOpenAnd((id, intent) => openExperiment(id, "overview", intent))}
        onOpenFile={keepOpenAnd((path, sessionId, line, exp, ref, intent) => openFile(path, sessionId ?? undefined, line, exp, ref, intent))}
        project={project}
        view={rightTab.view}
        runs={runs}
        selectedRunId={selectedRunId}
        onSelectRun={tabs.selectRun}
        logSeek={tabs.logSeek}
        onLogSeekTaken={tabs.takeLogSeek}
        parentExperiment={experiments.find((item) => item.id === experiment.parentExperimentId) ?? null}
        onOpenView={(view, runId, intent) => {
          if (view !== rightTab.view) tabs.promoteTab(rightTab);
          openExperiment(experiment.id, view, intent, runId);
        }}
        onOpenCode={keepOpenAnd((view, intent) => tabs.openCode(experiment.id, experiment.branchName, view, intent))}
      />
    );
  }
  if (rightTab.kind === "plan") {
    return <PlanTab tab={rightTab} route={route} plan={tabs.planTabs.find((tab) => tab.promptId === rightTab.promptId)?.plan} onOpenFile={keepOpenAnd(openFile)} />;
  }
  if (rightTab.kind === "side") return <SideChat {...chat} tab={rightTab} tabs={tabs} route={route} swarm={swarm} />;
  const { sessionId, spawnPartId } = rightTab;
  const isSearched = focusedMessage?.spawnPartId === spawnPartId;
  return (
    <SubagentTab
      key={spawnPartId}
      projectId={projectId}
      sessionId={sessionId}
      spawnPartId={spawnPartId}
      expansionState={tabs.subagentExpansionState(rightTab)}
      searchQuery={isSearched ? focusedMessage.query : undefined}
      searchNonce={focusedMessage?.nonce}
      searchPartId={focusedMessage?.partId}
      onOpenFile={keepOpenAnd((path, line, exp, ref, intent) => openFile(path, sessionId, line, exp, ref, intent))}
      onOpenRun={keepOpenAnd(openRunLogs)}
      runExperimentName={runExperimentName}
      onOpenExperiment={keepOpenAnd(openExperimentNotes)}
      experimentName={experimentName}
      onOpenSubagent={keepOpenAnd((id, label, intent) => tabs.openSubagent(sessionId, id, label, intent))}
    />
  );
}
