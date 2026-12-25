import {
  type ComponentProps,
  useContext,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { WorkspaceDomContext } from "./WorkspaceDom";
import { useWorkspace } from "./workspace";

import { EscapeScope } from "./components/EscapeScope";
import { chatSearchRanges } from "./chatSearch";

import { useQuery } from "@tanstack/react-query";
import { mutCancelRun, mutDeleteExperiment, mutSetExperimentArchived } from "./queries/projects";
import { mutUpdateUiState } from "./queries/settings";
import { mutDeleteChatSession, mutPatchChatSession } from "./queries/chat";
import { LOCAL_PREFIX } from "./queries/chatState";
import { EMPTY_COMPOSER_STASH } from "./composerStash";

import { useBlocker, useMatches, useRouter } from "@tanstack/react-router";
import {
  getTaskWorkspace,
  parseDestination,
  safeLocation,
  taskLocation,
  withPane,
  type Pane,
  type TaskWorkspace,
} from "./workspaceState";

import { PANEL_MIN_WIDTH, panelMaxWidth, sideChatPanelWidth } from "./panelLayout";
import {
  type FileViewDef,
  fileScrollKey,
  type SubagentViewDef,
  type CodeTabDef,
  type RightTab,
  type StripTab,
  type SwarmTab,
  type OpenTabs,
  isCodeTab,
  isFileTab,
  isPlanTab,
  isSubagentTab,
  isSwarmTab,
  isSwarmKey,
  openTab,
  touchTab,
  closeTabs,
  dockTab,
  placeBefore,
  shownIn,
  splitOf,
  rightTabKey,
  stripTabKey,
  type RightPaneSessionState,
  tabPane,
  paneTab,
  defaultTaskWorkspace,
  NO_TABS,
  SWARM_BOARD_TAB,
  swarmMemberKey,
} from "./workspaceTabs";

import { m } from "./paraglide/messages.js";

import { useLocale } from "./locale";
import { autoDir, ltr } from "./i18n";
import {
  ChartLine,
  ChartSpline,
  ArrowDownWideNarrow,
  Check,
  FileCode,
  Filter,
  FlaskConical,
  FolderOpen,
  GitBranch,
  Maximize2,
  MessagesSquare,
  Minimize2,
  Package,
  ScrollText,
  Terminal,
  Users,
  X,
} from "lucide-react";

import {
  isDemoProjectId,
  RejectedResponseError,
  UnconfirmedSendError,
  type FirstAction,
  type AgentSelection,
  type Project,
  type RuntimeInfo,
  type Run,
  type ChatMessage,
  type SwarmDetail,
} from "./api";
import type { SearchHit } from "./api.gen";
import { WorkspaceTools } from "./components/WorkspaceTools";
import { ProjectTerminal } from "./components/ProjectTerminal";
import { SettingsCommandTerminal } from "./components/SshConnectTerminal";
import { isWindowsDrivePath } from "./markdownTarget";
import { projectLabel } from "./components/NoProject";
import { ChatPanel } from "./components/ChatPanel";
import { findPartById } from "./components/chat/ToolRows";
import { spawnRowTitle } from "./components/chat/SubagentTranscript";
import type { FocusedMessage } from "./components/chat/Transcript";
import { OptionPicker, usePopover } from "./components/ModelPicker";
import { SubagentTab } from "./components/SubagentTab";
import { CodeTab, type CodeView } from "./components/CodeTab";
import { WorktreeTab, type WorktreeView } from "./components/WorktreeTab";
import { ArtifactsTab, findArtifactEntry } from "./components/ArtifactsTab";
import { ClosableTab } from "./components/ClosableTab";
import { PanelSplits, type PanelBody, type TabState } from "./components/PanelSplits";
import { PlanTab } from "./components/PlanTab";
import { CurrentTabContext } from "./currentTab";
import { MAIN_SPLIT, pruneSplits, splitIds, type DockTarget, type SplitSide } from "./panelSplits";
import type { LogSeek } from "./logWindow";
import { DetailDrawer, type ExperimentView } from "./components/DetailDrawer";
import { FileViewer, type FileScrollPosition } from "./components/FileViewer";
import { confirmFileDiscard, FileBufferSession, isDirtyFileBuffer } from "./fileSync";
import { DirectorCheckinBar } from "./components/swarm/DirectorCheckinBar";
import type { SwarmLaunchRequest } from "./components/swarm/SwarmProposalDock";
import { SwarmBoardView } from "./components/swarm/SwarmBoardView";
import { SwarmDock } from "./components/swarm/SwarmDock";
import { SwarmIcon } from "./components/swarm/SwarmIcon";
import { NewProjectDialog } from "./components/ProjectsHome";
import { ExperimentsTable } from "./components/ExperimentsTable";
import { ExperimentsClimb, measureClimb } from "./components/ExperimentsClimb";
import { archiveActionsByExperiment } from "./components/ArchiveMenu";
import type { HistoryOrder } from "./components/ExperimentLineage";
import { SettingsView, type SettingsTab } from "./components/SettingsPage";
import { DemoWelcomeModal } from "./components/Tour";

import type { TabOpenIntent } from "./tabPreview";
import { useHotkey, useHotkeys } from "@tanstack/react-hotkeys";
import { commandRegion, subscribeCommandRegion } from "./keyboardRegion";
import { appHotkeys, tabJumpHotkeys } from "./hotkeys";
import { Button, IconButton, MenuItem, showAlert, Spinner, Tooltip } from "./components/ui";
import { TabBody } from "./components/layout/TabBody";
import { WorkspaceConnection } from "./components/WorkspaceConnection";
import { useMachines } from "./machineSelection";
import { useShell } from "./components/Shell";
import { delegateModelLabel, mainChatId } from "./delegates";
import { useModelName } from "./components/pickerAgents";
import type { ChatSession, SwarmMember } from "./api";
import { AgentShapeMark } from "./components/swarm/AgentShapeMark";
import {
  findSwarmPostInTranscript,
  type SwarmPostJumpTarget,
} from "./components/swarm/SwarmBoardContext";
import { SwarmScope } from "./components/swarm/SwarmScope";
import { asAgentShape, memberToneClasses } from "./components/swarm/swarmConfig";

const MAX_CLOSED_TABS = 100;

interface ClosedTab {
  chatKey: string;
  tab: StripTab;
  index: number;
  split: string;
}

const HOME_TABS = {
  files: { label: m.app_files, Icon: FolderOpen },
  terminal: { label: m.workspace_terminal, Icon: Terminal },
  artifacts: { label: m.app_artifacts, Icon: Package },
  experiments: { label: m.app_progress, Icon: FlaskConical },
};

const EMPTY_STATE_CLASS_NAME = [
  "empty-state absolute inset-0 flex flex-col items-center",
  "justify-center gap-2.5 p-6 text-center text-subtext",
  "[&_p]:max-w-[46ch] [&_p]:m-0 [&_p]:text-sm [&_p]:leading-normal",
  "[&_p]:text-balance [&_p.empty-state-title]:text-2xl",
  "[&_p.empty-state-title]:font-normal [&_p.empty-state-title]:text-text",
  "[&_p.empty-state-hint]:text-lg [&_p.empty-state-hint]:text-subtext",
].join(" ");

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function parseFilePath(
  rawPath: string,
  repoPath?: string,
  contextSessionId?: string,
  artifactsDir?: string,
  slug?: string,
): FileViewDef | null {
  let path = rawPath;
  let sessionId: string | undefined;
  const clone = repoPath?.replace(/\/+$/, "");
  const artifacts = artifactsDir?.replace(/\/+$/, "");
  if (path.startsWith("artifacts/")) {
    path = path.slice("artifacts/".length);
    return path ? { path, source: "artifacts" } : null;
  }
  if (path === "~" || path.startsWith("~/") || isWindowsDrivePath(path)) return { path, source: "abs" };
  // `path` relative to `base` (`""` when equal), else null. macOS symlinks
  // `/tmp`→`/private/tmp` and `/var`→`/private/var`, so an agent-inlined path
  // and the stored dir can differ only by that prefix — strip it on both sides.
  const relUnder = (base: string): string | null => {
    const strip = (p: string) => p.replace(/^\/private(?=\/(?:tmp|var)(?:\/|$))/, "");
    const [p, b] = [strip(path), strip(base)];
    if (p === b) return "";
    return p.startsWith(`${b}/`) ? p.slice(b.length).replace(/^\/+/, "") : null;
  };
  const artifactRel = path.startsWith("/") && artifacts ? relUnder(artifacts) : null;
  const cloneRel = path.startsWith("/") && clone ? relUnder(clone) : null;
  if (!path.startsWith("/")) {
    sessionId = contextSessionId;
  } else if (artifactRel !== null) {
    return artifactRel ? { path: artifactRel, source: "artifacts" } : null;
  } else if (cloneRel !== null) {
    path = cloneRel;
  } else {
    const slugPat = slug ? escapeRegExp(slug) : "[^/]+";
    const fd = path.match(new RegExp(`/files/${slugPat}/(.+)$`));
    const wt = fd ? null : path.match(/\/openresearch\/worktrees\/[^/]+\/([^/]+)\/(.+)$/);
    const hub = fd || wt ? null : path.match(/\/openresearch\/repos\/[^/]+\/[^/]+\/(.+)$/);
    if (fd) {
      return { path: fd[1], source: "artifacts" };
    } else if (wt) {
      sessionId = wt[1];
      path = wt[2];
    } else if (hub) {
      path = hub[1];
    }
  }
  if (!path) return null;
  if (path.startsWith("/")) return { path, source: "abs" };
  return { path, sessionId };
}

function fileBranchLabel(tab: FileViewDef, baselineBranch?: string): string | undefined {
  if (tab.source === "artifacts" || tab.source === "abs") return undefined;
  return tab.ref ?? tab.branchLabel ?? baselineBranch;
}

const FULLSCREEN_SNAP_SLOP = 80;
const FULLSCREEN_RESTORE_DRAG = 48;

function useStableStringMap(next: Map<string, string>): Map<string, string> {
  const current = useRef(next);
  const unchanged = current.current.size === next.size
    && [...next].every(([key, value]) => current.current.get(key) === value);
  if (!unchanged) current.current = next;
  return current.current;
}

const errorText = (error: unknown) => ltr(error instanceof Error ? error.message : String(error));

const focusTabBody = (body: HTMLElement) => (body.querySelector<HTMLElement>(".xterm-helper-textarea") ?? body).focus();

export default function App({ runtime, projectId, pane }: { runtime: RuntimeInfo; projectId: string; pane?: Pane }) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const { onHostConnectRequest, onSettingsViewRequest, takeSettingsView } = useWorkspace().events;

  const { showCustomDialog, showConfirmDialog } = useWorkspace().dialogs;

  const workspace = useWorkspace();
  const {
    captureUiEvent,
    createSwarm,
    controlSwarmCheckin,
    openSideChat,
    sendChatMessage,
    citedMessage,
    closeProjectTerminal,
  } = workspace.api;
  const {
    listChatSessionsQuery,
    listProjectsQuery,
    getUiStateQuery,
    listExperimentsQuery,
    getProjectSettingsQuery,
    listRunsQuery,
    getArtifactsQuery,
    getChatMessagesQuery,
    getSessionSwarmQuery,
    listProjectSwarmsQuery,
    refreshChatMessages,
    readHarnesses,
  } = useWorkspace().queries;
  const {
    setScopedQueryData,
    queryClient,
    workspaceScope,
    isCurrentScope,
    deletedSessionIds,
  } = useWorkspace();
  const { useProjectWorkspace, inheritNewTaskWorkspace, getCachedProjectWorkspace } = useWorkspace().projects;
  const { globalWorkspaceWriter } = useWorkspace().persistence;
  const { onChatEvent } = useWorkspace().events;
  const machines = useMachines();

  const router = useRouter();
  const pathname = useMatches({ select: (matches) => matches[matches.length - 1].pathname });
  const location = withPane(pathname, pane);
  const destination = parseDestination(pathname);
  const mainView = destination?.kind === "skills" ? "agents" : destination?.kind === "settings" ? destination.section ?? "settings" : "chat";
  const rememberedSessionRef = useRef<string | null>(null);
  const rememberedProjectRef = useRef(projectId);
  if (rememberedProjectRef.current !== projectId) {
    rememberedProjectRef.current = projectId;
    rememberedSessionRef.current = null;
  }
  const routeSessionId = destination?.kind === "task" ? destination.sessionId ?? null : rememberedSessionRef.current;
  const sessionsQuery = useQuery(listChatSessionsQuery(projectId));
  const activeSessionId = routeSessionId && (mainChatId(sessionsQuery.data ?? [], routeSessionId) ?? routeSessionId);
  if (destination?.kind === "task") rememberedSessionRef.current = activeSessionId;
  const projectSwarmsQuery = useQuery(listProjectSwarmsQuery(projectId));
  const routeSwarmId = sessionsQuery.data?.find((session) => session.id === activeSessionId)?.swarmId;
  const routeSwarm = activeSessionId
    ? (projectSwarmsQuery.data?.find((swarm) => swarm.sessionId === activeSessionId || swarm.companionSessionId === activeSessionId || swarm.id === routeSwarmId) ?? null)
    : null;
  const chatSessionId = routeSwarm?.companionSessionId ?? activeSessionId;
  const routeSwarmQuery = useQuery({ ...getSessionSwarmQuery(routeSwarm?.sessionId ?? ""), enabled: Boolean(routeSwarm) });
  const activeSwarmDetail = routeSwarm ? (routeSwarmQuery.data ?? null) : null;
  const directorSessionId = activeSwarmDetail?.swarm.companionSessionId ?? null;
  const swarmRouteLoading = Boolean(activeSessionId) && (projectSwarmsQuery.isPending || sessionsQuery.isPending || Boolean(routeSwarm && !routeSwarm.companionSessionId));
  const [pendingSwarm, setPendingSwarm] = useState<{ detail: SwarmDetail; sourceSessionId: string | null } | null>(null);
  const shownSwarm = pendingSwarm
    ? { detail: pendingSwarm.detail, starting: true }
    : activeSwarmDetail ? { detail: activeSwarmDetail, starting: false } : null;
  const [swarmTabs, setSwarmTabs] = useState<SwarmTab[]>([]);
  const [openTabs, setOpenTabsState] = useState<OpenTabs>(NO_TABS);
  const { tabs, previewKey } = openTabs;
  const openTabsRef = useRef(openTabs);
  openTabsRef.current = openTabs;
  const setOpenTabs = useCallback((next: OpenTabs) => {
    openTabsRef.current = next;
    setOpenTabsState(next);
  }, []);
  const [swarmQuestionsState, setSwarmQuestionsState] = useState<{ swarmId: string; hidden: boolean; focusId: string | null; focusNonce: number } | null>(null);
  const shownSwarmId = shownSwarm?.detail.swarm.id ?? null;
  const swarmQuestionsHidden = swarmQuestionsState !== null && swarmQuestionsState.swarmId === shownSwarmId && swarmQuestionsState.hidden;
  const focusedSwarmQuestionId = swarmQuestionsState?.swarmId === shownSwarmId ? swarmQuestionsState.focusId : null;
  const focusedSwarmQuestionNonce = swarmQuestionsState?.swarmId === shownSwarmId ? swarmQuestionsState.focusNonce : 0;
  const shownSwarmTabs = swarmTabs.filter((tab) => tab.swarmId === shownSwarm?.detail.swarm.id);
  const activeSwarmTab = shownSwarmTabs.find((tab) => tab.key === openTabs.history.at(-1)) ?? null;
  const panelOpen = pane !== undefined || activeSwarmTab !== null;
  const selectedRunId = pane?.kind === "experiment" ? pane.runId ?? null : null;
  const [consumedLine, setConsumedLine] = useState<number | null>(null);
  const [lineJump, setLineJump] = useState(0);
  const paneKey = JSON.stringify(pane ?? null);
  const visitKey = `${location}\n${lineJump}`;
  const lineVisit = useRef({ key: "", value: 0 });
  if (lineVisit.current.key !== visitKey) lineVisit.current = { key: visitKey, value: lineVisit.current.value + 1 };
  const lineVisitValue = lineVisit.current.value;
  const paneVisit = useRef({ key: paneKey, value: 0 });
  if (paneVisit.current.key !== paneKey) paneVisit.current = { key: paneKey, value: paneVisit.current.value + 1 };
  const rightTab = useMemo<RightTab>(() => {
    const tab = pane ? paneTab(pane) : "experiments";
    return typeof tab === "object" && "path" in tab && tab.line && consumedLine !== lineVisitValue
      ? { ...tab, lineScrollRequest: lineVisitValue } : tab;
  }, [pane, consumedLine, lineVisitValue]);
  const activeTabKey = activeSwarmTab?.key ?? rightTabKey(rightTab);
  const sessions = useMemo(() => sessionsQuery.data?.map((session) => session.id) ?? null, [sessionsQuery.data]);
  const restoredFilesRef = useRef(new Set<string>());
  const intentionalFilesRef = useRef(new Set<string>());
  const sourceModesRef = useRef<Record<string, boolean>>({});
  const [metadataRevision, setMetadataRevision] = useState(0);
  const navigation = { projectId, activeSessionId, pane, activeSwarmTab, isTask: destination?.kind === "task" };
  const navigationRef = useRef(navigation);
  navigationRef.current = navigation;
  const navigatePane = useCallback((next: Pane | undefined, replace = false) => {
    const { current } = navigationRef;
    if (current.projectId) void router.navigate({ href: taskLocation(current.projectId, current.activeSessionId, next), replace });
  }, [router]);
  const closePanel = useCallback(() => navigatePane(undefined), [navigatePane]);
  const leaveSwarmTab = useCallback(() => {
    const { current } = openTabsRef;
    setOpenTabs({ ...current, history: current.history.filter((key) => !isSwarmKey(key)) });
  }, [setOpenTabs]);
  const hidePanel = useCallback(() => {
    leaveSwarmTab();
    closePanel();
  }, [leaveSwarmTab, closePanel]);
  useEffect(() => {
    if (destination?.kind !== "task" || !routeSessionId || routeSessionId === activeSessionId) return;
    leaveSwarmTab();
    navigatePane(pane ?? { kind: "side", sessionId: routeSessionId }, true);
  }, [destination?.kind, routeSessionId, activeSessionId, pane, leaveSwarmTab, navigatePane]);
  const setProjectId = useCallback((id: string | null) => {
    void router.navigate({ href: id ? `/projects/${encodeURIComponent(id)}` : "/projects" });
  }, [router]);

  const locale = useLocale();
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
  const experimentsQuery = useQuery(listExperimentsQuery(projectId));
  const experiments = useMemo(() => experimentsQuery.data ?? [], [experimentsQuery.data]);
  const experimentDataReady = !experimentsQuery.isPending;
  const runsQuery = useQuery(listRunsQuery(projectId));
  const runs = useMemo(() => runsQuery.data ?? [], [runsQuery.data]);
  const runDataReady = !runsQuery.isPending;
  const runsRef = useRef(runs);
  runsRef.current = runs;
  const experimentsRef = useRef(experiments);
  experimentsRef.current = experiments;
  const artifactsQuery = useQuery(getArtifactsQuery(projectId));
  const artifacts = artifactsQuery.data ?? null;

  const [showTableLineage, setShowTableLineage] = useState(false);
  const [tableOrder, setTableOrder] = useState<HistoryOrder>("lineage");
  const [showArchivedExperiments, setShowArchivedExperiments] = useState(false);
  const [scope, setScope] = useState<"agent" | "project">("project");
  const scopeTriggerRef = useRef<HTMLButtonElement>(null);
  const { open: scopeMenuOpen, setOpen: setScopeMenuOpen, ref: scopeMenuRef } =
    usePopover(scopeTriggerRef);
  const allExperimentsAttributed = experiments.every((experiment) => experiment.chatSessionId);
  const effectiveScope = activeSessionId && allExperimentsAttributed ? scope : "project";
  const scopedExperiments = useMemo(() => {
    if (effectiveScope !== "agent") return experiments;
    const sessions = sessionsQuery.data ?? [];
    return experiments.filter(({ chatSessionId: owner }) => owner && (mainChatId(sessions, owner) ?? owner) === activeSessionId);
  }, [experiments, effectiveScope, sessionsQuery.data, activeSessionId]);
  const visibleScopedExperiments = useMemo(
    () => scopedExperiments.filter((experiment) => showArchivedExperiments || !experiment.archived),
    [scopedExperiments, showArchivedExperiments],
  );
  const archiveActions = useMemo(() => archiveActionsByExperiment(experiments), [experiments]);
  const archiveExperiment = useCallback((id: string, direction: Parameters<typeof mutSetExperimentArchived.run>[2], archived: boolean) => {
    mutSetExperimentArchived.run(workspace, { id, projectId }, direction, archived);
  }, [workspace, projectId]);
  const deleteExperimentNode = useCallback(async (id: string) => {
    await mutDeleteExperiment.runAsHeadlessPromise(workspace, { id, projectId }, {});
  }, [workspace, projectId]);
  const cancelRun = useCallback(async (runId: string) => {
    await mutCancelRun.runAsHeadlessPromise(workspace, { id: runId, projectId }, {});
  }, [workspace, projectId]);
  const scopedRuns = useMemo(() => {
    if (effectiveScope !== "agent") return runs;
    const mine = new Set(scopedExperiments.map((experiment) => experiment.id));
    return runs.filter((r) => mine.has(r.experimentId));
  }, [runs, scopedExperiments, effectiveScope]);
  const climb = useMemo(() => measureClimb(experiments.filter((experiment) => !experiment.archived), runs), [experiments, runs]);

  const [closedTabs, setClosedTabs] = useState<ClosedTab[]>([]);
  const chatKey = activeSessionId ?? `project:${projectId}`;
  const [logSeek, setLogSeek] = useState<(LogSeek & { runId: string; visit: number }) | null>(null);
  const openLogSeek = logSeek?.visit === paneVisit.current.value ? logSeek : null;
  const takeLogSeek = useCallback((taken: LogSeek) => setLogSeek((current) => current === taken ? null : current), []);
  const terminalTabOpen = tabs.includes("terminal");
  const [terminalId, setTerminalId] = useState<string | null>(null);
  const [terminalStartedFor, setTerminalStartedFor] = useState<string | null>(null);
  const [setupRun, setSetupRun] = useState<{ command: string; path: string; attempt: number } | null>(null);
  const fileScrollPositionsRef = useRef(new Map<string, FileScrollPosition>());
  const fileBuffersRef = useRef(new Map<string, FileBufferSession>());
  const getFileBufferSession = (key: string) => {
    let buffer = fileBuffersRef.current.get(key);
    if (!buffer) {
      buffer = new FileBufferSession();
      fileBuffersRef.current.set(key, buffer);
    }
    return buffer;
  };
  const subagentExpansions = useRef(new Map<string, Map<string, boolean>>());
  const getSubagentExpansionState = (tab: SubagentViewDef) => {
    const key = `${tab.sessionId}:${tab.spawnPartId}`;
    let state = subagentExpansions.current.get(key);
    if (!state) {
      state = new Map();
      subagentExpansions.current.set(key, state);
    }
    return state;
  };
  const [filesView, setFilesView] = useState<WorktreeView>("files");
  const [filesToggled, setFilesToggled] = useState<ReadonlySet<string>>(new Set());
  const [panelMax, setPanelMax] = useState(false);
  const shell = useShell();
  const { windowWidth, railWidth, panelWidth, setPanelWidth } = shell;
  const mainFind = useState<number | null>(null);
  const mobile = windowWidth < 768;
  const panelCoversChat = panelOpen && (mobile || panelMax);
  const railVisible = shell.railDocked;
  const stackPanel = !mobile && mainView === "chat" && panelOpen && windowWidth < PANEL_MIN_WIDTH * 2;
  const visiblePanelWidth = Math.min(panelWidth, panelMaxWidth(windowWidth, railVisible ? railWidth : 0));
  const stripTabs: StripTab[] = [...shownSwarmTabs, ...tabs];
  const stripKeys = stripTabs.map(stripTabKey);
  const usedSplits = new Set(stripKeys.map((key) => splitOf(openTabs, key)));
  const splitTree = (mobile ? null : pruneSplits(openTabs.splitTree, usedSplits)) ?? MAIN_SPLIT;
  const splitFor = (key: string) => typeof splitTree === "string" ? splitTree : splitOf(openTabs, key);
  const currentSplit = splitFor(activeTabKey);
  const shownKeys = new Map(splitIds(splitTree).map((id) => [
    id,
    id === currentSplit && stripKeys.includes(activeTabKey) ? activeTabKey : shownIn(openTabs, id, stripKeys),
  ]));
  const terminalShown = [...shownKeys.values()].includes(rightTabKey("terminal"));
  const bodyRef = useRef<HTMLDivElement>(null);
  const pendingTabFocus = useRef<string | null>(null);
  const pendingViewFocus = useRef<SettingsTab | null>(null);
  useLayoutEffect(() => {
    if (pendingTabFocus.current && panelOpen && mainView === "chat" && pendingTabFocus.current === activeTabKey) {
      const content = bodyRef.current?.querySelector<HTMLElement>(".right-pane [data-current]");
      if (content) {
        if (!document.activeElement?.closest("[role=search]")) focusTabBody(content);
        pendingTabFocus.current = null;
      }
    }
    if (pendingViewFocus.current && pendingViewFocus.current === mainView) {
      const view = bodyRef.current?.querySelector<HTMLElement>(".chat-pane h1");
      if (view) {
        view.focus();
        pendingViewFocus.current = null;
      }
    }
  });
  const activeSessionIdRef = useRef<string | null>(activeSessionId);
  activeSessionIdRef.current = activeSessionId;

  const releaseTab = useCallback((tab: RightTab) => {
    if (isSubagentTab(tab)) subagentExpansions.current.delete(`${tab.sessionId}:${tab.spawnPartId}`);
    if (!isFileTab(tab)) return;
    const key = fileScrollKey(projectIdRef.current, activeSessionIdRef.current, tab);
    fileScrollPositionsRef.current.delete(key);
    fileBuffersRef.current.delete(key);
    intentionalFilesRef.current.delete(key);
    restoredFilesRef.current.delete(key);
    delete sourceModesRef.current[key];
  }, []);

  const selectRightTab = useCallback((tab: RightTab, replace = false) => {
    setOpenTabs(openTab(openTabsRef.current, tab));
    const next = tabPane(tab);
    navigatePane(next.kind === "file" ? { ...next, line: undefined } : next, replace);
  }, [setOpenTabs, navigatePane]);
  const selectTab = (tab: StripTab, replace = false) => {
    if (isSwarmTab(tab)) setOpenTabs(touchTab(openTabsRef.current, tab.key));
    else selectRightTab(tab, replace);
  };

  const openRightTab = useCallback((tab: RightTab, intent: TabOpenIntent, runId?: string) => {
    const key = rightTabKey(tab);
    setLogSeek(null);
    pendingViewFocus.current = null;
    pendingTabFocus.current = key;

    const { current } = openTabsRef;
    const next = openTab(current, tab, intent);
    if (next.previewKey === key && current.previewKey !== key) {
      const replaced = current.tabs.find((item) => rightTabKey(item) === current.previewKey);
      if (replaced && !next.tabs.includes(replaced)) releaseTab(replaced);
    }
    setOpenTabs(next);
    navigatePane(tabPane(tab, runId));
  }, [releaseTab, setOpenTabs, navigatePane]);

  const promoteRightTab = useCallback((tab: RightTab) => {
    const { current } = openTabsRef;
    if (current.previewKey === rightTabKey(tab)) setOpenTabs({ ...current, previewKey: null });
  }, [setOpenTabs]);

  useHotkey(
    appHotkeys["tab.keepOpen"],
    () => promoteRightTab(rightTab),
    { enabled: previewKey === rightTabKey(rightTab), ignoreInputs: true },
  );

  const rightPaneState = useMemo<RightPaneSessionState>(() => ({
    ...openTabs,
    rightTab,
    terminalId,
    filesView,
    filesToggled,
    selectedRunId,
    scope,
    panelOpen,
    panelMax,
  }), [openTabs, rightTab, terminalId, filesView, filesToggled, selectedRunId, scope, panelOpen, panelMax]);
  const getFileScroll = useCallback(() => Object.fromEntries(fileScrollPositionsRef.current), []);
  const scrollSaveTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const recordScroll = useCallback(() => {
    clearTimeout(scrollSaveTimer.current);
    scrollSaveTimer.current = setTimeout(() => setMetadataRevision((value) => value + 1), 200);
  }, []);
  useEffect(() => () => clearTimeout(scrollSaveTimer.current), []);
  const applyWorkspace = useCallback((state: RightPaneSessionState, saved: TaskWorkspace | undefined, restored: boolean) => {
    const plans = new Map(openTabsRef.current.tabs.filter(isPlanTab).map((tab) => [tab.promptId, tab.plan]));
    const next: OpenTabs = {
      tabs: state.tabs.map((tab) => isPlanTab(tab) ? { ...tab, plan: tab.plan || (plans.get(tab.promptId) ?? "") } : tab),
      previewKey: state.previewKey,
      history: state.history,
      splitTree: state.splitTree,
      splits: state.splits,
    };
    const swarmTab = restored ? navigationRef.current.activeSwarmTab : null;
    setOpenTabs(swarmTab ? touchTab(next, swarmTab.key) : next);
    setTerminalId(state.terminalId);
    setFilesView(state.filesView);
    setFilesToggled(state.filesToggled);
    setScope(state.scope);
    setPanelMax(state.panelMax);
    if (restored) {
      for (const [key, position] of Object.entries(saved?.scroll ?? {})) fileScrollPositionsRef.current.set(key, position);
      Object.assign(sourceModesRef.current, saved?.sourceModes);
    }
    const { current } = navigationRef;
    if (current.projectId) for (const tab of state.tabs.filter(isFileTab)) {
      const key = fileScrollKey(current.projectId, current.activeSessionId, tab);
      if (!intentionalFilesRef.current.has(key)) restoredFilesRef.current.add(key);
    }
  }, [setOpenTabs]);
  const { ready: workspaceReady, loaded: workspaceLoaded, error: workspaceError, retry: retryWorkspace, capture: captureWorkspace, workspace: workspaceRef } = useProjectWorkspace({
    projectId: uiState && sessions !== null && (destination?.kind !== "task" || !activeSessionId || sessions.includes(activeSessionId)) ? projectId : null, taskKey: activeSessionId ?? "new", location, pane,
    isTask: destination?.kind === "task", firstDemoOpen: uiState?.tourCompleted === false, state: rightPaneState,
    apply: applyWorkspace, getScroll: getFileScroll,
    sourceModes: sourceModesRef.current, revision: metadataRevision,
  });
  const { openMachineSettings, oneMachine } = machines;
  const ownMachine = runtime.kind === "ssh" ? runtime.session.host : null;
  const inSettings = destination?.kind === "settings" && destination.section !== "project";
  const selectMainView = useCallback((view: "chat" | SettingsTab) => {
    if (!projectId) return;
    if (view === "chat") {
      const id = rememberedSessionRef.current;
      void router.navigate({ href: taskLocation(projectId, id, getTaskWorkspace(workspaceRef.current, id ?? "new")?.active) });
    } else if (ownMachine && !oneMachine && view !== "project" && !inSettings) openMachineSettings(ownMachine, view);
    else void router.navigate({ href: `/projects/${encodeURIComponent(projectId)}/settings/${view}` });
  }, [router, projectId, workspaceRef, ownMachine, oneMachine, openMachineSettings, inSettings]);
  const onActiveSessionChange = useCallback((sessionId: string | null, options?: { replace?: boolean; projectId?: string; launching?: boolean }) => {
    const target = options?.projectId ?? projectId;
    if (!target) return;
    const sameProject = target === projectId;
    if (sessionId && sameProject) {
      if (options?.replace && activeSessionId === null) {
        captureWorkspace();
        inheritNewTaskWorkspace(target, sessionId);
      }
    }
    const saved = getTaskWorkspace(getCachedProjectWorkspace(target), sessionId ?? "new");
    const remembered = saved ? saved.active : (isDemoProjectId(target) ? defaultTaskWorkspace(sessionId ?? undefined, tourCompletedRef.current === false)?.active : undefined);
    const nextPane = sameProject && options?.replace && sessionId && activeSessionId === null ? navigationRef.current.pane : remembered;
    void router.navigate({
      href: taskLocation(target, sessionId, nextPane),
      replace: sameProject && options?.replace,
      state: options?.launching ? { launching: true } : undefined,
    });
  }, [router, projectId, activeSessionId, captureWorkspace, inheritNewTaskWorkspace, getCachedProjectWorkspace]);
  useEffect(() => {
    if (workspaceReady && destination?.kind !== "task" && !rememberedSessionRef.current && workspaceRef.current.lastTaskId && sessions?.includes(workspaceRef.current.lastTaskId)) {
      rememberedSessionRef.current = workspaceRef.current.lastTaskId;
      setMetadataRevision((value) => value + 1);
    }
  }, [workspaceReady, destination?.kind, workspaceRef, sessions]);
  useBlocker({
    shouldBlockFn: async ({ next }) => parseDestination(next.pathname)?.projectId !== projectId
      && [...fileBuffersRef.current.values()].some((buffer) => buffer.needsProtection) && !await confirmFileDiscard(m.file_viewer_discard_unsaved_changes(), showConfirmDialog),
    enableBeforeUnload: () => [...fileBuffersRef.current.values()].some((buffer) => buffer.needsProtection),
  });
  const lastGlobalLocation = useRef<string | null>(null);
  useEffect(() => {
    const savedLocation = safeLocation(location);
    if (!uiState || !workspaceReady || !savedLocation) return;
    globalWorkspaceWriter.save({ lastLocation: savedLocation }, lastGlobalLocation.current === savedLocation ? 250 : 0);
    lastGlobalLocation.current = savedLocation;
  }, [location, uiState, workspaceReady, globalWorkspaceWriter]);
  const onboarded = uiState?.onboardingCompleted ?? false;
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
        onProjectCreated(project, publicationError);
      },
    },
    onConfirm: () => {},
    onCancel: "close",
  });
  const openNewProjectRef = useRef(openNewProject);
  openNewProjectRef.current = openNewProject;
  const demoWelcomeShown = useRef(false);

  useEffect(() => {
    if (!projectId || !isDemoProjectId(projectId) || !onboarded) return;
    if (!projects?.some((project) => project.id === projectId)) return;
    if (uiState?.tourCompleted) return;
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
  }, [projectId, projects, onboarded, uiState?.tourCompleted, showCustomDialog, closeDemoWelcome]);

  const activeProject = projects?.find((p) => p.id === projectId) ?? null;
  const chatTitle = destination?.kind === "task" ? sessionsQuery.data?.find((session) => session.id === activeSessionId)?.title?.trim() || null : null;

  useEffect(() => {
    document.title = chatTitle ?? "OpenResearch";
    return () => { document.title = "OpenResearch"; };
  }, [chatTitle]);

  const projectIdRef = useRef(projectId);
  projectIdRef.current = projectId;

  const reportFirstAction = useCallback(
    (action: FirstAction) => {
      if (!projectId) return;
      captureUiEvent({
        name: "first_action",
        surface: isDemoProjectId(projectId) ? "demo" : "project",
        action,
      });
    },
    [projectId, captureUiEvent],
  );
  const reportFirstActionRef = useRef(reportFirstAction);
  reportFirstActionRef.current = reportFirstAction;
  useEffect(() => {
    if (mainView !== "chat") reportFirstAction("open_settings");
  }, [mainView, reportFirstAction]);

  const openExperimentsTab = useCallback(() => {
    reportFirstAction("open_experiment");
    selectRightTab("experiments");
  }, [selectRightTab, reportFirstAction]);

  const loadInitialState = () => {
    void projectsQuery.refetch();
    void uiStateQuery.refetch();
    void sessionsQuery.refetch();
  };
  useEffect(() => {
    if (sessions && rememberedSessionRef.current && !sessions.includes(rememberedSessionRef.current)) rememberedSessionRef.current = null;
  }, [sessions]);

  const persistPreferredAgent = useCallback((selection: AgentSelection) => new Promise<void>((resolve) => {
    mutUpdateUiState.run(workspace, { preferredAgent: selection });
    resolve();
  }), [workspace]);


  const openExperimentTab = useCallback((
    id: string,
    view: ExperimentView = "overview",
    intent: TabOpenIntent = "preview",
    runId?: string,
  ) => {
    reportFirstActionRef.current("open_experiment");
    if (view !== "overview" && isDemoProjectId(projectIdRef.current)) {
      setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
    }
    openRightTab({ id, view }, intent, runId);
  }, [openRightTab, setPanelWidth]);

  const openArtifactsTab = useCallback(() => selectRightTab("artifacts"), [selectRightTab]);
  const openTerminalTab = useCallback(() => selectRightTab("terminal"), [selectRightTab]);
  const runSetup = useCallback((command: string, path: string) => {
    setSetupRun((current) => ({ command, path, attempt: (current?.attempt ?? 0) + 1 }));
    openTerminalTab();
  }, [openTerminalTab]);
  // The run's socket closes whenever its tab body unmounts; remounting would start the command again.
  const setupMountable = panelOpen && mainView === "chat" && terminalTabOpen;
  useEffect(() => {
    if (!setupMountable) setSetupRun(null);
  }, [setupMountable]);
  useEffect(() => {
    if (!panelOpen) setTerminalStartedFor(null);
    else if (terminalShown) setTerminalStartedFor(chatKey);
    else setTerminalStartedFor((current) => (current === chatKey ? current : null));
  }, [panelOpen, terminalShown, chatKey]);

  const openRunPage = useCallback((run: Run, intent: TabOpenIntent) => {
    openExperimentTab(run.experimentId, "overview", intent, run.id);
  }, [openExperimentTab]);

  const openRunLogs = useCallback(
    (runId: string, intent: TabOpenIntent = "preview", seek?: LogSeek) => {
      const matches = runsRef.current.filter((run) => run.id === runId || run.id.startsWith(runId));
      const run = matches.length === 1 ? matches[0] : null;
      if (!run) return;

      const from = navigationRef.current.pane;
      const here = from?.kind === "experiment" && from.experimentId === run.experimentId && from.view === "terminal" && from.runId === run.id;
      const opens = experimentsRef.current.some((experiment) => experiment.id === run.experimentId);
      openExperimentTab(run.experimentId, "terminal", intent, run.id);
      if (seek && opens) setLogSeek({ ...seek, runId: run.id, visit: paneVisit.current.value + (here ? 0 : 1) });
    },
    [openExperimentTab],
  );

  const nextExperimentNames = useMemo(
    () => new Map(experiments.map((experiment) => [experiment.id, experiment.title?.trim() || experiment.slug || m.tree_experiment({}, { locale })])),
    [experiments, locale],
  );
  const experimentNames = useStableStringMap(nextExperimentNames);
  const nextRunExperimentNames = useMemo(() => {
    const names = new Map<string, string>();
    for (const run of runs) {
      names.set(run.id, experimentNames.get(run.experimentId) ?? m.tree_experiment({}, { locale }));
    }
    return names;
  }, [experimentNames, runs, locale]);
  const runExperimentNames = useStableStringMap(nextRunExperimentNames);

  const runExperimentName = useCallback((runId: string) => {
    const exact = runExperimentNames.get(runId);
    if (exact) return exact;
    const matches = [...runExperimentNames].filter(([id]) => id.startsWith(runId));
    return matches.length === 1 ? matches[0][1] : "";
  }, [runExperimentNames]);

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

  const experimentName = useCallback((experimentId: string) => {
    const exact = experimentNames.get(experimentId);
    if (exact) return exact;
    const matches = [...experimentNames].filter(([id]) => id.startsWith(experimentId));
    return matches.length === 1 ? matches[0][1] : "";
  }, [experimentNames]);

  const openExperimentNotes = useCallback((
    experimentId: string,
    intent: TabOpenIntent = "preview",
  ) => {
    const matches = experimentsRef.current.filter(
      (experiment) => experiment.id === experimentId || experiment.id.startsWith(experimentId),
    );
    if (matches.length === 1) openExperimentTab(matches[0].id, "overview", intent);
  }, [openExperimentTab]);

  const openResolvedFileTab = useCallback(
    (tab: FileViewDef, intent: TabOpenIntent = "preview") => {
      if (tab.line != null) setLineJump((value) => value + 1);
      const key = fileScrollKey(projectIdRef.current, activeSessionIdRef.current, tab);
      if (!openTabsRef.current.tabs.some((item) => rightTabKey(item) === rightTabKey(tab))) restoredFilesRef.current.delete(key);
      intentionalFilesRef.current.add(key);
      openRightTab(tab, intent);
    },
    [openRightTab],
  );

  const resolveFileTab = useCallback(
    (
      rawPath: string,
      contextSessionId?: string,
      ref?: string,
      line?: number,
      exp?: string,
      displayBranch?: string,
    ) => {
      const project = projects?.find((p) => p.id === projectId);
      const tab = parseFilePath(
        rawPath,
        project?.repoPath,
        contextSessionId,
        project?.artifactsDir ?? project?.filesDir,
        project?.slug,
      );
      if (!tab) return null;
      const experiment = exp
        ? experimentsRef.current.find(
          (e) => e.id === exp || (exp.length >= 6 && e.id.startsWith(exp)),
        )
        : undefined;
      const effectiveRef = ref ?? experiment?.branchName;
      const isRepoFile = tab.source == null || tab.source === "repo";
      if (effectiveRef && isRepoFile) tab.ref = effectiveRef;
      if (displayBranch && !tab.ref && isRepoFile) tab.branchLabel = displayBranch;
      if (line != null) {
        tab.line = line;
      }
      return tab;
    },
    [projects, projectId],
  );

  const openFileTab = useCallback(
    (
      rawPath: string,
      contextSessionId?: string,
      ref?: string,
      line?: number,
      exp?: string,
      displayBranch?: string,
      intent: TabOpenIntent = "preview",
    ) => {
      const tab = resolveFileTab(rawPath, contextSessionId, ref, line, exp, displayBranch);
      if (tab) openResolvedFileTab(tab, intent);
    },
    [openResolvedFileTab, resolveFileTab],
  );

  const openArtifactFileTab = useCallback(
    (path: string, editing = false) => {
      const tab: FileViewDef = { path, source: "artifacts" };
      const project = projectIdRef.current;
      if (editing && project) getFileBufferSession(fileScrollKey(project, activeSessionIdRef.current, tab)).setEditing(true);
      openResolvedFileTab(tab, "keepOpen");
    },
    [openResolvedFileTab],
  );

  const openChatFile = useCallback(
    (
      path: string,
      sessionId?: string,
      line?: number,
      exp?: string,
      ref?: string,
      intent: TabOpenIntent = "preview",
    ) => {
      const tab = resolveFileTab(path, sessionId, ref, line, exp);
      if (tab) openResolvedFileTab(tab, intent);
    },
    [openResolvedFileTab, resolveFileTab],
  );

  const openFromRightTab = useCallback(
    (host: RightTab, open: () => void) => {
      promoteRightTab(host);
      open();
    },
    [promoteRightTab],
  );

  const openPlanTab = useCallback((
    plan: string,
    sessionId: string,
    promptId: string,
    intent: TabOpenIntent = "preview",
  ) => {
    openRightTab({ kind: "plan", sessionId, promptId, plan }, intent);
  }, [openRightTab]);

  const openSubagentTab = useCallback((
    sessionId: string,
    spawnPartId: string,
    label?: string,
    intent: TabOpenIntent = "preview",
  ) => {
    openRightTab({ kind: "subagent", sessionId, spawnPartId, label }, intent);
  }, [openRightTab]);

  const openSideTab = useCallback((sessionId: string | null) => {
    setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
    openRightTab({ kind: "side", sessionId, ...(sessionId === null ? { mountKey: crypto.randomUUID() } : {}) }, "keepOpen");
  }, [openRightTab, setPanelWidth]);

  const [sideComposerFocus, setSideComposerFocus] = useState({ sessionId: "" as string | null, nonce: 0 });
  const focusSideTab = useCallback((sessionId: string | null) => {
    setSideComposerFocus(({ nonce }) => ({ sessionId, nonce: nonce + 1 }));
    openSideTab(sessionId);
  }, [openSideTab]);

  const revealMainChat = useCallback(() => {
    if (mobile) hidePanel();
    setPanelMax(false);
    setComposerFocusNonce((nonce) => nonce + 1);
  }, [mobile, hidePanel]);

  const openChat = useCallback((sessionId: string, owner = projectId) => {
    const mainId = mainChatId(queryClient.getQueryData(listChatSessionsQuery(owner).queryKey) ?? [], sessionId);

    if (sessionId === activeSessionId) revealMainChat();
    else if (mainId === activeSessionId) focusSideTab(sessionId);
    else if (!mainId || mainId === sessionId) onActiveSessionChange(sessionId, { projectId: owner });
    else {
      leaveSwarmTab();
      setSideComposerFocus(({ nonce }) => ({ sessionId, nonce: nonce + 1 }));
      setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
      void router.navigate({ href: taskLocation(owner, mainId, { kind: "side", sessionId }) });
    }
  }, [queryClient, listChatSessionsQuery, projectId, activeSessionId, revealMainChat, focusSideTab, onActiveSessionChange, leaveSwarmTab, setPanelWidth, router]);

  const [requestedFocus, setRequestedFocus] = useState<FocusedMessage | null>(null);
  const focusedMessage = destination?.projectId === projectId ? requestedFocus : null;
  const openSearchHit = useCallback((hit: SearchHit, query: string) => {
    const visible = hit.projectId === projectId && (hit.sessionId === activeSessionId ? !panelCoversChat
      : !activeSwarmTab && typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "side" && rightTab.sessionId === hit.sessionId);
    if (!visible) openChat(hit.sessionId, hit.projectId);
    setRequestedFocus({ sessionId: hit.sessionId, messageId: hit.messageId, nonce: Date.now(), query, partId: hit.partId ?? undefined, spawnPartId: hit.spawnPartId ?? undefined });
  }, [projectId, activeSessionId, panelCoversChat, activeSwarmTab, rightTab, openChat]);
  const clearSearch = useCallback(() => setRequestedFocus((current) => current?.query ? { ...current, query: undefined } : current), []);
  useLayoutEffect(() => {
    if (!focusedMessage?.query || typeof rightTab !== "object" || !("kind" in rightTab)) return;
    const relevant = rightTab.kind === "subagent" && rightTab.spawnPartId === focusedMessage.spawnPartId
      || rightTab.kind === "plan" && rightTab.promptId === focusedMessage.partId;
    const pane = document.querySelector<HTMLElement>(".right-pane [data-current]");
    if (!relevant || !pane) return;
    let frame = 0, anchoredAt: number | undefined;
    let holdPosition = true;
    let measuring = true, stable = 0, attempts = 0;
    let observed: HTMLElement | undefined;
    let highlight: Highlight | undefined;
    let content = pane.querySelector<HTMLElement>(".pane-content");
    if (content) content.style.visibility = "hidden";
    const finish = () => { measuring = false; if (content) content.style.visibility = ""; };
    const draw = () => {
      if (measuring) attempts++;
      const part = focusedMessage.partId ? pane.querySelector<HTMLElement>(`[data-part-id="${CSS.escape(focusedMessage.partId)}"]`) : null;
      const root = part ?? (focusedMessage.spawnPartId ? pane.querySelector<HTMLElement>(".subagent-tab-content .msg-assistant") : null);
      if (!root) {
        if (measuring && attempts < 12) frame = requestAnimationFrame(draw);
        else finish();
        return;
      }
      const scroll = root.closest<HTMLElement>(".pane-content");
      if (root !== observed) {
        resize.disconnect();
        resize.observe(root);
        if (scroll) resize.observe(scroll);
        observed = root;
      }
      const ranges = chatSearchRanges(root, focusedMessage.query ?? "");
      if ("highlights" in CSS && typeof Highlight !== "undefined") {
        highlight = new Highlight(...ranges);
        CSS.highlights.set("side-chat-search", highlight);
      }
      if (scroll !== content) {
        if (content) content.style.visibility = "";
        content = scroll;
        if (content && measuring) content.style.visibility = "hidden";
      }
      if (holdPosition && ranges[0] && scroll) {
        const bounds = ranges[0].getBoundingClientRect();
        const desired = measuring || anchoredAt === undefined
          ? Math.min(160, scroll.clientHeight / 3)
          : Math.min(anchoredAt, Math.max(0, scroll.clientHeight - bounds.height));
        scroll.scrollTop += bounds.top - scroll.getBoundingClientRect().top - desired;
        const top = ranges[0].getBoundingClientRect().top - scroll.getBoundingClientRect().top;
        if (measuring) {
          stable = anchoredAt !== undefined && Math.abs(top - anchoredAt) < 0.5 ? stable + 1 : 0;
          if (stable >= 2 || attempts >= 12) finish();
        }
        anchoredAt = top;
      }
      if (measuring) {
        if (attempts < 12) { cancelAnimationFrame(frame); frame = requestAnimationFrame(draw); }
        else finish();
      }
    };
    const schedule = () => { cancelAnimationFrame(frame); frame = requestAnimationFrame(draw); };
    const resize = new ResizeObserver(draw);
    const observer = new MutationObserver(schedule);
    observer.observe(pane, { childList: true, subtree: true, characterData: true });
    const release = () => { holdPosition = false; finish(); };
    for (const event of ["wheel", "touchstart", "pointerdown", "keydown"]) pane.addEventListener(event, release, { passive: true });
    frame = requestAnimationFrame(draw);
    return () => {
      cancelAnimationFrame(frame);
      finish();
      observer.disconnect();
      resize.disconnect();
      for (const event of ["wheel", "touchstart", "pointerdown", "keydown"]) pane.removeEventListener(event, release);
      if ("highlights" in CSS && CSS.highlights.get("side-chat-search") === highlight) CSS.highlights.delete("side-chat-search");
    };
  }, [focusedMessage, rightTab]);
  const openMessage = useCallback((cited: string) => {
    const missing = () => showAlert(m.chat_cited_message_missing(), "error");
    void citedMessage(cited).then(({ projectId: owner, sessionId, messageId }) => {
      const here = !owner || owner === projectId;
      if (here && !sessionsQuery.data?.some((session) => session.id === sessionId)) { missing(); return; }
      openChat(sessionId, owner ?? undefined);
      setRequestedFocus({ sessionId, messageId, nonce: Date.now() });
    }, missing);
  }, [projectId, sessionsQuery.data, openChat, citedMessage]);

  const [focusedSwarmPost, setFocusedSwarmPost] = useState<{ postId: number; nonce: number } | null>(null);
  const swarmFocusNonceRef = useRef(0);
  const nextSwarmFocusNonce = () => {
    const nonce = Math.max(Date.now(), swarmFocusNonceRef.current + 1);
    swarmFocusNonceRef.current = nonce;
    return nonce;
  };

  const openSwarmTab = useCallback((swarmId: string, member: SwarmMember | null = null, index = member ? Infinity : 0) => {
    const key = member ? swarmMemberKey(member.sessionId) : SWARM_BOARD_TAB;
    const tab = { key, swarmId, member };

    setSwarmTabs((prev) => {
      const others = prev.filter((item) => item.swarmId !== swarmId);
      const own = prev.filter((item) => item.swarmId === swarmId);
      if (own.some((item) => item.key === key)) return [...others, ...own.map((item) => item.key === key ? tab : item)];
      return [...others, ...own.slice(0, index), tab, ...own.slice(index)];
    });
    const { current } = openTabsRef;
    const split = splitOf(current, key in current.splits ? key : current.history.at(-1));
    setOpenTabs(touchTab({ ...current, splits: { ...current.splits, [key]: split } }, key));
    setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
  }, [setOpenTabs, setPanelWidth]);

  const closeSwarmTab = useCallback((swarmId: string, key: string) => {
    setSwarmTabs((prev) => prev.filter((tab) => tab.swarmId !== swarmId || tab.key !== key));

    const { activeSwarmTab, pane } = navigationRef.current;
    if (activeSwarmTab?.swarmId !== swarmId || activeSwarmTab.key !== key) return;
    setOpenTabs(closeTabs(openTabsRef.current, new Set([key])));
    if (!pane) setPanelMax(false);
  }, [setOpenTabs]);

  const jumpToSwarmBoardPost = useCallback((swarmId: string, postId: number) => {
    setPanelMax(false);
    openSwarmTab(swarmId);
    setFocusedSwarmPost({ postId, nonce: nextSwarmFocusNonce() });
  }, [openSwarmTab]);

  const focusSwarmPostInSession = useCallback(
    async (sessionId: string, target: SwarmPostJumpTarget) => {
      try {
        const transcript = await queryClient.fetchQuery(getChatMessagesQuery(sessionId));
        const match = findSwarmPostInTranscript(transcript.messages, target);
        if (!match) return;
        setRequestedFocus({ sessionId, messageId: match.messageId, partId: match.partId, nonce: nextSwarmFocusNonce() });
      } catch {
      }
    },
    [getChatMessagesQuery, queryClient],
  );

  const openSwarmMember = useCallback((member: SwarmMember, target?: SwarmPostJumpTarget) => {
    openSwarmTab(member.swarmId, member);
    if (target) void focusSwarmPostInSession(member.sessionId, target);
  }, [focusSwarmPostInSession, openSwarmTab]);

  const openSwarmExperiment = useCallback((experimentId: string, runId?: string) => {
    openExperimentTab(experimentId, "overview", "preview", runId);
  }, [openExperimentTab]);

  const focusDirectorPost = useCallback((target?: SwarmPostJumpTarget) => {
    if (target && directorSessionId) void focusSwarmPostInSession(directorSessionId, target);
    else setComposerFocusNonce((nonce) => nonce + 1);
  }, [directorSessionId, focusSwarmPostInSession]);

  useEffect(() => {
    if (!routeSwarm || routeSwarm.companionSessionId) return;
    const scope = workspaceScope();
    controlSwarmCheckin(routeSwarm.id, "ensure").then(
      () => { if (isCurrentScope(scope)) void queryClient.invalidateQueries({ queryKey: listProjectSwarmsQuery(routeSwarm.projectId).queryKey }); },
      (error: unknown) => showAlert(errorText(error), "error"),
    );
  }, [routeSwarm, controlSwarmCheckin, isCurrentScope, listProjectSwarmsQuery, queryClient, workspaceScope]);

  useEffect(() => {
    if (destination?.kind !== "task" || !routeSwarm?.companionSessionId || activeSessionId === routeSwarm.companionSessionId) return;
    const member = activeSwarmDetail?.members.find((item) => item.sessionId === activeSessionId);
    if (activeSessionId !== routeSwarm.sessionId && !member) return;
    onActiveSessionChange(routeSwarm.companionSessionId, { replace: true });
    if (member) openSwarmMember(member);
  }, [destination?.kind, routeSwarm, activeSessionId, activeSwarmDetail, onActiveSessionChange, openSwarmMember]);

  const openStartedSwarm = useCallback((detail: SwarmDetail) => {
    const scope = workspaceScope();
    const { swarm } = detail;
    queryClient.setQueryData(getSessionSwarmQuery(swarm.sessionId).queryKey, detail);
    queryClient.setQueryData(listProjectSwarmsQuery(swarm.projectId).queryKey, (prev) => [swarm, ...(prev ?? []).filter((item) => item.id !== swarm.id)]);
    void queryClient.invalidateQueries({ queryKey: listChatSessionsQuery(swarm.projectId).queryKey });
    openSwarmTab(swarm.id);
    if (!isCurrentScope(scope) || swarm.companionSessionId === activeSessionId) return;
    onActiveSessionChange(swarm.companionSessionId ?? swarm.sessionId);
  }, [activeSessionId, getSessionSwarmQuery, isCurrentScope, listChatSessionsQuery, listProjectSwarmsQuery, onActiveSessionChange, openSwarmTab, queryClient, workspaceScope]);

  const launchSwarm = useCallback((request: SwarmLaunchRequest) => {
    const scope = workspaceScope();
    const pendingId = request.optimistic.swarm.id;
    setPendingSwarm({ detail: request.optimistic, sourceSessionId: request.sourceSessionId });
    openSwarmTab(pendingId);
    void createSwarm(request.projectId, {
      ...(request.sourceSessionId ? { sourceSessionId: request.sourceSessionId } : {}),
      title: request.title,
      goal: request.goal,
      config: request.config,
    }).then((detail) => {
      request.onCreated?.(detail);
      if (!isCurrentScope(scope)) return;
      openStartedSwarm(detail);
      setSwarmTabs((prev) => prev.filter((tab) => tab.swarmId !== pendingId));
      setPendingSwarm(null);
    }).catch((err: unknown) => {
      if (!isCurrentScope(scope)) return;
      setPendingSwarm(null);
      closeSwarmTab(pendingId, SWARM_BOARD_TAB);
      showAlert(errorText(err), "error");
    });
  }, [closeSwarmTab, createSwarm, isCurrentScope, openStartedSwarm, openSwarmTab, workspaceScope]);

  const renameSideChat = useCallback((session: ChatSession, title: string) => {
    mutPatchChatSession.run(workspace, session, { title });
  }, [workspace]);
  const deleteSideChat = useCallback((session: ChatSession) => {
    showConfirmDialog({
      title: m.side_chat_delete(),
      description: m.side_chat_delete_confirm({ title: autoDir(session.title?.trim() || m.side_chat_untitled()) }),
      confirmLabel: m.chat_delete_forever(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => mutDeleteChatSession.run(workspace, session),
    });
  }, [showConfirmDialog, workspace]);

  const startSideChat = useCallback(async (parentSessionId: string, question: string) => {
    if (!question.trim()) {
      focusSideTab(null);
      return;
    }
    const scope = workspaceScope();
    const { composers } = workspace;
    const clientTurnId = `ct_${crypto.randomUUID()}`;
    composers.begin({
      id: clientTurnId,
      key: parentSessionId,
      sessionId: null,
      stash: { ...EMPTY_COMPOSER_STASH, draft: `/side ${question}` },
    }, { ...composers.stashOf(parentSessionId), draft: "" });
    let session;
    try {
      session = await openSideChat(parentSessionId);
    } catch (error) {
      const returned = composers.fail(clientTurnId, error instanceof RejectedResponseError ? "refused" : "unconfirmed", errorText(error));
      if (returned) showAlert(m.side_chat_open_failed({ error: errorText(error) }), "error");
      return;
    }
    const { id: sessionId, projectId } = session;
    const active = () => isCurrentScope(scope) && !deletedSessionIds.has(sessionId) && !deletedSessionIds.has(parentSessionId);
    if (!active()) return;
    composers.update(clientTurnId, {
      key: `side:${sessionId}`,
      sessionId,
      stash: { ...EMPTY_COMPOSER_STASH, draft: question },
    });
    setScopedQueryData(listChatSessionsQuery(projectId).queryKey, (current) =>
      current && [session, ...current.filter((row) => row.id !== sessionId)]);
    if (navigationRef.current.activeSessionId === parentSessionId) focusSideTab(sessionId);

    const messageId = `${LOCAL_PREFIX}${clientTurnId}`;
    try {
      await queryClient.fetchQuery(getChatMessagesQuery(sessionId));
      if (!active()) return;
      workspace.chat.dispatchChat(projectId, {
        type: "optimisticUser", sessionId, id: messageId, text: question, attachments: [], annotations: [],
      });
      const response = await sendChatMessage(sessionId, question, clientTurnId);
      composers.settle(clientTurnId);
      if (!active()) return;
      const refresh = "turn" in response && (response.turn.queued || response.turn.existing);
      workspace.chat.dispatchChat(projectId, { type: refresh ? "removeLocal" : "confirmLocal", sessionId, messageId });
      if (refresh) await refreshChatMessages(sessionId).catch(() => {});
    } catch (error) {
      if (!active()) return;
      const unconfirmed = error instanceof UnconfirmedSendError;
      const accepted = unconfirmed && await workspace.api.awaitChatSubmission(sessionId, clientTurnId, active);
      if (accepted === undefined) return;
      if (accepted) {
        composers.settle(clientTurnId);
        workspace.chat.dispatchChat(projectId, { type: "confirmLocal", sessionId, messageId });
        await refreshChatMessages(sessionId).catch(() => {});
        if (!active()) return;
      }
      workspace.chat.dispatchChat(projectId, { type: "removeLocal", sessionId, messageId });
      if (accepted) return;

      if (composers.fail(clientTurnId, unconfirmed ? "unconfirmed" : "refused", errorText(error))) {
        workspace.chat.dispatchChat(projectId, { type: "localError", sessionId, text: m.chat_message_not_sent({ error: errorText(error) }) });
      }
    }
  }, [focusSideTab, workspaceScope, openSideChat, isCurrentScope, deletedSessionIds, setScopedQueryData, listChatSessionsQuery, queryClient, getChatMessagesQuery, sendChatMessage, workspace, refreshChatMessages]);

  const subagentSessions = useStableStringMap(new Map(tabs.filter(isSubagentTab).map((tab) => [tab.spawnPartId, tab.sessionId])));
  const [spawnMeta, setSpawnMeta] = useState<Partial<Record<string, { label: string; running: boolean }>>>({});
  useEffect(() => {
    setSpawnMeta((prev) => {
      if (Object.keys(prev).every((id) => subagentSessions.has(id))) return prev;
      return Object.fromEntries(Object.entries(prev).filter(([id]) => subagentSessions.has(id)));
    });
    if (subagentSessions.size === 0) return;
    let live = true;
    // Spawn ids a live event already updated: the initial fetch can resolve
    // AFTER newer stream frames and must not roll those tabs back (a stale
    // `running` snapshot would shimmer forever).
    const liveUpdated = new Set<string>();
    const apply = (msgs: ChatMessage[], sessionId: string, fromSeed: boolean) => {
      setSpawnMeta((prev) => {
        let next = prev;
        for (const [spawnPartId, owner] of subagentSessions) {
          if (owner !== sessionId || (fromSeed && liveUpdated.has(spawnPartId))) continue;
          for (const m of msgs) {
            const part = findPartById(m.parts, spawnPartId);
            if (!part) continue;
            if (!fromSeed) liveUpdated.add(spawnPartId);
            const meta = { label: spawnRowTitle(part), running: part.state?.status === "running" };
            const cur = next[spawnPartId];
            if (!cur || cur.label !== meta.label || cur.running !== meta.running) {
              if (next === prev) next = { ...prev };
              next[spawnPartId] = meta;
            }
            break;
          }
        }
        return next;
      });
    };
    let seedGen = 0;
    const seed = (afterGap = false) => {
      const gen = ++seedGen;
      for (const sid of new Set(subagentSessions.values())) {
        (afterGap ? refreshChatMessages(sid) : queryClient.fetchQuery({ ...getChatMessagesQuery(sid), staleTime: 0 }))
          .then(({ messages }) => {
            if (live && gen === seedGen) apply(messages, sid, true);
          })
          .catch(() => {});
      }
    };
    seed();
    const off = onChatEvent((ev) => {
      if (ev.type === "reconnected") {
        liveUpdated.clear();
        seed(true);
        return;
      }
      if (ev.type === "message") apply([ev.message], ev.sessionId, false);
    });
    return () => {
      live = false;
      off();
    };
  }, [subagentSessions, refreshChatMessages, queryClient, getChatMessagesQuery, onChatEvent]);

  const openCodeTabForExperiment = useCallback(
    (
      experimentId: string,
      branch: string,
      view: CodeView = "files",
      intent: TabOpenIntent = "preview",
    ) => {
      openRightTab({ code: true, experimentId, branch, view, toggled: new Set() }, intent);
    },
    [openRightTab],
  );

  const updateCodeTab = useCallback(
    (tab: CodeTabDef, patch: Partial<Omit<CodeTabDef, "code" | "branch">>) => {
      const { current } = openTabsRef;
      setOpenTabs({ ...current, tabs: current.tabs.map((item) => isCodeTab(item) && item.branch === tab.branch ? { ...item, ...patch } : item) });
      if (patch.view) navigatePane(tabPane({ ...tab, ...patch }));
    },
    [navigatePane, setOpenTabs],
  );

  const openWorktreeTab = useCallback(() => selectRightTab("files"), [selectRightTab]);

  const endTerminal = useCallback((id: string) => {
    closeProjectTerminal(projectId, id).catch((error: unknown) =>
      showAlert(m.workspace_terminal_close_failed({ error: errorText(error) }), "error"));
  }, [closeProjectTerminal, projectId]);
  const restartTerminal = useCallback(() => {
    if (terminalId) endTerminal(terminalId);
    setTerminalId(crypto.randomUUID());
  }, [terminalId, endTerminal]);

  const closeStripTabs = useCallback(async (closing: StripTab[], showInstead?: StripTab) => {
    const focusWasInPanel = commandRegion() === "right";
    const unsaved = closing.some((tab) =>
      isFileTab(tab) && fileBuffersRef.current.get(fileScrollKey(projectId, activeSessionId, tab))?.needsProtection);
    const discard = closing.length > 1 ? m.file_viewer_discard_unsaved_tabs() : m.file_viewer_discard_unsaved_changes();
    if (unsaved && !await confirmFileDiscard(discard, showConfirmDialog)) return;

    const { current } = openTabsRef;
    const { pane, activeSwarmTab } = navigationRef.current;
    const paneKey = pane ? rightTabKey(paneTab(pane)) : "";
    const activeKey = activeSwarmTab?.key ?? paneKey;
    const activeSplit = splitOf(current, activeKey);
    const keys = new Set(closing.map(stripTabKey));
    const openKeys = current.tabs.map(rightTabKey);
    const closed = closing.map((tab) => ({
      chatKey,
      tab,
      index: isSwarmTab(tab) ? swarmTabs.filter(({ swarmId }) => swarmId === tab.swarmId).indexOf(tab) : openKeys.indexOf(rightTabKey(tab)),
      split: splitOf(current, stripTabKey(tab)),
    }));
    setClosedTabs((prev) => {
      const older = prev.filter(({ chatKey: owner, tab }) =>
        !deletedSessionIds.has(owner) && (owner !== chatKey || !keys.has(stripTabKey(tab))));
      return [...closed, ...older].slice(0, MAX_CLOSED_TABS);
    });

    for (const tab of closing) if (!isSwarmTab(tab)) releaseTab(tab);
    if (keys.has(rightTabKey("terminal"))) {
      setTerminalStartedFor(null);
      setSetupRun(null);
      if (terminalId) endTerminal(terminalId);
      setTerminalId(null);
    }
    const next = closeTabs(current, keys);
    setOpenTabs(next);
    setSwarmTabs((prev) => prev.filter((tab) => !closing.includes(tab)));
    if (!keys.has(activeKey)) {
      if (keys.has(paneKey)) navigatePane(undefined, true);
      if (focusWasInPanel && !document.activeElement?.closest("[data-current]")) pendingTabFocus.current = activeKey;
      return;
    }

    const left: StripTab[] = [...swarmTabs.filter((tab) => tab.swarmId === shownSwarmId), ...current.tabs].filter((tab) => !keys.has(stripTabKey(tab)));
    const leftKeys = left.map(stripTabKey);
    const nextKey = shownIn(next, activeSplit, leftKeys) ?? [...next.history].reverse().find((key) => leftKeys.includes(key)) ?? leftKeys.at(-1);
    const replacement = showInstead ?? left.find((tab) => stripTabKey(tab) === nextKey);
    if (replacement) {
      if (focusWasInPanel) pendingTabFocus.current = stripTabKey(replacement);
      if (!isSwarmTab(replacement)) selectRightTab(replacement);
      else {
        setOpenTabs(touchTab(next, replacement.key));
        if (keys.has(paneKey)) navigatePane(undefined, true);
      }
      return;
    }

    if (pane) closePanel();
    if (focusWasInPanel) bodyRef.current?.querySelector<HTMLElement>(".chat-pane .composer-input .cm-content")?.focus();
    setPanelMax(false);
  }, [projectId, activeSessionId, chatKey, deletedSessionIds, terminalId, swarmTabs, shownSwarmId, showConfirmDialog, releaseTab, endTerminal, setOpenTabs, selectRightTab, navigatePane, closePanel]);

  useEffect(() => {
    if (!sessions) return;
    const deleted = tabs.filter((tab) => typeof tab === "object" && "kind" in tab && tab.kind === "side"
      && tab.sessionId !== null && !sessions.includes(tab.sessionId));
    if (deleted.length) void closeStripTabs(deleted);
  }, [sessions, tabs, closeStripTabs]);

  const focusOpenedTab = (tab: RightTab, open: () => void) => {
    const key = rightTabKey(tab);
    pendingViewFocus.current = null;
    const content = panelOpen && mainView === "chat" && key === activeTabKey
      ? bodyRef.current?.querySelector<HTMLElement>(".right-pane [data-current]") : null;
    if (content) focusTabBody(content);
    pendingTabFocus.current = content ? null : key;
    open();
  };

  const focusOpenedView = (view: SettingsTab) => {
    pendingTabFocus.current = null;
    const currentView = mainView === view ? bodyRef.current?.querySelector<HTMLElement>(".chat-pane h1") : null;
    if (currentView) currentView.focus();
    pendingViewFocus.current = currentView ? null : view;
    selectMainView(view);
  };
  useEffect(() => onHostConnectRequest(() => openMachineSettings(ownMachine, "compute")), [onHostConnectRequest, openMachineSettings, ownMachine]);
  const focusOpenedViewRef = useRef(focusOpenedView);
  focusOpenedViewRef.current = focusOpenedView;
  useEffect(() => {
    const take = () => {
      const requested = takeSettingsView();
      if (requested) focusOpenedViewRef.current(requested);
    };
    take();
    return onSettingsViewRequest(take);
  }, [onSettingsViewRequest, takeSettingsView]);

  const lastClosed = closedTabs.find(({ chatKey: owner, tab }) => {
    if (owner !== chatKey || stripTabs.some((open) => stripTabKey(open) === stripTabKey(tab))) return false;
    if (isSwarmTab(tab)) return tab.swarmId === shownSwarmId;
    if (typeof tab === "string" || isFileTab(tab)) return true;
    if ("kind" in tab) return tab.sessionId === null || sessions?.includes(tab.sessionId);
    const experimentId = isCodeTab(tab) ? tab.experimentId : tab.id;
    return experiments.some((experiment) => experiment.id === experimentId);
  });
  const reopenTab = () => {
    if (!lastClosed) return;
    const { tab, index, split } = lastClosed;
    const { current } = openTabsRef;
    const key = stripTabKey(tab);
    const reopened = splitIds(current.splitTree).includes(split) ? { ...current, splits: { ...current.splits, [key]: split } } : current;
    setClosedTabs((prev) => prev.filter((item) => item !== lastClosed));
    if (isSwarmTab(tab)) {
      pendingTabFocus.current = key;
      setOpenTabs(reopened);
      openSwarmTab(tab.swarmId, tab.member, index);
      return;
    }

    const added = openTab(reopened, tab);
    setOpenTabs({ ...added, tabs: [...current.tabs.slice(0, index), tab, ...current.tabs.slice(index)], splits: { ...added.splits, ...reopened.splits } });
    focusOpenedTab(tab, () => selectRightTab(tab));
  };

  const focusedRegion = useSyncExternalStore(subscribeCommandRegion, commandRegion);
  useHotkey(appHotkeys["tab.close"], () => {
    const region = commandRegion();
    if (region === "left") {
      if (mainView !== "chat") selectMainView("chat");
      else if (activeSessionId) onActiveSessionChange(null);
      return;
    }
    if (region !== "right" || mainView !== "chat" || !panelOpen) return;
    void closeStripTabs(stripTabs.filter((tab) => stripTabKey(tab) === activeTabKey));
  }, { enabled: focusedRegion === "right" ? panelOpen && mainView === "chat" : focusedRegion === "left" && (mainView !== "chat" || activeSessionId !== null) });

  useHotkey(appHotkeys["experiments.open"], () => focusOpenedTab("experiments", openExperimentsTab), { enabled: !!projectId && workspaceReady, requireReset: true, capture: true, ignoreInputs: false });
  useHotkey(appHotkeys["tab.reopen"], reopenTab, { enabled: !!projectId && workspaceReady && lastClosed !== undefined, requireReset: true, capture: true, ignoreInputs: false });
  const openWorkspaceShortcut = (event: KeyboardEvent, open: () => void) => {
    if (event.ctrlKey && !event.metaKey && event.target instanceof Element && event.target.closest(".xterm")) return;
    event.preventDefault();
    open();
  };
  useHotkeys([
    { hotkey: appHotkeys["files.open"], callback: (event) => openWorkspaceShortcut(event, () => focusOpenedTab("files", () => { setFilesView("files"); openWorktreeTab(); })) },
    { hotkey: appHotkeys["artifacts.open"], callback: (event) => openWorkspaceShortcut(event, () => focusOpenedTab("artifacts", openArtifactsTab)) },
    { hotkey: appHotkeys["terminal.open"], callback: (event) => openWorkspaceShortcut(event, () => focusOpenedTab("terminal", openTerminalTab)) },
  ], { enabled: !!projectId && workspaceReady, requireReset: true, capture: true, preventDefault: false, ignoreInputs: false });
  const crowding = mainView === "chat" && panelOpen;
  const closePanelRef = useRef(closePanel);
  closePanelRef.current = closePanel;
  const { crowd } = shell;
  useEffect(() => {
    crowd(crowding ? () => closePanelRef.current() : null);
    return () => crowd(null);
  }, [crowd, crowding]);

  const resizePanel = (e: React.PointerEvent) => {
    e.preventDefault();
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.userSelect = "none";
    const startedMaximized = panelMax;
    const startX = e.clientX;
    let restoredFromMax = false;
    function stop() {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      document.body.style.userSelect = prevUserSelect;
    }
    function onMove(ev: PointerEvent) {
      if (startedMaximized) {
        const distance = ev.clientX - startX;
        if (restoredFromMax || distance < FULLSCREEN_RESTORE_DRAG) return;
        restoredFromMax = true;
        setPanelMax(false);
        window.removeEventListener("pointermove", onMove);
        return;
      }
      const w = Math.round(window.innerWidth - ev.clientX);
      const max = panelMaxWidth(window.innerWidth, railVisible ? railWidth : 0);
      if (w > max + FULLSCREEN_SNAP_SLOP) {
        setPanelMax(true);
        return;
      }
      setPanelMax(false);
      const clamped = Math.min(Math.max(w, Math.min(PANEL_MIN_WIDTH, max)), max);
      setPanelWidth(clamped);
    }
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
  };


  function onProjectCreated(project: Project, publicationError: string | null) {
    void router.navigate({ href: `/projects/${encodeURIComponent(project.id)}${publicationError ? "/settings/project" : ""}` });
    if (publicationError) {
      showAlert(publicationError, "error");
    }
  }

  const sideParentSession = sessionsQuery.data?.find((session) => session.id === activeSessionId);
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
  let activeWorkspaceView: "files" | "artifacts" | "experiments" | "terminal" | null = null;
  if (panelOpen && !activeSwarmTab) {
    if (typeof rightTab === "string") activeWorkspaceView = rightTab;
    else if (isFileTab(rightTab)) activeWorkspaceView = rightTab.source === "artifacts" ? "artifacts" : "files";
    else if (!("kind" in rightTab)) activeWorkspaceView = "experiments";
  }
  const workspaceToolProps = {
    activeView: activeWorkspaceView,
    sessionId: activeSessionId,
    onCompute: () => focusOpenedView("compute"),
    onFiles: () => focusOpenedTab("files", () => { setFilesView("files"); openWorktreeTab(); }),
    onTerminal: () => focusOpenedTab("terminal", openTerminalTab),
    findOpen: mainFind[0] !== null,
    onFind: () => mainFind[1](Date.now()),
    onArtifacts: () => focusOpenedTab("artifacts", openArtifactsTab),
    onExperiments: () => focusOpenedTab("experiments", openExperimentsTab),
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
  const tabsOf = (split: string) => stripTabs.filter((tab) => splitFor(stripTabKey(tab)) === split);
  const currentTabs = tabsOf(currentSplit);
  const canSwitchTabs = panelOpen && mainView === "chat" && currentTabs.length > 0;
  const switchTab = (tab: StripTab) => {
    pendingViewFocus.current = null;
    pendingTabFocus.current = stripTabKey(tab);
    selectTab(tab);
  };
  const cycleTab = (direction: number) => {
    const current = currentTabs.findIndex((tab) => stripTabKey(tab) === activeTabKey);
    switchTab(currentTabs[(current + direction + currentTabs.length) % currentTabs.length]);
  };
  useHotkeys([
    { hotkey: appHotkeys["tab.next"], callback: () => cycleTab(1) },
    { hotkey: appHotkeys["tab.previous"], callback: () => cycleTab(-1) },
    { hotkey: appHotkeys["tab.nextArrow"], callback: () => cycleTab(1) },
    { hotkey: appHotkeys["tab.previousArrow"], callback: () => cycleTab(-1) },
    ...tabJumpHotkeys.map((hotkey, index) => ({
      hotkey,
      callback: () => switchTab(currentTabs[index]),
      options: { enabled: canSwitchTabs && index < currentTabs.length },
    })),
  ], { enabled: canSwitchTabs, capture: true, preventDefault: "always", ignoreInputs: false });

  const tabFace = (tab: StripTab): { label: string; icon: React.ReactNode; shimmer?: boolean } => {
    if (typeof tab === "string") {
      const { label, Icon } = HOME_TABS[tab];
      return { label: label(), icon: <Icon size={12} className="shrink-0" /> };
    }
    if (isSwarmTab(tab)) {
      const { member } = tab;
      if (!member) return { label: m.swarm_board_tab(), icon: <SwarmIcon size={12} className="shrink-0 text-accent-teal" /> };
      return {
        label: member.name,
        shimmer: sessionsQuery.data?.find((session) => session.id === member.sessionId)?.busy ?? member.busy,
        icon: <AgentShapeMark shape={asAgentShape(member.shape)} size={12} className={memberToneClasses(member.tone).toneClass} />,
      };
    }
    if (isFileTab(tab)) return { label: tab.path.split("/").pop() || tab.path, icon: <FileCode size={12} className="shrink-0" /> };
    if (isCodeTab(tab)) {
      const experiment = experiments.find((item) => item.id === tab.experimentId);
      return { label: experiment?.slug ?? tab.branch, icon: <FolderOpen size={12} className="shrink-0" /> };
    }
    if ("id" in tab) {
      const experiment = experiments.find((item) => item.id === tab.id);
      const Icon = tab.view === "overview" ? ChartSpline : tab.view === "trackio" ? ChartLine : Terminal;
      return { label: experiment ? experiment.title || experiment.slug : "…", icon: <Icon size={12} className="shrink-0" /> };
    }
    if (tab.kind === "plan") return { label: m.chat_plan(), icon: <ScrollText size={12} className="shrink-0" /> };
    if (tab.kind === "side") {
      const session = sessionsQuery.data?.find((item) => item.id === tab.sessionId);
      return { label: session?.title?.trim() || m.side_chat_open(), shimmer: session?.busy, icon: <MessagesSquare size={12} className="shrink-0" /> };
    }
    const spawn = spawnMeta[tab.spawnPartId];
    return { label: spawn?.label ?? tab.label ?? m.app_subagent(), shimmer: spawn?.running, icon: <Users size={12} className="shrink-0" /> };
  };
  const tabId = (key: string) => elementId(`workspace-tab-${encodeURIComponent(key)}`);
  const dockPanelTab = (key: string, target: DockTarget) => {
    const tab = stripTabs.find((item) => stripTabKey(item) === key);
    if (!tab) return;
    const following = "index" in target ? tabsOf(target.split).filter((item) => item !== tab).slice(target.index) : [];
    const next = following.find((item) => isSwarmTab(item) === isSwarmTab(tab));
    const before = next && stripTabKey(next);
    setOpenTabs(dockTab(openTabsRef.current, key, target, before, stripKeys));
    if (isSwarmTab(tab) && "index" in target) setSwarmTabs((prev) => placeBefore(prev, key, before));
    if (!("index" in target) || target.split !== splitFor(key)) pendingTabFocus.current = key;
    if (key !== activeTabKey) selectTab(tab);
  };
  const focusSplit = (split: string) => {
    const tab = stripTabs.find((item) => stripTabKey(item) === shownKeys.get(split));
    if (tab) selectTab(tab, true);
  };
  const renderTab = (key: string, state: TabState) => {
    const tab = stripTabs.find((item) => stripTabKey(item) === key);
    if (!tab) return null;
    const split = splitFor(key);
    const shown = tabsOf(split);
    const index = shown.indexOf(tab);
    const others = shown.filter((item) => item !== tab);
    const after = shown.slice(index + 1);
    const ids = splitIds(splitTree);
    const nextSplit = ids[(ids.indexOf(split) + 1) % ids.length];
    const props = {
      ...tabFace(tab),
      ...state,
      id: tabId(key),
      tabKey: key,
      preview: key === previewKey,
      shortcut: split === currentSplit ? tabJumpHotkeys[index]?.hotkey : undefined,
      onSelect: key === activeTabKey ? undefined : () => selectTab(tab),
      onPromote: () => { if (!isSwarmTab(tab)) promoteRightTab(tab); },
      onClose: () => void closeStripTabs([tab]),
      onCloseOthers: others.length ? () => void closeStripTabs(others, tab) : undefined,
      onCloseAfter: after.length ? () => void closeStripTabs(after, tab) : undefined,
      onReopen: lastClosed ? reopenTab : undefined,
      onSplit: mobile || !others.length ? undefined : (side: SplitSide) => dockPanelTab(key, { split, side }),
      onMoveToSplit: ids.length > 1 ? () => dockPanelTab(key, { split: nextSplit, index: Infinity }) : undefined,
    };
    return isFileTab(tab)
      ? <FileClosableTab key={key} bufferSession={getFileBufferSession(fileScrollKey(projectId, activeSessionId, tab))} {...props} />
      : <ClosableTab key={key} {...props} />;
  };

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
    || (!sessionsQuery.data && sessionsQuery.error ? errorText(sessionsQuery.error) : null)
    || (destination.kind === "task" && activeSessionId && sessions && !sessions.includes(activeSessionId) ? m.model_picker_unavailable() : null);
  const conversationLoading = !conversationError && (!workspaceLoaded || sessions === null);
  const showWorkspaceTools = mainView === "chat" && workspaceReady && !conversationError;
  const retryConversation = () => { retryWorkspace(); void sessionsQuery.refetch(); };

  const spinner = <TabBody><Spinner /></TabBody>;
  const unavailable = <TabBody><div className="p-6 text-subtext">{m.model_picker_unavailable()}</div></TabBody>;
  const renderBody = (tab: StripTab, active: boolean): React.ReactNode => {
    if (isSwarmTab(tab)) {
      if (!shownSwarm) return null;
      if (tab.member) {
        return (
          <TabBody>
            <div className="flex min-h-0 flex-1">
              <SwarmScope detail={activeSwarmDetail} viewerSessionId={tab.member.sessionId} onJumpToBoardPost={jumpToSwarmBoardPost}>
              <ChatPanel
                key={tab.member.sessionId}
                embedded
                lockAgentSettings
                hidePermissions
                hideDelete
                confirmStop
                projectId={projectId}
                projectName={projectLabel(activeProject)}
                mainView="chat"
                onSelectMainView={selectMainView}
                onOpenFile={(path, sessionId, line, exp, ref, intent) =>
                  openChatFile(path, sessionId, line, exp, ref, intent)
                }
                onOpenRun={openRunLogs}
                onOpenRunPage={openRunPage}
                runExperimentName={runExperimentName}
                chatInfo={chatInfo}
                onOpenMessage={openMessage}
                focusedMessage={focusedMessage}
                onOpenSearchHit={openSearchHit}
                onClearSearch={clearSearch}
                onOpenExperiment={openExperimentNotes}
                experimentName={experimentName}
                onOpenPlan={openPlanTab}
                onOpenSubagent={openSubagentTab}
                runtime={runtime}
                activeSessionId={tab.member.sessionId}
                onOpenSideChat={(parentSessionId, question) => void startSideChat(parentSessionId, question)}
                onOpenDelegate={openChat}
                onActiveSessionChange={onActiveSessionChange}
                preferredAgent={uiState.preferredAgent}
                onPreferredAgentChange={persistPreferredAgent}
              />
              </SwarmScope>
            </div>
          </TabBody>
        );
      }
      return (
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
              setSwarmQuestionsState((prev) => ({
                swarmId,
                hidden: false,
                focusId: questionId,
                focusNonce: (prev?.focusNonce ?? 0) + 1,
              }));
            }}
          />
        </TabBody>
      );
    }

    if (tab === "terminal") {
      return (
        <>
          {setupRun && (
            <TabBody>
              <SettingsCommandTerminal
                key={setupRun.attempt}
                path={setupRun.path}
                label={setupRun.command}
                className="flex min-h-0 flex-1 flex-col"
                heightClass="min-h-0 flex-1"
                onComplete={() => void readHarnesses().catch(() => {})}
                onError={(error) => showAlert(error, "error")}
                onClose={() => setSetupRun(null)}
              />
            </TabBody>
          )}
          {terminalId && terminalStartedFor === chatKey && (
            <TabBody className={setupRun ? "hidden" : undefined}>
              <ProjectTerminal
                key={chatKey}
                projectId={activeProject.id}
                sessionId={activeSessionId}
                terminalId={terminalId}
                active={active && !setupRun}
                onRestart={restartTerminal}
              />
            </TabBody>
          )}
        </>
      );
    }

    if (!workspaceReady) return spinner;
    if (tab === "artifacts") {
      return (
        <TabBody>
          <ArtifactsTab
            key={activeProject.id}
            project={activeProject}
            artifacts={artifacts}
            onOpenFile={openArtifactFileTab}
            remote={runtime.kind === "ssh"}
            canRenameFile={(path) => !fileBuffersRef.current.get(
              fileScrollKey(activeProject.id, activeSessionId, { path, source: "artifacts" }),
            )?.needsProtection}
          />
        </TabBody>
      );
    }
    if (tab === "experiments") {
      return (
        <TabBody>
          {!climb && <div className="pane-toolbar flex shrink-0 flex-wrap items-center gap-2 bg-background px-3 pt-2.5 pb-2">
            <div className="experiments-toolbar-controls flex w-full items-center gap-1">
              <Tooltip interactive content={m.history_order()}>
                <OptionPicker
                  triggerIcon={<ArrowDownWideNarrow size={16} />}
                  choices={[
                    { id: "lineage", label: m.history_lineage() },
                    { id: "oldest", label: m.history_order_oldest() },
                    { id: "newest", label: m.history_order_newest() },
                  ]}
                  value={tableOrder}
                  header={m.history_order()}
                  title={m.history_order()}
                  variant="bare"
                  dropDown
                  align="left"
                  onSelect={(id) => {
                    if (id === "lineage" || id === "oldest" || id === "newest") setTableOrder(id);
                  }}
                />
              </Tooltip>
              <Tooltip interactive content={m.history_show_lineage()}>
                <IconButton
                  size="small"
                  active={showTableLineage && tableOrder === "lineage"}
                  className="[&.active]:text-text"
                  disabled={tableOrder !== "lineage"}
                  aria-label={m.history_show_lineage()}
                  aria-pressed={showTableLineage && tableOrder === "lineage"}
                  onClick={() => setShowTableLineage((show) => !show)}
                >
                  <GitBranch size={16} />
                </IconButton>
              </Tooltip>
              <div className="option-picker relative inline-flex" ref={scopeMenuRef}>
                <Tooltip interactive content={m.app_experiment_filter({ scope: effectiveScope === "agent" ? m.app_current_task() : m.app_entire_project() })}>
                  <IconButton size="small"
                    ref={scopeTriggerRef}
                    className="experiment-scope-trigger"
                    active={effectiveScope === "agent"}
                    aria-label={m.app_filter_experiments()}
                    aria-expanded={scopeMenuOpen}
                    onClick={() => setScopeMenuOpen((open) => !open)}
                  >
                    <Filter size={16} strokeWidth={2.5} />
                  </IconButton>
                </Tooltip>
                {scopeMenuOpen && (
                  <div className="option-menu absolute bottom-[calc(100%_+_8px)] start-0 max-h-95 flex flex-col bg-background border border-border rounded-lg shadow-menu z-50 overflow-hidden min-w-47.5 p-1.5 [&.align-right]:start-auto [&.align-right]:end-0 [&.drop-down]:bottom-auto [&.drop-down]:top-[calc(100%_+_4px)] [&.session-menu]:start-auto [&.session-menu]:end-1.5 [&.session-menu]:top-[calc(100%_-_2px)] [&.session-menu]:min-w-35 drop-down experiment-scope-menu [&_.model-item]:whitespace-nowrap [&_.model-item:disabled]:text-muted [&_.model-item:disabled]:cursor-default [&_.model-item:disabled:hover]:bg-transparent">
                    <MenuItem
                      aria-pressed={effectiveScope === "agent"}
                      aria-describedby={!activeSessionId || !allExperimentsAttributed ? elementId("experiment-scope-unavailable") : undefined}
                      disabled={!activeSessionId || !allExperimentsAttributed}
                      onClick={() => {
                        setScope("agent");
                        setScopeMenuOpen(false);
                      }}
                    >
                      <span>{m.app_current_task()}</span>
                      {effectiveScope === "agent" && <Check size={14} />}
                    </MenuItem>
                    {(!activeSessionId || !allExperimentsAttributed) && (
                      <p id={elementId("experiment-scope-unavailable")} className="px-2 pb-1 text-xs text-muted">
                        {!activeSessionId ? m.app_open_task_to_filter() : m.app_filter_unavailable_unattributed()}
                      </p>
                    )}
                    <MenuItem
                      aria-pressed={effectiveScope === "project"}
                      onClick={() => {
                        setScope("project");
                        setScopeMenuOpen(false);
                      }}
                    >
                      <span>{m.app_entire_project()}</span>
                      {effectiveScope === "project" && <Check size={14} />}
                    </MenuItem>
                    <div className="my-1 border-t border-border-variant" />
                    <MenuItem
                      aria-pressed={showArchivedExperiments}
                      onClick={() => {
                        setShowArchivedExperiments((show) => !show);
                        setScopeMenuOpen(false);
                      }}
                    >
                      <span>{m.app_show_archived_experiments()}</span>
                      {showArchivedExperiments && <Check size={14} />}
                    </MenuItem>
                  </div>
                )}
              </div>
            </div>
          </div>}
          <div className="pane-content flex-1 min-h-0 relative bg-background">
            {climb ? (
              <ExperimentsClimb
                measured={climb}
                onOpen={(experiment, intent) => {
                  openExperimentTab(experiment.id, "overview", intent);
                }}
                onOpenLogs={(experiment, runId, intent) => {
                  openExperimentTab(experiment.id, "terminal", intent, runId);
                }}
              />
            ) : (
              <ExperimentsTable
                showLineage={showTableLineage && tableOrder === "lineage"}
                order={tableOrder}
                archiveActions={archiveActions}
                runs={scopedRuns}
                emptyHint={
                  !showArchivedExperiments && scopedExperiments.length > 0 && visibleScopedExperiments.length === 0
                    ? m.tree_all_experiments_archived()
                    : effectiveScope === "agent" && experiments.length > 0
                    ? m.app_no_task_experiments()
                    : undefined
                }
                experiments={visibleScopedExperiments}
                onOpen={(experiment, intent) => {
                  openExperimentTab(experiment.id, "overview", intent);
                }}
                onOpenLogs={(experimentId, runId, intent) => {
                  openExperimentTab(experimentId, "terminal", intent, runId);
                }}
                onOpenCode={(experimentId, intent) => {
                  const experiment = experiments.find((item) => item.id === experimentId);
                  if (experiment)
                    openCodeTabForExperiment(
                      experiment.id,
                      experiment.branchName,
                      "files",
                      intent,
                    );
                }}
                onArchive={archiveExperiment}
                onDelete={deleteExperimentNode}
                onCancel={cancelRun}
              />
            )}
          </div>
        </TabBody>
      );
    }
    if (tab === "files") {
      return (
        <TabBody>
          <WorktreeTab
            key={`files:${activeSessionId ?? `project:${activeProject.id}`}`}
            sessionId={activeSessionId ?? undefined}
            project={activeProject}
            view={filesView}
            toggled={filesToggled}
            onViewChange={setFilesView}
            onToggledChange={setFilesToggled}
            remote={runtime.kind === "ssh"}
            canRenameFile={(path) => !fileBuffersRef.current.get(
              fileScrollKey(activeProject.id, activeSessionId, {
                path,
                source: "repo",
                sessionId: activeSessionId ?? undefined,
              }),
            )?.needsProtection}
            onOpenFile={(path, sessionId, ref, intent) =>
              openFileTab(
                path,
                sessionId,
                ref,
                undefined,
                undefined,
                undefined,
                intent,
              )
            }
          />
        </TabBody>
      );
    }

    if (isFileTab(tab)) {
      if (tab.sessionId && !sessions?.includes(tab.sessionId)) return unavailable;
      const entry = tab.source === "artifacts" && artifacts ? findArtifactEntry(artifacts.entries, tab.path) : null;
      const lineScrollRequest = active && isFileTab(rightTab) ? rightTab.lineScrollRequest : undefined;
      return (
        <TabBody>
          {projectId && (
            <FileViewer
              remote={runtime.kind === "ssh"}
              restored={restoredFilesRef.current.has(fileScrollKey(projectId, activeSessionId, tab))}
              onRestoreActivated={() => {
                const key = fileScrollKey(projectId, activeSessionId, tab);
                restoredFilesRef.current.delete(key);
                intentionalFilesRef.current.add(key);
              }}
              showSource={sourceModesRef.current[fileScrollKey(projectId, activeSessionId, tab)] ?? false}
              onShowSourceChange={(showSource) => {
                sourceModesRef.current[fileScrollKey(projectId, activeSessionId, tab)] = showSource;
                setMetadataRevision((value) => value + 1);
              }}
              key={fileScrollKey(projectId, activeSessionId, tab)}
              projectId={projectId}
              path={tab.path}
              source={tab.source}
              sessionId={
                tab.source === "artifacts"
                  ? (activeSessionId ?? undefined)
                  : tab.sessionId
              }
              gitRef={tab.ref}
              line={tab.line}
              branchLabel={fileBranchLabel(tab, activeProject.baselineBranch)}
              artifactVersion={entry ? `${entry.modifiedAt}:${entry.size}` : null}
              artifactEntries={tab.source === "artifacts" ? artifacts?.entries : undefined}
              bufferSession={getFileBufferSession(fileScrollKey(projectId, activeSessionId, tab))}
              onOpenFile={(path, sessionId, ref, intent) =>
                openFromRightTab(tab, () =>
                  openFileTab(
                    path,
                    sessionId,
                    ref,
                    undefined,
                    undefined,
                    undefined,
                    intent,
                  ),
                )
              }
              scrollPosition={fileScrollPositionsRef.current.get(
                fileScrollKey(projectId, activeSessionId, tab),
              )}
              onScrollPositionChange={(position) => {
                fileScrollPositionsRef.current.set(
                  fileScrollKey(projectId, activeSessionId, tab),
                  position,
                );
                recordScroll();
              }}
              lineScrollRequest={lineScrollRequest}
              onLineScrollRequestHandled={() => setConsumedLine(lineScrollRequest ?? null)}
              onEdit={() => promoteRightTab(tab)}
            />
          )}
        </TabBody>
      );
    }
    if (isCodeTab(tab)) {
      if (!experimentDataReady) return spinner;
      const experiment = experiments.find((item) => item.id === tab.experimentId && item.branchName === tab.branch);
      if (!experiment) return unavailable;
      return (
        <TabBody>
          <CodeTab
            key={`code:${tab.branch}`}
            projectId={projectId}
            project={activeProject}
            experiment={experiment}
            view={tab.view}
            toggled={tab.toggled}
            onViewChange={(view) => updateCodeTab(tab, { view })}
            onToggledChange={(toggled) => updateCodeTab(tab, { toggled })}
            onOpenFile={(path, sessionId, ref, intent) =>
              openFromRightTab(tab, () =>
                openFileTab(
                  path,
                  sessionId,
                  ref,
                  undefined,
                  undefined,
                  experiment.branchName,
                  intent,
                ),
              )
            }
          />
        </TabBody>
      );
    }
    if ("id" in tab) {
      const runId = active ? selectedRunId : tab.runId ?? null;
      if (!experimentDataReady || (runId && !runDataReady)) return spinner;
      const experiment = experiments.find((item) => item.id === tab.id);
      if (!experiment || (runId && !runs.some((run) => run.id === runId && run.experimentId === tab.id))) return unavailable;
      return (
        <TabBody>
          <DetailDrawer
            key={`${tab.id}:${tab.view}`}
            experiment={experiment}
            experiments={experiments}
            onOpenExperiment={(id, intent) =>
              openFromRightTab(tab, () => openExperimentTab(id, "overview", intent))
            }
            onOpenFile={(path, sessionId, line, exp, ref, intent) =>
              openFromRightTab(tab, () =>
                openChatFile(path, sessionId ?? undefined, line, exp, ref, intent),
              )
            }
            project={activeProject}
            view={tab.view}
            runs={runs}
            selectedRunId={runId}
            onSelectRun={(next) => navigatePane({ kind: "experiment", experimentId: tab.id, view: tab.view, ...(next ? { runId: next } : {}) })}
            logSeek={active ? openLogSeek : null}
            onLogSeekTaken={takeLogSeek}
            parentExperiment={
              experiments.find(
                (item) => item.id === experiment.parentExperimentId,
              ) ?? null
            }
            onOpenView={(view, nextRunId, intent) => {
              if (view !== tab.view) promoteRightTab(tab);
              openExperimentTab(experiment.id, view, intent, nextRunId);
            }}
            onOpenCode={(view, intent) =>
              openFromRightTab(tab, () =>
                openCodeTabForExperiment(
                  experiment.id,
                  experiment.branchName,
                  view,
                  intent,
                ),
              )
            }
          />
        </TabBody>
      );
    }

    if (tab.sessionId && !sessions?.includes(tab.sessionId)) return unavailable;
    if (tab.kind === "plan") {
      return (
          <PlanTab
            projectId={projectId}
            tab={tab}
            available={sessions !== null}
            onOpenFile={(path, line, exp, ref, intent) =>
              openFromRightTab(tab, () => openFileTab(path, tab.sessionId, ref, line, exp, undefined, intent))
            }
          />
      );
    }
    if (tab.kind === "side") {
      return (
        <TabBody>
          {tab.sessionId === null || sessionsQuery.data?.some((session) => session.id === tab.sessionId) ? (
            <div className="flex min-h-0 flex-1">
              <SwarmScope detail={activeSwarmDetail} viewerSessionId={tab.sessionId} onJumpToBoardPost={jumpToSwarmBoardPost}>
              <ChatPanel
                embedded
                composerFocusNonce={sideComposerFocus.sessionId === tab.sessionId ? sideComposerFocus.nonce : 0}
                projectId={projectId}
                projectName={projectLabel(activeProject)}
                mainView="chat"
                onSelectMainView={selectMainView}
                onOpenFile={(path, sessionId, line, exp, ref, intent) =>
                  openFromRightTab(tab, () => openChatFile(path, sessionId, line, exp, ref, intent))
                }
                onOpenRun={(runId, intent, seek) => openFromRightTab(tab, () => openRunLogs(runId, intent, seek))}
                onOpenRunPage={(run, intent) => openFromRightTab(tab, () => openRunPage(run, intent))}
                runExperimentName={runExperimentName}
                chatInfo={chatInfo}
                onOpenMessage={openMessage}
                focusedMessage={focusedMessage}
                onOpenSearchHit={openSearchHit}
                onClearSearch={clearSearch}
                onOpenExperiment={(experimentId, intent) =>
                  openFromRightTab(tab, () => openExperimentNotes(experimentId, intent))
                }
                experimentName={experimentName}
                onOpenPlan={(plan, sessionId, promptId, intent) =>
                  openFromRightTab(tab, () => openPlanTab(plan, sessionId, promptId, intent))
                }
                onOpenSubagent={(sessionId, spawnPartId, label, intent) =>
                  openFromRightTab(tab, () => openSubagentTab(sessionId, spawnPartId, label, intent))
                }
                runtime={runtime}
                activeSessionId={tab.sessionId}
                sideParentSessionId={tab.sessionId === null ? activeSessionId ?? undefined : undefined}
                onOpenSideChat={(parentSessionId, question) => void startSideChat(parentSessionId, question)}
                onLaunchSwarm={launchSwarm}
                onSwarmStarted={openStartedSwarm}
                pendingSwarmSourceSessionId={pendingSwarm?.sourceSessionId ?? null}
                onOpenDelegate={openChat}
                onActiveSessionChange={(sessionId, options) => {
                  if (tab.sessionId === null && sessionId !== null) {
                    const session = queryClient.getQueryData(listChatSessionsQuery(projectId).queryKey)
                      ?.find((row) => row.id === sessionId);
                    if (session?.sideParentSessionId !== activeSessionId) {
                      onActiveSessionChange(sessionId, options);
                      return;
                    }
                    const navigation = navigationRef.current;
                    const { current } = openTabsRef;
                    if (navigation.activeSessionId !== activeSessionId || !current.tabs.includes(tab)) return;

                    const draftKey = rightTabKey(tab);
                    const startedKey = rightTabKey({ kind: "side", sessionId });
                    const { [draftKey]: split, ...splits } = current.splits;
                    setOpenTabs({
                      ...current,
                      tabs: current.tabs.map((item) => item === tab ? { kind: "side", sessionId, mountKey: bodyKey(tab) } : item),
                      history: current.history.map((key) => key === draftKey ? startedKey : key),
                      splits: split ? { ...splits, [startedKey]: split } : splits,
                    });
                    if (navigation.pane?.kind === "side" && navigation.pane.sessionId === null) {
                      navigatePane({ kind: "side", sessionId }, true);
                    }
                    return;
                  }
                  const deleted = !queryClient.getQueryData(listChatSessionsQuery(projectId).queryKey)
                    ?.some((session) => session.id === tab.sessionId);
                  if (sessionId === null && deleted) void closeStripTabs([tab]);
                  else onActiveSessionChange(sessionId, options);
                }}
                preferredAgent={tab.sessionId === null ? sideDraftAgent : uiState.preferredAgent}
                onPreferredAgentChange={persistPreferredAgent}
              />
              </SwarmScope>
            </div>
          ) : (
            <div className="p-6 text-sm text-muted">
              {m.subagent_tab_loading()}
            </div>
          )}
        </TabBody>
      );
    }
    return (
      <SubagentTab
        projectId={projectId}
        key={tab.spawnPartId}
        sessionId={tab.sessionId}
        spawnPartId={tab.spawnPartId}
        expansionState={getSubagentExpansionState(tab)}
        searchQuery={focusedMessage?.spawnPartId === tab.spawnPartId ? focusedMessage.query : undefined}
        searchNonce={focusedMessage?.nonce}
        searchPartId={focusedMessage?.partId}
        onOpenFile={(path, line, exp, ref, intent) =>
          openFromRightTab(tab, () =>
            openChatFile(path, tab.sessionId, line, exp, ref, intent),
          )
        }
        onOpenRun={(runId, intent) =>
          openFromRightTab(tab, () => openRunLogs(runId, intent))
        }
        runExperimentName={runExperimentName}
        onOpenExperiment={(experimentId, intent) =>
          openFromRightTab(tab, () => openExperimentNotes(experimentId, intent))
        }
        experimentName={experimentName}
        onOpenSubagent={(pid, label, intent) =>
          openFromRightTab(tab, () =>
            openSubagentTab(tab.sessionId, pid, label, intent),
          )
        }
      />
    );
  };

  const bodyKey = (tab: StripTab) => typeof tab === "object" && "mountKey" in tab && tab.mountKey ? tab.mountKey : stripTabKey(tab);
  const panelBodies = stripTabs.map((tab): PanelBody => {
    const tabKey = stripTabKey(tab);
    const active = tabKey === activeTabKey;
    return {
      key: bodyKey(tab),
      tabKey,
      keep: tab === "terminal",
      labelledBy: tabId(tabKey),
      content: <CurrentTabContext value={active}>{renderBody(tab, active)}</CurrentTabContext>,
    };
  }).sort((a, b) => a.key < b.key ? -1 : 1);
  const panelControls = (
    <div className="panel-controls inline-flex items-center gap-0.5 ps-1.5 pe-0.5 mac-titlebar:pe-1">
      <Tooltip interactive content={panelMax ? m.app_restore_panel() : m.app_expand_panel()}>
        <IconButton
          size="small"
          className="rounded-md"
          aria-label={panelMax ? m.app_restore_panel() : m.app_expand_panel()}
          onClick={() => setPanelMax((m) => !m)}
        >
          {panelMax ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
        </IconButton>
      </Tooltip>
      <Tooltip interactive content={m.app_close_panel()}>
        <IconButton
          size="small"
          className="rounded-md"
          aria-label={m.app_close_panel()}
          onClick={() => {
            hidePanel();
            setPanelMax(false);
          }}
        >
          <X size={14} />
        </IconButton>
      </Tooltip>
    </div>
  );

  return (
    <div className="app-pane relative flex flex-col h-full">
      {workspaceError && <div role="alert" className="flex items-center gap-2 px-4 mac-titlebar:ps-titlebar-sidebar-controls mac-titlebar:min-h-titlebar win-titlebar:pe-win-controls py-2 text-subtext"><span>{workspaceError}</span><Button onClick={retryWorkspace}>{m.app_retry()}</Button></div>}
      <div ref={bodyRef} className={`workspace-body relative flex flex-1 min-h-0 ${stackPanel ? "flex-col [&>.chat-pane]:overflow-y-auto [&_.chat-empty]:min-h-0 [&_.chat-empty]:overflow-y-auto [&_.chat-empty]:justify-start [&_.chat-empty]:p-0" : ""} ${showWorkspaceTools ? "has-workspace-tools" : ""}`}>
        {projectId && (
          <SwarmScope detail={activeSwarmDetail} viewerSessionId={chatSessionId} onJumpToBoardPost={jumpToSwarmBoardPost}>
          <ChatPanel
            find={mainFind}
            headerTools={showWorkspaceTools && !panelCoversChat && (
              <WorkspaceTools placement="corner" showAddMenu={!panelOpen && !mobile} {...workspaceToolProps} />
            )}
            projectId={projectId}
            projectName={projectLabel(activeProject)}
            contentLoading={conversationLoading || swarmRouteLoading}
            contentError={conversationError || null}
            onRetryContent={retryConversation}
            contentInert={mobile && panelOpen && mainView === "chat"}
            onImportProject={openNewProject}
            mainView={mainView}
            onSelectMainView={selectMainView}
            onOpenFile={openChatFile}
            onOpenRun={openRunLogs}
            onOpenRunPage={openRunPage}
            runExperimentName={runExperimentName}
            chatInfo={chatInfo}
            onOpenMessage={openMessage}
            focusedMessage={focusedMessage}
            onOpenSearchHit={openSearchHit}
            onClearSearch={clearSearch}
            onOpenExperiment={openExperimentNotes}
            experimentName={experimentName}
            onOpenPlan={openPlanTab}
            onOpenSubagent={openSubagentTab}
            onOpenSideChat={(parentSessionId, question) => void startSideChat(parentSessionId, question)}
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
                onToggleQuestions={() => {
                  const swarmId = shownSwarm.detail.swarm.id;
                  setSwarmQuestionsState((prev) =>
                    prev && prev.swarmId === swarmId
                      ? { ...prev, hidden: !prev.hidden }
                      : { swarmId, hidden: true, focusId: null, focusNonce: 0 },
                  );
                }}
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
              onHide: () => {
                const swarmId = shownSwarm.detail.swarm.id;
                setSwarmQuestionsState((prev) =>
                  prev && prev.swarmId === swarmId
                    ? { ...prev, hidden: true }
                    : { swarmId, hidden: true, focusId: null, focusNonce: 0 },
                );
              },
              onInspectMember: openSwarmMember,
            } : null}
            composerLeading={activeSwarmDetail && <DirectorCheckinBar key={activeSwarmDetail.swarm.id} detail={activeSwarmDetail} />}
            onOpenDelegate={openChat}
            onRunSetup={runtime.kind === "ssh" ? undefined : runSetup}
            composerFocusNonce={composerFocusNonce}
            runtime={runtime}
            activeSessionId={chatSessionId}
            onActiveSessionChange={onActiveSessionChange}
            preferredAgent={projectSettingsQuery.isSuccess ? projectSettings?.agent ?? uiState.preferredAgent : null}
            onPreferredAgentChange={persistPreferredAgent}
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
          </SwarmScope>
        )}
        {showWorkspaceTools && mobile && (
          <WorkspaceTools placement="mobile" {...workspaceToolProps} />
        )}
        {mainView === "chat" && panelOpen && (
          <aside
            className={`right-pane relative shrink-0 min-w-0 flex flex-col bg-background [&.max]:fixed [&.max]:inset-0 [&.max]:z-40 [&.max]:border-s-0 overflow-hidden ${stackPanel ? "border-t border-t-border" : "border-s border-s-border"} ${panelMax ? "max" : ""}`}
            style={mobile || panelMax ? undefined : stackPanel ? { width: "100%", height: "50%" } : { width: visiblePanelWidth }}
            data-onboarding="experiments"
          >
            {!stackPanel && <div
              className={`panel-resizer absolute start-0 top-0 bottom-0 w-1.5 z-30 [&:hover]:bg-resizer-hover [&:active]:bg-resizer-hover ${panelMax ? "cursor-e-resize" : "cursor-col-resize"}`}
              title={panelMax ? m.app_drag_to_restore_panel() : m.app_drag_to_resize_panel()}
              onPointerDown={resizePanel}
            />}
            <PanelSplits
              layout={workspaceReady ? chatKey : null}
              tree={splitTree}
              splits={splitIds(splitTree).map((id) => {
                const shown = shownKeys.get(id) ?? (id === currentSplit ? activeTabKey : undefined);
                return {
                  id,
                  tabs: tabsOf(id).map(stripTabKey),
                  shown,
                  beneath: shownIn(openTabs, id, stripKeys.filter((key) => key !== shown)),
                  tools: showWorkspaceTools && <WorkspaceTools placement={panelCoversChat && id === splitIds(splitTree)[0] ? "max" : "tabs"} current={id === currentSplit} {...workspaceToolProps} />,
                };
              })}
              bodies={panelBodies.length ? panelBodies : [{ key: "loading", tabKey: activeTabKey, content: spinner }]}
              renderTab={renderTab}
              controls={panelControls}
              current={currentSplit}
              currentTab={activeTabKey}
              canSplit={!mobile}
              headerClassName={panelMax ? "mac-titlebar:ps-titlebar-controls" : undefined}
              onFocusSplit={focusSplit}
              onResize={(next) => setOpenTabs({ ...openTabsRef.current, splitTree: next })}
              onDock={dockPanelTab}
            />
          </aside>
        )}
      </div>
      <EscapeScope enabled={scopeMenuOpen} onEscape={() => { setScopeMenuOpen(false); scopeTriggerRef.current?.focus(); }} />
    </div>
  );
}

function FileClosableTab({
  bufferSession,
  ...props
}: Omit<ComponentProps<typeof ClosableTab>, "dirty"> & {
  bufferSession: FileBufferSession;
}) {
  useSyncExternalStore(bufferSession.subscribe, bufferSession.getRevision);
  const snapshot = bufferSession.getSnapshot();
  const dirty = snapshot !== null && isDirtyFileBuffer(snapshot);
  return <ClosableTab {...props} dirty={dirty} />;
}
