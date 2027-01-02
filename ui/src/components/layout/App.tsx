import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, useContext } from "react";
import { useQuery } from "@tanstack/react-query";
import { useHotkey, useHotkeys } from "@tanstack/react-hotkeys";
import { useRouter } from "@tanstack/react-router";
import { Maximize2, Minimize2, X } from "lucide-react";
import { isDemoProjectId, type AgentSelection, type RuntimeInfo } from "@/api/api";
import type { SearchHit } from "@/api/api.gen";
import { ChatPanel } from "@/components/chat/ChatPanel";
import { useModelName } from "@/components/chat/pickerAgents";
import type { FocusedMessage } from "@/components/chat/Transcript";
import { projectLabel } from "@/components/projects/NoProject";
import { NewProjectDialog } from "@/components/projects/ProjectsHome";
import { useExperimentsView } from "@/components/runs/ExperimentsTab";
import { SettingsView, type SettingsTab } from "@/components/settings/SettingsPage";
import { useShell } from "@/components/sidebar/Shell";
import { DemoWelcomeModal } from "@/components/sidebar/Tour";
import { DirectorCheckinBar } from "@/components/swarm/DirectorCheckinBar";
import { SwarmDock } from "@/components/swarm/SwarmDock";
import { SwarmScope } from "@/components/swarm/SwarmScope";
import { Button, IconButton, Spinner, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useMachines } from "@/hooks/useMachines";
import { useRightPaneSearchHighlight } from "./useRightPaneSearchHighlight";
import { SWARM_BOARD_TAB, useRightPaneTabs } from "./useRightPaneTabs";
import { useSideChats } from "./useSideChats";
import { useSwarms, useTaskSwarm } from "./useSwarms";
import { useStableCallback } from "@/hooks/useStableCallback";
import { useTaskRoute } from "./useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutUpdateUiState } from "@/mutations/settings";
import { m } from "@/paraglide/messages.js";
import { delegateModelLabel, mainChatId } from "@/utils/chat/delegates";
import { errorText } from "@/utils/errorText";
import { appHotkeys } from "@/utils/hotkeys";
import { ltr } from "@/utils/i18n";
import { navigateKeyboardList } from "@/utils/keyboardNavigation";
import { commandRegion, subscribeCommandRegion } from "@/utils/keyboardRegion";
import { useLocale } from "@/utils/locale";
import { PANEL_MIN_WIDTH, panelMaxWidth } from "@/utils/panelLayout";
import { showAlert } from "@/utils/showAlert";
import { getTaskWorkspace, safeLocation, taskLocation, type Pane } from "@/utils/workspaceState";
import { defaultTaskWorkspace } from "@/utils/workspaceTabs";
import { RightPaneContent } from "./RightPaneContent";
import { RightPaneResizer } from "./RightPaneResizer";
import { RightPaneTabStrip } from "./RightPaneTabStrip";
import { TabBody } from "./TabBody";
import { TerminalTab } from "./TerminalTab";
import { WorkspaceConnection } from "./WorkspaceConnection";
import { NotedDock, openNoted } from "@/notes/NotedDock";
import { WorkspaceTools } from "./WorkspaceTools";

const EMPTY_STATE_CLASS_NAME = [
  "empty-state absolute inset-0 flex flex-col items-center",
  "justify-center gap-2.5 p-6 text-center text-subtext",
  "[&_p]:max-w-[46ch] [&_p]:m-0 [&_p]:text-sm [&_p]:leading-normal",
  "[&_p]:text-balance [&_p.empty-state-title]:text-2xl",
  "[&_p.empty-state-title]:font-normal [&_p.empty-state-title]:text-text",
  "[&_p.empty-state-hint]:text-lg [&_p.empty-state-hint]:text-subtext",
].join(" ");

function useNameLookup(next: Map<string, string>) {
  const current = useRef(next);
  const unchanged = current.current.size === next.size
    && [...next].every(([key, value]) => current.current.get(key) === value);
  if (!unchanged) current.current = next;
  const names = current.current;
  return useCallback((idOrPrefix: string) => {
    const exact = names.get(idOrPrefix);
    if (exact) return exact;
    const matches = [...names].filter(([id]) => id.startsWith(idOrPrefix));
    return matches.length === 1 ? matches[0][1] : "";
  }, [names]);
}

