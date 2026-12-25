import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type Dispatch, type ReactNode, type RefObject, type SetStateAction } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { useQueries, useQuery } from "@tanstack/react-query";
import { useHotkey } from "@tanstack/react-hotkeys";
import { useVirtualizer, defaultRangeExtractor } from "@tanstack/react-virtual";
import { ChevronRight, FolderPlus, SquarePen } from "lucide-react";
import { isDemoProjectId, DEMO_EXPERIMENT_LABELS, DEMO_PROJECT_ID, fmtNumber, type ChatSession, type Project, type RuntimeInfo, type SidebarChatCursor, type Swarm } from "../api";
import { chatStatus, chatStatusWorking } from "../chatStatus";
import { markDemoSessionRead } from "../demoSessionState";
import { errorText } from "../errorText";
import { appHotkeys } from "../hotkeys";
import { autoDir, ltr } from "../i18n";
import { useMachines } from "../machineSelection";
import { RAIL_DEFAULT_WIDTH, clampRailWidth, initialPanelWidth, railWidthBesidePanel, sidebarFitsWithPanel } from "../panelLayout";
import { m } from "../paraglide/messages.js";
import { mutDeleteChatSession, mutPatchChatSession, sortsAfter, useSidebarLists } from "../queries/chat";
import { mutCreateScratchProject } from "../queries/projects";
import { RuntimeContext, usable } from "../RemoteRuntime";
import type { ShownRun } from "../runMonitor/types";
import { DONE_PREVIEW_HEIGHT, UNNAMED_GROUP, fitSidebarRows, sidebarGroup, sidebarRowHeight, type RailSection, type SidebarMachine, type SidebarRow } from "../sidebarLayout";
import { hasStoredSidebarGrouping, useSidebarGrouping, useFixedOrder, useWorkingPlace, type SidebarGrouping } from "../sidebarPrefs";
import { useTitleReveals } from "../titleReveals";
import { useWorkspace, WorkspaceContext } from "../workspace";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { getTaskWorkspace, parseDestination, taskLocation } from "../workspaceState";
import { defaultTaskWorkspace } from "../workspaceTabs";
import { AnnouncementBanner } from "./AnnouncementBanner";
import { DesktopAppBanner } from "./DesktopAppBanner";
import { RailHeader, SidebarToggle } from "./Header";
import { projectLabel, showCreateProject } from "./NoProject";
import { OfflineBanner } from "./OfflineBanner";
import { pluralMessage } from "./ResearchCards";
import { SidebarHostRow } from "./SidebarHostRow";
import { SidebarProjectFilter } from "./SidebarProjectFilter";
import { StatusStrip } from "./StatusStrip";
import { UpdateBanner, useUpdateStatus } from "./UpdateBanner";
import { canUpdate } from "./WorkspaceConnection";
import { Button, IconButton, showAlert, Spinner, Tooltip } from "./ui";
import {
  MachineStatusRow,
  SidebarProjectCard,
  SidebarSessionRow,
  SidebarViewMenu,
  type CardHover,
  type SessionFilter,
  type SidebarActions,
} from "./chat/SidebarRows";

interface ShellLayout {
  windowWidth: number;
  railDocked: boolean;
  railWidth: number;
  panelWidth: number;
  setPanelWidth: Dispatch<SetStateAction<number>>;
  showRail: () => void;
  newChat: () => void;
  crowd: (closePanel: (() => void) | null) => void;
}

const ShellContext = createContext<ShellLayout | null>(null);

export function useShell() {
  const shell = useContext(ShellContext);
  if (!shell) throw new Error("The shell is not mounted");
  return shell;
}

const EMPTY_SESSIONS: ChatSession[] = [];
const EMPTY_RUNS: ShownRun[] = [];
const EMPTY_PROJECTS: Project[] = [];
const runsIndexes = new WeakMap<readonly ShownRun[], Map<string, ShownRun[]>>();
function runsBySessionOf(shownRuns: readonly ShownRun[]) {
  let bySession = runsIndexes.get(shownRuns);
  if (bySession) return bySession;
  bySession = new Map<string, ShownRun[]>();
  for (const item of shownRuns) bySession.set(item.sessionId, [...bySession.get(item.sessionId) ?? [], item]);
  runsIndexes.set(shownRuns, bySession);
  return bySession;
}

type InboxChat = { machine: SidebarMachine | null; project: Project; session: ChatSession };

const matchesFilter = (filter: SessionFilter, archived: boolean) =>
  filter === "all" ? true : filter === "archived" ? archived : !archived;

const RAIL_MOVE_MS = 380;
const railSettled = (layout: Map<string, { row: SidebarRow }>) => [...layout.values()].some(({ row }) => "session" in row);
const RAIL_FADE_MS = 180;
const RAIL_CURVE = [0.47, 0.44, 0, 1] as const;
const RAIL_EASE = `cubic-bezier(${RAIL_CURVE.join(", ")})`;

function railEase(t: number) {
  const [x1, y1, x2, y2] = RAIL_CURVE;
  const at = (a: number, b: number, s: number) => 3 * a * s * (1 - s) ** 2 + 3 * b * s ** 2 * (1 - s) + s ** 3;
  let low = 0;
  let high = 1;
  for (let i = 0; i < 24; i++) {
    const mid = (low + high) / 2;
    if (at(x1, x2, mid) < t) low = mid;
    else high = mid;
  }
  return at(y1, y2, (low + high) / 2);
}

const retryList = (query: { isFetchNextPageError: boolean; fetchNextPage: () => Promise<unknown>; refetch: () => Promise<unknown> }) => {
  void (query.isFetchNextPageError ? query.fetchNextPage() : query.refetch());
};

const projectSettingsLocation = (projectId: string) => `/projects/${encodeURIComponent(projectId)}/settings/project`;

const PINNED_KEY = "sidebar-pinned-projects";
const PINNED_CHATS_KEY = "sidebar-pinned-chats";
const COLLAPSED_KEY = "sidebar-collapsed-projects";
const FILTER_KEY = "sidebar-project-filter";

function readStrings(key: string, fallback = "[]"): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(key) ?? fallback);
    return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
  } catch { return []; }
}

const machinePrefix = (machine: SidebarMachine | null | undefined) => (machine ? `${machine.id}\0` : "");
const groupKey = (machine: SidebarMachine | null, project: Project) => `${machinePrefix(machine)}${sidebarGroup(project)}`;
const pinKey = (machine: SidebarMachine | null, project: Project) => `${machinePrefix(machine)}${project.id}`;

const pinnedChatEntry = (session: ChatSession) => `${session.projectId}\0${session.id}`;
const isPinnedChatEntry = (entry: string, session: ChatSession) => entry.endsWith(`\0${session.id}`);
const byActivity = (a: ChatSession, b: ChatSession) => b.updatedAt - a.updatedAt;
const byCreation = (a: { createdAt: number; id: string }, b: { createdAt: number; id: string }) => b.createdAt - a.createdAt || a.id.localeCompare(b.id);

export function Shell({ runtime, children }: { runtime: RuntimeInfo | null; children: ReactNode }) {
  const machines = useMachines();
  const workspace = useWorkspace();
  const { globalWorkspaceWriter, getRememberedGlobalWorkspace } = workspace.persistence;
  const uiState = useQuery({ ...workspace.queries.getUiStateQuery(), enabled: runtime !== null }).data ?? null;
  const { status: updateStatus } = useUpdateStatus(runtime?.kind === "local");

  const destination = parseDestination(machines.openRoute.pathname);
  const sidebarShown = runtime !== null && (Boolean(destination?.projectId) || machines.openRoute.machine !== "local");

  const [windowWidth, setWindowWidth] = useState(() => window.innerWidth);
  const [railOpen, setRailOpen] = useState(true);
  const [railWidth, setRailWidth] = useState(RAIL_DEFAULT_WIDTH);
  const [panelWidth, setPanelWidth] = useState(initialPanelWidth);
  const [mobileRailOpen, setMobileRailOpen] = useState(false);
  const [crowding, setCrowding] = useState<{ close: () => void } | null>(null);
  const [preferencesLoaded, setPreferencesLoaded] = useState(false);
  const mobile = windowWidth < 768;
  const railTemporarilyHidden = crowding !== null && !sidebarFitsWithPanel(windowWidth, railWidth);
  const railVisible = sidebarShown && (mobile ? mobileRailOpen : railOpen && !railTemporarilyHidden);
  const newChatRef = useRef(() => {});

  useEffect(() => {
    if (!uiState || preferencesLoaded) return;
    const prefs = getRememberedGlobalWorkspace() ?? uiState.workspace;
    if (prefs) {
      setRailOpen(prefs.railOpen);
      setPanelWidth(prefs.panelWidth);
      if (prefs.railWidth) setRailWidth(clampRailWidth(prefs.railWidth));
    }
    setPreferencesLoaded(true);
  }, [uiState, preferencesLoaded, getRememberedGlobalWorkspace]);
  useEffect(() => {
    if (preferencesLoaded) globalWorkspaceWriter.save({ railOpen, panelWidth, railWidth }, 250);
  }, [preferencesLoaded, railOpen, panelWidth, railWidth, globalWorkspaceWriter]);

  const { openRoute } = machines;
  useEffect(() => { setMobileRailOpen(false); }, [mobile, openRoute.machine, openRoute.pathname]);

  const rootRef = useRef<HTMLDivElement>(null);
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
        const buttons = rootRef.current?.querySelectorAll<HTMLElement>(".session-rail button, .session-rail a");
        [...(buttons ?? [])].find((button) => button.getClientRects().length > 0
          && getComputedStyle(button).visibility !== "hidden")?.focus();
      }
      focusAfterRailChange.current = null;
    } else if (focusAfterRailChange.current === "show" && !railVisible) {
      const buttons = rootRef.current?.querySelectorAll<HTMLElement>("button[aria-label]");
      [...(buttons ?? [])].find((button) => button.getAttribute("aria-label") === m.chat_panel_show_sidebar()
        && button.getClientRects().length > 0 && getComputedStyle(button).visibility !== "hidden")?.focus();
      focusAfterRailChange.current = null;
    }
  }, [railVisible]);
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

  const showRail = useCallback(() => {
    if (mobile) {
      setMobileRailOpen(true);
      return;
    }
    focusAfterRailChange.current = "rail";
    setRailOpen(true);
    if (railTemporarilyHidden) crowding.close();
  }, [mobile, railTemporarilyHidden, crowding]);
  const hideRail = () => {
    focusAfterRailChange.current = "show";
    if (mobile) setMobileRailOpen(false);
    else setRailOpen(false);
  };
  const toggleSidebar = () => {
    if (mobile) setMobileRailOpen(!mobileRailOpen);
    else if (railVisible) setRailOpen(false);
    else showRail();
  };
  useHotkey(appHotkeys["sidebar.toggle"], toggleSidebar, { enabled: sidebarShown, requireReset: true, capture: true });
  useHotkey(appHotkeys["settings.open"], () => machines.openMachineSettings(null, "general"), { enabled: sidebarShown, requireReset: true, capture: true });
  useHotkey(appHotkeys["compute.open"], () => machines.openMachineSettings(null, "compute"), { enabled: sidebarShown, requireReset: true, capture: true });
  useEffect(() => {
    window.ipc?.postMessage(`menu:state:${JSON.stringify({ "sidebar.toggle": { checked: railVisible } })}`);
  }, [railVisible]);

  const resizeRail = (e: React.PointerEvent) => {
    e.preventDefault();
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.userSelect = "none";
    const direction = getComputedStyle(handle).direction === "rtl" ? -1 : 1;
    const startX = e.clientX;
    const startWidth = railWidth;
    const panelBesideRail = crowding !== null;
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

  const crowd = useCallback((close: (() => void) | null) => setCrowding(close && { close }), []);
  const newChat = useCallback(() => newChatRef.current(), []);
  const layout = useMemo<ShellLayout>(() => ({
    windowWidth,
    railDocked: railVisible && !mobile,
    railWidth,
    panelWidth,
    setPanelWidth,
    showRail,
    newChat,
    crowd,
  }), [windowWidth, railVisible, mobile, railWidth, panelWidth, showRail, newChat, crowd]);

  return (
    <ShellContext value={layout}>
      <div ref={rootRef} className="app relative flex h-full flex-col">
        {sidebarShown && <div className="titlebar-sidebar-toggle absolute start-titlebar-toggle top-0 z-10 hidden h-[calc(44px/min(1,var(--desktop-page-zoom,1)))] items-center mac-titlebar:flex">
          <SidebarToggle open={railVisible} onClick={toggleSidebar} />
        </div>}
        {runtime?.kind === "local" && <OfflineBanner hasSidebar={sidebarShown} />}
        {runtime?.kind === "local" && <UpdateBanner status={updateStatus} hasSidebar={sidebarShown} />}
        {runtime?.kind === "local" && <AnnouncementBanner hasSidebar={sidebarShown} />}
        {/* Pointing at the desktop app is noise on the dev server. */}
        {runtime && !import.meta.env.DEV && <DesktopAppBanner />}
        <div className="app-body relative flex min-h-0 flex-1">
          {sidebarShown && (
            <RuntimeContext value={runtime}>
              <Sidebar
                runtime={runtime}
                visible={railVisible}
                mobile={mobile}
                width={railWidth}
                onResize={resizeRail}
                onCollapse={hideRail}
                onCloseMobile={() => setMobileRailOpen(false)}
                newChatRef={newChatRef}
              />
            </RuntimeContext>
          )}
          <div className="relative min-w-0 flex-1">{children}</div>
        </div>
      </div>
    </ShellContext>
  );
}

