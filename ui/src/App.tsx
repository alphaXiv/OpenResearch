import {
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
import { navigateKeyboardList } from "./keyboardNavigation";
import { chatSearchRanges } from "./chatSearch";

import { useQuery } from "@tanstack/react-query";
import { mutCancelRun, mutDeleteExperiment, mutSetExperimentArchived } from "./queries/projects";
import { mutUpdateUiState } from "./queries/settings";
import { mutDeleteChatSession, mutPatchChatSession } from "./queries/chat";
import type { Viewport } from "@xyflow/react";

import { useBlocker, useRouter, useRouterState } from "@tanstack/react-router";
import {
  getTaskWorkspace,
  parseDestination,
  parsePane,
  safeLocation,
  taskLocation,
  type Pane,
  type TaskWorkspace,
} from "./workspaceState";

import { PANEL_MIN_WIDTH, RAIL_DEFAULT_WIDTH, clampRailWidth, initialPanelWidth, panelMaxWidth, railWidthBesidePanel, sideChatPanelWidth, sidebarFitsWithPanel } from "./panelLayout";
import {
  type ExpViewDef,
  sameExpTab,
  type FileViewDef,
  sameFileTab,
  fileTabKey,
  fileScrollKey,
  persistentFileTab,
  persistentRightTab,
  type PlanViewDef,
  type SubagentViewDef,
  type SideChatViewDef,
  type CodeTabDef,
  sameCodeTab,
  type RightTab,
  type ContentTab,
  rightTabKey,
  withoutTab,
  isPresent,
  type RightPaneSessionState,
  initialRightPaneSessionState,
  tabPane,
  paneTab,
  defaultTaskWorkspace,
} from "./workspaceTabs";
import { artifactOwners, chatArtifacts, chatEvidence, chatFamily, mainChatId } from "./workspaceEvidence";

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
  DEMO_MAIN_SESSION_ID,
  DEMO_OVERVIEW_ARTIFACT,
  isDemoProjectId,
  type FirstAction,
  type AgentSelection,
  type Project,
  type RuntimeInfo,
  type Run,
  type ChatMessage,
  type ChatSearchHit,
  type SwarmDetail,
} from "./api";
import { WorkspaceTools } from "./components/WorkspaceTools";
import { ProjectTerminal } from "./components/ProjectTerminal";
import { SettingsCommandTerminal } from "./components/SshConnectTerminal";
import { isWindowsDrivePath } from "./markdownTarget";
import { projectLabel } from "./components/NoProject";
import { ChatPanel, findPartById, spawnRowTitle, type FocusedMessage } from "./components/ChatPanel";
import { OptionPicker, usePopover } from "./components/ModelPicker";
import { SubagentTab } from "./components/SubagentTab";
import { CodeTab, type CodeView } from "./components/CodeTab";
import { WorktreeTab, type WorktreeView } from "./components/WorktreeTab";
import { ArtifactsTab, findArtifactEntry } from "./components/ArtifactsTab";
import { ClosableTab } from "./components/ClosableTab";
import { TabStrip } from "./components/TabStrip";
import type { LogSeek } from "./logWindow";
import { DetailDrawer, type ExperimentView } from "./components/DetailDrawer";
import { FileViewer, type FileScrollPosition } from "./components/FileViewer";
import { confirmFileDiscard, FileBufferSession } from "./fileSync";
import { RailHeader, SidebarToggle } from "./components/Header";
import { UpdateBanner, useUpdateStatus } from "./components/UpdateBanner";
import { DirectorCheckinBar } from "./components/swarm/DirectorCheckinBar";
import type { SwarmLaunchRequest } from "./components/swarm/SwarmProposalDock";
import { SwarmBoardView } from "./components/swarm/SwarmBoardView";
import { SwarmDock } from "./components/swarm/SwarmDock";
import { SwarmIcon } from "./components/swarm/SwarmIcon";
import { DesktopAppBanner } from "./components/DesktopAppBanner";
import { AnnouncementBanner } from "./components/AnnouncementBanner";
import { OfflineBanner } from "./components/OfflineBanner";
import { NewProjectDialog } from "./components/ProjectsHome";
import { ExperimentsTable } from "./components/ExperimentsTable";
import { archiveActionsByExperiment } from "./components/ArchiveMenu";
import type { HistoryOrder } from "./components/ExperimentLineage";
import { ChatImageScope, Md } from "./components/Md";
import { SettingsView, type SettingsTab } from "./components/SettingsPage";
import { DemoWelcomeModal } from "./components/Tour";
import { TreeView } from "./components/TreeView";

import { closeTab, openTab, type TabOpenIntent } from "./tabPreview";
import { useHotkey, useHotkeys } from "@tanstack/react-hotkeys";
import { commandRegion, subscribeCommandRegion } from "./keyboardRegion";
import { appHotkeys, tabJumpHotkeys } from "./hotkeys";
import { Button, IconButton, MenuItem, SEGMENTED_CLASS_NAME, showAlert, Spinner, Tooltip } from "./components/ui";
import { TabBody } from "./components/layout/TabBody";
import { WorkspaceConnection } from "./components/WorkspaceConnection";
import { useMachines } from "./machineSelection";
import { delegateModelLabel } from "./delegates";
import { useModelName } from "./components/pickerAgents";
import type { ChatSession, SwarmMember } from "./api";
import { AgentShapeMark } from "./components/swarm/AgentShapeMark";
import {
  SwarmBoardContext,
  findSwarmPostInTranscript,
  type SwarmBoardContextValue,
  type SwarmPostJumpTarget,
} from "./components/swarm/SwarmBoardContext";
import { SwarmMentions } from "./components/swarm/MentionChip";
import { asAgentShape, memberToneClasses } from "./components/swarm/swarmConfig";

type SwarmTab = { key: string; swarmId: string; member: SwarmMember | null };
const SWARM_BOARD_TAB = "swarm:board";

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

type ExperimentsView = "tree" | "table";

const WORKSPACE_CARD_MIN_WIDTH = 1420;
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