function useExperimentNames(projectId: string) {
  const { listExperimentsQuery, listRunsQuery } = useWorkspace().queries;
  const { data: experiments } = useQuery(listExperimentsQuery(projectId));
  const { data: runs } = useQuery(listRunsQuery(projectId));
  const locale = useLocale();
  const [experimentNames, runNames] = useMemo(() => {
    const unnamed = m.tree_experiment({}, { locale });
    const names = new Map(experiments?.map((experiment) => [experiment.id, experiment.title?.trim() || experiment.slug || unnamed]));
    return [names, new Map(runs?.map((run) => [run.id, names.get(run.experimentId) ?? unnamed]))];
  }, [experiments, runs, locale]);
  return { experimentName: useNameLookup(experimentNames), runExperimentName: useNameLookup(runNames) };
}

export default function App({ runtime, projectId, pane }: { runtime: RuntimeInfo; projectId: string; pane?: Pane }) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const {
    call,
    api: { captureUiEvent },
    dialogs: { showCustomDialog },
    persistence: { globalWorkspaceWriter },
    projects: { useProjectWorkspace, inheritNewTaskWorkspace, getCachedProjectWorkspace },
    queries: { listChatSessionsQuery, listProjectsQuery, getUiStateQuery, getProjectSettingsQuery, getArtifactsQuery },
    queryClient,
    requests: { hostConnect, settingsView },
  } = workspace;
  const { openMachineSettings, oneMachine } = useMachines();
  const router = useRouter();
  const shell = useShell();
  const locale = useLocale();

  const route = useTaskRoute(projectId, pane);
  const { href, destination, isTask, mainView, activeSessionId, rememberedSessionRef, sessionsQuery, currentRef, navigatePane } = route;
  const sessions = useMemo(() => sessionsQuery.data?.map((session) => session.id) ?? null, [sessionsQuery.data]);
  const taskSwarm = useTaskSwarm(route);
  const tabs = useRightPaneTabs(route, taskSwarm.shown?.swarm.id ?? null, shell.setPanelWidth);
  const { bodyRef, rightTab, activeSwarmTab, panelOpen, panelMax, setPanelMax, setActiveSwarmTabKey, pendingTabFocus, pendingViewFocus, openHomeTab, focusHomeTab, focusSide, files } = tabs;
  const { saveMetadata } = files;
  const closePanel = () => navigatePane(undefined);
  const openProject = (id: string | null) => void router.navigate({ href: id ? `/projects/${encodeURIComponent(id)}` : "/projects" });

  const projectsQuery = useQuery(listProjectsQuery());
  const projects = projectsQuery.data ?? null;
  const uiStateQuery = useQuery(getUiStateQuery());
  const uiState = uiStateQuery.data ?? null;
  const tourCompletedRef = useRef<boolean | undefined>(undefined);
  tourCompletedRef.current = uiState?.tourCompleted;
  const failedStartupItems = [
    !projectsQuery.data && projectsQuery.error ? m.app_projects() : null,
    !uiStateQuery.data && uiStateQuery.error ? m.app_settings() : null,
  ].filter((item) => item !== null);
  const startupError = failedStartupItems.length
    ? m.app_startup_load_failed({ items: new Intl.ListFormat(locale).format(failedStartupItems) })
    : null;
  const projectSettingsQuery = useQuery(getProjectSettingsQuery(projectId));
  const projectSettings = projectSettingsQuery.data;
  const artifacts = useQuery(getArtifactsQuery(projectId)).data ?? null;
  const experimentsView = useExperimentsView();

  const { windowWidth, railDocked, railWidth, panelWidth } = shell;
  const mainFind = useState<number | null>(null);
  const mobile = windowWidth < 768;
  const panelCoversChat = panelOpen && (mobile || panelMax);
  const stackPanel = !mobile && mainView === "chat" && panelOpen && windowWidth < PANEL_MIN_WIDTH * 2;
  const visiblePanelWidth = Math.min(panelWidth, panelMaxWidth(windowWidth, railDocked ? railWidth : 0));

  const { ready: workspaceReady, loaded: workspaceLoaded, error: workspaceError, retry: retryWorkspace, capture: captureWorkspace, workspace: workspaceRef } = useProjectWorkspace({
    projectId: uiState && sessions !== null && (!isTask || !activeSessionId || sessions.includes(activeSessionId)) ? projectId : null, taskKey: activeSessionId ?? "new", location: href, pane,
    isTask, firstDemoOpen: uiState?.tourCompleted === false, state: tabs.session,
    apply: tabs.restore, getScroll: files.getScroll,
    sourceModes: files.sourceModesRef.current, revision: files.metadataRevision,
  });
  const ownMachine = runtime.kind === "ssh" ? runtime.session.host : null;
  const inSettings = destination?.kind === "settings" && destination.section !== "project";
  const selectMainView = useCallback((view: "chat" | SettingsTab) => {
    if (view === "chat") {
      const id = rememberedSessionRef.current;
      void router.navigate({ href: taskLocation(projectId, id, getTaskWorkspace(workspaceRef.current, id ?? "new")?.active) });
    } else if (ownMachine && !oneMachine && view !== "project" && !inSettings) openMachineSettings(ownMachine, view);
    else void router.navigate({ href: `/projects/${encodeURIComponent(projectId)}/settings/${view}` });
  }, [router, projectId, rememberedSessionRef, workspaceRef, ownMachine, oneMachine, openMachineSettings, inSettings]);
  const onActiveSessionChange = useCallback((sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => {
    const target = options?.projectId ?? projectId;
    const sameProject = target === projectId;
    const startsNewTask = sameProject && options?.replace && sessionId && activeSessionId === null;
    if (startsNewTask) {
      captureWorkspace();
      inheritNewTaskWorkspace(target, sessionId);
    }
    const saved = getTaskWorkspace(getCachedProjectWorkspace(target), sessionId ?? "new");
    const remembered = saved ? saved.active : (isDemoProjectId(target) ? defaultTaskWorkspace(sessionId ?? undefined, tourCompletedRef.current === false)?.active : undefined);
    const nextPane = startsNewTask ? currentRef.current.pane : remembered;
    void router.navigate({
      href: taskLocation(target, sessionId, nextPane),
      replace: sameProject && options?.replace,
      state: options?.launching ? { launching: true } : undefined,
    });
  }, [router, projectId, activeSessionId, captureWorkspace, inheritNewTaskWorkspace, getCachedProjectWorkspace, currentRef]);
  useEffect(() => {
    if (workspaceReady && !isTask && !rememberedSessionRef.current && workspaceRef.current.lastTaskId && sessions?.includes(workspaceRef.current.lastTaskId)) {
      rememberedSessionRef.current = workspaceRef.current.lastTaskId;
      saveMetadata();
    }
  }, [workspaceReady, isTask, workspaceRef, sessions, rememberedSessionRef, saveMetadata]);
  const lastGlobalLocation = useRef<string | null>(null);
  useEffect(() => {
    const savedLocation = safeLocation(href);
    if (!uiState || !workspaceReady || !savedLocation) return;
    globalWorkspaceWriter.save({ lastLocation: savedLocation }, lastGlobalLocation.current === savedLocation ? 250 : 0);
    lastGlobalLocation.current = savedLocation;
  }, [href, uiState, workspaceReady, globalWorkspaceWriter]);

  const [composerFocusNonce, setComposerFocusNonce] = useState(0);
  const closeDemoWelcome = useCallback(async (choice: "explore_demo" | "create_project" | "dismiss") => {
    const firstClose = tourCompletedRef.current === false;
    await mutUpdateUiState.runAsHeadlessPromise(workspace, { tourCompleted: true }, {});
    if (firstClose) captureUiEvent({ name: "demo_welcome_choice", choice });
    if (choice === "explore_demo") setComposerFocusNonce((n) => n + 1);
  }, [workspace, captureUiEvent]);
  const openNewProject = (importDraft?: string) => showCustomDialog({
    component: NewProjectDialog,
    props: {
      preferredAgent: uiState?.preferredAgent ?? null,
      remote: runtime.kind === "ssh",
      importing: importDraft !== undefined,
      onCreated: (project, publicationError) => {
        if (importDraft?.trim()) workspace.composers.seedComposer(project.id, importDraft);
        void router.navigate({ href: `/projects/${encodeURIComponent(project.id)}${publicationError ? "/settings/project" : ""}` });
        if (publicationError) showAlert(publicationError, "error");
      },
    },
    onConfirm: () => {},
    onCancel: "close",
  });
  const openNewProjectRef = useRef(openNewProject);
  openNewProjectRef.current = openNewProject;
  const demoWelcomeShown = useRef(false);

  useEffect(() => {
    if (!isDemoProjectId(projectId) || !uiState?.onboardingCompleted) return;
    if (!projects?.some((project) => project.id === projectId)) return;
    if (uiState.tourCompleted) return;
    if (demoWelcomeShown.current) return;
    demoWelcomeShown.current = true;
    const openNew = openNewProjectRef.current;
    showCustomDialog({
      component: DemoWelcomeModal,
      props: {},
      onConfirm: async (choice) => {
        try {
          await closeDemoWelcome(choice);
        } catch {
          throw new Error(m.tour_save_error());
        }
        if (choice === "create_project") openNew();
      },
      onCancel: () => closeDemoWelcome("dismiss"),
    });
  }, [projectId, projects, uiState?.onboardingCompleted, uiState?.tourCompleted, showCustomDialog, closeDemoWelcome]);

  const activeProject = projects?.find((p) => p.id === projectId) ?? null;
  const chatTitle = isTask ? sessionsQuery.data?.find((session) => session.id === activeSessionId)?.title?.trim() || null : null;

  useEffect(() => {
    document.title = chatTitle ?? "OpenResearch";
    return () => { document.title = "OpenResearch"; };
  }, [chatTitle]);

  useEffect(() => {
    if (sessions && rememberedSessionRef.current && !sessions.includes(rememberedSessionRef.current)) rememberedSessionRef.current = null;
  }, [sessions, rememberedSessionRef]);

  const persistPreferredAgent = useCallback((selection: AgentSelection) => new Promise<void>((resolve) => {
    mutUpdateUiState.run(workspace, { preferredAgent: selection });
    resolve();
  }), [workspace]);

  const [setupRun, setSetupRun] = useState<{ command: string; path: string; attempt: number } | null>(null);
  const runSetup = (command: string, path: string) => {
    setSetupRun((current) => ({ command, path, attempt: (current?.attempt ?? 0) + 1 }));
    openHomeTab("terminal");
  };
  // The run's socket closes whenever its tab body unmounts; remounting would start the command again.
  const setupMountable = panelOpen && mainView === "chat" && tabs.terminalTabOpen;
  useEffect(() => {
    if (!setupMountable) setSetupRun(null);
  }, [setupMountable]);

  const { experimentName, runExperimentName } = useExperimentNames(projectId);
  const modelName = useModelName();
  const chatSessionsRef = useRef(sessionsQuery.data);
  chatSessionsRef.current = sessionsQuery.data;
  const chatInfoKey = (sessionsQuery.data ?? [])
    .map((session) => `${session.id}\u0000${session.title ?? ""}\u0000${session.model ?? ""}\u0000${session.harness}\u0000${session.profile ?? ""}`)
    .join("\u0001");
  const chatInfo = useMemo(() => {
    void chatInfoKey;
    const chats = new Map((chatSessionsRef.current ?? []).map((session) => [
      session.id,
      { title: session.title?.trim() || delegateModelLabel(session, modelName), harness: session.harness },
    ]));
    return (sessionId: string) => chats.get(sessionId);
  }, [chatInfoKey, modelName]);

  const revealMainChat = () => {
    if (mobile) {
      setActiveSwarmTabKey(null);
      closePanel();
    }
    setPanelMax(false);
    setComposerFocusNonce((nonce) => nonce + 1);
  };
  const openChat = useStableCallback((sessionId: string, owner: string = projectId) => {
    const mainId = mainChatId(queryClient.getQueryData(listChatSessionsQuery(owner).queryKey) ?? [], sessionId);

    if (sessionId === activeSessionId) revealMainChat();
    else if (mainId === activeSessionId) focusSide(sessionId);
    else if (!mainId || mainId === sessionId) onActiveSessionChange(sessionId, { projectId: owner });
    else {
      setActiveSwarmTabKey(null);
      tabs.focusSideComposer();
      tabs.widenPanel();
      void router.navigate({ href: taskLocation(owner, mainId, { kind: "side", sessionId }) });
    }
  });

  const [requestedFocus, setRequestedFocus] = useState<FocusedMessage | null>(null);
  const focusedMessage = destination?.projectId === projectId ? requestedFocus : null;
  const openSearchHit = useStableCallback((hit: SearchHit, query: string) => {
    const visible = hit.projectId === projectId && (hit.sessionId === activeSessionId ? !panelCoversChat
      : !activeSwarmTab && typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "side" && rightTab.sessionId === hit.sessionId);
    if (!visible) openChat(hit.sessionId, hit.projectId);
    setRequestedFocus({ sessionId: hit.sessionId, messageId: hit.messageId, nonce: Date.now(), query, partId: hit.partId ?? undefined, spawnPartId: hit.spawnPartId ?? undefined });
  });
  const clearSearch = useCallback(() => setRequestedFocus((current) => current?.query ? { ...current, query: undefined } : current), []);
  useRightPaneSearchHighlight(focusedMessage, rightTab);
  const openMessage = useStableCallback((cited: string) => {
    const missing = () => showAlert(m.chat_cited_message_missing(), "error");
    void call("chats.citedMessage", { cited }, null).then(({ projectId: owner, sessionId, messageId }) => {
      const here = !owner || owner === projectId;
      if (here && !sessionsQuery.data?.some((session) => session.id === sessionId)) { missing(); return; }
      openChat(sessionId, owner ?? projectId);
      setRequestedFocus({ sessionId, messageId, nonce: Date.now() });
    }, missing);
  });

  const swarm = useSwarms(route, taskSwarm, tabs, {
    onActiveSessionChange,
    onFocusMessage: setRequestedFocus,
    onFocusComposer: () => setComposerFocusNonce((nonce) => nonce + 1),
  });
  const { detail: swarmDetail, shown: shownSwarm } = swarm;
  const chatSessionId = swarm.swarm?.companionSessionId ?? activeSessionId;
  const { startSideChat, renameSideChat, deleteSideChat } = useSideChats(route, focusSide);

  const focusOpenedView = (view: SettingsTab) => {
    pendingTabFocus.current = null;
    const currentView = mainView === view ? bodyRef.current?.querySelector<HTMLElement>(".chat-pane h1") : null;
    if (currentView) currentView.focus();
    pendingViewFocus.current = currentView ? null : view;
    selectMainView(view);
  };
  useEffect(() => hostConnect.onSent(() => openMachineSettings(ownMachine, "compute")), [hostConnect, openMachineSettings, ownMachine]);
  const focusOpenedViewRef = useRef(focusOpenedView);
  focusOpenedViewRef.current = focusOpenedView;
  useEffect(() => {
    const take = () => {
      const requested = settingsView.take();
      if (requested) focusOpenedViewRef.current(requested);
    };
    take();
    return settingsView.onSent(take);
  }, [settingsView]);

  const focusedRegion = useSyncExternalStore(subscribeCommandRegion, commandRegion);
  useHotkey(appHotkeys["tab.close"], () => {
    const region = commandRegion();
    if (region === "left") {
      if (mainView !== "chat") selectMainView("chat");
      else if (activeSessionId) onActiveSessionChange(null);
      return;
    }
    if (region !== "right" || mainView !== "chat" || !panelOpen) return;
    if (activeSwarmTab) tabs.closeSwarmTab(activeSwarmTab.swarmId, activeSwarmTab.key);
    else void tabs.closeTab(rightTab);
  }, { enabled: focusedRegion === "right" ? panelOpen && mainView === "chat" : focusedRegion === "left" && (mainView !== "chat" || activeSessionId !== null) });

  useHotkey(appHotkeys["experiments.open"], () => focusHomeTab("experiments"), { enabled: workspaceReady, requireReset: true, capture: true, ignoreInputs: false });
  const openWorkspaceShortcut = (event: KeyboardEvent, open: () => void) => {
    if (event.ctrlKey && !event.metaKey && event.target instanceof Element && event.target.closest(".xterm")) return;
    event.preventDefault();
    open();
  };
  useHotkeys([
    { hotkey: appHotkeys["files.open"], callback: (event) => openWorkspaceShortcut(event, () => focusHomeTab("files")) },
    { hotkey: appHotkeys["artifacts.open"], callback: (event) => openWorkspaceShortcut(event, () => focusHomeTab("artifacts")) },
    { hotkey: appHotkeys["terminal.open"], callback: (event) => openWorkspaceShortcut(event, () => focusHomeTab("terminal")) },
  ], { enabled: workspaceReady, requireReset: true, capture: true, preventDefault: false, ignoreInputs: false });
  const crowding = mainView === "chat" && panelOpen;
  const closePanelRef = useRef(closePanel);
  closePanelRef.current = closePanel;
  const { crowd } = shell;
  useEffect(() => {
    crowd(crowding ? () => closePanelRef.current() : null);
    return () => crowd(null);
  }, [crowd, crowding]);

  let activeView: "files" | "artifacts" | "experiments" | "terminal" | null = null;
  if (panelOpen && !activeSwarmTab) {
    if (typeof rightTab === "string") activeView = rightTab;
    else if ("id" in rightTab || "code" in rightTab) activeView = "experiments";
    else if ("path" in rightTab) activeView = rightTab.source === "artifacts" ? "artifacts" : "files";
  }
  const workspaceToolProps = {
    activeView,
    onNotes: runtime.kind === "local" ? openNoted : undefined,
    sessionId: activeSessionId,
    onCompute: () => focusOpenedView("compute"),
    onFiles: () => focusHomeTab("files"),
    onTerminal: () => focusHomeTab("terminal"),
    findOpen: mainFind[0] !== null,
    onFind: () => mainFind[1](Date.now()),
    onArtifacts: () => focusHomeTab("artifacts"),
    onExperiments: () => focusHomeTab("experiments"),
    onBoard: shownSwarm ? () => {
      pendingTabFocus.current = SWARM_BOARD_TAB;
      tabs.openSwarmTab(shownSwarm.swarm.id);
    } : undefined,
    onSideChat: activeSessionId ? () => void startSideChat(activeSessionId, "") : undefined,
    sessions: sessionsQuery.data ?? [],
    onSelectSideChat: focusSide,
    onRenameSideChat: renameSideChat,
    onDeleteSideChat: deleteSideChat,
  };

  if (!destination || destination.kind === "resume") return null;

  if (startupError) {
    return (
      <div className="app-pane flex flex-col h-full">
        <div className={EMPTY_STATE_CLASS_NAME}>
          <p>{startupError}</p>
          <Button variant="primary" onClick={() => { void projectsQuery.refetch(); void uiStateQuery.refetch(); void sessionsQuery.refetch(); }}>{m.app_retry()}</Button>
        </div>
        {oneMachine && <WorkspaceConnection runtime={runtime} />}
      </div>
    );
  }

  if (projects && !activeProject) {
    return <div className={EMPTY_STATE_CLASS_NAME}>{m.model_picker_unavailable()}<Button onClick={() => openProject(null)}>{m.app_projects()}</Button></div>;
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
    return <div className={EMPTY_STATE_CLASS_NAME}>{m.model_picker_unavailable()}<Button onClick={() => openProject(null)}>{m.app_projects()}</Button></div>;
  }

  const conversationError = (!workspaceLoaded && workspaceError)
    || (!sessionsQuery.data && sessionsQuery.error ? ltr(errorText(sessionsQuery.error)) : null)
    || (isTask && activeSessionId && sessions && !sessions.includes(activeSessionId) ? m.model_picker_unavailable() : null);
  const conversationLoading = !conversationError && (!workspaceLoaded || sessions === null);
  const showWorkspaceTools = mainView === "chat" && workspaceReady && !conversationError;
  const retryConversation = () => { retryWorkspace(); void sessionsQuery.refetch(); };

  const chat = {
    projectId,
    projectName: projectLabel(activeProject),
    mainView: "chat" as const,
    onSelectMainView: selectMainView,
    onOpenFile: tabs.openFile,
    onOpenRun: tabs.openRunLogs,
    onOpenRunPage: tabs.openRunPage,
    runExperimentName,
    chatInfo,
    onOpenMessage: openMessage,
    focusedMessage,
    onOpenSearchHit: openSearchHit,
    onClearSearch: clearSearch,
    onOpenExperiment: tabs.openExperimentNotes,
    experimentName,
    onOpenPlan: tabs.openPlan,
    onOpenSubagent: tabs.openSubagent,
    runtime,
    onOpenSideChat: (parentSessionId: string, question: string) => void startSideChat(parentSessionId, question),
    onOpenDelegate: openChat,
    onActiveSessionChange,
    preferredAgent: uiState.preferredAgent,
    onPreferredAgentChange: persistPreferredAgent,
  };

  return (
    <div className="app-pane relative flex flex-col h-full">
      {workspaceError && <div role="alert" className="flex items-center gap-2 px-4 mac-titlebar:ps-titlebar-sidebar-controls mac-titlebar:min-h-titlebar win-titlebar:pe-win-controls py-2 text-subtext"><span>{workspaceError}</span><Button onClick={retryWorkspace}>{m.app_retry()}</Button></div>}
      <div ref={bodyRef} className={`workspace-body relative flex flex-1 min-h-0 ${stackPanel ? "flex-col [&>.chat-pane]:overflow-y-auto [&_.chat-empty]:min-h-0 [&_.chat-empty]:overflow-y-auto [&_.chat-empty]:justify-start [&_.chat-empty]:p-0" : ""} ${showWorkspaceTools ? "max-md:pb-mobile-nav" : ""}`}>
        <SwarmScope detail={swarmDetail} sessionId={chatSessionId} onJumpToPost={swarm.jumpToPost}>
          <ChatPanel
            {...chat}
            find={mainFind}
            headerTools={showWorkspaceTools && !panelCoversChat && (
              <WorkspaceTools placement="corner" showAddMenu={!panelOpen && !mobile} {...workspaceToolProps} />
            )}
            contentLoading={conversationLoading || swarm.loading}
            contentError={conversationError || null}
            onRetryContent={retryConversation}
            contentInert={mobile && panelOpen && mainView === "chat"}
            onImportProject={openNewProject}
            mainView={mainView}
            onLaunchSwarm={swarm.launch}
            onSwarmStarted={swarm.openStarted}
            pendingSwarmSourceSessionId={swarm.pending?.sourceSessionId ?? null}
            composerTop={shownSwarm && (
              <SwarmDock
                key={shownSwarm.swarm.id}
                detail={shownSwarm}
                starting={swarm.pending !== null}
                boardOpen={activeSwarmTab?.key === SWARM_BOARD_TAB}
                questionsShown={!swarm.questions?.hidden}
                onToggleBoard={() => {
                  if (activeSwarmTab?.key === SWARM_BOARD_TAB) tabs.closeSwarmTab(shownSwarm.swarm.id, SWARM_BOARD_TAB);
                  else tabs.openSwarmTab(shownSwarm.swarm.id);
                }}
                onToggleQuestions={() => swarm.setQuestionsHidden(!swarm.questions?.hidden)}
                onInspectMember={swarm.openMember}
                onOpenAgentSettings={() => selectMainView("agents")}
              />
            )}
            swarmQuestions={shownSwarm ? {
              swarmId: shownSwarm.swarm.id,
              paused: shownSwarm.swarm.status === "paused",
              questions: shownSwarm.questions,
              members: shownSwarm.members,
              hidden: swarm.questions?.hidden ?? false,
              focusId: swarm.questions?.focusId ?? null,
              focusNonce: swarm.questions?.focusNonce ?? 0,
              onHide: () => swarm.setQuestionsHidden(true),
              onInspectMember: swarm.openMember,
            } : null}
            composerLeading={swarmDetail && <DirectorCheckinBar key={swarmDetail.swarm.id} detail={swarmDetail} />}
            onRunSetup={runtime.kind === "ssh" ? undefined : runSetup}
            composerFocusNonce={composerFocusNonce}
            activeSessionId={chatSessionId}
            preferredAgent={projectSettingsQuery.isSuccess ? projectSettings?.agent ?? uiState.preferredAgent : null}
          >
            {mainView !== "chat" ? (
              <SettingsView
                remote={runtime.kind === "ssh"}
                tab={mainView}
                project={activeProject}
                onSelectTab={selectMainView}
                onProjectRemoved={() => openProject(null)}
              />
            ) : null}
          </ChatPanel>
        </SwarmScope>
        {showWorkspaceTools && mobile && (
          <WorkspaceTools placement="mobile" {...workspaceToolProps} />
        )}
        {mainView === "chat" && panelOpen && (
          <aside
            className={cn(
              "right-pane relative shrink-0 min-w-0 flex flex-col bg-background overflow-hidden",
              stackPanel ? "border-t border-t-border" : "border-s border-s-border",
              panelMax && "max fixed inset-0 z-40 border-s-0",
              mobile && "fixed inset-x-0 top-[env(safe-area-inset-top)] bottom-mobile-nav z-40 w-full border-0",
            )}
            style={mobile || panelMax ? undefined : stackPanel ? { width: "100%", height: "50%" } : { width: visiblePanelWidth }}
            data-onboarding="experiments"
          >
            {!stackPanel && !mobile && <RightPaneResizer panelMax={panelMax} setPanelMax={setPanelMax} />}
            <div className={`tabs relative flex items-end gap-0 pt-1.5 pe-1.5 pb-0 ps-2 h-9.5 mac-titlebar:pt-2 mac-titlebar:h-[calc(2.5rem/min(1,var(--desktop-page-zoom,1)))] bg-background shrink-0 after:absolute after:inset-x-0 after:bottom-0 after:h-px after:bg-border ${mobile ? "min-h-13" : ""} ${panelMax ? "mac-titlebar:ps-titlebar-controls" : ""}`}>
              <RightPaneTabStrip route={route} tabs={tabs} />
              {showWorkspaceTools && <div className="flex h-8 shrink-0 items-center self-end ps-1"><WorkspaceTools placement={panelCoversChat ? "max" : "tabs"} {...workspaceToolProps} /></div>}
              <div className="ms-auto inline-flex items-center gap-0.5 self-center py-0 ps-1.5 pe-0.5 mac-titlebar:pe-1 shrink-0">
                {!mobile && <Tooltip interactive content={panelMax ? m.app_restore_panel() : m.app_expand_panel()}>
                  <IconButton
                    size="small"
                    className="rounded-md"
                    aria-label={panelMax ? m.app_restore_panel() : m.app_expand_panel()}
                    onClick={() => setPanelMax(!panelMax)}
                  >
                    {panelMax ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
                  </IconButton>
                </Tooltip>}
                <Tooltip interactive content={m.app_close_panel()}>
                  <IconButton
                    size="small"
                    className={cn("rounded-md", mobile && "size-11")}
                    aria-label={m.app_close_panel()}
                    onClick={() => {
                      setActiveSwarmTabKey(null);
                      closePanel();
                      setPanelMax(false);
                    }}
                  >
                    <X size={14} />
                  </IconButton>
                </Tooltip>
              </div>
            </div>
            <div data-workspace-content role="region" aria-labelledby={elementId("active-workspace-tab")} tabIndex={-1} onKeyDown={navigateKeyboardList} className="relative flex min-h-0 flex-1 flex-col focus-visible:after:pointer-events-none focus-visible:after:absolute focus-visible:after:inset-0 focus-visible:after:z-50 focus-visible:after:border-2 focus-visible:after:border-focus focus-visible:after:content-['']">
              {(activeSwarmTab || rightTab !== "terminal" || !tabs.terminalTabOpen) && (
                <TabBody>
                  <RightPaneContent
                    project={activeProject}
                    route={route}
                    tabs={tabs}
                    swarm={swarm}
                    chat={chat}
                    ready={workspaceReady}
                    artifacts={artifacts}
                    experimentsView={experimentsView}
                    onRevealMainChat={revealMainChat}
                  />
                </TabBody>
              )}
              {tabs.terminalTabOpen && <TerminalTab route={route} tabs={tabs} setup={setupRun} onSetupClose={() => setSetupRun(null)} />}
            </div>
          </aside>
        )}
        {runtime.kind === "local" && mainView === "chat" && (
          <NotedDock
            currentProjectId={projectId}
            currentSessionId={activeSessionId}
            preferredHarness={(projectSettings?.agent ?? uiState.preferredAgent)?.harness}
            preferredModel={(projectSettings?.agent ?? uiState.preferredAgent)?.model}
            onOpenSession={(sid, pid) => onActiveSessionChange(sid, pid ? { projectId: pid } : undefined)}
            onOpenFile={tabs.openFile}
          />
        )}
      </div>
    </div>
  );
}
