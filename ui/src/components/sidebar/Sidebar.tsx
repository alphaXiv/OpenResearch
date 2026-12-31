import { useCallback, useContext, useEffect, useRef, useState, type RefObject } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { noop, useQueries, useQuery } from "@tanstack/react-query";
import { FolderPlus, SquarePen } from "lucide-react";
import { isDemoProjectId, DEMO_EXPERIMENT_LABELS, DEMO_PROJECT_ID, type ChatSession, type Project, type RuntimeInfo, type SidebarChatCursor, type Swarm } from "@/api/api";
import { chatStatus, chatStatusWorking } from "@/utils/chat/chatStatus";
import { markDemoSessionRead } from "@/utils/chat/demoSessionState";
import { errorText } from "@/utils/errorText";
import { useMachines } from "@/hooks/useMachines";
import { useInboxCleanup } from "./useInboxCleanup";
import { useSidebarKeyboard } from "./useSidebarKeyboard";
import { useSidebarRail } from "./useSidebarRail";
import { useSidebarSessionEdits } from "./useSidebarSessionEdits";
import { m } from "@/paraglide/messages.js";
import { sortsAfter, useSidebarLists } from "@/queries/chat";
import { mutPatchChatSession } from "@/mutations/chat";
import { mutCreateScratchProject } from "@/mutations/projects";
import { usable } from "@/components/layout/RemoteRuntime";
import type { ShownRun } from "@/api/runMonitorTypes";
import { DONE_PREVIEW_HEIGHT, UNNAMED_GROUP, fitSidebarRows, groupKey, machinePrefix, pinKey, sidebarRowHeight, sidebarRowKey, type InboxChat, type SidebarMachine, type SidebarRow } from "@/utils/sidebarLayout";
import { hasStoredSidebarGrouping, useSidebarGrouping, useWorkingPlace, type SidebarGrouping } from "@/utils/sidebarPrefs";
import { useTitleReveals } from "@/hooks/useTitleReveals";
import { useWorkspace, WorkspaceContext } from "@/hooks/useWorkspace";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { getTaskWorkspace, parseDestination, taskLocation } from "@/utils/workspaceState";
import { defaultTaskWorkspace } from "@/utils/workspaceTabs";
import { RailHeader } from "@/components/layout/Header";
import { projectLabel, showCreateProject } from "@/components/projects/NoProject";
import { showAlert } from "@/utils/showAlert";
import { SidebarHostRow } from "./SidebarHostRow";
import { SidebarProjectFilter } from "./SidebarProjectFilter";
import { StatusStrip } from "./StatusStrip";
import { canUpdate } from "@/components/layout/WorkspaceConnection";
import { Button, IconButton, Spinner, Tooltip } from "@/components/ui";
import { MachineStatusRow, SidebarProjectCard, SidebarSessionRow, SidebarViewMenu, type CardHover, type SessionFilter, type SidebarActions } from "./SidebarRows";
import { SidebarSectionRow } from "./SidebarSectionRow";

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

const matchesFilter = (filter: SessionFilter, archived: boolean) =>
  filter === "all" ? true : filter === "archived" ? archived : !archived;

const retryList = (query: { isFetchNextPageError: boolean; fetchNextPage: () => Promise<unknown>; refetch: () => Promise<unknown> }) => {
  void (query.isFetchNextPageError ? query.fetchNextPage() : query.refetch());
};

const newestFirst = (activity: Map<string, number>) => (a: Project, b: Project) =>
  Math.max(activity.get(b.id) ?? 0, b.updatedAt) - Math.max(activity.get(a.id) ?? 0, a.updatedAt);

const FILTER_KEY = "sidebar-project-filter";

function readStrings(key: string, fallback: string): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(key) ?? fallback);
    return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
  } catch { return []; }
}

function useStoredStrings(key: string, fallback = "[]") {
  const [strings, setStrings] = useState(() => readStrings(key, fallback));
  const toggle = (value: string) => {
    const next = strings.includes(value) ? strings.filter((item) => item !== value) : [...strings, value];
    setStrings(next);
    try { localStorage.setItem(key, JSON.stringify(next)); } catch {}
  };
  return [strings, toggle] as const;
}