function Sidebar({
  runtime,
  visible,
  mobile,
  width,
  onResize,
  onCollapse,
  onCloseMobile,
  newChatRef,
}: {
  runtime: RuntimeInfo;
  visible: boolean;
  mobile: boolean;
  width: number;
  onResize: (event: React.PointerEvent) => void;
  onCollapse: () => void;
  onCloseMobile: () => void;
  newChatRef: RefObject<() => void>;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const { captureUiEvent } = workspace.api;
  const {
    listProjectsQuery,
    listProjectActivityQuery,
    listChatSessionsQuery,
    listChatShownRunsQuery,
    getUiStateQuery,
  } = workspace.queries;
  const { queryClient } = workspace;
  const machineSelection = useMachines();
  const { openRoute } = machineSelection;
  const openDestination = parseDestination(openRoute.pathname);
  const openOwn = openRoute.machine === "local";
  const openProjectId = openOwn ? openDestination?.projectId ?? null : null;
  const openSessionId = openDestination?.kind === "task" ? openDestination.sessionId ?? null : null;
  const settingsOpen = openDestination?.kind === "skills" || (openDestination?.kind === "settings" && openDestination.section !== "project");
  const chatOpen = openDestination?.kind === "task";
  const tourCompleted = useQuery(getUiStateQuery()).data?.tourCompleted;
  const titleReveals = useTitleReveals(workspace.events.onChatEvent);

  const { data: sidebarProjects = [], isSuccess: projectsLoaded } = useQuery(listProjectsQuery());
  const { data: projectActivity = [] } = useQuery(listProjectActivityQuery());
  const [groupingChosen, setGroupingChosen] = useState(() => {
    try {
      const stored = localStorage.getItem("sidebar-grouping");
      if (stored && stored !== "projects" && !localStorage.getItem("sidebar-inbox-intro")) localStorage.setItem("sidebar-inbox-intro", "seen");
      return stored !== null;
    } catch { return true; }
  });
  const [storedSidebarGrouping, setSidebarGrouping] = useSidebarGrouping();
  const sidebarGrouping: SidebarGrouping = groupingChosen || hasStoredSidebarGrouping() ? storedSidebarGrouping : "projects";
  const [workingPlace, setWorkingPlace] = useWorkingPlace();
  const [fixedOrder, setFixedOrder] = useFixedOrder();
  const [collapsedInbox, setCollapsedInbox] = useState<string[]>(() => readStrings("sidebar-inbox-collapsed", '["done"]'));
  const [filteredProjectId, setFilteredProjectId] = useState<string | null>(() => {
    try { return localStorage.getItem(FILTER_KEY) || null; }
    catch { return null; }
  });
  const [pinnedProjects, setPinnedProjects] = useState<string[]>(() => readStrings(PINNED_KEY));
  const [pinnedChats, setPinnedChats] = useState<string[]>(() => readStrings(PINNED_CHATS_KEY));
  const [collapsedProjects, setCollapsedProjects] = useState<string[]>(() => readStrings(COLLAPSED_KEY));
  const [sessionFilter, setSessionFilter] = useState<SessionFilter>("active");
  const [sidebarExpandedAll, setSidebarExpandedAll] = useState(false);
  const railBodyRef = useRef<HTMLDivElement>(null);
  const cardHover = useRef<CardHover>({ warmUntil: 0, aim: null });
  const [railHeight, setRailHeight] = useState(0);
  const [focusedSidebarRow, setFocusedSidebarRow] = useState<string | null>(null);
  const [chatLimits, setChatLimits] = useState<Record<string, number>>({});
  const sidebarExpanded = sidebarExpandedAll || Object.keys(chatLimits).length > 0;
  const setRailBody = useCallback((body: HTMLDivElement | null) => {
    railBodyRef.current = body;
    if (!body) return;
    const resize = () => setRailHeight(body.clientHeight);
    const observer = new ResizeObserver(resize);
    observer.observe(body);
    resize();
    return () => { observer.disconnect(); railBodyRef.current = null; };
  }, []);
  const recentActivity = new Map(projectActivity.map((activity) => [activity.projectId, activity.lastActivityAt]));
  const byRecency = (a: Project, b: Project) => Math.max(recentActivity.get(b.id) ?? 0, b.updatedAt) - Math.max(recentActivity.get(a.id) ?? 0, a.updatedAt);
  const byProjectOrder = fixedOrder ? byCreation : byRecency;
  const byChatOrder = fixedOrder ? byCreation : byActivity;
  const chatPin = (session: ChatSession) => session.archived ? -1 : pinnedChats.findIndex((entry) => isPinnedChatEntry(entry, session));
  const chatPinned = (session: ChatSession) => chatPin(session) >= 0;
  const byPin = (a: ChatSession, b: ChatSession) => Number(chatPinned(b)) - Number(chatPinned(a)) || chatPin(a) - chatPin(b);
  const hasPinnedChat = (project: Project) => pinnedChats.some((entry) => entry.startsWith(`${project.id}\0`));
  const currentProject = sidebarProjects.find((project) => project.id === openProjectId);
  const chatCounts = new Map(projectActivity.map((activity) => [activity.projectId, activity.totalAgents]));
  const unnamedProjects = sidebarProjects.filter((project) => project.unnamed && (project.id === openProjectId || chatCounts.get(project.id))).sort(byProjectOrder);
  const pinned = (machine: SidebarMachine | null, project: Project) => Number(pinnedProjects.includes(pinKey(machine, project)));
  const sortedProjects = sidebarProjects.filter((project) => !project.unnamed)
    .sort((a, b) => pinned(null, b) - pinned(null, a) || byProjectOrder(a, b));
  const ownMachineVisible = machineSelection.oneMachine || machineSelection.isMachineVisible("local");
  const filteredProject = ownMachineVisible ? sortedProjects.find((project) => project.id === filteredProjectId) ?? null : null;
  const selectProjectFilter = useCallback((next: string | null) => {
    setFilteredProjectId(next);
    try {
      if (next) localStorage.setItem(FILTER_KEY, next);
      else localStorage.removeItem(FILTER_KEY);
    } catch {}
    setSidebarExpandedAll(false);
    setChatLimits({});
    if (railBodyRef.current) railBodyRef.current.scrollTop = 0;
  }, []);
  const visibleHosts = machineSelection.oneMachine ? [] : [...new Set([...machineSelection.hosts, ...machineSelection.sessions.map((session) => session.host)])]
    .filter(machineSelection.isMachineVisible);
  const groupedHosts = !filteredProject && sidebarGrouping === "projects" ? visibleHosts : [];
  const hostSession = (host: string) => machineSelection.sessions.find((item) => item.host === host && usable(item.status))
    ?? machineSelection.sessions.find((item) => item.host === host) ?? null;
  const hasGroupedHosts = groupedHosts.length > 0;
  const candidateLimit = sidebarGrouping !== "projects" || sidebarExpanded
    ? sortedProjects.length : Math.max(1, Math.ceil(railHeight / 36));
  let shownProjects = filteredProject ? [filteredProject] : sortedProjects.slice(0, candidateLimit);
  if (!filteredProject && currentProject && !currentProject.unnamed && !shownProjects.includes(currentProject)) {
    shownProjects = [...shownProjects.slice(0, candidateLimit - 1), currentProject];
  }
  const unnamedLimit = chatLimits[UNNAMED_GROUP] ?? 6;
  const shownUnnamed = unnamedProjects.filter((project, index) => index < unnamedLimit || hasPinnedChat(project));
  if (currentProject?.unnamed && !shownUnnamed.includes(currentProject)) shownUnnamed.push(currentProject);
  const allMachineKeys = machineSelection.oneMachine ? ["local"] : ["local", ...machineSelection.hosts];
  const allMachinesHidden = !machineSelection.oneMachine && allMachineKeys.every((key) => !machineSelection.isMachineVisible(key));

  const allOtherMachines = machineSelection.machines.filter((machine) => machine.workspace !== workspace);
  const allOtherReachable = allOtherMachines.map((machine) => !machine.session || usable(machine.session.status));
  const allOtherProjects = useQueries({
    queries: allOtherMachines.map((machine, index) => ({
      ...machine.workspace.queries.listProjectsQuery(),
      enabled: allOtherReachable[index],
    })),
  });
  const allOtherActivity = useQueries({
    queries: allOtherMachines.map((machine, index) => ({
      ...machine.workspace.queries.listProjectActivityQuery(),
      enabled: allOtherReachable[index],
    })),
  });
  const allOtherShownRuns = useQueries({
    queries: allOtherMachines.map((machine, index) => ({
      ...machine.workspace.queries.listChatShownRunsQuery(),
      enabled: allOtherReachable[index] && (sidebarGrouping === "inbox" || hasGroupedHosts),
    })),
  });
  const runsBySession = runsBySessionOf(useQuery(listChatShownRunsQuery()).data?.runs ?? EMPTY_RUNS);

  const visibleOtherIndexes = !filteredProject
    ? allOtherMachines.flatMap((machine, index) => {
        const key = machine.session ? machine.session.host : "local";
        return machineSelection.oneMachine || machineSelection.isMachineVisible(key) ? [index] : [];
      })
    : [];
  const otherMachines = sidebarGrouping === "inbox"
    ? visibleOtherIndexes.map((index) => allOtherMachines[index])
    : [];
  const reachable = sidebarGrouping === "inbox"
    ? visibleOtherIndexes.map((index) => allOtherReachable[index])
    : [];
  const listReachable = (index: number) => index === 0 ? ownMachineVisible : reachable[index - 1];
  const openLists = useSidebarLists([
    { workspace, enabled: sidebarGrouping !== "projects" && !filteredProject && ownMachineVisible },
    ...otherMachines.map((machine, index) => ({ workspace: machine.workspace, enabled: reachable[index] })),
  ], "active");
  const flatSessions = openLists[0];
  useEffect(() => {
    if (groupingChosen || !projectsLoaded) return;
    const returning = sidebarProjects.some((project) => project.createdAt < Date.now() - 24 * 60 * 60 * 1000);
    const grouping = returning ? "projects" : "inbox";
    setSidebarGrouping(grouping);
    setGroupingChosen(true);
  }, [groupingChosen, projectsLoaded, sidebarProjects, setSidebarGrouping]);
  const doneExpanded = sidebarGrouping === "inbox" && !collapsedInbox.includes("done");
  const doneLists = useSidebarLists([workspace, ...otherMachines.map((machine) => machine.workspace)].map((listed, index) => ({
    workspace: listed,
    enabled: sidebarGrouping === "inbox" && !filteredProject && listReachable(index) && (doneExpanded || openLists[index].isSuccess && !openLists[index].data.pages.at(0)?.totals),
  })), "archived");
  const sidebarMachines = visibleOtherIndexes.map((otherIndex, index): SidebarMachine => {
    const machine = allOtherMachines[otherIndex];
    const list = sidebarGrouping === "inbox" ? openLists[index + 1] : null;
    const done = sidebarGrouping === "inbox" ? doneLists[index + 1] : null;
    const failed = list?.error ?? done?.error ?? allOtherProjects[otherIndex].error;
    return {
      id: machine.id,
      workspace: machine.workspace,
      host: machine.session?.host ?? null,
      status: machine.session?.status ?? null,
      projects: allOtherProjects[otherIndex].data ?? EMPTY_PROJECTS,
      runsBySession: runsBySessionOf(allOtherShownRuns[otherIndex].data?.runs ?? EMPTY_RUNS),
      error: failed?.message ?? null,
      retry: () => {
        if (list) retryList(list);
        if (done?.error) retryList(done);
        void allOtherProjects[otherIndex].refetch();
      },
    };
  });
  const reachableSidebarMachines = sidebarMachines.filter((machine) => machine.status === null || usable(machine.status));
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
  const openPrefix = openOwn ? "" : `${openRoute.machine}\0`;
  const railActiveId = openSessionId ? swarmCompanions.get(`${openPrefix}${openSessionId}`) ?? openSessionId : null;
  const isOpen = (machine: SidebarMachine | null, sessionId: string) =>
    (machine?.id ?? "local") === openRoute.machine && sessionId === railActiveId;
  const openWorkspace = machineSelection.machines.find((machine) => machine.id === openRoute.machine)?.workspace ?? workspace;
  const openSessions = useQuery({
    ...openWorkspace.queries.listChatSessionsQuery(openDestination?.projectId ?? ""),
    enabled: Boolean(openDestination?.projectId && railActiveId),
  }).data;
  const openSession = openSessions?.find((session) => session.id === railActiveId);
  const otherProjectGroups = sidebarGrouping === "projects"
    ? sidebarMachines.flatMap((machine, index) => {
        const otherIndex = visibleOtherIndexes[index];
        if (!allOtherReachable[otherIndex]) return [];
        const activity = allOtherActivity[otherIndex].data ?? [];
        const byOtherRecency = (a: Project, b: Project) => {
          const map = new Map(activity.map((row) => [row.projectId, row.lastActivityAt]));
          return Math.max(map.get(b.id) ?? 0, b.updatedAt) - Math.max(map.get(a.id) ?? 0, a.updatedAt);
        };
        const byOtherOrder = fixedOrder ? byCreation : byOtherRecency;
        const counts = new Map(activity.map((row) => [row.projectId, row.totalAgents]));
        const openHere = openRoute.machine === machine.id ? openDestination?.projectId : undefined;
        const unnamed = machine.projects.filter((project) => project.unnamed && (project.id === openHere || counts.get(project.id))).sort(byOtherOrder);
        const limit = chatLimits[`${machinePrefix(machine)}${UNNAMED_GROUP}`] ?? 6;
        const shownUnnamed = unnamed.filter((project, index) => index < limit || hasPinnedChat(project));
        const open = unnamed.find((project) => project.id === openHere);
        if (open && !shownUnnamed.includes(open)) shownUnnamed.push(open);
        const named = machine.projects.filter((project) => !project.unnamed).sort((a, b) => pinned(machine, b) - pinned(machine, a) || byOtherOrder(a, b));
        return [{ machine, unnamed, entries: [...shownUnnamed, ...named].map((project) => ({ machine, project })) }];
      })
    : [];
  const otherProjectEntries = otherProjectGroups.flatMap((group) => group.entries);
  const ownProjectEntries = filteredProject
    ? [{ machine: null as SidebarMachine | null, project: filteredProject }]
    : sidebarGrouping === "projects" && ownMachineVisible
      ? [...shownUnnamed, ...shownProjects].map((project) => ({ machine: null as SidebarMachine | null, project }))
      : [];
  const queriedProjectEntries = [...ownProjectEntries, ...otherProjectEntries];
  const projectSessionsQueries = useQueries({
    queries: queriedProjectEntries.map((entry) => (entry.machine?.workspace ?? workspace).queries.listChatSessionsQuery(entry.project.id)),
  });
  const prefetchDone = () => {
    if (filteredProject) return;
    [workspace, ...otherMachines.map((machine) => machine.workspace)].forEach((listed, index) => {
      if (listReachable(index)) void queryClient.prefetchInfiniteQuery(listed.queries.listSidebarChatSessionsQuery("archived"));
    });
  };

  const showOn = (machine: string, href: string, replace = false) => {
    onCloseMobile();
    machineSelection.open(machine, href, replace).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
  };
  const openChat = (machine: SidebarMachine | null, projectId: string, sessionId: string | null) => {
    const target = machine?.workspace ?? workspace;
    const saved = getTaskWorkspace(target.projects.getCachedProjectWorkspace(projectId), sessionId ?? "new");
    const pane = saved ? saved.active : isDemoProjectId(projectId) ? defaultTaskWorkspace(sessionId ?? undefined, tourCompleted === false)?.active : undefined;
    showOn(machine?.id ?? "local", taskLocation(projectId, sessionId, pane));
  };
  const startChatIn = (machine: SidebarMachine | null, projectId: string, newProject = false) => {
    const unnamed = (machine?.projects ?? sidebarProjects).find((project) => project.id === projectId)?.unnamed === true;
    setSessionFilter("active");
    (machine?.workspace ?? workspace).events.requestNewChat(projectId, newProject || unnamed);
    openChat(machine, projectId, null);
  };
  const startNewProject = () => {
    const projectId = openProjectId ?? [...sidebarProjects].sort(byRecency).at(0)?.id;
    if (projectId) startChatIn(null, projectId, true);
    else showOn("local", "/projects");
  };
  const startNewTask = async () => {
    if (filteredProject) {
      startChatIn(null, filteredProject.id);
      return;
    }
    const failure = await queryClient.fetchQuery({ ...listProjectActivityQuery(), staleTime: 0 }).then(() => null, (error: unknown) => error);
    const latest = [{ machine: null, workspace }, ...reachableSidebarMachines.map((machine) => ({ machine, workspace: machine.workspace }))]
      .flatMap(({ machine, workspace: { queries } }) => (queryClient.getQueryData(queries.listProjectActivityQuery().queryKey) ?? [])
        .map((row) => ({ machine, projectId: row.projectId, at: row.lastActivityAt })))
      .reduce<{ machine: SidebarMachine | null; projectId: string; at: number } | null>((current, item) => !current || item.at > current.at ? item : current, null);

    if (latest) startChatIn(latest.machine, latest.projectId);
    else if (openProjectId) startChatIn(null, openProjectId);
    else if (failure) showAlert(errorText(failure), "error");
    else startNewProject();
  };
  newChatRef.current = () => { void startNewTask(); };

  function setArchived(session: ChatSession, archived: boolean, working: boolean, machine: SidebarMachine | null = null) {
    const target = machine?.workspace ?? workspace;
    if (!archived || !working) {
      mutPatchChatSession.run(target, session, { archived });
      return;
    }
    showConfirmDialog({
      title: m.chat_inbox_stop_done_title(),
      description: m.chat_inbox_stop_done_description(),
      confirmLabel: m.chat_inbox_stop_done_confirm(),
      destructive: true,
      onCancel: "close",
      onConfirm: async () => {
        await mutPatchChatSession.runAsHeadlessPromise(target, session, "stop-and-archive", {});
      },
    });
  }

  function rename(session: ChatSession, title: string, machine: SidebarMachine | null = null) {
    mutPatchChatSession.run(machine?.workspace ?? workspace, session, { title });
  }

  function setChatPinned(session: ChatSession, pinned: boolean) {
    const others = readStrings(PINNED_CHATS_KEY).filter((entry) => !isPinnedChatEntry(entry, session));
    const next = pinned ? [...others, pinnedChatEntry(session)] : others;
    setPinnedChats(next);
    try { localStorage.setItem(PINNED_CHATS_KEY, JSON.stringify(next)); } catch {}
  }

  function removeSession(session: ChatSession, machine: SidebarMachine | null = null) {
    const target = machine?.workspace ?? workspace;
    const title = session.title?.trim() || m.chat_untitled();
    const unnamed = (machine?.projects ?? sidebarProjects).find((project) => project.id === session.projectId)?.unnamed;
    const siblings = queryClient.getQueryData(target.queries.listChatSessionsQuery(session.projectId).queryKey)?.filter((row) => row.id !== session.id && !row.sideParentSessionId);
    const lastOfUnnamed = unnamed && !siblings?.length;
    showConfirmDialog({
      title: m.chat_delete_forever(),
      description: lastOfUnnamed
        ? m.chat_delete_scratch_session_confirm({ title: autoDir(title) })
        : session.sideParentSessionId
          ? m.side_chat_delete_confirm({ title: autoDir(title) })
          : m.chat_delete_session_confirm({ title: autoDir(title) }),
      confirmLabel: m.chat_delete_forever(),
      destructive: true,
      onCancel: "close",
      onConfirm: () => {
        const active = isOpen(machine, session.id);
        const machineId = machine?.id ?? "local";
        if (active && !lastOfUnnamed) showOn(machineId, taskLocation(session.projectId, null), true);
        mutDeleteChatSession.runWithOptions(target, session, { onSuccessData: () => {
          setChatPinned(session, false);
          if (!lastOfUnnamed) return;
          target.setScopedQueryData(target.queries.listProjectsQuery().queryKey, (rows) => rows?.filter((row) => row.id !== session.projectId));
          target.invalidation.removeProject(session.projectId);
          if (active) showOn(machineId, "/projects", true);
        } });
      },
    });
  }

  const sessionWaiting = (session: ChatSession) => session.awaitingInput === true;
  const sidebarRowKey = (row: SidebarRow) => row.kind === "chat" ? `${machinePrefix(row.machine)}${row.session.id}`
    : row.kind === "inbox" || row.kind === "done" ? `${machinePrefix(row.machine)}${row.session.id}`
    : row.kind === "machine" ? `machine:${row.machine.id}`
    : row.kind === "host" ? `host:${row.host ?? "local"}`
    : row.kind === "section" ? `section:${row.section}` : row.kind === "spacer" ? row.kind
    : row.kind === "status" ? `status:${machinePrefix(row.machine)}${row.project.id}:${row.empty ?? ""}`
    : `${row.kind}:${machinePrefix(row.machine)}${sidebarGroup(row.project)}`;
  const sidebarRows: SidebarRow[] = [];
  const projectEntryIndex = (project: Project, machine: SidebarMachine | null = null) =>
    queriedProjectEntries.findIndex((entry) => entry.machine === machine && entry.project.id === project.id);
  const projectSessions = (project: Project, machine: SidebarMachine | null = null) =>
    projectSessionsQueries[projectEntryIndex(project, machine)]?.data ?? EMPTY_SESSIONS;
  const sidebarListed = (session: ChatSession) => !session.sideParentSessionId && !session.delegate && !session.swarmId;
  const chatSwarm = ({ machine, session }: InboxChat) => swarmsBySession.get(`${machinePrefix(machine)}${session.id}`) ?? null;
  const pushProjectRows = (entries: typeof queriedProjectEntries, unnamed: readonly Project[], machine: SidebarMachine | null = null) => {
    const projectUnnamedEntries = entries.filter((entry) => entry.project.unnamed);
    const projectNamedEntries = entries.filter((entry) => !entry.project.unnamed);
    projectUnnamedEntries
      .flatMap(({ machine, project }) => projectSessions(project, machine).map((session) => ({ machine, project, session })))
      .filter(({ machine, session }) => sidebarListed(session) && (matchesFilter(sessionFilter, session.archived) || isOpen(machine, session.id)))
      .sort((a, b) => byPin(a.session, b.session) || byChatOrder(a.session, b.session))
      .forEach(({ machine, project, session }) => sidebarRows.push({ kind: "chat", machine, project, session }));
    if (unnamed.length > 6) sidebarRows.push({ kind: "more", machine, project: unnamed[0] });
    projectUnnamedEntries.forEach(({ machine, project }) => {
      const query = projectSessionsQueries[projectEntryIndex(project, machine)];
      if (query.error && !projectSessions(project, machine).length) {
        sidebarRows.push({ kind: "status", machine, project, pending: false, error: true, retry: () => void query.refetch() });
      }
    });
    projectNamedEntries.forEach(({ machine, project }) => {
      const group = groupKey(machine, project);
      const query = projectSessionsQueries[projectEntryIndex(project, machine)];
      const matching = projectSessions(project, machine)
        .filter((session) => sidebarListed(session) && (matchesFilter(sessionFilter, session.archived) || isOpen(machine, session.id)))
        .sort((a, b) => byPin(a, b) || byChatOrder(a, b));
      const preview = Math.max(6, matching.filter(chatPinned).length);
      const chatLimit = filteredProject ? Infinity : (chatLimits[group] ?? preview);
      let shown = matching.slice(0, chatLimit);
      const selected = matching.find((session) => isOpen(machine, session.id));
      if (selected && !shown.includes(selected)) shown = [...shown.slice(0, chatLimit - 1), selected];
      const collapsed = collapsedProjects.includes(group);
      const projectIsBusy = matching.some((session) => (session.busy && !sessionWaiting(session)) || chatSwarm({ machine, project, session })?.status === "running");
      sidebarRows.push({ kind: "project", machine, project, collapsed, busy: collapsed && projectIsBusy });
      if (collapsed) return;
      shown.forEach((session) => sidebarRows.push({ kind: "chat", machine, project, session }));
      if (!filteredProject && matching.length > preview) sidebarRows.push({ kind: "more", machine, project });
      if (!shown.length) sidebarRows.push({ kind: "status", machine, project, pending: query.isPending, error: Boolean(query.error), retry: () => void query.refetch() });
    });
  };
  if (sidebarGrouping === "projects") {
    if (!hasGroupedHosts) {
      pushProjectRows(queriedProjectEntries, !filteredProject && ownMachineVisible ? unnamedProjects : []);
    } else {
      if (ownMachineVisible) {
        const collapsed = collapsedProjects.includes("host:local");
        sidebarRows.push({ kind: "host", host: null, session: null, workspace, collapsed });
        if (!collapsed) pushProjectRows(queriedProjectEntries.filter((entry) => entry.machine === null), unnamedProjects);
      }
      for (const host of groupedHosts) {
        const session = hostSession(host);
        const machine = sidebarMachines.find((item) => item.id === session?.id);
        const collapsed = collapsedProjects.includes(`host:${host}`);
        sidebarRows.push({ kind: "host", host, session, workspace: machine?.workspace ?? null, collapsed });
        if (!session || !usable(session.status) || collapsed) continue;
        if (machine?.error) sidebarRows.push({ kind: "machine", machine, error: machine.error });
        const unnamed = otherProjectGroups.find((group) => group.machine === machine)?.unnamed ?? [];
        pushProjectRows(queriedProjectEntries.filter((entry) => entry.machine !== null && entry.machine.host === host), unnamed, machine);
      }
    }
  }
  const chatRuns = ({ machine, session }: InboxChat) => (machine?.runsBySession ?? runsBySession).get(session.id) ?? EMPTY_RUNS;
  const atWork = (chat: InboxChat) => chatStatusWorking(chatStatus(chat.session, chat.session.busy, sessionWaiting(chat.session), chatRuns(chat), chatSwarm(chat)));
  const listedChats = (listed: readonly ChatSession[], archived: boolean | null, machine: SidebarMachine | null = null): InboxChat[] => {
    const byId = new Map(listed.map((session) => [session.id, session]));
    const selected = (machine?.id ?? "local") === openRoute.machine ? openSession : undefined;
    if (selected && sidebarListed(selected) && !byId.has(selected.id) && (archived === null || selected.archived === archived)) byId.set(selected.id, selected);
    const deleted = (machine?.workspace ?? workspace).deletedSessionIds;
    const projects = machine?.projects ?? sidebarProjects;
    const shown = (session: ChatSession) => !deleted.has(session.id) && (!filteredProject || session.projectId === filteredProject.id);
    return [...byId.values()].filter(shown).sort(archived ? byActivity : byChatOrder).flatMap((session) => {
      const project = projects.find((project) => project.id === session.projectId);
      return project ? [{ machine, project, session }] : [];
    });
  };
  const inboxChats = async () => {
    if (filteredProject) {
      const read = (await queryClient.fetchQuery({ ...listChatSessionsQuery(filteredProject.id), staleTime: 0 })).filter(sidebarListed);
      const fetched = new Set(read.map((session) => session.id));
      return listedChats(read.filter((session) => !session.archived), false).filter((chat) => fetched.has(chat.session.id) && !atWork(chat) && !chatPinned(chat.session));
    }
    const activeMachines: (SidebarMachine | null)[] = [
      ...(ownMachineVisible ? [null] : []),
      ...sidebarMachines.filter((_, index) => reachable[index]),
    ];
    const lists = await Promise.all(activeMachines.map(async (machine) => {
      const read: ChatSession[] = [];
      let next: SidebarChatCursor | null = null;
      do {
        const page = await (machine?.workspace ?? workspace).queries.readSidebarChatPage("active", next, new AbortController().signal);
        read.push(...page.sessions);
        next = page.next;
      } while (next);
      const fetched = new Set(read.map((session) => session.id));
      return listedChats(read, false, machine).filter((chat) => fetched.has(chat.session.id) && !atWork(chat) && !chatPinned(chat.session));
    }));
    return lists.flat().sort((a, b) => byChatOrder(a.session, b.session));
  };
  const markBelowDone = async (session: ChatSession, machine: SidebarMachine | null) => {
    const chats = await inboxChats().catch((error: unknown) => {
      showAlert(m.chat_inbox_mark_below_failed({ error: ltr(error instanceof Error ? error.message : String(error)) }), "error");
      return null;
    });
    const at = chats?.findIndex((chat) => chat.machine?.id === machine?.id && chat.session.id === session.id) ?? -1;
    if (at >= 0) chats!.slice(at + 1).forEach((chat) => setArchived(chat.session, true, false, chat.machine));
  };
  const idleChats = async () => {
    const cutoff = Date.now() - 3 * 24 * 60 * 60 * 1000;
    return (await inboxChats()).filter((chat) => chat.session.updatedAt < cutoff);
  };
  const cleanupScanning = useRef(false);
  const offerInboxCleanup = async () => {
    if (cleanupScanning.current) return;
    try {
      if (localStorage.getItem("sidebar-inbox-intro") === "seen") return;
      localStorage.setItem("sidebar-inbox-intro", "pending");
    } catch { return; }
    cleanupScanning.current = true;
    const stale = await idleChats().catch(() => null).finally(() => { cleanupScanning.current = false; });
    if (!stale) return;
    try { localStorage.setItem("sidebar-inbox-intro", "seen"); } catch {}
    if (!stale.length) return;
    const count = fmtNumber(stale.length);
    showConfirmDialog({
      title: m.sidebar_inbox_intro_title(),
      description: pluralMessage(stale.length, m.sidebar_inbox_intro_body_one, m.sidebar_inbox_intro_body_other)({ count }),
      confirmLabel: m.sidebar_inbox_intro_confirm({ count }),
      cancelLabel: m.sidebar_inbox_intro_keep(),
      onCancel: "close",
      onConfirm: () => sidebarActions.current.markIdleDone(),
    });
  };
  const machinesChats = (lists: typeof openLists, archived: boolean) => {
    const chats = lists.flatMap((list, index) => {
      if (!listReachable(index)) return [];
      return listedChats(list.data?.pages.flatMap((page) => page.sessions) ?? EMPTY_SESSIONS, archived, index ? sidebarMachines[index - 1] : null);
    });
    const cursors = lists.flatMap((list, index) => listReachable(index) ? list.data?.pages.at(-1)?.next ?? [] : []);
    const frontier = cursors.length ? cursors.reduce((newest, cursor) => sortsAfter(newest, cursor) ? cursor : newest) : null;
    const shown = frontier ? chats.filter((chat) => isOpen(chat.machine, chat.session.id) || chat.session.busy || atWork(chat) || !sortsAfter(chat.session, frontier)) : chats;
    const order = archived ? byActivity : byChatOrder;
    return shown.sort((a, b) => order(a.session, b.session));
  };
  const statusProject = filteredProject ?? currentProject ?? sidebarProjects.at(0);
  const pushListStatus = (list: typeof flatSessions, empty: boolean, emptyText?: string) => {
    const query = filteredProject ? projectSessionsQueries[0] : list;
    const fetchingMore = !filteredProject && list.isFetchingNextPage;
    if (statusProject && (empty || fetchingMore || query.isError)) {
      sidebarRows.push({ kind: "status", project: statusProject, pending: query.isPending || fetchingMore, error: query.isError, empty: emptyText,
        retry: () => filteredProject ? void query.refetch() : retryList(list) });
    }
  };
  let inboxEnd = 0;
  let openEnd = 0;
  if (sidebarGrouping === "inbox" && !allMachinesHidden) {
    const scoped = filteredProject ? projectSessions(filteredProject).filter(sidebarListed) : null;
    const open = scoped ? listedChats(scoped.filter((session) => !session.archived), false) : machinesChats(openLists, false);
    const pinnedOpen = open.filter((chat) => chatPinned(chat.session)).sort((a, b) => byPin(a.session, b.session));
    const working = fixedOrder ? [] : open.filter((chat) => !chatPinned(chat.session) && atWork(chat));
    working.sort((a, b) => b.session.createdAt - a.session.createdAt);
    const waiting = open.filter((chat) => !pinnedOpen.includes(chat) && !working.includes(chat));

    const pushSection = (section: "pinned" | "inbox" | "working", chats: typeof open, count = chats.length) => {
      const collapsed = collapsedInbox.includes(section);
      sidebarRows.push({ kind: "section", section, collapsed, count });
      if (!collapsed) chats.forEach((chat) => sidebarRows.push({
        kind: "inbox",
        section,
        ...chat,
        swarm: chatSwarm(chat)?.status === "running",
      }));
      return collapsed;
    };
    const pushWorking = () => { if (working.length) pushSection("working", working); };
    const pushWaiting = () => {
      const visibleLists = openLists.filter((_, index) => listReachable(index));
      const totals = visibleLists.map((list) => list.data?.pages[0]?.total);
      const openTotal = !scoped && totals.length > 0 && totals.every((total) => total !== undefined) ? totals.reduce((sum, total) => sum + total, 0) : undefined;
      const count = openTotal === undefined ? waiting.length : Math.max(waiting.length, openTotal - pinnedOpen.length - working.length);
      if (!pushSection("inbox", waiting, count)) pushListStatus(visibleLists[0] ?? flatSessions, !open.length);
      openEnd = sidebarRows.length;
    };

    for (const host of filteredProject ? [] : visibleHosts) {
      const session = hostSession(host);
      if (session && usable(session.status) && !canUpdate(session)) continue;
      const machine = sidebarMachines.find((item) => item.id === session?.id);
      sidebarRows.push({ kind: "host", host, session, workspace: machine?.workspace ?? null, collapsed: true });
    }
    for (const machine of sidebarMachines) {
      if (machine.error && (machine.status === null || usable(machine.status))) sidebarRows.push({ kind: "machine", machine, error: machine.error });
    }
    if (pinnedOpen.length) pushSection("pinned", pinnedOpen);
    if (workingPlace === "above") pushWorking();
    pushWaiting();
    if (workingPlace === "below") pushWorking();
    inboxEnd = sidebarRows.length;
    if (workingPlace === "bottom") pushWorking();
    const scopedDone = scoped ? listedChats(scoped.filter((session) => session.archived), true) : null;
    const doneCount = scopedDone ? scopedDone.length : doneLists.reduce((sum, list, index) => {
      if (!listReachable(index)) return sum;
      const archived = list.data?.pages;
      return sum + (openLists[index].data?.pages[0]?.totals?.archived ?? archived?.[0]?.total ?? archived?.flatMap((page) => page.sessions).length ?? 0);
    }, 0);
    sidebarRows.push({ kind: "section", section: "done", collapsed: !doneExpanded, count: doneCount });
    const doneStart = sidebarRows.length;
    if (doneExpanded) {
      const done = scopedDone ?? machinesChats(doneLists, true);
      done.forEach((chat) => sidebarRows.push({ kind: "done", ...chat }));
      const firstDoneList = doneLists.find((_, index) => listReachable(index)) ?? doneLists[0];
      pushListStatus(firstDoneList, !done.length, m.chat_inbox_done_empty());
    }

    const seen = new Set<string>();
    const unique = sidebarRows.filter((row) => !("session" in row) || (!seen.has(sidebarRowKey(row)) && Boolean(seen.add(sidebarRowKey(row)))));
    sidebarRows.splice(0, sidebarRows.length, ...unique);

    const heightOf = (rows: SidebarRow[]) => rows.reduce((total, row) => total + sidebarRowHeight(row), 0);
    const height = heightOf(sidebarRows.slice(0, doneStart)) + Math.min(heightOf(sidebarRows.slice(doneStart)), DONE_PREVIEW_HEIGHT);
    if (height < railHeight) sidebarRows.splice(inboxEnd, 0, { kind: "spacer", height: railHeight - height });
  }
  const sidebarScrollable = sidebarGrouping !== "projects" || sidebarExpanded || Boolean(filteredProject) || hasGroupedHosts;
  const inboxPinned = sidebarScrollable && sidebarRows[inboxEnd]?.kind === "spacer";
  const initialRows = sidebarScrollable ? [] : fitSidebarRows(sidebarRows, railHeight, railActiveId);
  const showProjectMore = sidebarGrouping === "projects" && !sidebarExpanded && !filteredProject && (
    (ownMachineVisible && shownProjects.length < sortedProjects.length) || (!sidebarScrollable && initialRows.length < sidebarRows.length)
  );
  const defaultRows = !sidebarScrollable && showProjectMore
    ? fitSidebarRows(sidebarRows, Math.max(0, railHeight - 38), railActiveId) : initialRows;
  const defaultRowsHeight = defaultRows.reduce((height, row) => height + sidebarRowHeight(row), 0);
  const sidebarVirtualizer = useVirtualizer({
    useFlushSync: false,
    count: sidebarRows.length,
    getScrollElement: () => railBodyRef.current,
    getItemKey: (index) => sidebarRowKey(sidebarRows[index]),
    estimateSize: (index) => sidebarRowHeight(sidebarRows[index]),
    overscan: 5,
    rangeExtractor: (range) => {
      const pinnedIndexes = sidebarRows.flatMap((row, index) => row.kind === "section" || (inboxPinned && index < inboxEnd) ? [index] : []);
      const indexes = [...new Set([...pinnedIndexes, ...railFlightIndexes, ...defaultRangeExtractor(range)])].sort((a, b) => a - b);
      const focused = sidebarRows.findIndex((row) => sidebarRowKey(row) === focusedSidebarRow);
      return focused < 0 || indexes.includes(focused) ? indexes : [...indexes, focused].sort((a, b) => a - b);
    },
    enabled: sidebarScrollable && visible,
  });

  let railTop = 0;
  const railTops = sidebarRows.map((row) => (railTop += sidebarRowHeight(row)) - sidebarRowHeight(row));
  const railLayout = new Map(sidebarRows.map((row, index) => [sidebarRowKey(row), { row, top: railTops[index] }]));
  const railCommitted = useRef<{ grouping: SidebarGrouping; filter: string; layout: typeof railLayout; scrollTop: number } | null>(null);
  const railGhosts = useRef(new Map<string, { row: SidebarRow; top: number }>());
  const [, setRailGhostsSettled] = useState(0);
  const railReducedMotion = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const railFilter = `${filteredProject?.id ?? ""}\0${allMachineKeys.filter(machineSelection.isMachineVisible).join("\0")}`;
  const railSameList = railCommitted.current?.grouping === sidebarGrouping && railCommitted.current.filter === railFilter && sidebarScrollable && !railReducedMotion;
  if (!railSameList) railGhosts.current.clear();
  const railFlight = useRef(new Map<string, number>());
  const railReturns = useRef(new Map<string, number>());
  const now = performance.now();
  for (const [key, until] of railFlight.current) if (until < now) railFlight.current.delete(key);
  for (const [key, ghost] of railGhosts.current) {
    if (!railLayout.has(key)) continue;
    railGhosts.current.delete(key);
    railReturns.current.set(key, ghost.top);
    railFlight.current.set(key, now + RAIL_MOVE_MS);
  }
  if (railSameList && railSettled(railCommitted.current!.layout)) {
    const viewTop = sidebarVirtualizer.scrollOffset ?? 0;
    for (const [key, was] of railCommitted.current?.layout ?? []) {
      const onScreen = was.top < viewTop + railHeight && was.top + sidebarRowHeight(was.row) > viewTop;
      if (!onScreen || was.row.kind === "spacer") continue;
      const next = railLayout.get(key);
      if (!next) railGhosts.current.set(key, was);
      else if (next.top !== was.top) railFlight.current.set(key, now + RAIL_MOVE_MS);
    }
  }
  const railFlightIndexes = sidebarRows.flatMap((row, index) => railFlight.current.has(sidebarRowKey(row)) ? [index] : []);
  const sidebarVirtualItems = sidebarVirtualizer.getVirtualItems();

  const railReveal = useRef<RailSection | null>(null);
  const railRest = useRef(new Map<string, number>());
  useLayoutEffect(() => {
    const previous = railCommitted.current;
    const body = railBodyRef.current;
    railCommitted.current = { grouping: sidebarGrouping, filter: railFilter, layout: railLayout, scrollTop: body?.scrollTop ?? 0 };
    if (!body) return;

    const reveal = railReveal.current;
    const start = sidebarRows.findIndex((row) => row.kind === "section" && row.section === reveal);
    if (reveal && start >= 0) {
      railReveal.current = null;
      let end = start;
      while (end + 1 < sidebarRows.length && sidebarRows[end + 1].kind !== "section") end++;
      const sectionTop = railTops[start];
      const shown = Math.min(railTops[end] + sidebarRowHeight(sidebarRows[end]), sectionTop + sidebarRowHeight(sidebarRows[start]) + DONE_PREVIEW_HEIGHT);
      const target = Math.min(sectionTop, shown + railStickyBottom(reveal) - body.clientHeight);
      if (target > body.scrollTop) body.scrollTo({ top: target, behavior: railReducedMotion ? "instant" : "smooth" });
    }

    const viewTop = body.getBoundingClientRect().top;
    syncRailPins();
    const pinnedSections = [...railPins.current?.querySelectorAll<HTMLElement>("[data-pin]") ?? []].filter((pin) => pin.style.visibility === "visible");
    const shown = [
      ...[...body.querySelectorAll<HTMLElement>("[data-rail-key]")].filter((el) => el.style.visibility !== "hidden").map((el) => ({ el, key: el.dataset.railKey! })),
      ...pinnedSections.map((el) => ({ el, key: `section:${el.dataset.pin}` })),
    ];
    const rows = shown.map(({ el, key }) => {
      const transform = el.getAnimations().length ? getComputedStyle(el).transform : "none";
      const drawn = transform === "none" ? 0 : new DOMMatrixReadOnly(transform).m42;
      return { el, key, drawn, at: el.getBoundingClientRect().top - viewTop - drawn };
    });
    const before = railRest.current;
    railRest.current = new Map(rows.map(({ key, at }) => [key, at]));

    if (!previous || previous.grouping !== sidebarGrouping || previous.filter !== railFilter || previous.layout === railLayout || !railSettled(previous.layout)) return;
    const changed = previous.layout.size !== railLayout.size || [...railLayout].some(([key, { top }]) => previous.layout.get(key)?.top !== top);
    if (!changed) return;
    if (railReducedMotion) return;

    const delay = 0;

    const moves: { el: HTMLElement; key: string; at: number; offset: number; from: number | undefined }[] = [];
    for (const { el, key, drawn, at } of rows) {
      const known = previous.layout.get(key)?.top;
      const returning = railReturns.current.get(key);
      const was = returning !== undefined ? returning - previous.scrollTop : before.get(key) ?? (known === undefined ? undefined : known - previous.scrollTop);
      if (was === undefined) {
        el.animate([{ opacity: 0 }, { opacity: 1 }], { id: "rail-arrive", duration: RAIL_FADE_MS, delay, easing: "ease-out", fill: "backwards" });
        continue;
      }
      if (el.getAnimations().some((animation) => animation.id === "rail-arrive")) continue;
      moves.push({ el, key, at, offset: was + drawn - at, from: returning ?? known });
    }

    const move = { duration: RAIL_MOVE_MS, delay, easing: RAIL_EASE, fill: "backwards" } as const;
    const heightOf = (key: string) => sidebarRowHeight(railLayout.get(key)!.row);
    const offsets = new Map(moves.map(({ key, offset }) => [key, offset]));
    for (const { el, key, at, offset, from } of moves) {
      el.getAnimations().forEach((animation) => animation.cancel());
      if (Math.abs(offset) < 0.5) continue;
      el.animate([{ transform: `translateY(${offset}px)` }, { transform: "none" }], move);

      const to = railLayout.get(key)!.top;
      const passed = from === undefined ? 0 : [...railLayout].filter(([other, { top }]) => {
        const otherWas = previous.layout.get(other)?.top;
        return other !== key && otherWas !== undefined && (otherWas < from) !== (top < to);
      }).length;
      if (passed < 2) continue;
      const height = heightOf(key);
      const frames = Array.from({ length: 25 }, (_, step) => {
        const progress = railEase(step / 24);
        const top = at + offset * (1 - progress);
        const covered = rows.reduce((sum, other) => {
          if (other.key === key) return sum;
          const otherTop = other.at + (offsets.get(other.key) ?? 0) * (1 - progress);
          return sum + Math.max(0, Math.min(top + height, otherTop + heightOf(other.key)) - Math.max(top, otherTop));
        }, 0);
        return { offset: step / 24, opacity: 1 - 0.8 * Math.min(1, covered / height) };
      });
      el.animate(frames, { ...move, easing: "linear" });
    }

    railReturns.current.clear();

    const scrolled = previous.scrollTop - body.scrollTop;
    for (const el of body.querySelectorAll<HTMLElement>("[data-rail-ghost]:not([data-fading])")) {
      el.dataset.fading = "";
      const key = el.dataset.railGhost!;
      const held = `translateY(${-scrolled}px)`;
      el.animate([{ opacity: 1, transform: held }, { opacity: 0, transform: held }], { duration: RAIL_FADE_MS / 2, easing: "ease-out", fill: "forwards" }).finished.then(() => {
        railGhosts.current.delete(key);
        setRailGhostsSettled((settled) => settled + 1);
      }, () => {});
    }

    if (railFlight.current.size) {
      const landed = window.setTimeout(() => setRailGhostsSettled((settled) => settled + 1), RAIL_MOVE_MS + 20);
      return () => window.clearTimeout(landed);
    }
  });
  const pendingSidebarFocus = useRef<number | null>(null);
  useLayoutEffect(() => {
    if (pendingSidebarFocus.current === null) return;
    const rows = railBodyRef.current?.parentElement?.querySelectorAll<HTMLElement>(`[data-index="${pendingSidebarFocus.current}"] [data-sidebar-keyboard-row]`) ?? [];
    const row = [...rows].find((el) => getComputedStyle(el).visibility !== "hidden");
    if (row) {
      pendingSidebarFocus.current = null;
      row.focus();
    }
  });
  const lastVisibleIndex = sidebarVirtualizer.range?.endIndex ?? -1;
  const listReachableRef = useRef(listReachable);
  listReachableRef.current = listReachable;
  const wholeInbox = fixedOrder || pinnedChats.length > 0;
  useEffect(() => {
    if (!visible || sidebarGrouping === "projects" || filteredProject) return;
    const page = (query: typeof flatSessions, end: number) => {
      if (lastVisibleIndex >= end - 6 && query.hasNextPage && !query.isFetching && !query.isError) void query.fetchNextPage();
    };
    if (wholeInbox || !collapsedInbox.includes("inbox")) openLists.forEach((list, index) => { if (listReachableRef.current(index)) page(list, wholeInbox ? 0 : openEnd); });
    if (doneExpanded) doneLists.forEach((list, index) => { if (listReachableRef.current(index)) page(list, sidebarRows.length); });
  }, [sidebarGrouping, filteredProject, visible, lastVisibleIndex, openEnd, openLists, collapsedInbox, doneExpanded, doneLists, sidebarRows.length, wholeInbox]);
  const sidebarMachine = (id: string | null) => sidebarMachines.find((machine) => machine.id === id) ?? null;
  const toggleCollapsed = (group: string) => {
    const next = collapsedProjects.includes(group) ? collapsedProjects.filter((id) => id !== group) : [...collapsedProjects, group];
    setCollapsedProjects(next);
    try { localStorage.setItem(COLLAPSED_KEY, JSON.stringify(next)); } catch {}
  };
  const sidebarActions = useRef<SidebarActions>(null!);
  sidebarActions.current = {
    toggleProjectCollapsed: (project, machine) => toggleCollapsed(groupKey(sidebarMachine(machine), project)),
    pinProject: (project, machine) => {
      const key = pinKey(sidebarMachine(machine), project);
      const next = pinnedProjects.includes(key) ? pinnedProjects.filter((id) => id !== key) : [...pinnedProjects, key];
      setPinnedProjects(next);
      try { localStorage.setItem(PINNED_KEY, JSON.stringify(next)); } catch {}
    },
    projectRemoved: (project, machine) => {
      if ((machine ?? "local") === openRoute.machine && project.id === openDestination?.projectId) showOn(machine ?? "local", "/projects");
    },
    openProjectSettings: (project, machine) => showOn(machine ?? "local", projectSettingsLocation(project.id)),
    newProjectChat: (project, machine) => {
      const target = sidebarMachine(machine);
      if (!project.unnamed) startChatIn(target, project.id);
      else if (!target) startNewProject();
      else {
        void mutCreateScratchProject.runAsHeadlessPromise(target.workspace, {})
          .then((created) => startChatIn(target, created.id))
          .catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
      }
    },
    openSession: (s, project, machine) => {
      openChat(sidebarMachine(machine), project.id, s.id);
      if (machine || project.id !== DEMO_PROJECT_ID) return;
      markDemoSessionRead(s.id);
      const experiment = DEMO_EXPERIMENT_LABELS[s.id];
      if (experiment) {
        captureUiEvent({
          name: "demo_experiment_started",
          kind: "curated",
          experiment,
        });
        captureUiEvent({
          name: "first_action",
          surface: "demo",
          action: "open_experiment",
        });
      }
    },
    openExperiment: (s, targetProjectId, experimentId, machine) => {
      showOn(machine ?? "local", taskLocation(targetProjectId, targetProjectId === s.projectId ? s.id : null, { kind: "experiment", experimentId, view: "overview" }));
    },
    openChatProjectSettings: (project, machine) => showOn(machine ?? "local", projectSettingsLocation(project.id)),
    rename: (s, title, machine) => rename(s, title, sidebarMachine(machine)),
    setArchived: (s, archived, working, machine) => setArchived(s, archived, working, sidebarMachine(machine)),
    markBelowDone: (session, machine) => void markBelowDone(session, sidebarMachine(machine)),
    pin: (session) => setChatPinned(session, !chatPinned(session)),
    markIdleDone: async () => (await idleChats()).forEach((chat) => setArchived(chat.session, true, false, chat.machine)),
    moveToProject: (s, project, machine) => {
      const target = sidebarMachine(machine);
      if (target) showOn(target.id, taskLocation(project.id, s.id));
      showCreateProject(target?.workspace ?? workspace, project, s);
    },
    remove: (s, machine) => removeSession(s, sidebarMachine(machine)),
  };

  const railStickyBottom = (section: RailSection) => {
    const start = sidebarRows.findIndex((row) => row.kind === "section" && row.section === section);
    return sidebarRows.slice(start + 1).reduce((height, row) => height + (row.kind === "section" ? sidebarRowHeight(row) : 0), 0);
  };
  const railGap = inboxPinned ? sidebarVirtualizer.measurementsCache[inboxEnd]?.size ?? 0 : 0;

  const railPins = useRef<HTMLDivElement>(null);
  const railPinState = useRef({ rows: sidebarRows, tops: railTops });
  railPinState.current = { rows: sidebarRows, tops: railTops };
  const syncRailPins = useCallback(() => {
    const body = railBodyRef.current;
    const pins = railPins.current;
    if (!body || !pins) return;
    const { rows, tops } = railPinState.current;
    const viewBottom = body.scrollTop + body.clientHeight;
    const pinnedSections = new Set<string>();
    let below = 0;
    for (let index = rows.length - 1; index >= 0; index--) {
      const row = rows[index];
      if (row.kind !== "section") continue;
      if (tops[index] + sidebarRowHeight(row) <= viewBottom - below + 0.5) break;
      pinnedSections.add(row.section);
      below += sidebarRowHeight(row);
    }
    for (const pin of pins.querySelectorAll<HTMLElement>("[data-pin]")) {
      const shown = pinnedSections.has(pin.dataset.pin!);
      pin.style.visibility = shown ? "visible" : "hidden";
      const inList = body.querySelector<HTMLElement>(`[data-rail-key="section:${pin.dataset.pin}"]`);
      if (!inList) continue;
      inList.style.visibility = shown ? "hidden" : "";
      const [from, to] = shown ? [inList, pin] : [pin, inList];
      if (from.contains(document.activeElement)) to.querySelector<HTMLElement>("[data-sidebar-keyboard-row]")?.focus({ preventScroll: true });
    }
    body.style.setProperty("--rail-pinned", `${below}px`);
    body.toggleAttribute("data-pinned", below > 0);
  }, []);
  useEffect(() => {
    const body = railBodyRef.current;
    body?.addEventListener("scroll", syncRailPins, { passive: true });
    return () => body?.removeEventListener("scroll", syncRailPins);
  }, [syncRailPins, railHeight]);

  // Each row sits at the end of a wrapper that starts at the top of the list, so `sticky`
  // can hold the inbox at the top while the gap below it closes.
  // Wrappers stack in flow, each pulling the next back to the top with a negative margin;
  // WebKit doesn't stick inside absolutely positioned boxes.
  const placeRailRow = (row: SidebarRow, top: number, index: number, ghostKey?: string) => {
    if (row.kind === "spacer") return null;
    const key = sidebarRowKey(row);
    const height = sidebarRowHeight(row);
    const pinTop = !ghostKey && railGap > 0 && index < inboxEnd;
    const wrapper = top + height + (pinTop ? railGap : 0);
    return (
      <div key={ghostKey ? `ghost:${ghostKey}` : key} className={`pointer-events-none ${ghostKey ? "absolute inset-x-0 top-0" : "relative"}`}
        style={{ height: wrapper, marginBottom: ghostKey ? undefined : -wrapper }}>
        {/* A spacer, not a margin: sticky keeps a row's margin box inside its wrapper. */}
        <div style={{ height: top }} />
        <div data-rail-key={ghostKey ? undefined : key} data-rail-ghost={ghostKey} inert={Boolean(ghostKey)}
          className={`${pinTop ? "sticky" : "relative"} ${ghostKey ? "" : "pointer-events-auto"}`}
          style={{ height, top: pinTop ? top : undefined }}>
          {renderRailRow({ row, top, index })}
        </div>
      </div>
    );
  };

  const renderRailRow = ({ row, top, index }: { row: SidebarRow; top: number; index: number }) => {
    if (row.kind === "spacer") return null;
    if (row.kind === "section") {
      const setCollapsed = (collapsed: boolean) => {
        const next = collapsed ? [...collapsedInbox, row.section] : collapsedInbox.filter((id) => id !== row.section);
        setCollapsedInbox(next);
        try { localStorage.setItem("sidebar-inbox-collapsed", JSON.stringify(next)); } catch {}
      };
      const toggle = () => {
        const body = railBodyRef.current;
        const pinnedRow = body && top + sidebarRowHeight(row) > body.scrollTop + body.clientHeight - railStickyBottom(row.section) + 1;
        if (row.collapsed || pinnedRow) {
          setCollapsed(false);
          railReveal.current = row.section;
          if (!row.collapsed) setRailGhostsSettled((settled) => settled + 1);
          return;
        }
        setCollapsed(true);
      };
      return (
        <div key={sidebarRowKey(row)} data-index={index} className="relative" style={{ height: sidebarRowHeight(row) }}
          onFocusCapture={() => setFocusedSidebarRow(sidebarRowKey(row))}>
          <button data-sidebar-keyboard-row aria-expanded={!row.collapsed} onClick={toggle}
            onPointerEnter={row.section === "done" ? prefetchDone : undefined} onFocus={row.section === "done" ? prefetchDone : undefined}
            className="group/section flex h-full w-full items-end gap-1 rounded-md px-2.25 pb-1.5 text-start text-sm font-medium text-subtext hover:text-text">
            <span>{row.section === "pinned" ? m.sidebar_pinned() : row.section === "inbox" ? m.sidebar_inbox() : row.section === "working" ? m.chat_inbox_working() : m.chat_inbox_done()}</span>
            {row.section === "done"
              ? row.count > 0 && <span className={`tabular-nums text-muted ${row.collapsed ? "hidden group-hover/section:inline group-focus-visible/section:inline" : ""}`}>{fmtNumber(row.count)}</span>
              : row.collapsed && <span className="tabular-nums text-muted">{fmtNumber(row.count)}</span>}
            <ChevronRight size={14} aria-hidden="true"
              className={`mb-0.5 shrink-0 text-muted transition-transform duration-120 ease-standard motion-reduce:transition-none ${row.collapsed ? "" : "rotate-90"}`} />
            <span aria-hidden="true" className="mb-2.25 ms-1.5 h-px flex-1 bg-border-variant" />
          </button>
        </div>
      );
    }
    const sessionRow = (chat: InboxChat, variant: "list" | "inbox" | "done", markBelowDone: boolean) => {
      const { machine, project, session: s } = chat;
      const element = (
        <SidebarSessionRow
          key={s.id}
          actions={sidebarActions}
          machine={machine?.id ?? null}
          project={project}
          session={s}
          cardHover={cardHover}
          projectName={sidebarGrouping !== "projects" ? projectLabel(project) : undefined}
          machineName={machine?.host ? machineSelection.machineName(machine.host) : undefined}
          active={isOpen(machine, s.id) && chatOpen}
          busy={s.busy}
          waiting={sessionWaiting(s)}
          runs={chatRuns(chat)}
          swarm={chatSwarm(chat)}
          markBelowDone={markBelowDone}
          pinned={chatPinned(s)}
          variant={variant}
          revealTitle={machine ? undefined : titleReveals.get(s.id)}
        />
      );
      return machine ? <WorkspaceContext value={machine.workspace}>{element}</WorkspaceContext> : element;
    };
    if (row.kind === "machine") return (
      <MachineStatusRow
        key={sidebarRowKey(row)}
        index={index}
        machine={row.machine}
        error={row.error}
      />
    );
    if (row.kind === "host") return (
      <div data-index={index} className="h-full" onFocusCapture={() => setFocusedSidebarRow(sidebarRowKey(row))}>
        <SidebarHostRow row={row} toggle={sidebarGrouping === "projects" ? () => toggleCollapsed(`host:${row.host ?? "local"}`) : undefined} />
      </div>
    );
    const { project } = row;
    const s = row.kind === "chat" || row.kind === "inbox" || row.kind === "done" ? row.session : null;
    const rowMachine = row.machine ?? null;
    return (
      <div
        key={sidebarRowKey(row)}
        data-index={index}
        onFocusCapture={() => setFocusedSidebarRow(sidebarRowKey(row))}
        onBlurCapture={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget) && !(event.relatedTarget instanceof Element && event.relatedTarget.closest(`[data-session-hover-card="${sidebarRowKey(row)}"]`))) setFocusedSidebarRow(null);
        }}
        className={`relative${hasGroupedHosts ? " ms-4" : ""}`}
        style={{ height: sidebarRowHeight(row) }}
      >
        {row.kind === "project" ? (() => {
          const otherIdx = rowMachine ? allOtherMachines.findIndex((entry) => entry.id === rowMachine.id) : -1;
          const activityList = otherIdx >= 0 ? (allOtherActivity[otherIdx]?.data ?? []) : projectActivity;
          const card = (
            <div className="group h-9 flex items-end gap-1 rounded-md px-2.25 text-text">
              <SidebarProjectCard
                actions={sidebarActions}
                machine={rowMachine?.id ?? null}
                project={project}
                chatCount={activityList.find((activity) => activity.projectId === project.id)?.totalAgents}
                collapsed={row.collapsed}
                busy={row.busy}
                pinned={pinned(rowMachine, project) === 1}
              />
            </div>
          );
          return rowMachine ? <WorkspaceContext value={rowMachine.workspace}>{card}</WorkspaceContext> : card;
        })() : s ? (
          <div className={sidebarGrouping === "projects" && !project.unnamed ? "ms-5.5" : undefined}>
            {sessionRow({ machine: rowMachine, project, session: s }, row.kind === "inbox" ? "inbox" : row.kind === "done" ? "done" : "list", row.kind === "inbox" && row.section === "inbox" && !atWork(row) && (!row.machine?.status || usable(row.machine.status)))}
          </div>
        ) : row.kind === "more" ? (() => {
          const moreGroup = groupKey(rowMachine, project);
          return (
            <Button variant="ghost" size="small" className="ms-5.5 font-normal text-subtext" aria-expanded={moreGroup in chatLimits} onClick={() => {
              setChatLimits((current) => {
                const next = { ...current };
                if (moreGroup in next) delete next[moreGroup];
                else next[moreGroup] = Infinity;
                return next;
              });
            }}>
              {moreGroup in chatLimits ? m.common_show_less() : m.common_show_more()}
            </Button>
          );
        })() : row.kind === "status" && (
          <div className={`flex h-full items-center px-2.25 text-sm text-subtext ${sidebarGrouping === "projects" ? "ms-5.5" : ""}`}>
            {row.error ? <Button size="small" onClick={row.retry}>{m.app_retry()}</Button>
              : row.pending ? <Spinner />
                : row.empty ?? (sessionFilter === "archived" ? m.chat_no_archived_sessions() : m.chat_no_sessions_yet())}
          </div>
        )}
      </div>
    );
  };

  const rail = (
    <aside style={mobile ? undefined : { width }} className="session-rail relative shrink-0 flex flex-col bg-background min-h-0 [&_.rail-body]:flex-1 [&_.rail-body]:min-h-0 [&_.rail-body]:pt-0 [&_.rail-body]:pb-0 [&_.rail-body]:ps-1 [&_.rail-body]:pe-1 border-e border-e-border overflow-visible">
      {!mobile && <div
        className="rail-resizer absolute -end-1 top-0 bottom-0 w-1.5 z-30 cursor-col-resize [&:hover]:bg-resizer-hover [&:active]:bg-resizer-hover"
        onPointerDown={onResize}
      />}
      <RailHeader onCollapse={onCollapse} />
      <div data-titlebar-drag className="rail-section-head @container flex items-center justify-between gap-2 shrink-0 pt-0 pe-2 pb-0.5 ps-3.25 select-none">
        <Button variant="ghost" size="small" className="-ms-2 min-w-0 px-2 font-normal text-subtext hover:text-text" aria-label={m.chat_panel_new_chat()} onClick={() => { void startNewTask(); }}>
          <SquarePen size={14} aria-hidden="true" />
          {/* Beside the new project button, a rail at its narrowest has room for the icon only. */}
          <span className={sidebarGrouping === "projects" ? "@max-[16.5rem]:hidden" : "@max-[14.5rem]:hidden"}>{m.chat_panel_new_chat()}</span>
        </Button>
        <div className="rail-section-actions flex shrink-0 items-center gap-1">
          {sidebarGrouping === "projects" && <Tooltip interactive content={m.projects_home_new_project()} className="rounded-sm">
            <IconButton size="small" className="text-subtext" aria-label={m.projects_home_new_project()} onClick={startNewProject}>
              <FolderPlus size={16} className="text-subtext" />
            </IconButton>
          </Tooltip>}
          {ownMachineVisible && <SidebarProjectFilter
            projects={sortedProjects}
            activity={projectActivity}
            selected={filteredProject}
            onSelect={selectProjectFilter}
          />}
          <SidebarViewMenu value={sessionFilter} onChange={setSessionFilter} grouping={sidebarGrouping} onGroupingChange={(grouping) => {
            setGroupingChosen(true);
            setSidebarGrouping(grouping);
            if (grouping === "inbox") void offerInboxCleanup();
            setSidebarExpandedAll(false);
            setChatLimits({});
            if (railBodyRef.current) railBodyRef.current.scrollTop = 0;
          }} workingPlace={workingPlace} onWorkingPlaceChange={(place) => {
            setWorkingPlace(place);
          }} fixedOrder={fixedOrder} onFixedOrderChange={setFixedOrder} />
        </div>
      </div>
      <div className="relative flex-1 min-h-0"
        onKeyDown={(event) => {
          if (event.defaultPrevented || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
          const { target } = event;
          if (!(target instanceof HTMLElement) || (target !== railBodyRef.current && !target.hasAttribute("data-sidebar-keyboard-row"))) return;
          const rows = sidebarScrollable ? sidebarRows : defaultRows;
          const indexes = rows.flatMap((row, index) => row.kind === "project" || row.kind === "chat" || row.kind === "inbox" || row.kind === "section" || row.kind === "done" || row.kind === "host" ? [index] : []);
          if (indexes.length === 0) return;
          const rowIndex = Number(target.closest("[data-index]")?.getAttribute("data-index") ?? -1);
          const position = indexes.indexOf(rowIndex);
          let next: number;
          if (event.key === "ArrowDown") next = position < 0 ? 0 : Math.min(position + 1, indexes.length - 1);
          else if (event.key === "ArrowUp") next = position < 0 ? indexes.length - 1 : Math.max(position - 1, 0);
          else if (event.key === "Home") next = 0;
          else if (event.key === "End") next = indexes.length - 1;
          else if (target instanceof HTMLButtonElement && event.key === "ArrowRight" && target.getAttribute("aria-expanded") === "false") {
            event.preventDefault();
            target.click();
            return;
          } else if (target instanceof HTMLButtonElement && event.key === "ArrowLeft" && target.getAttribute("aria-expanded") === "true") {
            event.preventDefault();
            target.click();
            return;
          } else return;
          event.preventDefault();
          const index = indexes[next];
          if (index === rowIndex) return;
          pendingSidebarFocus.current = index;
          setFocusedSidebarRow(sidebarRowKey(rows[index]));
          const body = railBodyRef.current;
          if (sidebarScrollable && body && rows[index].kind !== "section") {
            const covered = Number.parseFloat(body.style.getPropertyValue("--rail-pinned")) || 0;
            const top = railTops[index];
            const bottom = top + sidebarRowHeight(rows[index]);
            if (top < body.scrollTop) body.scrollTop = top;
            else if (bottom > body.scrollTop + body.clientHeight - covered) body.scrollTop = bottom - body.clientHeight + covered;
          }
        }}>
      <div ref={setRailBody} tabIndex={-1}
        className={`rail-body h-full overflow-x-hidden ${sidebarScrollable ? "overflow-y-auto" : "overflow-y-hidden"} data-pinned:mask-b-from-[calc(100%-var(--rail-pinned)-0.75rem)] data-pinned:mask-b-to-[calc(100%-var(--rail-pinned)+0.25rem)]`}>
        {allMachinesHidden ? (
          <div className="flex flex-col items-start gap-2 px-3 py-4 text-sm text-subtext">
            <p className="m-0">{m.machines_all_hidden()}</p>
            <Button type="button" size="small" onClick={machineSelection.showAllMachines}>{m.machines_show_all()}</Button>
          </div>
        ) : (
        <div className="relative" style={{ height: (sidebarScrollable ? sidebarVirtualizer.getTotalSize() : defaultRowsHeight) + (showProjectMore ? 38 : 0) + (sidebarExpandedAll ? 46 : 0) }}>
          {sidebarScrollable
            ? <>
              {sidebarVirtualItems.map((item) => placeRailRow(sidebarRows[item.index], item.start, item.index))}
              {/* Clipped, so leaving rows don't hold the list at its old height. */}
              <div className="pointer-events-none absolute inset-0 overflow-hidden">
                {[...railGhosts.current].map(([key, ghost]) => placeRailRow(ghost.row, ghost.top, -1, key))}
              </div>
            </>
            : defaultRows.map((row, index) => renderRailRow({ row, top: 0, index }))}
          {(showProjectMore || sidebarExpandedAll) && (
            <div className="absolute start-0 flex h-9.5 w-full items-center pt-1" style={{ top: sidebarScrollable ? sidebarVirtualizer.getTotalSize() : defaultRowsHeight }}>
              <Button variant="ghost" size="small" className="text-subtext" aria-expanded={sidebarExpandedAll} onClick={() => {
                if (sidebarExpandedAll) {
                  setChatLimits({});
                  setFocusedSidebarRow(null);
                  if (railBodyRef.current) {
                    railBodyRef.current.scrollTop = 0;
                    railBodyRef.current.focus();
                  }
                }
                setSidebarExpandedAll(!sidebarExpandedAll);
              }}>{sidebarExpandedAll ? m.common_show_less() : m.common_show_more()}</Button>
            </div>
          )}
        </div>
        )}
      </div>
      {sidebarScrollable && !allMachinesHidden && (
        <div ref={railPins} className="pointer-events-none absolute inset-x-0 bottom-0 ps-1 pe-1">
          {sidebarRows.flatMap((row, index) => row.kind === "section" ? [
            <div key={sidebarRowKey(row)} data-pin={row.section} className="pointer-events-auto invisible">{renderRailRow({ row, top: railTops[index], index })}</div>,
          ] : [])}
        </div>
      )}
      </div>
      <StatusStrip runtime={runtime} onDetails={() => machineSelection.openMachineSettings(null, "openresearch")} settingsOpen={settingsOpen} onSettings={() => machineSelection.openMachineSettings(null, "general")} />
    </aside>
  );

  return mobile ? (
    <Dialog.Root open={visible} onOpenChange={(open) => { if (!open) onCloseMobile(); }}>
      <Dialog.Portal container={portalContainer}>
        <Dialog.Backdrop className="fixed inset-0 z-70 bg-modal-backdrop" />
        <Dialog.Popup aria-modal="true" aria-label={m.chat_panel_show_sidebar()} className="mobile-rail-dialog fixed inset-y-0 start-0 z-80 outline-none">{rail}</Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  ) : visible ? rail : null;
}