export default function App({ runtime, projectId: routeProjectId }: { runtime: RuntimeInfo; projectId: string }) {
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
  const { globalWorkspaceWriter, getRememberedGlobalWorkspace } = useWorkspace().persistence;
  const { onChatEvent } = useWorkspace().events;
  const machines = useMachines();

  const router = useRouter();
  const location = useRouterState({
    select: (state) => (state.matches.some((match) => match.status === "pending")
      ? state.location
      : (state.resolvedLocation ?? state.location)),
  });
  const destination = parseDestination(location.pathname);
  const projectId = destination?.projectId ?? routeProjectId;
  const pane = useMemo(() => parsePane(location.search.pane), [location.search.pane]);
  const mainView = destination?.kind === "skills" ? "agents" : destination?.kind === "settings" ? destination.section ?? "settings" : "chat";
  const rememberedSessionRef = useRef<string | null>(null);
  const rememberedProjectRef = useRef(projectId);
  if (rememberedProjectRef.current !== projectId) {
    rememberedProjectRef.current = projectId;
    rememberedSessionRef.current = null;
  }
  const activeSessionId = destination?.kind === "task" ? destination.sessionId ?? null : rememberedSessionRef.current;
  if (destination?.kind === "task") rememberedSessionRef.current = activeSessionId;
  const sessionsQuery = useQuery(listChatSessionsQuery(projectId));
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
  const [activeSwarmTabKey, setActiveSwarmTabKey] = useState<string | null>(null);
  const [swarmQuestionsState, setSwarmQuestionsState] = useState<{ swarmId: string; hidden: boolean; focusId: string | null; focusNonce: number } | null>(null);
  const shownSwarmId = shownSwarm?.detail.swarm.id ?? null;
  const swarmQuestionsHidden = swarmQuestionsState !== null && swarmQuestionsState.swarmId === shownSwarmId && swarmQuestionsState.hidden;
  const focusedSwarmQuestionId = swarmQuestionsState?.swarmId === shownSwarmId ? swarmQuestionsState.focusId : null;
  const focusedSwarmQuestionNonce = swarmQuestionsState?.swarmId === shownSwarmId ? swarmQuestionsState.focusNonce : 0;
  const shownSwarmTabs = swarmTabs.filter((tab) => tab.swarmId === shownSwarm?.detail.swarm.id);
  const activeSwarmTab = shownSwarmTabs.find((tab) => tab.key === activeSwarmTabKey) ?? null;
  const panelOpen = pane !== undefined || activeSwarmTab !== null;
  const selectedRunId = pane?.kind === "experiment" ? pane.runId ?? null : null;
  const [consumedLine, setConsumedLine] = useState<number | null>(null);
  const [lineJump, setLineJump] = useState(0);
  const paneKey = JSON.stringify(pane ?? null);
  const visitKey = `${location.href}\n${paneKey}\n${lineJump}`;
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
  const sessions = useMemo(() => sessionsQuery.data?.map((session) => session.id) ?? null, [sessionsQuery.data]);
  const sessionsById = useMemo(() => new Map(sessionsQuery.data?.map((session) => [session.id, session])), [sessionsQuery.data]);
  const taskChatIds = useMemo(() => chatFamily(sessionsById, activeSessionId, routeSwarm), [sessionsById, activeSessionId, routeSwarm]);
  const restoredFilesRef = useRef(new Set<string>());
  const intentionalFilesRef = useRef(new Set<string>());
  const sourceModesRef = useRef<Record<string, boolean>>({});
  const [metadataRevision, setMetadataRevision] = useState(0);
  const navigationRef = useRef({ projectId, activeSessionId, pane, isTask: destination?.kind === "task" });
  navigationRef.current = { projectId, activeSessionId, pane, isTask: destination?.kind === "task" };
  const navigatePane = useCallback((next: Pane | undefined, replace = false) => {
    const { current } = navigationRef;
    if (current.projectId) void router.navigate({ href: taskLocation(current.projectId, current.activeSessionId, next), replace });
  }, [router]);
  const setRightTab = useCallback((tab: RightTab) => {
    const next = tabPane(tab);
    navigatePane(next.kind === "file" ? { ...next, line: undefined } : next);
  }, [navigatePane]);
  const closePanel = useCallback(() => navigatePane(undefined), [navigatePane]);
  const setSelectedRunId = useCallback((runId: string | null) => {
    if (pane?.kind === "experiment") navigatePane({ ...pane, runId: runId ?? undefined });
  }, [pane, navigatePane]);
  const setProjectId = useCallback((id: string | null) => {
    void router.navigate({ href: id ? `/projects/${encodeURIComponent(id)}` : "/projects" });
  }, [router]);

  const locale = useLocale();
  const { status: updateStatus } = useUpdateStatus(runtime.kind === "local");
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

  const [view, setView] = useState<ExperimentsView>("table");
  const [showTableLineage, setShowTableLineage] = useState(false);
  const [tableOrder, setTableOrder] = useState<HistoryOrder>("lineage");
  const [showArchivedExperiments, setShowArchivedExperiments] = useState(false);
  const [scope, setScope] = useState<"agent" | "project">("agent");
  const scopeTriggerRef = useRef<HTMLButtonElement>(null);
  const { open: scopeMenuOpen, setOpen: setScopeMenuOpen, ref: scopeMenuRef } =
    usePopover(scopeTriggerRef);
  const [demoOverviewLeading, setDemoOverviewLeading] = useState(false);
  const effectiveScope = activeSessionId ? scope : "project";
  const taskEvidence = useMemo(() => chatEvidence(experiments, runs, taskChatIds), [experiments, runs, taskChatIds]);
  const scopedExperiments = effectiveScope === "agent" ? taskEvidence.experiments : experiments;
  const scopedRuns = effectiveScope === "agent" ? taskEvidence.runs : runs;
  const taskExperimentIds = useMemo(() => new Set(taskEvidence.experiments.map((exp) => exp.id)), [taskEvidence]);
  const taskRunIds = useMemo(() => new Set(taskEvidence.runs.map((run) => run.id)), [taskEvidence]);
  const artifactOwnerByPath = useMemo(() => artifactOwners(artifacts, runs), [artifacts, runs]);
  const scopedArtifacts = useMemo(
    () => artifacts && effectiveScope === "agent" ? chatArtifacts(artifacts, artifactOwnerByPath, taskChatIds) : artifacts,
    [artifacts, artifactOwnerByPath, taskChatIds, effectiveScope],
  );
  const canShowRightTab = useCallback((tab: RightTab) => {
    if (typeof tab === "string") return true;
    if ("kind" in tab) return tab.sessionId === null ? activeSessionId !== null : taskChatIds.has(tab.sessionId);
    if (effectiveScope === "project") return true;
    if ("code" in tab) return taskExperimentIds.has(tab.experimentId);
    if ("id" in tab) return taskExperimentIds.has(tab.id) && (!tab.runId || taskRunIds.has(tab.runId));
    const owner = tab.source === "artifacts" ? artifactOwnerByPath.get(tab.path) : tab.sessionId;
    return owner ? taskChatIds.has(owner) : tab.source !== "artifacts";
  }, [activeSessionId, taskChatIds, effectiveScope, taskExperimentIds, taskRunIds, artifactOwnerByPath]);
  const tabScopeRef = useRef({ canShowRightTab, artifactOwnerByPath, sessionsById });
  tabScopeRef.current = { canShowRightTab, artifactOwnerByPath, sessionsById };
  const redirectTabOpen = useCallback((tab: ContentTab) => {
    const { canShowRightTab, artifactOwnerByPath, sessionsById } = tabScopeRef.current;
    if (canShowRightTab(tab)) return false;
    const { projectId, activeSessionId } = navigationRef.current;
    const owner = "kind" in tab ? tab.sessionId
      : "path" in tab ? (tab.source === "artifacts" ? artifactOwnerByPath.get(tab.path) : tab.sessionId)
      : "code" in tab ? experimentsRef.current.find((exp) => exp.id === tab.experimentId)?.chatSessionId
      : tab.runId ? runsRef.current.find((run) => run.id === tab.runId)?.chatSessionId
      : experimentsRef.current.find((exp) => exp.id === tab.id)?.chatSessionId;
    const root = owner && mainChatId(sessionsById, owner);
    if (root && root !== activeSessionId) {
      void router.navigate({ href: taskLocation(projectId, root, tabPane(tab)) });
      return true;
    }
    if ("kind" in tab) return true;
    setScope("project");
    return false;
  }, [router]);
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
  const restoreArchivedRegion = useCallback((id: string) => {
    archiveExperiment(id, effectiveScope === "agent" ? "taskRegion" : "region", false);
  }, [archiveExperiment, effectiveScope]);
  const [tabHistory, setTabHistory] = useState<RightTab[]>([]);
  const [logSeek, setLogSeek] = useState<(LogSeek & { runId: string; visit: number }) | null>(null);
  const openLogSeek = logSeek?.visit === paneVisit.current.value ? logSeek : null;
  const takeLogSeek = useCallback((taken: LogSeek) => setLogSeek((current) => current === taken ? null : current), []);
  const [experimentsTabOpen, setExperimentsTabOpen] = useState(false);
  const [filesTabOpen, setFilesTabOpen] = useState(false);
  const [artifactsTabOpen, setArtifactsTabOpen] = useState(false);
  const [terminalTabOpen, setTerminalTabOpen] = useState(false);
  const [terminalId, setTerminalId] = useState<string | null>(null);
  const [terminalStartedFor, setTerminalStartedFor] = useState<string | null>(null);
  const [setupRun, setSetupRun] = useState<{ command: string; path: string; attempt: number } | null>(null);
  const [expTabs, setExpTabs] = useState<ExpViewDef[]>([]);
  const [fileTabs, setFileTabs] = useState<FileViewDef[]>([]);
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
  const [planTabs, setPlanTabs] = useState<PlanViewDef[]>([]);
  const [subagentTabs, setSubagentTabs] = useState<SubagentViewDef[]>([]);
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
  const [sideTabs, setSideTabs] = useState<SideChatViewDef[]>([]);
  const [codeTabs, setCodeTabs] = useState<CodeTabDef[]>([]);
  const [contentTabOrder, setContentTabOrderState] = useState<string[]>([]);
  const [previewTab, setPreviewTabState] = useState<RightTab | null>(null);
  const [filesView, setFilesView] = useState<WorktreeView>("files");
  const [filesToggled, setFilesToggled] = useState<ReadonlySet<string>>(new Set());
  const [panelMax, setPanelMax] = useState(false);
  const [treeViewport, setTreeViewport] = useState<Viewport | null>(null);
  const [panelWidth, setPanelWidth] = useState(initialPanelWidth);
  const [railWidth, setRailWidth] = useState(RAIL_DEFAULT_WIDTH);
  const [windowWidth, setWindowWidth] = useState(() => window.innerWidth);
  const workspaceWide = windowWidth >= WORKSPACE_CARD_MIN_WIDTH;
  const workspaceCardVisible = mainView === "chat" && !panelOpen && workspaceWide;
  const [railOpen, setRailOpen] = useState(true);
  const mainFind = useState<number | null>(null);
  const [mobileRailOpen, setMobileRailOpen] = useState(false);
  const mobile = windowWidth < 768;
  useEffect(() => { setMobileRailOpen(false); }, [mobile, location.href]);
  const [preferencesLoaded, setPreferencesLoaded] = useState(false);
  const railTemporarilyHidden = mainView === "chat" && panelOpen && !sidebarFitsWithPanel(windowWidth, railWidth);
  const railVisible = mobile ? mobileRailOpen : railOpen && !railTemporarilyHidden;
  const stackPanel = !mobile && mainView === "chat" && panelOpen && windowWidth < PANEL_MIN_WIDTH * 2;
  const visiblePanelWidth = Math.min(panelWidth, panelMaxWidth(windowWidth, railVisible ? railWidth : 0));
  const bodyRef = useRef<HTMLDivElement>(null);
  const pendingTabFocus = useRef<string | null>(null);
  const pendingViewFocus = useRef<SettingsTab | null>(null);
  useLayoutEffect(() => {
    if (pendingTabFocus.current && panelOpen && mainView === "chat" && pendingTabFocus.current === rightTabKey(rightTab)) {
      const content = bodyRef.current?.querySelector<HTMLElement>(".right-pane [data-workspace-content]");
      if (content) {
        if (!document.activeElement?.closest("[role=search]")) content.focus();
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
  const focusAfterRailChange = useRef<"rail" | "show" | Element | null>(null);
  const lastFocused = useRef<Element | null>(null);
  useEffect(() => {
    const rememberFocus = (event: FocusEvent) => { lastFocused.current = event.target instanceof Element ? event.target : null; };
    document.addEventListener("focusin", rememberFocus);
    return () => document.removeEventListener("focusin", rememberFocus);
  }, []);
  useLayoutEffect(() => {
    if (!railVisible && lastFocused.current?.closest(".session-rail") && !lastFocused.current.isConnected
      && document.activeElement === document.body) focusAfterRailChange.current = "show";
    const pendingFocus = focusAfterRailChange.current;
    if (pendingFocus && pendingFocus !== "show" && railVisible) {
      if (pendingFocus === "rail" || (document.activeElement === document.body && pendingFocus === lastFocused.current && !pendingFocus.isConnected)) {
        const buttons = bodyRef.current?.querySelectorAll<HTMLElement>(".session-rail button, .session-rail a");
        [...(buttons ?? [])].find((button) => button.getClientRects().length > 0
          && getComputedStyle(button).visibility !== "hidden")?.focus();
      }
      focusAfterRailChange.current = null;
    } else if (focusAfterRailChange.current === "show" && !railVisible) {
      const buttons = bodyRef.current?.parentElement?.querySelectorAll<HTMLElement>("button[aria-label]");
      [...(buttons ?? [])].find((button) => button.getAttribute("aria-label") === m.chat_panel_show_sidebar()
        && button.getClientRects().length > 0 && getComputedStyle(button).visibility !== "hidden")?.focus();
      focusAfterRailChange.current = null;
    }
  }, [railVisible]);
  const currentRightPaneStateRef = useRef<RightPaneSessionState>(initialRightPaneSessionState());
  const activeSessionIdRef = useRef<string | null>(activeSessionId);
  activeSessionIdRef.current = activeSessionId;
  const tabHistoryRef = useRef(tabHistory);
  tabHistoryRef.current = tabHistory;
  const contentTabOrderRef = useRef(contentTabOrder);
  contentTabOrderRef.current = contentTabOrder;
  const previewTabRef = useRef<RightTab | null>(null);

  const setContentTabOrder = useCallback((order: readonly string[]) => {
    const next = [...order];
    contentTabOrderRef.current = next;
    setContentTabOrderState(next);
  }, []);

  const setPreviewTab = useCallback((tab: RightTab | null) => {
    previewTabRef.current = tab;
    setPreviewTabState(tab);
  }, []);

  const retireRightTab = useCallback((tab: ContentTab) => {
    const key = rightTabKey(tab);
    if (typeof tab === "object" && "spawnPartId" in tab) subagentExpansions.current.delete(`${tab.sessionId}:${tab.spawnPartId}`);
    setExpTabs((prev) => withoutTab(prev, key));
    setFileTabs((prev) => withoutTab(prev, key));
    setPlanTabs((prev) => withoutTab(prev, key));
    setSubagentTabs((prev) => withoutTab(prev, key));
    setCodeTabs((prev) => withoutTab(prev, key));
    const project = projectIdRef.current;
    if (project && "path" in tab) {
      const fileKey = fileScrollKey(project, activeSessionIdRef.current, tab);
      fileScrollPositionsRef.current.delete(fileKey);
      fileBuffersRef.current.delete(fileKey);
      intentionalFilesRef.current.delete(fileKey);
      restoredFilesRef.current.delete(fileKey);
    }
    const next = tabHistoryRef.current.filter((item) => rightTabKey(item) !== key);
    tabHistoryRef.current = next;
    setTabHistory(next);
  }, []);

  const selectRightTab = useCallback((tab: RightTab) => {
    setActiveSwarmTabKey(null);
    const key = rightTabKey(tab);
    const next = [
      ...tabHistoryRef.current.filter((item) => rightTabKey(item) !== key),
      persistentRightTab(tab),
    ];
    tabHistoryRef.current = next;
    setTabHistory(next);
    setRightTab(tab);
  }, [setRightTab]);

  const openRightTab = useCallback((tab: ContentTab, intent: TabOpenIntent, runId?: string, focus = true) => {
    setActiveSwarmTabKey(null);
    const key = rightTabKey(tab);
    setLogSeek(null);
    if (focus) {
      pendingViewFocus.current = null;
      pendingTabFocus.current = key;
    }
    const outgoing = previewTabRef.current;
    const transition = openTab(
      {
        order: contentTabOrderRef.current,
        previewKey: outgoing ? rightTabKey(outgoing) : null,
      },
      key,
      intent,
    );
    if (
      transition.replacedKey &&
      outgoing &&
      typeof outgoing !== "string" &&
      rightTabKey(outgoing) === transition.replacedKey
    ) {
      retireRightTab(outgoing);
    }
    setContentTabOrder(transition.order);
    if (transition.previewKey === null) setPreviewTab(null);
    else if (transition.previewKey === key) setPreviewTab(persistentRightTab(tab));

    const next = [
      ...tabHistoryRef.current.filter((item) => rightTabKey(item) !== key),
      persistentRightTab(tab),
    ];
    tabHistoryRef.current = next;
    setTabHistory(next);
    navigatePane(tabPane(tab, runId));
  }, [retireRightTab, setContentTabOrder, setPreviewTab, navigatePane]);

  const promoteRightTab = useCallback((tab: RightTab) => {
    const { current } = previewTabRef;
    if (current && rightTabKey(current) === rightTabKey(tab)) setPreviewTab(null);
  }, [setPreviewTab]);

  useHotkey(
    appHotkeys["tab.keepOpen"],
    () => {
      if (previewTab) promoteRightTab(previewTab);
    },
    { enabled: previewTab !== null && rightTabKey(previewTab) === rightTabKey(rightTab), ignoreInputs: true },
  );

  const forgetRightTab = useCallback((tab: RightTab, selectFallback: boolean) => {
    const key = rightTabKey(tab);
    if (typeof tab === "object" && "spawnPartId" in tab) subagentExpansions.current.delete(`${tab.sessionId}:${tab.spawnPartId}`);
    const preview = previewTabRef.current;
    if (preview && rightTabKey(preview) === key) setPreviewTab(null);
    const contentState = closeTab(
      {
        order: contentTabOrderRef.current,
        previewKey: preview ? rightTabKey(preview) : null,
      },
      key,
      tabHistoryRef.current.map(rightTabKey),
    );
    setContentTabOrder(contentState.order);
    const next = tabHistoryRef.current.filter((item) => rightTabKey(item) !== key);
    tabHistoryRef.current = next;
    setTabHistory(next);
    if (!selectFallback) return;
    const { canShowRightTab } = tabScopeRef.current;
    const fallback = contentState.fallbackKey
      ? next.find((item) => rightTabKey(item) === contentState.fallbackKey && canShowRightTab(item))
        ?? next.slice().reverse().find(canShowRightTab)
      : undefined;
    const focusWasInPanel = document.activeElement?.closest(".right-pane");
    if (fallback) {
      if (focusWasInPanel) pendingTabFocus.current = rightTabKey(fallback);
      setRightTab(fallback);
    } else {
      if (focusWasInPanel) bodyRef.current?.querySelector<HTMLElement>(".chat-pane .composer-input .cm-content")?.focus();
      closePanel();
      setPanelMax(false);
    }
  }, [setContentTabOrder, setPreviewTab, setRightTab, closePanel]);

  const rightPaneState = useMemo<RightPaneSessionState>(() => ({
    rightTab: persistentRightTab(rightTab),
    tabHistory,
    experimentsTabOpen,
    filesTabOpen,
    artifactsTabOpen,
    terminalTabOpen,
    terminalId,
    expTabs,
    fileTabs,
    planTabs,
    subagentTabs,
    sideTabs,
    codeTabs,
    contentTabOrder,
    previewTab,
    filesView,
    filesToggled,
    selectedRunId,
    scope,
    panelOpen,
    panelMax,
    treeViewport,
  }), [rightTab, tabHistory, experimentsTabOpen, filesTabOpen, artifactsTabOpen, terminalTabOpen, terminalId, expTabs, fileTabs, planTabs, subagentTabs, sideTabs, codeTabs, contentTabOrder, previewTab, filesView, filesToggled, selectedRunId, scope, panelOpen, panelMax, treeViewport]);
  currentRightPaneStateRef.current = rightPaneState;
  const getFileScroll = useCallback(() => Object.fromEntries(fileScrollPositionsRef.current), []);
  const scrollSaveTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const recordScroll = useCallback(() => {
    clearTimeout(scrollSaveTimer.current);
    scrollSaveTimer.current = setTimeout(() => setMetadataRevision((value) => value + 1), 200);
  }, []);
  useEffect(() => () => clearTimeout(scrollSaveTimer.current), []);
  const applyWorkspace = useCallback((state: RightPaneSessionState, saved: TaskWorkspace | undefined, restored: boolean) => {
    setTabHistory(state.tabHistory);
    tabHistoryRef.current = state.tabHistory;
    setExperimentsTabOpen(state.experimentsTabOpen);
    setFilesTabOpen(state.filesTabOpen);
    setArtifactsTabOpen(state.artifactsTabOpen);
    setTerminalTabOpen(state.terminalTabOpen);
    setTerminalId(state.terminalId);
    setExpTabs(state.expTabs);
    setFileTabs(state.fileTabs);
    setPlanTabs((current) => current === state.planTabs ? current : state.planTabs.map((tab) => ({ ...tab, plan: current.find((item) => item.sessionId === tab.sessionId && item.promptId === tab.promptId)?.plan ?? "" })));
    setSubagentTabs(state.subagentTabs);
    setSideTabs(state.sideTabs);
    setCodeTabs(state.codeTabs);
    setContentTabOrder(state.contentTabOrder);
    setPreviewTab(state.previewTab);
    setFilesView(state.filesView);
    setFilesToggled(state.filesToggled);
    const { activeSessionId: taskId, projectId: taskProject } = navigationRef.current;
    setScope(restored && taskId && !isDemoProjectId(taskProject) ? "agent" : state.scope);
    setPanelMax(state.panelMax);
    setTreeViewport(state.treeViewport);
    setDemoOverviewLeading(navigationRef.current.activeSessionId === DEMO_MAIN_SESSION_ID && state.fileTabs.some((tab) => sameFileTab(tab, { path: DEMO_OVERVIEW_ARTIFACT, source: "artifacts" })));
    if (restored) {
      setScopeMenuOpen(false);
      for (const [key, position] of Object.entries(saved?.scroll ?? {})) fileScrollPositionsRef.current.set(key, position);
      Object.assign(sourceModesRef.current, saved?.sourceModes);
    }
    const { current } = navigationRef;
    if (current.projectId) for (const tab of state.fileTabs) {
      const key = fileScrollKey(current.projectId, current.activeSessionId, tab);
      if (!intentionalFilesRef.current.has(key)) restoredFilesRef.current.add(key);
    }
  }, [setContentTabOrder, setPreviewTab, setScopeMenuOpen]);
  const { ready: workspaceReady, loaded: workspaceLoaded, error: workspaceError, retry: retryWorkspace, capture: captureWorkspace, workspace: workspaceRef } = useProjectWorkspace({
    projectId: uiState && sessions !== null && (destination?.kind !== "task" || !activeSessionId || sessions.includes(activeSessionId)) ? projectId : null, taskKey: activeSessionId ?? "new", location: location.href, pane,
    isTask: destination?.kind === "task", firstDemoOpen: uiState?.tourCompleted === false, state: rightPaneState,
    apply: applyWorkspace, getScroll: getFileScroll,
    sourceModes: sourceModesRef.current, revision: metadataRevision,
  });
  const selectMainView = useCallback((view: "chat" | SettingsTab) => {
    if (!projectId) return;
    if (view === "chat") {
      const id = rememberedSessionRef.current;
      void router.navigate({ href: taskLocation(projectId, id, getTaskWorkspace(workspaceRef.current, id ?? "new")?.active) });
    } else void router.navigate({ href: `/projects/${encodeURIComponent(projectId)}/settings/${view}` });
  }, [router, projectId, workspaceRef]);
  const rightTabInScope = canShowRightTab(rightTab);
  const rightTabScopeReady = effectiveScope === "project" || (
    pane?.kind === "experiment" || pane?.kind === "code" ? experimentDataReady && runDataReady
      : pane?.kind === "file" && pane.source === "artifacts" ? artifacts !== null && runDataReady
      : true
  );
  useEffect(() => {
    if (!workspaceReady || sessions === null || (activeSessionId && !sessionsById.has(activeSessionId))) return;
    const mainId = destination?.kind === "task" && activeSessionId && !swarmRouteLoading && !routeSwarm
      ? mainChatId(sessionsById, activeSessionId)
      : null;
    if (mainId && mainId !== activeSessionId) {
      void router.navigate({ href: taskLocation(projectId, mainId, { kind: "side", sessionId: activeSessionId }), replace: true });
      return;
    }
    if (!pane || !rightTabScopeReady || rightTabInScope) return;
    const fallback = tabHistoryRef.current.slice().reverse().find(canShowRightTab);
    navigatePane(fallback ? tabPane(fallback) : undefined, true);
  }, [workspaceReady, destination?.kind, activeSessionId, swarmRouteLoading, routeSwarm, sessions, sessionsById, projectId, router, pane, rightTabScopeReady, rightTabInScope, navigatePane, canShowRightTab]);
  const previousTreeScope = useRef<{ projectId: string | undefined; taskId: string | null; scope: string } | null>(null);
  useLayoutEffect(() => {
    if (!workspaceReady || !experimentDataReady || destination?.kind !== "task") return;
    const previous = previousTreeScope.current;
    if (previous?.projectId === projectId && previous.taskId === activeSessionId && previous.scope !== effectiveScope) {
      setTreeViewport(null);
    }
    previousTreeScope.current = { projectId, taskId: activeSessionId, scope: effectiveScope };
  }, [workspaceReady, experimentDataReady, destination?.kind, projectId, activeSessionId, effectiveScope]);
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
    const savedLocation = safeLocation(location.href);
    if (!uiState || !workspaceReady || !preferencesLoaded || !savedLocation) return;
    globalWorkspaceWriter.queue({ lastLocation: savedLocation, railOpen, panelWidth, railWidth, experimentsView: view }, lastGlobalLocation.current === savedLocation ? 250 : 0);
    lastGlobalLocation.current = savedLocation;
  }, [location.href, uiState, workspaceReady, preferencesLoaded, railOpen, panelWidth, railWidth, view, globalWorkspaceWriter]);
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
  const { machineName } = machines;

  useEffect(() => {
    const name = startupError || uiState === null || !activeProject ? null : projectLabel(activeProject);
    const machine = runtime.kind === "ssh" ? `${autoDir(machineName(runtime.session.host))} — ` : "";
    document.title = name ? `${machine}${autoDir(name)} — OpenResearch` : `${machine}OpenResearch`;
  }, [startupError, uiState, activeProject, runtime, machineName]);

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

  const openExperimentsTab = useCallback((replace = false) => {
    if (replace && (!navigationRef.current.isTask || navigationRef.current.pane)) return;
    if (!replace) setActiveSwarmTabKey(null);
    reportFirstAction("open_experiment");
    setExperimentsTabOpen(true);
    navigatePane({ kind: "home", view: "experiments" }, replace);
  }, [navigatePane, reportFirstAction]);

  const loadInitialState = () => {
    void projectsQuery.refetch();
    void uiStateQuery.refetch();
    void sessionsQuery.refetch();
  };
  useEffect(() => {
    if (!uiState || preferencesLoaded) return;
    const prefs = getRememberedGlobalWorkspace() ?? uiState.workspace;
    if (prefs) {
      setRailOpen(prefs.railOpen);
      setPanelWidth(prefs.panelWidth);
      if (prefs.railWidth) setRailWidth(clampRailWidth(prefs.railWidth));
      setView(prefs.experimentsView === "tree" ? "tree" : "table");
    }
    setPreferencesLoaded(true);
  }, [uiState, preferencesLoaded, getRememberedGlobalWorkspace]);
  useEffect(() => {
    if (sessions && rememberedSessionRef.current && !sessions.includes(rememberedSessionRef.current)) rememberedSessionRef.current = null;
  }, [sessions]);

  const persistPreferredAgent = useCallback((selection: AgentSelection) => new Promise<void>((resolve) => {
    mutUpdateUiState.run(workspace, { preferredAgent: selection });
    resolve();
  }), [workspace]);

  useEffect(() => {
    const onResize = () => {
      const focused = document.activeElement;
      if (railOpen && railTemporarilyHidden && sidebarFitsWithPanel(window.innerWidth, railWidth)
        && focused?.closest(".chat-pane") && focused.getAttribute("aria-label") === m.chat_panel_show_sidebar()) {
        focusAfterRailChange.current = focused;
      } else if (focusAfterRailChange.current && typeof focusAfterRailChange.current !== "string") {
        focusAfterRailChange.current = null;
      }
      setWindowWidth(window.innerWidth);
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [railOpen, railTemporarilyHidden, railWidth]);

  const openExperimentTab = useCallback((
    id: string,
    view: ExperimentView = "overview",
    intent: TabOpenIntent = "preview",
    runId?: string,
  ) => {
    reportFirstActionRef.current("open_experiment");
    const tab = { id, view, ...(runId ? { runId } : {}) };
    if (redirectTabOpen(tab)) return;
    setExpTabs((prev) => (prev.some((t) => sameExpTab(t, tab)) ? prev : [...prev, tab]));
    if (view !== "overview" && isDemoProjectId(projectIdRef.current)) {
      setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
    }
    openRightTab(tab, intent, runId);
  }, [openRightTab, redirectTabOpen]);

  const openArtifactsTab = useCallback(() => {
    setArtifactsTabOpen(true);
    selectRightTab("artifacts");
  }, [selectRightTab]);

  const openTerminalTab = useCallback(() => {
    setTerminalTabOpen(true);
    setTerminalId((current) => current ?? crypto.randomUUID());
    selectRightTab("terminal");
  }, [selectRightTab]);
  const runSetup = useCallback((command: string, path: string) => {
    setSetupRun((current) => ({ command, path, attempt: (current?.attempt ?? 0) + 1 }));
    openTerminalTab();
  }, [openTerminalTab]);
  const terminalKey = activeSessionId ?? (projectId ? `project:${projectId}` : null);
  // The run's socket closes whenever its tab body unmounts; remounting would start the command again.
  const setupMountable = panelOpen && mainView === "chat" && terminalTabOpen;
  useEffect(() => {
    if (!setupMountable) setSetupRun(null);
  }, [setupMountable]);
  useEffect(() => {
    if (!panelOpen) setTerminalStartedFor(null);
    else if (rightTab === "terminal") setTerminalStartedFor(terminalKey);
    else setTerminalStartedFor((current) => (current === terminalKey ? current : null));
  }, [panelOpen, rightTab, terminalKey]);

  const showProjectScope = useCallback(() => setScope("project"), []);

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

  const closeExperimentTab = useCallback(
    (tab: ExpViewDef) => {
      const idx = expTabs.findIndex((t) => sameExpTab(t, tab));
      if (idx === -1) return;
      setExpTabs((prev) => prev.filter((_, i) => i !== idx));
      forgetRightTab(tab, rightTabKey(rightTab) === rightTabKey(tab));
    },
    [expTabs, forgetRightTab, rightTab],
  );

  const openResolvedFileTab = useCallback(
    (tab: FileViewDef, intent: TabOpenIntent = "preview") => {
      if (redirectTabOpen(tab)) return;
      if (tab.line != null) setLineJump((value) => value + 1);
      const project = projectIdRef.current;
      if (project) {
        const key = fileScrollKey(project, activeSessionIdRef.current, tab);
        if (!currentRightPaneStateRef.current.fileTabs.some((item) => sameFileTab(item, tab))) restoredFilesRef.current.delete(key);
        intentionalFilesRef.current.add(key);
      }
      const persistentTab = persistentFileTab(tab);
      setFileTabs((prev) => {
        const idx = prev.findIndex((item) => sameFileTab(item, tab));
        if (idx === -1) return [...prev, persistentTab];
        const next = prev.slice();
        next[idx] = persistentTab;
        return next;
      });
      openRightTab(tab, intent);
    },
    [openRightTab, redirectTabOpen],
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
    (path: string) => openResolvedFileTab({ path, source: "artifacts" }, "keepOpen"),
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

  const closeFileTab = useCallback(
    async (tab: FileViewDef) => {
      if (!fileTabs.some((candidate) => sameFileTab(candidate, tab))) return;
      const key = projectId ? fileScrollKey(projectId, activeSessionId, tab) : null;
      if (key && fileBuffersRef.current.get(key)?.needsProtection && !await confirmFileDiscard(m.file_viewer_discard_unsaved_changes(), showConfirmDialog)) return;

      setFileTabs((prev) => prev.filter((candidate) => !sameFileTab(candidate, tab)));
      if (key) {
        fileScrollPositionsRef.current.delete(key);
        fileBuffersRef.current.delete(key);
        intentionalFilesRef.current.delete(key);
        restoredFilesRef.current.delete(key);
        delete sourceModesRef.current[key];
      }
      if (
        activeSessionId === DEMO_MAIN_SESSION_ID &&
        sameFileTab(tab, { path: DEMO_OVERVIEW_ARTIFACT, source: "artifacts" })
      ) {
        setDemoOverviewLeading(false);
      }
      forgetRightTab(tab, rightTabKey(rightTab) === rightTabKey(tab));
    },
    [activeSessionId, fileTabs, forgetRightTab, projectId, rightTab, showConfirmDialog],
  );

  const consumeFileLineScrollRequest = useCallback((tab: FileViewDef) => {
    if (tab.lineScrollRequest === undefined) return;
    setConsumedLine(tab.lineScrollRequest);
  }, []);

  const openPlanTab = useCallback((
    plan: string,
    sessionId: string,
    promptId: string,
    intent: TabOpenIntent = "preview",
  ) => {
    const tab: PlanViewDef = { kind: "plan", sessionId, promptId, plan };
    if (redirectTabOpen(tab)) return;
    setPlanTabs((prev) => {
      const idx = prev.findIndex((t) => t.promptId === promptId);
      if (idx === -1) return [...prev, tab];
      const next = prev.slice();
      next[idx] = tab;
      return next;
    });
    openRightTab(tab, intent);
  }, [openRightTab, redirectTabOpen]);

  const closePlanTab = useCallback(
    (tab: PlanViewDef) => {
      const idx = planTabs.findIndex((t) => t.promptId === tab.promptId);
      if (idx === -1) return;
      setPlanTabs((prev) => prev.filter((_, i) => i !== idx));
      forgetRightTab(tab, rightTabKey(rightTab) === rightTabKey(tab));
    },
    [forgetRightTab, planTabs, rightTab],
  );

  const openSubagentTab = useCallback((
    sessionId: string,
    spawnPartId: string,
    label?: string,
    intent: TabOpenIntent = "preview",
  ) => {
    const tab: SubagentViewDef = { kind: "subagent", sessionId, spawnPartId, label };
    if (redirectTabOpen(tab)) return;
    setSubagentTabs((prev) =>
      prev.some((t) => t.spawnPartId === tab.spawnPartId) ? prev : [...prev, tab],
    );
    openRightTab(tab, intent);
  }, [openRightTab, redirectTabOpen]);

  const closeSubagentTab = useCallback(
    (tab: SubagentViewDef) => {
      const idx = subagentTabs.findIndex((t) => t.spawnPartId === tab.spawnPartId);
      if (idx === -1) return;
      setSubagentTabs((prev) => prev.filter((_, i) => i !== idx));
      forgetRightTab(tab, rightTabKey(rightTab) === rightTabKey(tab));
    },
    [forgetRightTab, rightTab, subagentTabs],
  );

  const openSideTab = useCallback((sessionId: string | null) => {
    const tab: SideChatViewDef = { kind: "side", sessionId };
    setSideTabs((prev) => prev.some((t) => t.sessionId === sessionId) ? prev : [...prev, tab]);
    setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
    openRightTab(tab, "keepOpen");
  }, [openRightTab]);

  const [sideComposerFocusNonce, setSideComposerFocusNonce] = useState(0);
  const focusSideTab = useCallback((sessionId: string | null) => {
    setSideComposerFocusNonce((nonce) => nonce + 1);
    openSideTab(sessionId);
  }, [openSideTab]);

  const openDelegate = useCallback((sessionId: string) => {
    const root = mainChatId(sessionsById, sessionId);
    if (!root) return;
    if (root === sessionId) onActiveSessionChange(sessionId);
    else if (root !== activeSessionId) {
      setSideComposerFocusNonce((nonce) => nonce + 1);
      setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
      void router.navigate({ href: taskLocation(projectId, root, { kind: "side", sessionId }) });
    } else focusSideTab(sessionId);
  }, [sessionsById, onActiveSessionChange, focusSideTab, projectId, activeSessionId, router]);

  const [requestedFocus, setRequestedFocus] = useState<FocusedMessage | null>(null);
  const focusedMessage = destination?.projectId === projectId ? requestedFocus : null;
  const openSearchHit = useCallback((hit: ChatSearchHit, query: string) => {
    const visible = hit.projectId === projectId && (hit.sessionId === activeSessionId
      || typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "side" && rightTab.sessionId === hit.sessionId);
    if (!visible) {
      if (hit.projectId === projectId && sessionsQuery.data?.some((session) => session.id === hit.sessionId)) openDelegate(hit.sessionId);
      else onActiveSessionChange(hit.sessionId, { projectId: hit.projectId });
    }
    setRequestedFocus({ sessionId: hit.sessionId, messageId: hit.messageId, nonce: Date.now(), query, partId: hit.partId ?? undefined, spawnPartId: hit.spawnPartId ?? undefined });
  }, [projectId, activeSessionId, rightTab, sessionsQuery.data, openDelegate, onActiveSessionChange]);
  const clearSearch = useCallback(() => setRequestedFocus((current) => current?.query ? { ...current, query: undefined } : current), []);
  useLayoutEffect(() => {
    if (!focusedMessage?.query || typeof rightTab !== "object" || !("kind" in rightTab)) return;
    const relevant = rightTab.kind === "subagent" && rightTab.spawnPartId === focusedMessage.spawnPartId
      || rightTab.kind === "plan" && rightTab.promptId === focusedMessage.partId;
    const pane = document.querySelector<HTMLElement>(".right-pane");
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
      if (owner && owner !== projectId) onActiveSessionChange(sessionId, { projectId: owner });
      else if (sessionsQuery.data?.some((session) => session.id === sessionId)) openDelegate(sessionId);
      else { missing(); return; }
      setRequestedFocus({ sessionId, messageId, nonce: Date.now() });
    }, missing);
  }, [projectId, sessionsQuery.data, openDelegate, onActiveSessionChange, citedMessage]);

  const forgetSideTab = useCallback(
    (tab: SideChatViewDef) => {
      if (!sideTabs.some((t) => t.sessionId === tab.sessionId)) return;
      setSideTabs((prev) => prev.filter((t) => t.sessionId !== tab.sessionId));
      forgetRightTab(tab, rightTabKey(rightTab) === rightTabKey(tab));
    },
    [forgetRightTab, rightTab, sideTabs],
  );

  useEffect(() => {
    const live = sessionsQuery.data;
    if (!live) return;
    for (const tab of sideTabs) if (tab.sessionId !== null && !live.some((session) => session.id === tab.sessionId)) forgetSideTab(tab);
  }, [sessionsQuery.data, sideTabs, forgetSideTab]);

  const [focusedSwarmPost, setFocusedSwarmPost] = useState<{ postId: number; nonce: number } | null>(null);
  const swarmFocusNonceRef = useRef(0);
  const nextSwarmFocusNonce = () => {
    const nonce = Math.max(Date.now(), swarmFocusNonceRef.current + 1);
    swarmFocusNonceRef.current = nonce;
    return nonce;
  };

  const openSwarmTab = useCallback((tab: SwarmTab) => {
    setSwarmTabs((prev) => {
      const rest = prev.filter((item) => item.swarmId !== tab.swarmId || item.key !== tab.key);
      return tab.member ? [...rest, tab] : [tab, ...rest];
    });
    setActiveSwarmTabKey(tab.key);
    setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
  }, []);

  const closeSwarmTab = useCallback((swarmId: string, key: string) => {
    setSwarmTabs((prev) => prev.filter((tab) => tab.swarmId !== swarmId || tab.key !== key));
    setActiveSwarmTabKey((cur) => (cur === key ? null : cur));
  }, []);

  const jumpToSwarmBoardPost = useCallback((swarmId: string, postId: number) => {
    setPanelMax(false);
    openSwarmTab({ key: SWARM_BOARD_TAB, swarmId, member: null });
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
    openSwarmTab({ key: `swarm:member:${member.sessionId}`, swarmId: member.swarmId, member });
    if (target) void focusSwarmPostInSession(member.sessionId, target);
  }, [focusSwarmPostInSession, openSwarmTab]);

  const openSwarmExperiment = useCallback((experimentId: string, runId?: string) => {
    setActiveSwarmTabKey(null);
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

  const mainSwarmCtx = useMemo<SwarmBoardContextValue | null>(() => activeSwarmDetail && chatSessionId
    ? {
      detail: activeSwarmDetail,
      viewerSessionId: chatSessionId,
      onJumpToBoardPost: (postId) => jumpToSwarmBoardPost(activeSwarmDetail.swarm.id, postId),
    }
    : null, [activeSwarmDetail, chatSessionId, jumpToSwarmBoardPost]);

  const activeSwarmMemberCtx = useMemo<SwarmBoardContextValue | null>(
    () =>
      activeSwarmDetail && activeSwarmTab?.member
        ? {
          detail: activeSwarmDetail,
          viewerSessionId: activeSwarmTab.member.sessionId,
          onJumpToBoardPost: (postId) => jumpToSwarmBoardPost(activeSwarmDetail.swarm.id, postId),
        }
        : null,
    [activeSwarmDetail, activeSwarmTab, jumpToSwarmBoardPost],
  );

  const openStartedSwarm = useCallback((detail: SwarmDetail) => {
    const scope = workspaceScope();
    const { swarm } = detail;
    setMobileRailOpen(false);
    queryClient.setQueryData(getSessionSwarmQuery(swarm.sessionId).queryKey, detail);
    queryClient.setQueryData(listProjectSwarmsQuery(swarm.projectId).queryKey, (prev) => [swarm, ...(prev ?? []).filter((item) => item.id !== swarm.id)]);
    void queryClient.invalidateQueries({ queryKey: listChatSessionsQuery(swarm.projectId).queryKey });
    openSwarmTab({ key: SWARM_BOARD_TAB, swarmId: swarm.id, member: null });
    if (!isCurrentScope(scope) || swarm.companionSessionId === activeSessionId) return;
    onActiveSessionChange(swarm.companionSessionId ?? swarm.sessionId);
  }, [activeSessionId, getSessionSwarmQuery, isCurrentScope, listChatSessionsQuery, listProjectSwarmsQuery, onActiveSessionChange, openSwarmTab, queryClient, workspaceScope]);

  const launchSwarm = useCallback((request: SwarmLaunchRequest) => {
    const scope = workspaceScope();
    const pendingId = request.optimistic.swarm.id;
    setMobileRailOpen(false);
    setPendingSwarm({ detail: request.optimistic, sourceSessionId: request.sourceSessionId });
    openSwarmTab({ key: SWARM_BOARD_TAB, swarmId: pendingId, member: null });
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
      confirmLabel: m.chat_panel_delete(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => mutDeleteChatSession.run(workspace, session),
    });
  }, [showConfirmDialog, workspace]);

  const startSideChat = useCallback(async (parentSessionId: string, question: string) => {
    if (!question.trim()) {
      if (navigationRef.current.activeSessionId === parentSessionId) focusSideTab(null);
      return;
    }
    const scope = workspaceScope();
    let session;
    try {
      session = await openSideChat(parentSessionId);
    } catch (error) {
      showAlert(m.side_chat_open_failed({ error: errorText(error) }), "error");
      return;
    }
    if (!isCurrentScope(scope) || deletedSessionIds.has(session.id) || deletedSessionIds.has(parentSessionId)) return;
    setScopedQueryData(listChatSessionsQuery(session.projectId).queryKey, (current) =>
      current && [session, ...current.filter((row) => row.id !== session.id)]);
    if (navigationRef.current.activeSessionId === parentSessionId) focusSideTab(session.id);
    if (!question) return;
    try {
      await queryClient.fetchQuery(getChatMessagesQuery(session.id));
      await sendChatMessage(session.id, question);
    } catch (error) {
      showAlert(errorText(error), "error");
    }
  }, [focusSideTab, workspaceScope, openSideChat, isCurrentScope, deletedSessionIds, setScopedQueryData, listChatSessionsQuery, queryClient, getChatMessagesQuery, sendChatMessage]);

  const closeSideTab = forgetSideTab;

  const [spawnMeta, setSpawnMeta] = useState<Partial<Record<string, { label: string; running: boolean }>>>({});
  useEffect(() => {
    setSpawnMeta((prev) => {
      const open = new Set(subagentTabs.map((t) => t.spawnPartId));
      if (Object.keys(prev).every((id) => open.has(id))) return prev;
      return Object.fromEntries(Object.entries(prev).filter(([id]) => open.has(id)));
    });
    if (subagentTabs.length === 0) return;
    let live = true;
    // Spawn ids a live event already updated: the initial fetch can resolve
    // AFTER newer stream frames and must not roll those tabs back (a stale
    // `running` snapshot would shimmer forever).
    const liveUpdated = new Set<string>();
    const apply = (msgs: ChatMessage[], tabs: SubagentViewDef[], fromSeed: boolean) => {
      setSpawnMeta((prev) => {
        let next = prev;
        for (const t of tabs) {
          if (fromSeed && liveUpdated.has(t.spawnPartId)) continue;
          for (const m of msgs) {
            const part = findPartById(m.parts, t.spawnPartId);
            if (!part) continue;
            if (!fromSeed) liveUpdated.add(t.spawnPartId);
            const meta = { label: spawnRowTitle(part), running: part.state?.status === "running" };
            const cur = next[t.spawnPartId];
            if (!cur || cur.label !== meta.label || cur.running !== meta.running) {
              if (next === prev) next = { ...prev };
              next[t.spawnPartId] = meta;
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
      for (const sid of new Set(subagentTabs.map((t) => t.sessionId))) {
        (afterGap ? refreshChatMessages(sid) : queryClient.fetchQuery({ ...getChatMessagesQuery(sid), staleTime: 0 }))
          .then(({ messages }) => {
            if (live && gen === seedGen)
              apply(messages, subagentTabs.filter((t) => t.sessionId === sid), true);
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
      if (ev.type !== "message") return;
      const tabs = subagentTabs.filter((t) => t.sessionId === ev.sessionId);
      if (tabs.length) apply([ev.message], tabs, false);
    });
    return () => {
      live = false;
      off();
    };
  }, [subagentTabs, refreshChatMessages, queryClient, getChatMessagesQuery, onChatEvent]);

  const openCodeTabForExperiment = useCallback(
    (
      experimentId: string,
      branch: string,
      view: CodeView = "files",
      intent: TabOpenIntent = "preview",
    ) => {
      const opened: CodeTabDef = {
        code: true,
        experimentId,
        branch,
        view,
        toggled: new Set<string>(),
      };
      if (redirectTabOpen(opened)) return;
      setCodeTabs((prev) =>
        prev.some((tab) => sameCodeTab(tab, opened))
          ? prev.map((tab) =>
            sameCodeTab(tab, opened) ? { ...tab, experimentId, view } : tab,
          )
          : [...prev, opened],
      );
      openRightTab(opened, intent);
    },
    [openRightTab, redirectTabOpen],
  );

  const updateCodeTab = useCallback(
    (tab: CodeTabDef, patch: Partial<Omit<CodeTabDef, "code" | "branch">>) => {
      setCodeTabs((prev) =>
        prev.map((item) => (sameCodeTab(item, tab) ? { ...item, ...patch } : item)),
      );
      if (patch.view) navigatePane(tabPane({ ...tab, ...patch }));
    },
    [navigatePane],
  );

  const closeCodeTab = useCallback(
    (tab: CodeTabDef) => {
      const idx = codeTabs.findIndex((item) => sameCodeTab(item, tab));
      if (idx === -1) return;
      setCodeTabs((prev) => prev.filter((_, index) => index !== idx));
      forgetRightTab(tab, rightTabKey(rightTab) === rightTabKey(tab));
    },
    [codeTabs, forgetRightTab, rightTab],
  );

  const openWorktreeTab = useCallback(() => {
    setFilesTabOpen(true);
    selectRightTab("files");
  }, [selectRightTab]);

  const endTerminal = useCallback((id: string) => {
    closeProjectTerminal(projectId, id).catch((error: unknown) =>
      showAlert(m.workspace_terminal_close_failed({ error: errorText(error) }), "error"));
  }, [closeProjectTerminal, projectId]);
  const restartTerminal = useCallback(() => {
    if (terminalId) endTerminal(terminalId);
    setTerminalId(crypto.randomUUID());
  }, [terminalId, endTerminal]);

  const closeHomeTab = useCallback(
    (tab: "experiments" | "files" | "artifacts" | "terminal") => {
      if (tab === "experiments") setExperimentsTabOpen(false);
      else if (tab === "files") setFilesTabOpen(false);
      else if (tab === "terminal") {
        setTerminalTabOpen(false);
        setTerminalStartedFor(null);
        setSetupRun(null);
        if (terminalId) endTerminal(terminalId);
        setTerminalId(null);
      }
      else setArtifactsTabOpen(false);
      forgetRightTab(tab, rightTab === tab);
    },
    [forgetRightTab, rightTab, terminalId, endTerminal],
  );

  const focusOpenedTab = (tab: RightTab, open: () => void) => {
    const key = rightTabKey(tab);
    pendingViewFocus.current = null;
    const content = panelOpen && mainView === "chat" && key === rightTabKey(rightTab)
      ? bodyRef.current?.querySelector<HTMLElement>(".right-pane [data-workspace-content]") : null;
    if (content) content.focus();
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
  const { setSettingsMachine } = machines;
  const ownMachine = runtime.kind === "ssh" ? runtime.session.host : null;
  useEffect(() => onHostConnectRequest(() => {
    setSettingsMachine(ownMachine);
    selectMainView("compute");
  }), [onHostConnectRequest, selectMainView, setSettingsMachine, ownMachine]);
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

  const focusedRegion = useSyncExternalStore(subscribeCommandRegion, commandRegion);
  useHotkey(appHotkeys["tab.close"], () => {
    const region = commandRegion();
    if (region === "left") {
      if (mainView !== "chat") selectMainView("chat");
      else if (activeSessionId) onActiveSessionChange(null);
      return;
    }
    if (region !== "right" || mainView !== "chat" || !panelOpen) return;
    if (typeof rightTab === "string") closeHomeTab(rightTab);
    else if ("code" in rightTab) closeCodeTab(rightTab);
    else if ("kind" in rightTab) {
      if (rightTab.kind === "plan") closePlanTab(rightTab);
      else if (rightTab.kind === "side") closeSideTab(rightTab);
      else closeSubagentTab(rightTab);
    } else if ("path" in rightTab) void closeFileTab(rightTab);
    else closeExperimentTab(rightTab);
  }, { enabled: focusedRegion === "right" ? panelOpen && mainView === "chat" : focusedRegion === "left" && (mainView !== "chat" || activeSessionId !== null) });

  const toggleSidebar = () => {
    if (mobile) setMobileRailOpen(!mobileRailOpen);
    else if (railVisible) setRailOpen(false);
    else {
      focusAfterRailChange.current = "rail";
      setRailOpen(true);
      if (railTemporarilyHidden) closePanel();
    }
  };
  useHotkey(appHotkeys["settings.open"], () => focusOpenedView("general"), { enabled: !!projectId, requireReset: true, capture: true });
  useHotkey(appHotkeys["compute.open"], () => focusOpenedView("compute"), { enabled: !!projectId, requireReset: true, capture: true });
  useHotkey(appHotkeys["experiments.open"], () => focusOpenedTab("experiments", openExperimentsTab), { enabled: !!projectId && workspaceReady, requireReset: true, capture: true, ignoreInputs: false });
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
  useHotkey(appHotkeys["sidebar.toggle"], toggleSidebar, { enabled: !!projectId, requireReset: true, capture: true });
  useEffect(() => {
    window.ipc?.postMessage(`menu:state:${JSON.stringify({ "sidebar.toggle": { checked: railVisible } })}`);
  }, [railVisible]);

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

  const resizeRail = (e: React.PointerEvent) => {
    e.preventDefault();
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.userSelect = "none";
    const direction = getComputedStyle(handle).direction === "rtl" ? -1 : 1;
    const startX = e.clientX;
    const startWidth = railWidth;
    const panelBesideRail = mainView === "chat" && panelOpen;
    function stop() {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      document.body.style.userSelect = prevUserSelect;
    }
    function onMove(ev: PointerEvent) {
      const width = clampRailWidth(startWidth + direction * (ev.clientX - startX));
      setRailWidth(panelBesideRail ? Math.min(width, railWidthBesidePanel(window.innerWidth)) : width);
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

  const expTab =
    typeof rightTab === "object" && "id" in rightTab ? rightTab : null;
  const fileTab = typeof rightTab === "object" && "path" in rightTab ? rightTab : null;
  const fileArtifactEntry = fileTab?.source === "artifacts" && artifacts
    ? findArtifactEntry(artifacts.entries, fileTab.path)
    : null;
  const artifactVersion = fileArtifactEntry
    ? `${fileArtifactEntry.modifiedAt}:${fileArtifactEntry.size}`
    : null;
  const onboardingOverviewTab =
    activeSessionId === DEMO_MAIN_SESSION_ID && demoOverviewLeading
      ? fileTabs.find(
        (tab) =>
          canShowRightTab(tab) && sameFileTab(tab, {
            path: DEMO_OVERVIEW_ARTIFACT,
            source: "artifacts",
          }),
      )
      : undefined;
  const leadingFileTabs = onboardingOverviewTab ? [onboardingOverviewTab] : [];
  const planTab =
    typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "plan"
      ? rightTab
      : null;
  const planSessionId = planTab?.sessionId;
  const planPromptId = planTab?.promptId;
  const planEnabled = Boolean(planSessionId && planPromptId && sessions?.includes(planSessionId));
  const planQuery = useQuery({ ...getChatMessagesQuery(planSessionId ?? ""), enabled: planEnabled, subscribed: planEnabled });
  const planContent = useMemo(() => {
    if (!planSessionId || !planPromptId || !planQuery.data) return null;
    const part = planQuery.data.messages.flatMap((message) => {
      const found = findPartById(message.parts, planPromptId);
      return found ? [found] : [];
    }).at(0);
    return { key: `${planSessionId}:${planPromptId}`, text: part?.prompt?.plan ?? null };
  }, [planSessionId, planPromptId, planQuery.data]);
  const subagentTab =
    typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "subagent"
      ? rightTab
      : null;
  const sideTab =
    typeof rightTab === "object" && "kind" in rightTab && rightTab.kind === "side"
      ? rightTab
      : null;
  const activeSwarmSideCtx = useMemo<SwarmBoardContextValue | null>(
    () =>
      activeSwarmDetail && sideTab?.sessionId
        ? {
          detail: activeSwarmDetail,
          viewerSessionId: sideTab.sessionId,
          onJumpToBoardPost: (postId) => jumpToSwarmBoardPost(activeSwarmDetail.swarm.id, postId),
        }
        : null,
    [activeSwarmDetail, sideTab?.sessionId, jumpToSwarmBoardPost],
  );
  const sideSession = sideTab ? sessionsQuery.data?.find((session) => session.id === sideTab.sessionId) : undefined;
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
  const contentTabByKey = new Map<string, ContentTab>();
  for (const tab of [...expTabs, ...fileTabs, ...planTabs, ...subagentTabs, ...sideTabs, ...codeTabs]) {
    contentTabByKey.set(rightTabKey(tab), tab);
  }
  const leadingContentKey = onboardingOverviewTab
    ? rightTabKey(onboardingOverviewTab)
    : null;
  const orderedContentTabs = contentTabOrder
    .filter((key) => key !== leadingContentKey)
    .map((key) => contentTabByKey.get(key))
    .filter(isPresent)
    .filter(canShowRightTab);
  const homeTabs = [
    { id: "files" as const, open: filesTabOpen, label: m.app_files(), icon: FolderOpen },
    { id: "terminal" as const, open: terminalTabOpen, label: m.workspace_terminal(), icon: Terminal },
    { id: "artifacts" as const, open: artifactsTabOpen, label: m.app_artifacts(), icon: Package },
    { id: "experiments" as const, open: experimentsTabOpen, label: m.app_experiments(), icon: FlaskConical },
  ].filter((tab) => tab.open);
  const visibleRightTabs: RightTab[] = [...leadingFileTabs, ...homeTabs.map((tab) => tab.id), ...orderedContentTabs];
  const canSwitchTabs = workspaceReady && panelOpen && mainView === "chat" && visibleRightTabs.length > 0;
  const cycleTab = (direction: number) => {
    const current = visibleRightTabs.findIndex((tab) => rightTabKey(tab) === rightTabKey(rightTab));
    const tab = visibleRightTabs[(current + direction + visibleRightTabs.length) % visibleRightTabs.length];
    focusOpenedTab(tab, () => selectRightTab(tab));
  };
  useHotkeys([
    { hotkey: appHotkeys["tab.next"], callback: () => cycleTab(1) },
    { hotkey: appHotkeys["tab.previous"], callback: () => cycleTab(-1) },
    { hotkey: appHotkeys["tab.nextArrow"], callback: () => cycleTab(1) },
    { hotkey: appHotkeys["tab.previousArrow"], callback: () => cycleTab(-1) },
    ...tabJumpHotkeys.map((hotkey, index) => ({
      hotkey,
      callback: () => focusOpenedTab(visibleRightTabs[index], () => selectRightTab(visibleRightTabs[index])),
      options: { enabled: canSwitchTabs && index < visibleRightTabs.length },
    })),
  ], { enabled: canSwitchTabs, capture: true, preventDefault: "always", ignoreInputs: false });

  const isPreviewTab = (tab: RightTab) =>
    previewTab !== null && rightTabKey(previewTab) === rightTabKey(tab);
  const tabShortcut = (tab: RightTab) => {
    const index = visibleRightTabs.findIndex((item) => rightTabKey(item) === rightTabKey(tab));
    return tabJumpHotkeys[index]?.hotkey;
  };
  const renderFileTab = (tab: FileViewDef) => (
    <ClosableTab
      shortcut={tabShortcut(tab)}
      key={`file:${fileTabKey(tab)}`}
      active={!activeSwarmTab && fileTab !== null && sameFileTab(fileTab, tab)}
      label={tab.path.split("/").pop() || tab.path}
      icon={<FileCode size={12} className="shrink-0" />}
      preview={isPreviewTab(tab)}
      onSelect={() => selectRightTab(tab)}
      onPromote={() => promoteRightTab(tab)}
      onClose={() => { void closeFileTab(tab); }}
    />
  );
  const tabExperiment = expTab ? (experiments.find((e) => e.id === expTab.id) ?? null) : null;
  const codeExperiment = codeTab
    ? (experiments.find((experiment) => experiment.id === codeTab.experimentId && experiment.branchName === codeTab.branch) ?? null)
    : null;
  const renderContentTab = (tab: ContentTab) => {
    if ("path" in tab) return renderFileTab(tab);
    if ("id" in tab) {
      const experiment = experiments.find((item) => item.id === tab.id);
      return (
        <ClosableTab
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          active={!activeSwarmTab && expTab !== null && sameExpTab(expTab, tab)}
          label={experiment ? experiment.title || experiment.slug : "…"}
          icon={
            tab.view === "overview" ? (
              <ChartSpline size={12} className="shrink-0" />
            ) : tab.view === "trackio" ? (
              <ChartLine size={12} className="shrink-0" />
            ) : (
              <Terminal size={12} className="shrink-0" />
            )
          }
          preview={isPreviewTab(tab)}
          onSelect={() => selectRightTab(tab)}
          onPromote={() => promoteRightTab(tab)}
          onClose={() => closeExperimentTab(tab)}
        />
      );
    }
    if ("kind" in tab && tab.kind === "plan") {
      return (
        <ClosableTab
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          active={!activeSwarmTab && planTab !== null && planTab.promptId === tab.promptId}
          label={m.chat_plan()}
          icon={<ScrollText size={12} className="shrink-0" />}
          preview={isPreviewTab(tab)}
          onSelect={() => selectRightTab(tab)}
          onPromote={() => promoteRightTab(tab)}
          onClose={() => closePlanTab(tab)}
        />
      );
    }
    if ("kind" in tab && tab.kind === "side") {
      const session = sessionsQuery.data?.find((item) => item.id === tab.sessionId);
      return (
        <ClosableTab
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          active={!activeSwarmTab && sideTab !== null && sideTab.sessionId === tab.sessionId}
          label={session?.title?.trim() || m.side_chat_open()}
          shimmer={session?.busy ?? false}
          icon={<MessagesSquare size={12} className="shrink-0" />}
          preview={isPreviewTab(tab)}
          onSelect={() => selectRightTab(tab)}
          onPromote={() => promoteRightTab(tab)}
          onClose={() => closeSideTab(tab)}
        />
      );
    }
    if ("kind" in tab) {
      return (
        <ClosableTab
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          active={!activeSwarmTab && subagentTab !== null && subagentTab.spawnPartId === tab.spawnPartId}
          label={spawnMeta[tab.spawnPartId]?.label ?? tab.label ?? m.app_subagent()}
          shimmer={spawnMeta[tab.spawnPartId]?.running ?? false}
          icon={<Users size={12} className="shrink-0" />}
          preview={isPreviewTab(tab)}
          onSelect={() => selectRightTab(tab)}
          onPromote={() => promoteRightTab(tab)}
          onClose={() => closeSubagentTab(tab)}
        />
      );
    }
    const experiment = experiments.find((item) => item.id === tab.experimentId);
    return (
      <ClosableTab
        shortcut={tabShortcut(tab)}
        key={rightTabKey(tab)}
        active={!activeSwarmTab && codeTab !== null && sameCodeTab(codeTab, tab)}
        label={experiment?.slug ?? tab.branch}
        icon={<FolderOpen size={12} className="shrink-0" />}
        preview={isPreviewTab(tab)}
        onSelect={() => selectRightTab(tab)}
        onPromote={() => promoteRightTab(tab)}
        onClose={() => closeCodeTab(tab)}
      />
    );
  };

  if (!destination || destination.kind === "resume") return null;

  if (startupError) {
    return (
      <div className="app flex flex-col h-full">
        <div className={EMPTY_STATE_CLASS_NAME}>
          <p>{startupError}</p>
          <div className="flex items-center gap-2">
            <Button variant="primary" onClick={loadInitialState}>{m.app_retry()}</Button>
            {machines.canSwitch && machines.activeId !== "local" && (
              <Button onClick={machines.selectLocal}>{m.remote_back_to_local()}</Button>
            )}
          </div>
        </div>
        {!machines.canSwitch && <WorkspaceConnection runtime={runtime} corner />}
      </div>
    );
  }

  if (projects && !activeProject) {
    return <div className={EMPTY_STATE_CLASS_NAME}>{m.model_picker_unavailable()}<Button onClick={() => setProjectId(null)}>{m.app_projects()}</Button></div>;
  }

  if (projects === null || uiState === null) {
    return (
      <div className="app flex flex-col h-full">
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
  const retryConversation = () => { retryWorkspace(); void sessionsQuery.refetch(); };

  const railHeader = (
    <RailHeader
      onCollapse={() => {
        focusAfterRailChange.current = "show";
        if (mobile) setMobileRailOpen(false);
        else setRailOpen(false);
      }}
    />
  );

  const renderScopeMenu = (showExperimentOptions: boolean) => {
    const currentScopeLabel = effectiveScope === "agent" ? m.app_current_task() : m.app_entire_project();
    const label = showExperimentOptions
      ? m.app_experiment_filter({ scope: currentScopeLabel })
      : m.artifacts_scope({ scope: currentScopeLabel });
    return (
      <div className="option-picker relative inline-flex" ref={scopeMenuRef}>
        <Tooltip interactive content={label}>
          <IconButton
            size="small"
            ref={scopeTriggerRef}
            className="experiment-scope-trigger"
            active={effectiveScope === "agent"}
            aria-label={showExperimentOptions ? m.app_filter_experiments() : label}
            aria-expanded={scopeMenuOpen}
            onClick={() => setScopeMenuOpen((open) => !open)}
          >
            <Filter size={16} strokeWidth={2.5} />
          </IconButton>
        </Tooltip>
        {scopeMenuOpen && (
          <div className="option-menu absolute bottom-[calc(100%_+_8px)] start-0 max-h-95 flex flex-col bg-background border border-border rounded-lg shadow-menu z-50 overflow-hidden min-w-47.5 p-1.5 [&.drop-down]:bottom-auto [&.drop-down]:top-[calc(100%_+_4px)] drop-down experiment-scope-menu [&_.model-item]:whitespace-nowrap [&_.model-item:disabled]:text-muted">
            <MenuItem
              aria-pressed={effectiveScope === "agent"}
              aria-describedby={!activeSessionId ? elementId("experiment-scope-unavailable") : undefined}
              disabled={!activeSessionId}
              onClick={() => { setScope("agent"); setScopeMenuOpen(false); }}
            >
              <span>{m.app_current_task()}</span>
              {effectiveScope === "agent" && <Check size={14} />}
            </MenuItem>
            {!activeSessionId && (
              <p id={elementId("experiment-scope-unavailable")} className="px-2 pb-1 text-xs text-muted">
                {m.app_open_task_to_filter()}
              </p>
            )}
            <MenuItem
              aria-pressed={effectiveScope === "project"}
              onClick={() => { showProjectScope(); setScopeMenuOpen(false); }}
            >
              <span>{m.app_entire_project()}</span>
              {effectiveScope === "project" && <Check size={14} />}
            </MenuItem>
            {showExperimentOptions && (
              <>
                <div className="my-1 border-t border-border-variant" />
                <MenuItem
                  aria-pressed={showArchivedExperiments}
                  onClick={() => { setShowArchivedExperiments((show) => !show); setScopeMenuOpen(false); }}
                >
                  <span>{m.app_show_archived_experiments()}</span>
                  {showArchivedExperiments && <Check size={14} />}
                </MenuItem>
              </>
            )}
          </div>
        )}
      </div>
    );
  };

  return (
    <div className="app relative flex flex-col h-full">
      {projectId && <div className="titlebar-sidebar-toggle absolute start-titlebar-toggle top-0 z-10 hidden h-[calc(44px/min(1,var(--desktop-page-zoom,1)))] items-center mac-titlebar:flex">
        <SidebarToggle open={railVisible} onClick={toggleSidebar} />
      </div>}
      {runtime.kind === "local" && <OfflineBanner hasSidebar={Boolean(projectId)} />}
      {runtime.kind === "local" && <UpdateBanner status={updateStatus} hasSidebar={Boolean(projectId)} />}
      {runtime.kind === "local" && <AnnouncementBanner hasSidebar={Boolean(projectId)} />}
      {/* Pointing at the desktop app is noise on the dev server. */}
      {!import.meta.env.DEV && <DesktopAppBanner />}
      {workspaceError && <div role="alert" className="flex items-center gap-2 px-4 mac-titlebar:ps-titlebar-sidebar-controls mac-titlebar:min-h-titlebar win-titlebar:pe-win-controls py-2 text-subtext"><span>{workspaceError}</span><Button onClick={retryWorkspace}>{m.app_retry()}</Button></div>}
      <div ref={bodyRef} className={`app-body workspace-body relative flex flex-1 min-h-0 ${stackPanel ? "flex-col [&>.chat-pane]:overflow-y-auto [&_.chat-empty]:min-h-0 [&_.chat-empty]:overflow-y-auto [&_.chat-empty]:justify-start [&_.chat-empty]:p-0" : ""} ${workspaceCardVisible ? "workspace-card-visible" : ""} ${mainView === "chat" && workspaceReady && !conversationError ? "has-workspace-tools" : ""}`}>
        {projectId && (
          <SwarmBoardContext value={mainSwarmCtx}>
          <SwarmMentions members={mainSwarmCtx?.detail.members}>
          <ChatPanel
            find={mainFind}
            projectId={projectId}
            projectName={projectLabel(activeProject)}
            contentLoading={conversationLoading || swarmRouteLoading}
            contentError={conversationError || null}
            onRetryContent={retryConversation}
            railHeader={railHeader}
            railOpen={railVisible}
            railWidth={railWidth}
            onResizeRail={resizeRail}
            mobileRail={mobile}
            onCloseMobileRail={() => setMobileRailOpen(false)}
            contentInert={mobile && panelOpen && mainView === "chat"}
            onShowRail={() => {
              if (mobile) setMobileRailOpen(true);
              else {
                focusAfterRailChange.current = "rail";
                setRailOpen(true);
                if (railTemporarilyHidden) closePanel();
              }
            }}
            onImportProject={(draft) => { setMobileRailOpen(false); openNewProject(draft); }}
            mainView={mainView}
            onSelectMainView={(view) => { setMobileRailOpen(false); selectMainView(view); }}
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
                  else openSwarmTab({ key: SWARM_BOARD_TAB, swarmId, member: null });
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
                onOpenExperiment={openSwarmExperiment}
                onOpenAgentSettings={() => selectMainView("agents")}
              />
            )}
            swarmQuestions={shownSwarm ? {
              swarmId: shownSwarm.detail.swarm.id,
              paused: shownSwarm.detail.swarm.status === "paused",
              questions: shownSwarm.detail.questions ?? [],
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
            onOpenDelegate={openDelegate}
            onRunSetup={runtime.kind === "ssh" ? undefined : runSetup}
            composerFocusNonce={composerFocusNonce}
            runtime={runtime}
            activeSessionId={chatSessionId}
            onActiveSessionChange={(...args) => { setMobileRailOpen(false); onActiveSessionChange(...args); }}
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
          </SwarmMentions>
          </SwarmBoardContext>
        )}
        {mainView === "chat" && workspaceReady && !conversationError && (
          <WorkspaceTools
            expanded={workspaceCardVisible}
            experiments={taskEvidence.experiments}
            runs={taskEvidence.runs}
            onOpenExperiment={(id, runId) => openExperimentTab(id, "overview", "preview", runId)}
            rightOffset={panelOpen && !stackPanel ? visiblePanelWidth + 14 : undefined}
            activeView={activeWorkspaceView}
            projectId={activeProject.id}
            onCompute={() => focusOpenedView("compute")}
            sessionId={activeSessionId}
            busy={sessionsQuery.data?.some((session) => session.id === activeSessionId && session.busy) ?? false}
            onChanges={() => focusOpenedTab("files", () => { setFilesView("changes"); openWorktreeTab(); })}
            onFiles={() => focusOpenedTab("files", () => { setFilesView("files"); openWorktreeTab(); })}
            onTerminal={() => focusOpenedTab("terminal", openTerminalTab)}
            findOpen={mainFind[0] !== null}
            onFind={() => mainFind[1](Date.now())}
            onArtifacts={() => focusOpenedTab("artifacts", openArtifactsTab)}
            onExperiments={() => focusOpenedTab("experiments", openExperimentsTab)}
            onSideChat={activeSessionId ? () => void startSideChat(activeSessionId, "") : undefined}
            sessions={sessionsQuery.data ?? []}
            onSelectSideChat={focusSideTab}
            onRenameSideChat={renameSideChat}
            onDeleteSideChat={deleteSideChat}
            onOpenDelegate={openDelegate}
          />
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
            <div className={`tabs relative flex items-end gap-0 pt-1 pe-1.5 pb-0 ps-2 h-10 mac-titlebar:h-titlebar bg-background shrink-0 after:absolute after:inset-x-0 after:bottom-0 after:h-px after:bg-border ${panelMax ? "mac-titlebar:ps-titlebar-controls" : ""}`}>
              <TabStrip activeKey={activeSwarmTab ? activeSwarmTab.key : rightTabKey(rightTab)}>
                {shownSwarmTabs.map(({ key, swarmId, member }) => {
                  const session = member ? sessionsQuery.data?.find((item) => item.id === member.sessionId) : undefined;
                  return (
                    <ClosableTab
                      key={key}
                      active={activeSwarmTab?.key === key}
                      label={member ? member.name : m.swarm_board_tab()}
                      shimmer={member ? (session?.busy ?? member.busy) : false}
                      icon={member
                        ? <AgentShapeMark shape={asAgentShape(member.shape)} size={12} className={memberToneClasses(member.tone).toneClass} />
                        : <SwarmIcon size={12} className="shrink-0 text-accent-teal" />}
                      onSelect={() => setActiveSwarmTabKey(key)}
                      onClose={() => closeSwarmTab(swarmId, key)}
                    />
                  );
                })}
                {visibleRightTabs.map((tab) => {
                  if (typeof tab !== "string") return renderContentTab(tab);
                  const home = homeTabs.find((home) => home.id === tab);
                  if (!home) return null;
                  const Icon = home.icon;
                  return <ClosableTab key={tab} shortcut={tabShortcut(tab)} active={!activeSwarmTab && rightTab === tab} label={home.label}
                    icon={<Icon size={12} className="shrink-0" />}
                    onSelect={() => selectRightTab(tab)} onClose={() => closeHomeTab(tab)} />;
                })}
              </TabStrip>
              <div className="panel-controls inline-flex items-center gap-0.5 self-center py-0 px-1.5 shrink-0">
                <Tooltip interactive content={panelMax ? m.app_restore_panel() : m.app_expand_panel()}>
                  <IconButton
                    aria-label={panelMax ? m.app_restore_panel() : m.app_expand_panel()}
                    onClick={() => setPanelMax((m) => !m)}
                  >
                    {panelMax ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
                  </IconButton>
                </Tooltip>
                <Tooltip interactive content={m.app_close_panel()}>
                  <IconButton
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
                    if (mobile) {
                      setActiveSwarmTabKey(null);
                      closePanel();
                    }
                    if (panelMax) setPanelMax(false);
                    setSwarmQuestionsState((prev) => ({
                      swarmId,
                      hidden: false,
                      focusId: questionId,
                      focusNonce: (prev?.focusNonce ?? 0) + 1,
                    }));
                    setComposerFocusNonce((nonce) => nonce + 1);
                  }}
                />
              </TabBody>
            ) : activeSwarmTab?.member && projectId ? (
              <TabBody>
                <div className="flex min-h-0 flex-1">
                  <SwarmBoardContext value={activeSwarmMemberCtx}>
                  <SwarmMentions members={activeSwarmMemberCtx?.detail.members}>
                  <ChatPanel
                    key={activeSwarmTab.member.sessionId}
                    embedded
                    lockAgentSettings
                    hidePermissions
                    hideDelete
                    confirmStop
                    composerFocusNonce={sideComposerFocusNonce}
                    projectId={projectId}
                    projectName={projectLabel(activeProject)}
                    railOpen={false}
                    onShowRail={() => setRailOpen(true)}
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
                    activeSessionId={activeSwarmTab.member.sessionId}
                    onOpenSideChat={(parentSessionId, question) => void startSideChat(parentSessionId, question)}
                    onOpenDelegate={openDelegate}
                    onActiveSessionChange={onActiveSessionChange}
                    preferredAgent={uiState.preferredAgent}
                    onPreferredAgentChange={persistPreferredAgent}
                  />
                  </SwarmMentions>
                  </SwarmBoardContext>
                </div>
              </TabBody>
            ) : rightTab === "terminal" && terminalTabOpen ? null : !pane || !workspaceReady || !rightTabScopeReady || !rightTabInScope || ((pane.kind === "experiment" || pane.kind === "code") && !experimentDataReady) || (pane.kind === "experiment" && pane.runId && !runDataReady) ? (
              <TabBody><Spinner /></TabBody>
            ) : (expTab && (!tabExperiment || (selectedRunId && !runs.some((run) => run.id === selectedRunId && run.experimentId === expTab.id))))
              || (requestedCodeTab && !codeExperiment)
              || ("sessionId" in pane && pane.sessionId && !sessions?.includes(pane.sessionId)) ? (
              <TabBody><div className="p-6 text-subtext">{m.model_picker_unavailable()}</div></TabBody>
            ) : rightTab === "artifacts" ? (
              <TabBody>
                {activeSessionId && (
                  <div className="pane-toolbar flex shrink-0 bg-background px-3 pt-2.5 pb-2">
                    {renderScopeMenu(false)}
                  </div>
                )}
                <ArtifactsTab
                  key={`${activeProject.id}:${activeSessionId ?? "project"}`}
                  project={activeProject}
                  artifacts={scopedArtifacts}
                  taskScoped={effectiveScope === "agent"}
                  onOpenFile={openArtifactFileTab}
                  remote={runtime.kind === "ssh"}
                  canRenameFile={(path) => !fileBuffersRef.current.get(
                    fileScrollKey(activeProject.id, activeSessionId, { path, source: "artifacts" }),
                  )?.needsProtection}
                />
              </TabBody>
            ) : rightTab === "experiments" ? (
              <TabBody>
                <div className="pane-toolbar flex shrink-0 flex-wrap items-center gap-2 bg-background px-3 pt-2.5 pb-2">
                  <div className="experiments-toolbar-controls flex w-full items-center gap-1">
                    {view === "table" && (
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
                    )}
                    {view === "table" && (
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
                    )}
                    {renderScopeMenu(true)}
                    <span className="flex-1" />
                    <div
                      className={`${SEGMENTED_CLASS_NAME} experiments-view-toggle`}
                      role="group"
                      aria-label={m.app_experiment_view()}
                    >
                      <button
                        className={view === "table" ? "active" : ""}
                        aria-pressed={view === "table"}
                        onClick={() => setView("table")}
                      >
                        {m.app_table()}
                      </button>
                      <button
                        className={view === "tree" ? "active" : ""}
                        aria-pressed={view === "tree"}
                        onClick={() => setView("tree")}
                      >
                        {m.app_tree()}
                      </button>
                    </div>
                  </div>
                </div>
                <div className="pane-content flex-1 min-h-0 relative bg-background">
                  {view === "tree" ? (
                    <TreeView
                      experiments={experiments}
                      archiveActions={archiveActions}
                      showArchived={showArchivedExperiments}
                      runs={scopedRuns}
                      project={activeProject}
                      onOpenView={openExperimentTab}
                      onOpenCode={openCodeTabForExperiment}
                      onArchive={archiveExperiment}
                      onDelete={deleteExperimentNode}
                      key={activeSessionId ?? "project"}
                      scopedExperimentIds={effectiveScope === "agent" ? taskExperimentIds : null}
                      onShowProjectScope={showProjectScope}
                      onRestoreRegion={restoreArchivedRegion}
                      viewport={treeViewport}
                      onViewportChange={setTreeViewport}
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
            ) : rightTab === "files" ? (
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
            ) : fileTab ? (
              <TabBody>
                {projectId && (
                  <FileViewer
                    remote={runtime.kind === "ssh"}
                    restored={restoredFilesRef.current.has(fileScrollKey(projectId, activeSessionId, fileTab))}
                    onRestoreActivated={() => {
                      const key = fileScrollKey(projectId, activeSessionId, fileTab);
                      restoredFilesRef.current.delete(key);
                      intentionalFilesRef.current.add(key);
                    }}
                    showSource={sourceModesRef.current[fileScrollKey(projectId, activeSessionId, fileTab)] ?? false}
                    onShowSourceChange={(showSource) => {
                      sourceModesRef.current[fileScrollKey(projectId, activeSessionId, fileTab)] = showSource;
                      setMetadataRevision((value) => value + 1);
                    }}
                    key={fileScrollKey(projectId, activeSessionId, fileTab)}
                    projectId={projectId}
                    path={fileTab.path}
                    source={fileTab.source}
                    sessionId={
                      fileTab.source === "artifacts"
                        ? (activeSessionId ?? undefined)
                        : fileTab.sessionId
                    }
                    gitRef={fileTab.ref}
                    line={fileTab.line}
                    branchLabel={fileBranchLabel(fileTab, activeProject.baselineBranch)}
                    artifactVersion={artifactVersion}
                    artifactEntries={fileTab.source === "artifacts" ? artifacts?.entries : undefined}
                    bufferSession={getFileBufferSession(fileScrollKey(projectId, activeSessionId, fileTab))}
                    onOpenFile={(path, sessionId, ref, intent) =>
                      openFromRightTab(fileTab, () =>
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
                      fileScrollKey(projectId, activeSessionId, fileTab),
                    )}
                    onScrollPositionChange={(position) => {
                      fileScrollPositionsRef.current.set(
                        fileScrollKey(projectId, activeSessionId, fileTab),
                        position,
                      );
                      recordScroll();
                    }}
                    lineScrollRequest={fileTab.lineScrollRequest}
                    onLineScrollRequestHandled={() => consumeFileLineScrollRequest(fileTab)}
                    onEdit={() => promoteRightTab(fileTab)}
                  />
                )}
              </TabBody>
            ) : planTab ? (
              <TabBody>
                {/* The plan markdown is already client-side — render directly,
                  file links resolve against the plan's session worktree. */}
                <div className="pane-content flex-1 min-h-0 relative plan-tab-content overflow-y-auto [overflow-anchor:none] bg-background py-4.5 px-6 [&_.md]:max-w-readable">
                  <ChatImageScope projectId={projectId} sessionId={planTab.sessionId}>
                  <Md
                    partId={planTab.promptId}
                    text={planContent?.key === `${planTab.sessionId}:${planTab.promptId}` ? planContent.text ?? m.model_picker_unavailable() : planTabs.find((tab) => tab.promptId === planTab.promptId)?.plan || m.artifacts_tab_loading()}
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
                  </ChatImageScope>
                </div>
              </TabBody>
            ) : sideTab && projectId ? (
              <TabBody>
                {sideSession || sideTab.sessionId === null ? (
                  <div className="flex min-h-0 flex-1">
                    <SwarmBoardContext value={activeSwarmSideCtx}>
                    <SwarmMentions members={activeSwarmSideCtx?.detail.members}>
                    <ChatPanel
                      embedded
                      composerFocusNonce={sideComposerFocusNonce}
                      projectId={projectId}
                      projectName={projectLabel(activeProject)}
                      railOpen={false}
                      onShowRail={() => setRailOpen(true)}
                      mainView="chat"
                      onSelectMainView={selectMainView}
                      onOpenFile={(path, sessionId, line, exp, ref, intent) =>
                        openFromRightTab(sideTab, () => openChatFile(path, sessionId, line, exp, ref, intent))
                      }
                      onOpenRun={(runId, intent, seek) => openFromRightTab(sideTab, () => openRunLogs(runId, intent, seek))}
                      onOpenRunPage={(run, intent) => openFromRightTab(sideTab, () => openRunPage(run, intent))}
                      runExperimentName={runExperimentName}
                      chatInfo={chatInfo}
                      onOpenMessage={openMessage}
                      focusedMessage={focusedMessage}
                      onOpenSearchHit={openSearchHit}
                      onClearSearch={clearSearch}
                      onOpenExperiment={(experimentId, intent) =>
                        openFromRightTab(sideTab, () => openExperimentNotes(experimentId, intent))
                      }
                      experimentName={experimentName}
                      onOpenPlan={(plan, sessionId, promptId, intent) =>
                        openFromRightTab(sideTab, () => openPlanTab(plan, sessionId, promptId, intent))
                      }
                      onOpenSubagent={(sessionId, spawnPartId, label, intent) =>
                        openFromRightTab(sideTab, () => openSubagentTab(sessionId, spawnPartId, label, intent))
                      }
                      runtime={runtime}
                      activeSessionId={sideTab.sessionId}
                      sideParentSessionId={sideTab.sessionId === null ? activeSessionId ?? undefined : undefined}
                      onOpenSideChat={(parentSessionId, question) => void startSideChat(parentSessionId, question)}
                      onLaunchSwarm={launchSwarm}
                      onSwarmStarted={openStartedSwarm}
                      pendingSwarmSourceSessionId={pendingSwarm?.sourceSessionId ?? null}
                      onOpenDelegate={openDelegate}
                      onActiveSessionChange={(sessionId, options) => {
                        if (sideTab.sessionId === null && sessionId !== null) {
                          const session = queryClient.getQueryData(listChatSessionsQuery(projectId).queryKey)
                            ?.find((row) => row.id === sessionId);
                          if (session?.sideParentSessionId !== activeSessionId) {
                            onActiveSessionChange(sessionId, options);
                            return;
                          }
                          const navigation = navigationRef.current;
                          if (navigation.activeSessionId !== activeSessionId || navigation.pane?.kind !== "side" || navigation.pane.sessionId !== null) return;
                          setSideTabs((current) => current.filter((tab) => tab.sessionId !== null));
                          forgetRightTab(sideTab, false);
                          openSideTab(sessionId);
                          return;
                        }
                        const deleted = !queryClient.getQueryData(listChatSessionsQuery(projectId).queryKey)
                          ?.some((session) => session.id === sideTab.sessionId);
                        if (sessionId === null && deleted) forgetSideTab(sideTab);
                        else onActiveSessionChange(sessionId, options);
                      }}
                      preferredAgent={sideTab.sessionId === null ? sideDraftAgent : uiState.preferredAgent}
                      onPreferredAgentChange={persistPreferredAgent}
                    />
                    </SwarmMentions>
                    </SwarmBoardContext>
                  </div>
                ) : (
                  <div className="p-6 text-sm text-muted">
                    {m.subagent_tab_loading()}
                  </div>
                )}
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
            ) : codeTab ? (
              <TabBody>
                {projectId && codeExperiment && (
                  <CodeTab
                    key={`code:${codeTab.branch}`}
                    projectId={projectId}
                    project={activeProject}
                    experiment={codeExperiment}
                    view={codeTab.view}
                    toggled={codeTab.toggled}
                    onViewChange={(view) => updateCodeTab(codeTab, { view })}
                    onToggledChange={(toggled) => updateCodeTab(codeTab, { toggled })}
                    onOpenFile={(path, sessionId, ref, intent) =>
                      openFromRightTab(codeTab, () =>
                        openFileTab(
                          path,
                          sessionId,
                          ref,
                          undefined,
                          undefined,
                          codeExperiment.branchName,
                          intent,
                        ),
                      )
                    }
                  />
                )}
              </TabBody>
            ) : (
              <TabBody>
                {expTab && tabExperiment && (
                  <DetailDrawer
                    key={`${expTab.id}:${expTab.view}`}
                    experiment={tabExperiment}
                    experiments={scopedExperiments}
                    onOpenExperiment={(id, intent) =>
                      openFromRightTab(expTab, () => openExperimentTab(id, "overview", intent))
                    }
                    onOpenFile={(path, sessionId, line, exp, ref, intent) =>
                      openFromRightTab(expTab, () =>
                        openChatFile(path, sessionId ?? undefined, line, exp, ref, intent),
                      )
                    }
                    project={activeProject}
                    view={expTab.view}
                    runs={scopedRuns}
                    selectedRunId={selectedRunId}
                    onSelectRun={setSelectedRunId}
                    logSeek={openLogSeek}
                    onLogSeekTaken={takeLogSeek}
                    parentExperiment={
                      scopedExperiments.find(
                        (experiment) => experiment.id === tabExperiment.parentExperimentId,
                      ) ?? null
                    }
                    onOpenView={(view, runId, intent) => {
                      if (view !== expTab.view) promoteRightTab(expTab);
                      openExperimentTab(tabExperiment.id, view, intent, runId);
                    }}
                    onOpenCode={(view, intent) =>
                      openFromRightTab(expTab, () =>
                        openCodeTabForExperiment(
                          tabExperiment.id,
                          tabExperiment.branchName,
                          view,
                          intent,
                        ),
                      )
                    }
                  />
                )}
              </TabBody>
            )}
            {terminalTabOpen && setupRun && (
              <TabBody className={rightTab === "terminal" && !activeSwarmTab ? undefined : "hidden"}>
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
            {/* Hidden rather than unmounted so the shell survives tab switches within the panel. */}
            {terminalTabOpen && terminalId && terminalStartedFor !== null && terminalStartedFor === terminalKey && (
              <TabBody className={rightTab === "terminal" && !activeSwarmTab && !setupRun ? undefined : "hidden"}>
                <ProjectTerminal
                  key={terminalKey}
                  projectId={activeProject.id}
                  sessionId={activeSessionId}
                  terminalId={terminalId}
                  active={rightTab === "terminal" && !activeSwarmTab && !setupRun}
                  onRestart={restartTerminal}
                />
              </TabBody>
            )}
            </div>
          </aside>
        )}
      </div>
      <EscapeScope enabled={scopeMenuOpen} onEscape={() => { setScopeMenuOpen(false); scopeTriggerRef.current?.focus(); }} />
    </div>
  );
}