function useSidebarSwarms(sidebarProjects: Project[], reachableSidebarMachines: SidebarMachine[]) {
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

export function Sidebar({ runtime, visible, mobile, width, onResize, onCollapse, onCloseMobile, newChatRef }: {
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
  const { captureUiEvent } = workspace.api;
  const { listProjectsQuery, listProjectActivityQuery, listChatSessionsQuery, listChatShownRunsQuery, getUiStateQuery } = workspace.queries;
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
  const titleReveals = useTitleReveals();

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
  const [filteredProjectId, setFilteredProjectId] = useState<string | null>(() => {
    try { return localStorage.getItem(FILTER_KEY) || null; }
    catch { return null; }
  });
  const [collapsedInbox, toggleSection] = useStoredStrings("sidebar-inbox-collapsed", '["done"]');
  const [pinnedProjects, togglePinned] = useStoredStrings("sidebar-pinned-projects");
  const [collapsedProjects, toggleCollapsed] = useStoredStrings("sidebar-collapsed-projects");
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
    if (!body) return undefined;
    const resize = () => setRailHeight(body.clientHeight);
    const observer = new ResizeObserver(resize);
    observer.observe(body);
    resize();
    return () => { observer.disconnect(); railBodyRef.current = null; };
  }, []);
  const recentActivity = new Map(projectActivity.map((activity) => [activity.projectId, activity.lastActivityAt]));
  const byRecency = newestFirst(recentActivity);
  const currentProject = sidebarProjects.find((project) => project.id === openProjectId);
  const chatCounts = new Map(projectActivity.map((activity) => [activity.projectId, activity.totalAgents]));
  const unnamedProjects = sidebarProjects.filter((project) => project.unnamed && (project.id === openProjectId || chatCounts.get(project.id))).sort(byRecency);
  const pinned = (machine: SidebarMachine | null, project: Project) => Number(pinnedProjects.includes(pinKey(machine, project)));
  const sortedProjects = sidebarProjects.filter((project) => !project.unnamed)
    .sort((a, b) => pinned(null, b) - pinned(null, a) || byRecency(a, b));
  const ownMachineVisible = machineSelection.oneMachine || machineSelection.isMachineVisible("local");
  const filteredProject = ownMachineVisible ? sortedProjects.find((project) => project.id === filteredProjectId) ?? null : null;
  const showFromTop = () => {
    setSidebarExpandedAll(false);
    setChatLimits({});
    if (railBodyRef.current) railBodyRef.current.scrollTop = 0;
  };
  const selectProjectFilter = (next: string | null) => {
    setFilteredProjectId(next);
    try {
      if (next) localStorage.setItem(FILTER_KEY, next);
      else localStorage.removeItem(FILTER_KEY);
    } catch {}
    showFromTop();
  };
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
  const shownUnnamed = unnamedProjects.slice(0, unnamedLimit);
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
    setSidebarGrouping(returning ? "projects" : "inbox");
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
  const { swarmsBySession, swarmCompanions } = useSidebarSwarms(sidebarProjects, reachableSidebarMachines);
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
        const byOtherRecency = newestFirst(new Map(activity.map((row) => [row.projectId, row.lastActivityAt])));
        const counts = new Map(activity.map((row) => [row.projectId, row.totalAgents]));
        const openHere = openRoute.machine === machine.id ? openDestination?.projectId : undefined;
        const unnamed = machine.projects.filter((project) => project.unnamed && (project.id === openHere || counts.get(project.id))).sort(byOtherRecency);
        const shownUnnamed = unnamed.slice(0, chatLimits[`${machinePrefix(machine)}${UNNAMED_GROUP}`] ?? 6);
        const open = unnamed.find((project) => project.id === openHere);
        if (open && !shownUnnamed.includes(open)) shownUnnamed.push(open);
        const named = machine.projects.filter((project) => !project.unnamed).sort((a, b) => pinned(machine, b) - pinned(machine, a) || byOtherRecency(a, b));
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
      if (listReachable(index)) void queryClient.infiniteQuery(listed.queries.listSidebarChatSessionsQuery("archived")).catch(noop);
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
    (machine?.workspace ?? workspace).requests.newChat.send({ projectId, newProject: newProject || unnamed });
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
    const { owner } = machineSelection;
    const sessionsKey = owner.queries.listRemoteSessionsQuery().queryKey;
    const [failure] = await Promise.all([
      queryClient.query({ ...listProjectActivityQuery(), staleTime: 0 }).then(() => null, (error: unknown) => error),
      owner.queryClient.refetchQueries({ queryKey: sessionsKey, exact: true }),
    ]);
    const connected = new Set(owner.queryClient.getQueryData(sessionsKey)?.filter((session) => usable(session.status)).map((session) => session.id));
    const reachableMachines = sidebarMachines.filter((machine) => machine.status === null || connected.has(machine.id));
    const latest = [{ machine: null, workspace }, ...reachableMachines.map((machine) => ({ machine, workspace: machine.workspace }))]
      .flatMap(({ machine, workspace: { queries } }) => (queryClient.getQueryData(queries.listProjectActivityQuery().queryKey) ?? [])
        .map((row) => ({ machine, projectId: row.projectId, at: row.lastActivityAt })))
      .reduce<{ machine: SidebarMachine | null; projectId: string; at: number } | null>((current, item) => !current || item.at > current.at ? item : current, null);

    if (latest) startChatIn(latest.machine, latest.projectId);
    else if (openProjectId) startChatIn(null, openProjectId);
    else if (failure) showAlert(errorText(failure), "error");
    else startNewProject();
  };
  newChatRef.current = () => { void startNewTask(); };

  const { setArchived, removeSession } = useSidebarSessionEdits({ sidebarProjects, isOpen, showOn });

  const sessionWaiting = (session: ChatSession) => session.awaitingInput === true;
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
      .sort((a, b) => b.session.updatedAt - a.session.updatedAt)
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
        .sort((a, b) => b.updatedAt - a.updatedAt);
      const chatLimit = filteredProject ? Infinity : (chatLimits[group] ?? 6);
      let shown = matching.slice(0, chatLimit);
      const selected = matching.find((session) => isOpen(machine, session.id));
      if (selected && !shown.includes(selected)) shown = [...shown.slice(0, chatLimit - 1), selected];
      const collapsed = collapsedProjects.includes(group);
      const projectIsBusy = matching.some((session) => (session.busy && !sessionWaiting(session)) || chatSwarm({ machine, project, session })?.status === "running");
      sidebarRows.push({ kind: "project", machine, project, collapsed, busy: collapsed && projectIsBusy });
      if (collapsed) return;
      shown.forEach((session) => sidebarRows.push({ kind: "chat", machine, project, session }));
      if (!filteredProject && matching.length > 6) sidebarRows.push({ kind: "more", machine, project });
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
        pushProjectRows(queriedProjectEntries.filter((entry) => entry.machine?.host === host), unnamed, machine);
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
    return [...byId.values()].filter(shown).sort((a, b) => b.updatedAt - a.updatedAt).flatMap((session) => {
      const project = projects.find((project) => project.id === session.projectId);
      return project ? [{ machine, project, session }] : [];
    });
  };
  const inboxChats = async () => {
    if (filteredProject) {
      const read = (await queryClient.query({ ...listChatSessionsQuery(filteredProject.id), staleTime: 0 })).filter(sidebarListed);
      const fetched = new Set(read.map((session) => session.id));
      return listedChats(read.filter((session) => !session.archived), false).filter((chat) => fetched.has(chat.session.id) && !atWork(chat));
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
      return listedChats(read, false, machine).filter((chat) => fetched.has(chat.session.id) && !atWork(chat));
    }));
    return lists.flat().sort((a, b) => b.session.updatedAt - a.session.updatedAt);
  };
  const { markBelowDone, markIdleDone, offerInboxCleanup } = useInboxCleanup({ inboxChats, setArchived });
  const machinesChats = (lists: typeof openLists, archived: boolean) => {
    const chats = lists.flatMap((list, index) => {
      if (!listReachable(index)) return [];
      return listedChats(list.data?.pages.flatMap((page) => page.sessions) ?? EMPTY_SESSIONS, archived, index ? sidebarMachines[index - 1] : null);
    });
    const cursors = lists.flatMap((list, index) => listReachable(index) ? list.data?.pages.at(-1)?.next ?? [] : []);
    const frontier = cursors.length ? cursors.reduce((newest, cursor) => sortsAfter(newest, cursor) ? cursor : newest) : null;
    const shown = frontier ? chats.filter((chat) => isOpen(chat.machine, chat.session.id) || chat.session.busy || atWork(chat) || !sortsAfter(chat.session, frontier)) : chats;
    return shown.sort((a, b) => b.session.updatedAt - a.session.updatedAt);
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
    const working = open.filter(atWork);
    working.sort((a, b) => b.session.createdAt - a.session.createdAt);
    const waiting = open.filter((chat) => !working.includes(chat));

    const pushSection = (section: "inbox" | "working", chats: typeof open, count = chats.length) => {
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
      const count = openTotal === undefined ? waiting.length : Math.max(waiting.length, openTotal - working.length);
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
  const initialRows = sidebarScrollable ? [] : fitSidebarRows(sidebarRows, railHeight, railActiveId);
  const showProjectMore = sidebarGrouping === "projects" && !sidebarExpanded && !filteredProject && (
    (ownMachineVisible && shownProjects.length < sortedProjects.length) || (!sidebarScrollable && initialRows.length < sidebarRows.length)
  );
  const defaultRows = !sidebarScrollable && showProjectMore
    ? fitSidebarRows(sidebarRows, Math.max(0, railHeight - 38), railActiveId) : initialRows;
  const defaultRowsHeight = defaultRows.reduce((height, row) => height + sidebarRowHeight(row), 0);
  const railFilter = `${filteredProject?.id ?? ""}\0${allMachineKeys.filter(machineSelection.isMachineVisible).join("\0")}`;
  const { sidebarVirtualizer, sidebarVirtualItems, railTops, railGap, railGhosts, railPins, railStickyBottom, revealSection } = useSidebarRail({
    sidebarRows, inboxEnd, sidebarGrouping, railFilter, sidebarScrollable, visible, railBodyRef, railHeight, focusedSidebarRow,
  });
  const moveSidebarFocus = useSidebarKeyboard({ rows: sidebarScrollable ? sidebarRows : defaultRows, railTops, sidebarScrollable, railBodyRef, setFocusedSidebarRow });
  const lastVisibleIndex = sidebarVirtualizer.range?.endIndex ?? -1;
  const listReachableRef = useRef(listReachable);
  listReachableRef.current = listReachable;
  useEffect(() => {
    if (!visible || sidebarGrouping === "projects" || filteredProject) return;
    const page = (query: typeof flatSessions, end: number) => {
      if (lastVisibleIndex >= end - 6 && query.hasNextPage && !query.isFetching && !query.isError) void query.fetchNextPage();
    };
    if (!collapsedInbox.includes("inbox")) openLists.forEach((list, index) => { if (listReachableRef.current(index)) page(list, openEnd); });
    if (doneExpanded) doneLists.forEach((list, index) => { if (listReachableRef.current(index)) page(list, sidebarRows.length); });
  }, [sidebarGrouping, filteredProject, visible, lastVisibleIndex, openEnd, openLists, collapsedInbox, doneExpanded, doneLists, sidebarRows.length]);
  const sidebarMachine = (id: string | null) => sidebarMachines.find((machine) => machine.id === id) ?? null;
  const actions: SidebarActions = {
    toggleProjectCollapsed: (project, machine) => toggleCollapsed(groupKey(sidebarMachine(machine), project)),
    pinProject: (project, machine) => togglePinned(pinKey(sidebarMachine(machine), project)),
    projectRemoved: (project, machine) => {
      if ((machine ?? "local") === openRoute.machine && project.id === openDestination?.projectId) showOn(machine ?? "local", "/projects");
    },
    openProjectSettings: (project, machine) => showOn(machine ?? "local", `/projects/${encodeURIComponent(project.id)}/settings/project`),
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
        captureUiEvent({ name: "demo_experiment_started", kind: "curated", experiment });
        captureUiEvent({ name: "first_action", surface: "demo", action: "open_experiment" });
      }
    },
    openExperiment: (s, targetProjectId, experimentId, machine) => {
      showOn(machine ?? "local", taskLocation(targetProjectId, targetProjectId === s.projectId ? s.id : null, { kind: "experiment", experimentId, view: "overview" }));
    },
    rename: (s, title, machine) => mutPatchChatSession.run(sidebarMachine(machine)?.workspace ?? workspace, s, { title }),
    setArchived: (s, archived, working, machine) => setArchived(s, archived, working, sidebarMachine(machine)),
    markBelowDone: (session, machine) => void markBelowDone(session, sidebarMachine(machine)),
    markIdleDone,
    moveToProject: (s, project, machine) => {
      const target = sidebarMachine(machine);
      if (target) showOn(target.id, taskLocation(project.id, s.id));
      showCreateProject(target?.workspace ?? workspace, project, s);
    },
    remove: (s, machine) => removeSession(s, sidebarMachine(machine)),
  };
  const sidebarActions = useRef(actions);
  sidebarActions.current = actions;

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
      const toggle = () => {
        const body = railBodyRef.current;
        const pinnedRow = body && top + sidebarRowHeight(row) > body.scrollTop + body.clientHeight - railStickyBottom(row.section) + 1;
        if (row.collapsed || !pinnedRow) toggleSection(row.section);
        if (row.collapsed || pinnedRow) revealSection(row);
      };
      return (
        <SidebarSectionRow
          key={sidebarRowKey(row)}
          row={row}
          index={index}
          onToggle={toggle}
          onFocus={() => setFocusedSidebarRow(sidebarRowKey(row))}
          prefetchDone={prefetchDone}
        />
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
            {sessionRow({ machine: rowMachine, project, session: s }, row.kind === "inbox" ? "inbox" : row.kind === "done" ? "done" : "list", row.kind === "inbox" && row.section === "inbox" && (!row.machine?.status || usable(row.machine.status)))}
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
    <aside style={mobile ? undefined : { width }} className={`session-rail [--border:var(--material-border)] [--border-variant:var(--material-border-variant)] ${mobile ? "size-full" : ""} relative shrink-0 flex flex-col bg-background min-h-0 [&_.rail-body]:flex-1 [&_.rail-body]:min-h-0 [&_.rail-body]:pt-0 [&_.rail-body]:pb-0 [&_.rail-body]:ps-1 [&_.rail-body]:pe-1 border-e border-e-border overflow-visible`}>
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
            showFromTop();
          }} workingPlace={workingPlace} onWorkingPlaceChange={setWorkingPlace} />
        </div>
      </div>
      <div className="relative flex-1 min-h-0"
        onKeyDown={moveSidebarFocus}>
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
      <StatusStrip runtime={runtime} onDetails={() => { void machineSelection.openMachineSettings(null, "openresearch"); }} settingsOpen={settingsOpen} onSettings={() => { void machineSelection.openMachineSettings(null, "general"); }} />
    </aside>
  );

  return mobile ? (
    <Dialog.Root open={visible} onOpenChange={(open) => { if (!open) onCloseMobile(); }}>
      <Dialog.Portal container={portalContainer}>
        <Dialog.Backdrop className="fixed inset-0 z-70 bg-modal-backdrop" />
        <Dialog.Popup aria-modal="true" aria-label={m.chat_panel_show_sidebar()} className="mobile-rail-dialog fixed inset-y-0 start-0 z-80 w-[min(20rem,calc(100vw-2.5rem))] bg-background pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)] outline-none">{rail}</Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  ) : visible ? rail : null;
}
