import { useCallback, useMemo, useRef, useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";

import { EscapeScope } from "@/components/ui/EscapeScope";

import { useRouter } from "@tanstack/react-router";
import type { Pane } from "@/utils/workspaceState";

import { PANEL_MIN_WIDTH } from "@/utils/panelLayout";
import {
  sameCodeTab,
  type RightTab,
  fileScrollKey,
  rightTabKey,
} from "@/utils/workspaceTabs";

import { m } from "@/paraglide/messages.js";

import { ltr } from "@/utils/i18n";

import type { Project, RuntimeInfo } from "@/api/api";
import { WorkspaceTools } from "./WorkspaceTools";
import { projectLabel } from "@/components/projects/NoProject";
import { ChatPanel } from "@/components/chat/ChatPanel";
import { PlanTab } from "@/components/chat/PlanTab";
import { type ProjectChatProps, SideChat, SwarmMemberChat } from "@/components/chat/RightPaneChats";
import { usePopover } from "@/components/chat/ModelPicker";
import { SubagentTab } from "@/components/chat/SubagentTab";
import { DirectorCheckinBar } from "@/components/swarm/DirectorCheckinBar";
import { SwarmBoardView } from "@/components/swarm/SwarmBoardView";
import { SwarmDock } from "@/components/swarm/SwarmDock";
import { NewProjectDialog } from "@/components/projects/ProjectsHome";
import { ExperimentsTab } from "@/components/runs/ExperimentsTab";
import { SettingsView, type SettingsTab } from "@/components/settings/SettingsPage";
import { DemoWelcomeModal } from "@/components/sidebar/Tour";

import { Button, Spinner } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { TabBody } from "./TabBody";
import { WorkspaceConnection } from "./WorkspaceConnection";
import { useMachines } from "@/hooks/useMachines";
import { useShell } from "@/components/sidebar/Shell";
import { useModelName } from "@/components/chat/pickerAgents";
import { errorText } from "@/utils/errorText";
import { ProjectTabContent } from "./ProjectTabContent";
import { RightPane } from "./RightPane";
import { RightPaneTabStrip } from "./RightPaneTabStrip";
import { TerminalTab } from "./TerminalTab";
import { SwarmBoardContext, type SwarmBoardContextValue, type SwarmPostJumpTarget } from "@/components/swarm/SwarmBoardContext";
import { SwarmMentions } from "@/components/swarm/MentionChip";
import { useChatInfo } from "@/hooks/useChatInfo";
import { useCloseTabHotkey } from "@/hooks/useCloseTabHotkey";
import { useContentTabs } from "@/hooks/useContentTabs";
import { useCrowdRail } from "@/hooks/useCrowdRail";
import { useDemoWelcome } from "@/hooks/useDemoWelcome";
import { useDocumentTitle } from "@/hooks/useDocumentTitle";
import { useExperimentNames } from "@/hooks/useExperimentNames";
import { useExperimentTableView } from "@/hooks/useExperimentTableView";
import { useFileTabs } from "@/hooks/useFileTabs";
import { useFileViewState } from "@/hooks/useFileViewState";
import { useFocusedMessage } from "@/hooks/useFocusedMessage";
import { useHomeTabs } from "@/hooks/useHomeTabs";
import { useOpenChat } from "@/hooks/useOpenChat";
import { useOpenHomeTabHotkeys } from "@/hooks/useOpenHomeTabHotkeys";
import { useOpenedContentFocus } from "@/hooks/useOpenedContentFocus";
import { usePaneNavigation } from "@/hooks/usePaneNavigation";
import { usePersistPreferredAgent } from "@/hooks/usePersistPreferredAgent";
import { usePlanText } from "@/hooks/usePlanText";
import { useProjectData } from "@/hooks/useProjectData";
import { useReportFirstAction } from "@/hooks/useReportFirstAction";
import { useRequestedSettingsView } from "@/hooks/useRequestedSettingsView";
import { useRightPaneSearchHighlight } from "@/hooks/useRightPaneSearchHighlight";
import { useRightPaneTabs } from "@/hooks/useRightPaneTabs";
import { useRightTab } from "@/hooks/useRightTab";
import { useSaveLastLocation } from "@/hooks/useSaveLastLocation";
import { useSessionNavigation } from "@/hooks/useSessionNavigation";
import { useSideChats } from "@/hooks/useSideChats";
import { useSwarmActions } from "@/hooks/useSwarmActions";
import { useSwarmQuestions } from "@/hooks/useSwarmQuestions";
import { SWARM_BOARD_TAB, useSwarmTabs } from "@/hooks/useSwarmTabs";
import { useTabSwitchHotkeys } from "@/hooks/useTabSwitchHotkeys";
import { useTaskRoute } from "@/hooks/useTaskRoute";
import { useUnsavedFileGuard } from "@/hooks/useUnsavedFileGuard";

const EMPTY_STATE_CLASS_NAME = [
  "empty-state absolute inset-0 flex flex-col items-center",
  "justify-center gap-2.5 p-6 text-center text-subtext",
  "[&_p]:max-w-[46ch] [&_p]:m-0 [&_p]:text-sm [&_p]:leading-normal",
  "[&_p]:text-balance [&_p.empty-state-title]:text-2xl",
  "[&_p.empty-state-title]:font-normal [&_p.empty-state-title]:text-text",
  "[&_p.empty-state-hint]:text-lg [&_p.empty-state-hint]:text-subtext",
].join(" ");

export default function App({ runtime, projectId, pane }: { runtime: RuntimeInfo; projectId: string; pane?: Pane }) {
  const { showCustomDialog } = useWorkspace().dialogs;

  const workspace = useWorkspace();
  const { useProjectWorkspace } = useWorkspace().projects;
  const machines = useMachines();

  const router = useRouter();
  const route = useTaskRoute(projectId);
  const { location, destination, mainView, routeSessionId, sessionsQuery, activeSessionId } = route;
  const swarm = useSwarmTabs({ projectId, activeSessionId, sessions: sessionsQuery.data, sessionsPending: sessionsQuery.isPending });
  const { chatSessionId, activeSwarmDetail, directorSessionId, swarmRouteLoading, pendingSwarm, shownSwarm, setActiveSwarmTabKey, shownSwarmTabs, activeSwarmTab } = swarm;
  const shownSwarmId = shownSwarm?.detail.swarm.id ?? null;
  const { swarmQuestionsHidden, focusedSwarmQuestionId, focusedSwarmQuestionNonce, toggleSwarmQuestions, hideSwarmQuestions, focusSwarmQuestion } = useSwarmQuestions(shownSwarmId);
  const panelOpen = pane !== undefined || activeSwarmTab !== null;
  const selectedRunId = pane?.kind === "experiment" ? pane.runId ?? null : null;
  const { rightTab, paneVisit, setConsumedLine, setLineJump } = useRightTab(pane, location.href);
  const activeTabKey = activeSwarmTab?.key ?? rightTabKey(rightTab);
  const sessions = useMemo(() => sessionsQuery.data?.map((session) => session.id) ?? null, [sessionsQuery.data]);
  const navigation = usePaneNavigation({ projectId, activeSessionId, pane, activeSwarmTab, isTask: destination?.kind === "task" }, { routeSessionId, setActiveSwarmTabKey });
  const { navigationRef, closePanel, setSelectedRunId } = navigation;
  const setProjectId = useCallback((id: string | null) => {
    void router.navigate({ href: id ? `/projects/${encodeURIComponent(id)}` : "/projects" });
  }, [router]);

  const {
    projects, uiState, startupError, refetchStartupData, projectSettingsQuery, projectSettings,
    experiments, experimentDataReady, runs, runDataReady, artifacts,
  } = useProjectData(projectId);
  const tourCompletedRef = useRef<boolean | undefined>(undefined);
  tourCompletedRef.current = uiState?.tourCompleted;

  const experimentTableView = useExperimentTableView();
  const scopeTriggerRef = useRef<HTMLButtonElement>(null);
  const scopeMenu = usePopover(scopeTriggerRef);
  const { open: scopeMenuOpen, setOpen: setScopeMenuOpen } = scopeMenu;
  const { windowWidth, setPanelWidth, crowd } = useShell();
  const mainFind = useState<number | null>(null);
  const mobile = windowWidth < 768;
  const stackPanel = !mobile && mainView === "chat" && panelOpen && windowWidth < PANEL_MIN_WIDTH * 2;
  const focus = useOpenedContentFocus({ panelOpen, mainView, activeTabKey });
  const { bodyRef, pendingTabFocus, focusOpenedTab } = focus;
  const files = useFileViewState(navigationRef);
  const { sourceModesRef, fileBuffersRef, metadataRevision, setMetadataRevision, getFileBufferSession, getFileScroll } = files;
  const tabs = useRightPaneTabs({ activeSessionId, rightTab, paneVisit, selectedRunId, panelOpen, navigation, focus, files, setActiveSwarmTabKey });
  const {
    rightPaneState, applyWorkspace, visibleRightTabs, previewTab, selectRightTab, promoteRightTab, openFromRightTab,
    terminalTabOpen, terminalId, planTabs, codeTabs, getSubagentExpansionState,
    setFilesView, scope, setScope, panelMax, setPanelMax,
  } = tabs;
  const panelCoversChat = panelOpen && (mobile || panelMax);
  const { ready: workspaceReady, loaded: workspaceLoaded, error: workspaceError, retry: retryWorkspace, capture: captureWorkspace, workspace: workspaceRef } = useProjectWorkspace({
    projectId: uiState && sessions !== null && (destination?.kind !== "task" || !activeSessionId || sessions.includes(activeSessionId)) ? projectId : null, taskKey: activeSessionId ?? "new", location: location.href, pane,
    isTask: destination?.kind === "task", firstDemoOpen: uiState?.tourCompleted === false, state: rightPaneState,
    apply: applyWorkspace, getScroll: getFileScroll,
    sourceModes: sourceModesRef.current, revision: metadataRevision,
  });
  const ownMachine = runtime.kind === "ssh" ? runtime.session.host : null;
  const { selectMainView, onActiveSessionChange } = useSessionNavigation({
    projectId, route, sessions, navigationRef, workspaceReady, workspaceRef, captureWorkspace, ownMachine, tourCompletedRef, setMetadataRevision,
  });
  useUnsavedFileGuard(projectId, fileBuffersRef);
  useSaveLastLocation(location.href, uiState, workspaceReady);
  const [composerFocusNonce, setComposerFocusNonce] = useState(0);
  const focusComposer = useCallback(() => setComposerFocusNonce((nonce) => nonce + 1), []);
  const openNewProject = (importDraft?: string) => showCustomDialog({
    component: NewProjectDialog,
    props: {
      preferredAgent: uiState?.preferredAgent ?? null,
      remote: runtime.kind === "ssh",
      importing: importDraft !== undefined,
      onCreated: (project, publicationError) => {
        if (importDraft?.trim()) workspace.composers.seedComposer(project.id, importDraft);
        onProjectCreated(project, publicationError);
      },
    },
    onConfirm: () => {},
    onCancel: "close",
  });
  useDemoWelcome({
    projectId, projects, uiState, tourCompletedRef, focusComposer,
    showDemoWelcome: (closeDemoWelcome) => showCustomDialog({
      component: DemoWelcomeModal,
      props: {},
      onConfirm: async (choice) => {
        try {
          await closeDemoWelcome(choice);
        } catch {
          throw new Error(m.tour_save_error());
        }
        if (choice === "create_project") openNewProject();
      },
      onCancel: () => closeDemoWelcome("dismiss"),
    }),
  });

  const activeProject = projects?.find((p) => p.id === projectId) ?? null;
  const chatTitle = destination?.kind === "task" ? sessionsQuery.data?.find((session) => session.id === activeSessionId)?.title?.trim() || null : null;

  useDocumentTitle(chatTitle);
  const reportFirstAction = useReportFirstAction(projectId, mainView);

  const loadInitialState = () => {
    refetchStartupData();
    void sessionsQuery.refetch();
  };

  const persistPreferredAgent = usePersistPreferredAgent();
  const { runExperimentName, experimentName } = useExperimentNames(experiments, runs);

  const modelName = useModelName();
  const chatInfo = useChatInfo(sessionsQuery.data, modelName);
  const contentTabs = useContentTabs({ rightTab, paneVisit, tabs, navigation, experiments, runs, setPanelWidth, reportFirstAction });
  const {
    openExperimentTab, closeExperimentTab, openRunPage, openRunLogs, openExperimentNotes, openPlanTab, closePlanTab, openSubagentTab, closeSubagentTab,
    openSideTab, forgetSideTab, openCodeTabForExperiment, closeCodeTab,
  } = contentTabs;
  const fileTabs = useFileTabs({ projectId, projects, experiments, activeSessionId, rightTab, setLineJump, setConsumedLine, tabs, files, navigationRef });
  const { openFileTab, openChatFile, closeFileTab } = fileTabs;
  const {
    openExperimentsTab, openArtifactsTab, openWorktreeTab, openTerminalTab, closeHomeTab,
    runSetup, setupRun, setSetupRun, terminalKey, terminalStartedFor, restartTerminal,
  } = useHomeTabs({ projectId, activeSessionId, mainView, panelOpen, rightTab, tabs, navigation, setActiveSwarmTabKey, reportFirstAction });

  const sideChats = useSideChats({
    projectId, activeSessionId, sessions: sessionsQuery.data, navigationRef, tabs, openSideTab, forgetSideTab, onActiveSessionChange,
  });
  const { sideComposerFocusNonce, focusSideTab, renameSideChat, deleteSideChat, startSideChat, changeSideSession } = sideChats;
  const { revealMainChat, openChat } = useOpenChat({
    projectId, activeSessionId, mobile, closePanel, setPanelMax, setPanelWidth, setActiveSwarmTabKey, sideChats, focusComposer, onActiveSessionChange,
  });

  const { focusedMessage, setRequestedFocus, openSearchHit, clearSearch, openMessage } = useFocusedMessage({
    projectId, routeProjectId: destination?.projectId, activeSessionId, sessions: sessionsQuery.data, panelCoversChat, activeSwarmTab, rightTab, openChat,
  });
  useRightPaneSearchHighlight(focusedMessage, rightTab);

  const { focusedSwarmPost, openSwarmTab, closeSwarmTab, jumpToSwarmBoardPost, focusSwarmPostInSession, openSwarmMember, openStartedSwarm, launchSwarm } = useSwarmActions({
    swarm, isTask: destination?.kind === "task", activeSessionId, navigationRef, setPanelMax, setPanelWidth, setRequestedFocus, onActiveSessionChange,
  });

  const openSwarmExperiment = useCallback((experimentId: string, runId?: string) => {
    setActiveSwarmTabKey(null);
    openExperimentTab(experimentId, "overview", "preview", runId);
  }, [openExperimentTab, setActiveSwarmTabKey]);

  const focusDirectorPost = useCallback((target?: SwarmPostJumpTarget) => {
    if (target && directorSessionId) void focusSwarmPostInSession(directorSessionId, target);
    else focusComposer();
  }, [focusComposer, directorSessionId, focusSwarmPostInSession]);

  const mainSwarmCtx = useMemo<SwarmBoardContextValue | null>(() => activeSwarmDetail && chatSessionId
    ? {
      detail: activeSwarmDetail,
      viewerSessionId: chatSessionId,
      onJumpToBoardPost: (postId) => jumpToSwarmBoardPost(activeSwarmDetail.swarm.id, postId),
    }
    : null, [activeSwarmDetail, chatSessionId, jumpToSwarmBoardPost]);

  const closeRightTab = (tab: RightTab) => {
    if (typeof tab === "string") closeHomeTab(tab);
    else if ("code" in tab) closeCodeTab(tab);
    else if ("kind" in tab) {
      if (tab.kind === "plan") closePlanTab(tab);
      else if (tab.kind === "side") forgetSideTab(tab);
      else closeSubagentTab(tab);
    } else if ("path" in tab) void closeFileTab(tab);
    else closeExperimentTab(tab);
  };

  const openView = (view: SettingsTab) => focus.focusOpenedView(view, () => selectMainView(view));

  useRequestedSettingsView(openView, ownMachine);

  const panelShown = panelOpen && mainView === "chat";
  useCloseTabHotkey({
    mainView, activeSessionId, panelShown, selectMainView, onActiveSessionChange,
    closeActiveTab: () => {
      if (activeSwarmTab) closeSwarmTab(activeSwarmTab.swarmId, activeSwarmTab.key);
      else closeRightTab(rightTab);
    },
  });
  const openExperiments = () => focusOpenedTab("experiments", openExperimentsTab);
  const openFiles = () => focusOpenedTab("files", () => { setFilesView("files"); openWorktreeTab(); });
  const openArtifacts = () => focusOpenedTab("artifacts", openArtifactsTab);
  const openTerminal = () => focusOpenedTab("terminal", openTerminalTab);
  useOpenHomeTabHotkeys({ enabled: workspaceReady, openExperiments, openFiles, openArtifacts, openTerminal });
  useCrowdRail(crowd, panelShown, closePanel);

  function onProjectCreated(project: Project, publicationError: string | null) {
    void router.navigate({ href: `/projects/${encodeURIComponent(project.id)}${publicationError ? "/settings/project" : ""}` });
    if (publicationError) {
      showAlert(publicationError, "error");
    }
  }

  const expTab =
    typeof rightTab === "object" && "id" in rightTab ? rightTab : null;
  const fileTab = typeof rightTab === "object" && "path" in rightTab ? rightTab : null;
  const planTab =
    typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "plan"
      ? rightTab
      : null;
  const planText = usePlanText(planTab, planTabs, sessions);
  const subagentTab =
    typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "subagent"
      ? rightTab
      : null;
  const sideTab =
    typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "side"
      ? rightTab
      : null;
  const sideSession = sideTab ? sessionsQuery.data?.find((session) => session.id === sideTab.sessionId) : undefined;
  const sideParentSession = sessionsQuery.data?.find((session) => session.id === activeSessionId);
  const requestedCodeTab =
    typeof rightTab === "object" && "code" in rightTab ? rightTab : null;
  const codeTab = requestedCodeTab
    ? (codeTabs.find((tab) => sameCodeTab(tab, requestedCodeTab)) ?? null)
    : null;
  let activeWorkspaceView: "files" | "artifacts" | "experiments" | "terminal" | null = null;
  if (panelOpen && !activeSwarmTab) {
    if (expTab || codeTab) activeWorkspaceView = "experiments";
    else if (fileTab) activeWorkspaceView = fileTab.source === "artifacts" ? "artifacts" : "files";
    else if (rightTab === "files" || rightTab === "artifacts" || rightTab === "experiments" || rightTab === "terminal") activeWorkspaceView = rightTab;
  }
  const workspaceToolProps = {
    activeView: activeWorkspaceView,
    sessionId: activeSessionId,
    onCompute: () => openView("compute"),
    onFiles: openFiles,
    onTerminal: openTerminal,
    findOpen: mainFind[0] !== null,
    onFind: () => mainFind[1](Date.now()),
    onArtifacts: openArtifacts,
    onExperiments: openExperiments,
    onBoard: shownSwarmId ? () => {
      pendingTabFocus.current = SWARM_BOARD_TAB;
      openSwarmTab(shownSwarmId);
    } : undefined,
    onSideChat: activeSessionId ? () => void startSideChat(activeSessionId, "") : undefined,
    sessions: sessionsQuery.data ?? [],
    onSelectSideChat: focusSideTab,
    onRenameSideChat: renameSideChat,
    onDeleteSideChat: deleteSideChat,
  };
  useTabSwitchHotkeys({ panelShown, visibleRightTabs, rightTab, focusOpenedTab, selectRightTab });
  const tabExperiment = expTab ? (experiments.find((e) => e.id === expTab.id) ?? null) : null;
  const codeExperiment = codeTab
    ? (experiments.find((experiment) => experiment.id === codeTab.experimentId && experiment.branchName === codeTab.branch) ?? null)
    : null;

  if (!destination || destination.kind === "resume") return null;

  if (startupError) {
    return (
      <div className="app-pane flex flex-col h-full">
        <div className={EMPTY_STATE_CLASS_NAME}>
          <p>{startupError}</p>
          <Button variant="primary" onClick={loadInitialState}>{m.app_retry()}</Button>
        </div>
        {machines.oneMachine && <WorkspaceConnection runtime={runtime} />}
      </div>
    );
  }

  if (projects && !activeProject) {
    return <div className={EMPTY_STATE_CLASS_NAME}>{m.model_picker_unavailable()}<Button onClick={() => setProjectId(null)}>{m.app_projects()}</Button></div>;
  }

  if (projects === null || uiState === null) {
    return (
      <div className="app-pane flex flex-col h-full">
        <div className={EMPTY_STATE_CLASS_NAME}>
          <Spinner />
        </div>
      </div>
    );
  }

  if (!activeProject) {
    return <div className={EMPTY_STATE_CLASS_NAME}>{m.model_picker_unavailable()}<Button onClick={() => setProjectId(null)}>{m.app_projects()}</Button></div>;
  }

  const conversationError = (!workspaceLoaded && workspaceError)
    || (!sessionsQuery.data && sessionsQuery.error ? ltr(errorText(sessionsQuery.error)) : null)
    || (destination.kind === "task" && activeSessionId && sessions && !sessions.includes(activeSessionId) ? m.model_picker_unavailable() : null);
  const conversationLoading = !conversationError && (!workspaceLoaded || sessions === null);
  const showWorkspaceTools = mainView === "chat" && workspaceReady && !conversationError;
  const retryConversation = () => { retryWorkspace(); void sessionsQuery.refetch(); };

  const chatProps: ProjectChatProps = {
    projectId,
    projectName: projectLabel(activeProject),
    onSelectMainView: selectMainView,
    onOpenFile: openChatFile,
    onOpenRun: openRunLogs,
    onOpenRunPage: openRunPage,
    runExperimentName,
    chatInfo,
    onOpenMessage: openMessage,
    focusedMessage,
    onOpenSearchHit: openSearchHit,
    onClearSearch: clearSearch,
    onOpenExperiment: openExperimentNotes,
    experimentName,
    onOpenPlan: openPlanTab,
    onOpenSubagent: openSubagentTab,
    onOpenSideChat: (parentSessionId, question) => void startSideChat(parentSessionId, question),
    onOpenDelegate: openChat,
    runtime,
    onPreferredAgentChange: persistPreferredAgent,
  };

  return (
    <div className="app-pane relative flex flex-col h-full">
      {workspaceError && <div role="alert" className="flex items-center gap-2 px-4 mac-titlebar:ps-titlebar-sidebar-controls mac-titlebar:min-h-titlebar win-titlebar:pe-win-controls py-2 text-subtext"><span>{workspaceError}</span><Button onClick={retryWorkspace}>{m.app_retry()}</Button></div>}
      <div ref={bodyRef} className={`workspace-body relative flex flex-1 min-h-0 ${stackPanel ? "flex-col [&>.chat-pane]:overflow-y-auto [&_.chat-empty]:min-h-0 [&_.chat-empty]:overflow-y-auto [&_.chat-empty]:justify-start [&_.chat-empty]:p-0" : ""} ${showWorkspaceTools ? "max-md:pb-mobile-nav" : ""}`}>
        {projectId && (
          <SwarmBoardContext value={mainSwarmCtx}>
          <SwarmMentions members={mainSwarmCtx?.detail.members}>
          <ChatPanel
            {...chatProps}
            find={mainFind}
            headerTools={showWorkspaceTools && !panelCoversChat && (
              <WorkspaceTools placement="corner" showAddMenu={!panelOpen && !mobile} {...workspaceToolProps} />
            )}
            contentLoading={conversationLoading || swarmRouteLoading}
            contentError={conversationError || null}
            onRetryContent={retryConversation}
            contentInert={mobile && panelOpen && mainView === "chat"}
            onImportProject={openNewProject}
            mainView={mainView}
            onLaunchSwarm={launchSwarm}
            onSwarmStarted={openStartedSwarm}
            pendingSwarmSourceSessionId={pendingSwarm?.sourceSessionId ?? null}
            composerTop={shownSwarm && (
              <SwarmDock
                key={shownSwarm.detail.swarm.id}
                detail={shownSwarm.detail}
                starting={shownSwarm.starting}
                boardOpen={activeSwarmTab?.key === SWARM_BOARD_TAB}
                questionsShown={!swarmQuestionsHidden}
                onToggleBoard={() => {
                  const swarmId = shownSwarm.detail.swarm.id;
                  if (activeSwarmTab?.key === SWARM_BOARD_TAB) closeSwarmTab(swarmId, SWARM_BOARD_TAB);
                  else openSwarmTab(swarmId);
                }}
                onToggleQuestions={() => toggleSwarmQuestions(shownSwarm.detail.swarm.id)}
                onInspectMember={openSwarmMember}
                onOpenAgentSettings={() => selectMainView("agents")}
              />
            )}
            swarmQuestions={shownSwarm ? {
              swarmId: shownSwarm.detail.swarm.id,
              paused: shownSwarm.detail.swarm.status === "paused",
              questions: shownSwarm.detail.questions,
              members: shownSwarm.detail.members,
              hidden: swarmQuestionsHidden,
              focusId: focusedSwarmQuestionId,
              focusNonce: focusedSwarmQuestionNonce,
              onHide: () => hideSwarmQuestions(shownSwarm.detail.swarm.id),
              onInspectMember: openSwarmMember,
            } : null}
            composerLeading={activeSwarmDetail && <DirectorCheckinBar key={activeSwarmDetail.swarm.id} detail={activeSwarmDetail} />}
            onRunSetup={runtime.kind === "ssh" ? undefined : runSetup}
            composerFocusNonce={composerFocusNonce}
            activeSessionId={chatSessionId}
            onActiveSessionChange={onActiveSessionChange}
            preferredAgent={projectSettingsQuery.isSuccess ? projectSettings?.agent ?? uiState.preferredAgent : null}
          >
            {mainView !== "chat" ? (
              <SettingsView
                remote={runtime.kind === "ssh"}
                tab={mainView}
                project={activeProject}
                onSelectTab={selectMainView}
                onProjectRemoved={() => setProjectId(null)}
              />
            ) : null}
          </ChatPanel>
          </SwarmMentions>
          </SwarmBoardContext>
        )}
        {showWorkspaceTools && mobile && (
          <WorkspaceTools placement="mobile" {...workspaceToolProps} />
        )}
        {mainView === "chat" && panelOpen && (
          <RightPane
            mobile={mobile}
            stackPanel={stackPanel}
            panelMax={panelMax}
            setPanelMax={setPanelMax}
            onClose={() => {
              setActiveSwarmTabKey(null);
              closePanel();
              setPanelMax(false);
            }}
            tabStrip={
              <RightPaneTabStrip
                activeTabKey={activeTabKey}
                shownSwarmTabs={shownSwarmTabs}
                onSelectSwarmTab={setActiveSwarmTabKey}
                onCloseSwarmTab={closeSwarmTab}
                visibleRightTabs={visibleRightTabs}
                previewTab={previewTab}
                sessions={sessionsQuery.data}
                experiments={experiments}
                getFileBufferSession={(tab) => getFileBufferSession(fileScrollKey(projectId, activeSessionId, tab))}
                onSelect={selectRightTab}
                onPromote={promoteRightTab}
                onClose={closeRightTab}
              />
            }
            tools={showWorkspaceTools && <div className="flex h-8 shrink-0 items-center self-end ps-1"><WorkspaceTools placement={panelCoversChat ? "max" : "tabs"} {...workspaceToolProps} /></div>}
          >
            {/* The terminal body is the standalone TabBody after this chain. */}
            {activeSwarmTab && shownSwarm && !activeSwarmTab.member ? (
              <TabBody>
                <SwarmBoardView
                  key={shownSwarm.detail.swarm.id}
                  detail={shownSwarm.detail}
                  starting={shownSwarm.starting}
                  focusedPost={focusedSwarmPost}
                  onInspectMember={openSwarmMember}
                  onOpenExperiment={openSwarmExperiment}
                  onOpenFile={(path, line, exp, ref, intent) => openChatFile(path, shownSwarm.detail.swarm.sessionId, line, exp, ref, intent)}
                  onOpenRun={openRunLogs}
                  onOpenDirector={focusDirectorPost}
                  onOpenQuestion={(questionId) => {
                    const swarmId = shownSwarm.detail.swarm.id;
                    revealMainChat();
                    focusSwarmQuestion(swarmId, questionId);
                  }}
                />
              </TabBody>
            ) : activeSwarmTab?.member && projectId ? (
              <TabBody>
                <SwarmMemberChat
                  member={activeSwarmTab.member}
                  activeSwarmDetail={activeSwarmDetail}
                  jumpToSwarmBoardPost={jumpToSwarmBoardPost}
                  chatProps={chatProps}
                  composerFocusNonce={sideComposerFocusNonce}
                  onActiveSessionChange={onActiveSessionChange}
                  preferredAgent={uiState.preferredAgent}
                />
              </TabBody>
            ) : rightTab === "terminal" && terminalTabOpen ? null : !pane || !workspaceReady || ((pane.kind === "experiment" || pane.kind === "code") && !experimentDataReady) || (pane.kind === "experiment" && pane.runId && !runDataReady) ? (
              <TabBody><Spinner /></TabBody>
            ) : (expTab && (!tabExperiment || (selectedRunId && !runs.some((run) => run.id === selectedRunId && run.experimentId === expTab.id))))
              || (requestedCodeTab && !codeExperiment)
              || ("sessionId" in pane && pane.sessionId && !sessions?.includes(pane.sessionId)) ? (
              <TabBody><div className="p-6 text-subtext">{m.model_picker_unavailable()}</div></TabBody>
            ) : rightTab === "experiments" ? (
              <TabBody>
                <ExperimentsTab
                  projectId={projectId}
                  activeSessionId={activeSessionId}
                  sessions={sessionsQuery.data}
                  experiments={experiments}
                  runs={runs}
                  scope={scope}
                  setScope={setScope}
                  scopeMenu={scopeMenu}
                  scopeTriggerRef={scopeTriggerRef}
                  tableView={experimentTableView}
                  openExperimentTab={openExperimentTab}
                  openCodeTabForExperiment={openCodeTabForExperiment}
                />
              </TabBody>
            ) : planTab ? (
              <TabBody>
                {/* The plan markdown is already client-side — render directly,
                  file links resolve against the plan's session worktree. */}
                <PlanTab
                  projectId={projectId}
                  planTab={planTab}
                  text={planText}
                  onOpenFile={(path, line, exp, ref, intent) =>
                    openFromRightTab(planTab, () =>
                      openFileTab(
                        path,
                        planTab.sessionId,
                        ref,
                        line,
                        exp,
                        undefined,
                        intent,
                      ),
                    )
                  }
                />
              </TabBody>
            ) : sideTab && projectId ? (
              <TabBody>
                <SideChat
                  sideTab={sideTab}
                  sideSession={sideSession}
                  sideParentSession={sideParentSession}
                  activeSwarmDetail={activeSwarmDetail}
                  jumpToSwarmBoardPost={jumpToSwarmBoardPost}
                  chatProps={chatProps}
                  openFromSideTab={(open) => openFromRightTab(sideTab, open)}
                  composerFocusNonce={sideComposerFocusNonce}
                  sideParentSessionId={sideTab.sessionId === null ? activeSessionId ?? undefined : undefined}
                  onLaunchSwarm={launchSwarm}
                  onSwarmStarted={openStartedSwarm}
                  pendingSwarmSourceSessionId={pendingSwarm?.sourceSessionId ?? null}
                  onActiveSessionChange={(sessionId, options) => changeSideSession(sideTab, sessionId, options)}
                  preferredAgent={uiState.preferredAgent}
                />
              </TabBody>
            ) : subagentTab ? (
              <SubagentTab
                projectId={projectId}
                key={subagentTab.spawnPartId}
                sessionId={subagentTab.sessionId}
                spawnPartId={subagentTab.spawnPartId}
                expansionState={getSubagentExpansionState(subagentTab)}
                searchQuery={focusedMessage?.spawnPartId === subagentTab.spawnPartId ? focusedMessage.query : undefined}
                searchNonce={focusedMessage?.nonce}
                searchPartId={focusedMessage?.partId}
                onOpenFile={(path, line, exp, ref, intent) =>
                  openFromRightTab(subagentTab, () =>
                    openChatFile(path, subagentTab.sessionId, line, exp, ref, intent),
                  )
                }
                onOpenRun={(runId, intent) =>
                  openFromRightTab(subagentTab, () => openRunLogs(runId, intent))
                }
                runExperimentName={runExperimentName}
                onOpenExperiment={(experimentId, intent) =>
                  openFromRightTab(subagentTab, () => openExperimentNotes(experimentId, intent))
                }
                experimentName={experimentName}
                onOpenSubagent={(pid, label, intent) =>
                  openFromRightTab(subagentTab, () =>
                    openSubagentTab(subagentTab.sessionId, pid, label, intent),
                  )
                }
              />
            ) : (
              <ProjectTabContent
                project={activeProject}
                activeSessionId={activeSessionId}
                remote={runtime.kind === "ssh"}
                rightTab={rightTab}
                tabs={tabs}
                contentTabs={contentTabs}
                fileTabs={fileTabs}
                files={files}
                artifacts={artifacts}
                experiments={experiments}
                runs={runs}
                tabExperiment={tabExperiment}
                selectedRunId={selectedRunId}
                setSelectedRunId={setSelectedRunId}
                codeTab={codeTab}
                codeExperiment={codeExperiment}
              />
            )}
            {terminalTabOpen && (
              <TerminalTab
                projectId={activeProject.id}
                activeSessionId={activeSessionId}
                terminalId={terminalId}
                active={rightTab === "terminal" && !activeSwarmTab}
                setupRun={setupRun}
                setSetupRun={setSetupRun}
                terminalKey={terminalKey}
                terminalStartedFor={terminalStartedFor}
                restartTerminal={restartTerminal}
              />
            )}
          </RightPane>
        )}
      </div>
      <EscapeScope enabled={scopeMenuOpen} onEscape={() => { setScopeMenuOpen(false); scopeTriggerRef.current?.focus(); }} />
    </div>
  );
}
