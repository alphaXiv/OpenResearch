import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { useQuery } from "@tanstack/react-query";
import { useHotkey, useHotkeys } from "@tanstack/react-hotkeys";
import { DEMO_MAIN_SESSION_ID, DEMO_OVERVIEW_ARTIFACT, isDemoProjectId, type FirstAction, type Run, type SwarmMember } from "@/api/api";
import type { LogSeek } from "@/api/logWindow";
import type { CodeView } from "@/components/files/CodeTab";
import { isHtmlFile } from "@/components/files/FileTypeIcon";
import type { ExperimentView } from "@/components/runs/DetailDrawer";
import type { SettingsTab } from "@/components/settings/SettingsPage";
import { useFileViews } from "./useFileViews";
import { useStableCallback } from "@/hooks/useStableCallback";
import type { TaskRoute } from "./useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { errorText } from "@/utils/errorText";
import { parseFilePath } from "@/utils/files/parseFilePath";
import { appHotkeys, tabJumpHotkeys } from "@/utils/hotkeys";
import { ltr } from "@/utils/i18n";
import { sideChatPanelWidth } from "@/utils/panelLayout";
import { showAlert } from "@/utils/showAlert";
import { openTab, type TabOpenIntent } from "@/utils/tabPreview";
import type { TaskWorkspace } from "@/utils/workspaceState";
import {
  applyPane,
  type CodeTabDef,
  type ContentTab,
  type FileViewDef,
  initialRightPaneSessionState,
  isPresent,
  paneTab,
  persistentFileTab,
  persistentRightTab,
  type RightPaneSessionState,
  type RightTab,
  rightTabKey,
  sameFileTab,
  type SubagentViewDef,
  tabPane,
  withoutTab,
  withTab,
} from "@/utils/workspaceTabs";

export type HtmlPopoverDef = { file: FileViewDef; sessionId: string };
export type RightPaneTabs = ReturnType<typeof useRightPaneTabs>;
type HomeTab = Extract<RightTab, string>;

export const SWARM_BOARD_TAB = "swarm:board";
const HOME_TABS = ["files", "terminal", "artifacts", "experiments"] as const;
const DEMO_OVERVIEW_TAB: FileViewDef = { path: DEMO_OVERVIEW_ARTIFACT, source: "artifacts" };

export function useRightPaneTabs(route: TaskRoute, shownSwarmId: string | null, setPanelWidth: Dispatch<SetStateAction<number>>) {
  const { projectId, activeSessionId, routeSessionId, pane, mainView, isTask, sessionsQuery, navigatePane } = route;
  const { call, api: { captureUiEvent }, queries: { listExperimentsQuery, listProjectsQuery, listRunsQuery }, queryClient } = useWorkspace();
  const project = useQuery(listProjectsQuery()).data?.find((item) => item.id === projectId);
  const files = useFileViews(route);

  const [state, setState] = useState(() => initialRightPaneSessionState());
  const stateRef = useRef(state);
  const update = useCallback((patch: Partial<RightPaneSessionState>) => {
    stateRef.current = { ...stateRef.current, ...patch };
    setState(stateRef.current);
  }, []);
  const setPanelMax = (panelMax: boolean) => {
    if (stateRef.current.panelMax !== panelMax) update({ panelMax });
  };
  const { fileTabs, sideTabs, codeTabs, previewTab, terminalId } = state;
  const [demoOverviewLeading, setDemoOverviewLeading] = useState(false);

  const [swarmTabs, setSwarmTabs] = useState<{ key: string; swarmId: string; member: SwarmMember | null }[]>([]);
  const [activeSwarmTabKey, setActiveSwarmTabKey] = useState<string | null>(null);
  const shownSwarmTabs = swarmTabs.filter((tab) => tab.swarmId === shownSwarmId);
  const activeSwarmTab = shownSwarmTabs.find((tab) => tab.key === activeSwarmTabKey) ?? null;

  const panelOpen = pane !== undefined || activeSwarmTab !== null;
  const [consumedLine, setConsumedLine] = useState<number | null>(null);
  const [lineJump, setLineJump] = useState(0);
  const paneKey = JSON.stringify(pane ?? null);
  const visitKey = `${route.href}\n${paneKey}\n${lineJump}`;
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
  const [htmlPopover, setHtmlPopover] = useState<HtmlPopoverDef | null>(null);
  useEffect(() => setHtmlPopover(null), [route.href]);
  const activeTabKey = activeSwarmTab?.key ?? rightTabKey(rightTab);
  const selectedRunId = pane?.kind === "experiment" ? pane.runId ?? null : null;
  const session = useMemo<RightPaneSessionState>(
    () => ({ ...state, rightTab: persistentRightTab(rightTab), selectedRunId, panelOpen }),
    [state, rightTab, selectedRunId, panelOpen],
  );

  useEffect(() => {
    if (!isTask || !routeSessionId || routeSessionId === activeSessionId) return;
    setActiveSwarmTabKey(null);
    navigatePane(pane ?? { kind: "side", sessionId: routeSessionId }, true);
  }, [isTask, routeSessionId, activeSessionId, pane, navigatePane]);

  const bodyRef = useRef<HTMLDivElement>(null);
  const pendingTabFocus = useRef<string | null>(null);
  const pendingViewFocus = useRef<SettingsTab | null>(null);
  const paneContent = () => bodyRef.current?.querySelector<HTMLElement>(".right-pane [data-workspace-content]");
  useLayoutEffect(() => {
    if (pendingTabFocus.current && panelOpen && mainView === "chat" && pendingTabFocus.current === activeTabKey) {
      const content = paneContent();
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
  const focusTab = (tab: RightTab, open: () => void) => {
    const key = rightTabKey(tab);
    pendingViewFocus.current = null;
    const content = panelOpen && mainView === "chat" && key === activeTabKey ? paneContent() : null;
    if (content) content.focus();
    pendingTabFocus.current = content ? null : key;
    open();
  };

  const reportFirstAction = useStableCallback((action: FirstAction) => {
    captureUiEvent({ name: "first_action", surface: isDemoProjectId(projectId) ? "demo" : "project", action });
  });
  useEffect(() => {
    if (mainView !== "chat") reportFirstAction("open_settings");
  }, [mainView, projectId, reportFirstAction]);

  const [logSeek, setLogSeek] = useState<(LogSeek & { runId: string; visit: number }) | null>(null);
  const takeLogSeek = useCallback((taken: LogSeek) => setLogSeek((current) => current === taken ? null : current), []);
  const subagentExpansions = useRef(new Map<string, Map<string, boolean>>());
  const subagentExpansionState = ({ sessionId, spawnPartId }: SubagentViewDef) => {
    const key = `${sessionId}:${spawnPartId}`;
    const expansions = subagentExpansions.current.get(key) ?? new Map<string, boolean>();
    subagentExpansions.current.set(key, expansions);
    return expansions;
  };

  const forgetTab = (tab: RightTab) => {
    const key = rightTabKey(tab);
    const { current } = stateRef;
    if (typeof tab === "object" && "spawnPartId" in tab) subagentExpansions.current.delete(`${tab.sessionId}:${tab.spawnPartId}`);
    update({
      expTabs: withoutTab(current.expTabs, key),
      fileTabs: withoutTab(current.fileTabs, key),
      planTabs: withoutTab(current.planTabs, key),
      subagentTabs: withoutTab(current.subagentTabs, key),
      sideTabs: withoutTab(current.sideTabs, key),
      codeTabs: withoutTab(current.codeTabs, key),
      contentTabOrder: current.contentTabOrder.filter((item) => item !== key),
      previewTab: current.previewTab && rightTabKey(current.previewTab) === key ? null : current.previewTab,
      tabHistory: withoutTab(current.tabHistory, key),
    });
  };
  const rememberTab = (tab: RightTab) =>
    update({ tabHistory: [...withoutTab(stateRef.current.tabHistory, rightTabKey(tab)), persistentRightTab(tab)] });

  const selectTab = (tab: RightTab) => {
    setActiveSwarmTabKey(null);
    rememberTab(tab);
    const next = tabPane(tab);
    navigatePane(next.kind === "file" ? { ...next, line: undefined } : next);
  };

  const openContentTab = (tab: ContentTab, intent: TabOpenIntent, runId?: string) => {
    setHtmlPopover(null);
    setActiveSwarmTabKey(null);
    const key = rightTabKey(tab);
    setLogSeek(null);
    pendingViewFocus.current = null;
    pendingTabFocus.current = key;
    const { contentTabOrder, previewTab: outgoing } = stateRef.current;
    const transition = openTab({ order: contentTabOrder, previewKey: outgoing ? rightTabKey(outgoing) : null }, key, intent);
    if (transition.replacedKey && outgoing && typeof outgoing !== "string") {
      if ("path" in outgoing) files.replace(outgoing);
      forgetTab(outgoing);
    }
    update({ contentTabOrder: [...transition.order] });
    if (transition.previewKey === null) update({ previewTab: null });
    else if (transition.previewKey === key) update({ previewTab: persistentRightTab(tab) });
    rememberTab(tab);
    navigatePane(tabPane(tab, runId));
  };

  const promoteTab = (tab: RightTab) => {
    const { current } = stateRef;
    if (current.previewTab && rightTabKey(current.previewTab) === rightTabKey(tab)) update({ previewTab: null });
  };
  const keepingOpen = (host: RightTab) => <Args extends unknown[]>(open: (...args: Args) => void) => (...args: Args) => {
    promoteTab(host);
    open(...args);
  };

  const closeTab = useStableCallback(async (tab: RightTab) => {
    const key = rightTabKey(tab);
    const wasSelected = rightTabKey(rightTab) === key;
    if (typeof tab === "string") {
      if (tab === "terminal") {
        if (terminalId) endTerminal(terminalId);
        update({ terminalId: null });
      }
      update({ [`${tab}TabOpen` as const]: false });
    } else {
      if (!contentTabs.has(key) || ("path" in tab && !await files.close(tab))) return;
      if ("path" in tab && sameFileTab(tab, DEMO_OVERVIEW_TAB)) setDemoOverviewLeading(false);
    }
    forgetTab(tab);
    if (!wasSelected) return;
    const fallback = stateRef.current.tabHistory.at(-1);
    const focusWasInPanel = document.activeElement?.closest(".right-pane");
    if (fallback) {
      if (focusWasInPanel) pendingTabFocus.current = rightTabKey(fallback);
      const next = tabPane(fallback);
      navigatePane(next.kind === "file" ? { ...next, line: undefined } : next);
    } else {
      if (focusWasInPanel) bodyRef.current?.querySelector<HTMLElement>(".chat-pane .composer-input .cm-content")?.focus();
      navigatePane(undefined);
      setPanelMax(false);
    }
  });

  const endTerminal = (id: string) => {
    call("projects.terminals.close", { id: projectId, terminal_id: id }, null).catch((error: unknown) =>
      showAlert(m.workspace_terminal_close_failed({ error: ltr(errorText(error)) }), "error"));
  };
  const restartTerminal = () => {
    if (terminalId) endTerminal(terminalId);
    update({ terminalId: crypto.randomUUID() });
  };

  const openHomeTab = useStableCallback((tab: HomeTab) => {
    if (tab === "experiments") reportFirstAction("open_experiment");
    update(applyPane(stateRef.current, { kind: "home", view: tab }));
    selectTab(tab);
  });
  const focusHomeTab = (tab: HomeTab) => focusTab(tab, () => {
    if (tab === "files") update({ filesView: "files" });
    openHomeTab(tab);
  });

  const openExperiment = useStableCallback((id: string, view: ExperimentView = "overview", intent: TabOpenIntent = "preview", runId?: string) => {
    reportFirstAction("open_experiment");
    const tab = { id, view };
    update({ expTabs: withTab(stateRef.current.expTabs, tab) });
    if (view !== "overview" && isDemoProjectId(projectId)) widenPanel();
    openContentTab(tab, intent, runId);
  });
  const widenPanel = () => setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
  const cachedExperiments = () => queryClient.getQueryData(listExperimentsQuery(projectId).queryKey) ?? [];
  const openExperimentNotes = useStableCallback((experimentId: string, intent: TabOpenIntent = "preview") => {
    const matches = cachedExperiments().filter((experiment) => experiment.id.startsWith(experimentId));
    if (matches.length === 1) openExperiment(matches[0].id, "overview", intent);
  });
  const selectRun = (runId: string | null) => {
    if (pane?.kind === "experiment") navigatePane({ ...pane, runId: runId ?? undefined });
  };
  const openRunPage = useStableCallback((run: Run, intent: TabOpenIntent) => openExperiment(run.experimentId, "overview", intent, run.id));
  const openRunLogs = useStableCallback((runId: string, intent: TabOpenIntent = "preview", seek?: LogSeek) => {
    const matches = (queryClient.getQueryData(listRunsQuery(projectId).queryKey) ?? []).filter((run) => run.id.startsWith(runId));
    if (matches.length !== 1) return;
    const [run] = matches;
    const here = pane?.kind === "experiment" && pane.experimentId === run.experimentId && pane.view === "terminal" && pane.runId === run.id;
    openExperiment(run.experimentId, "terminal", intent, run.id);
    if (seek && cachedExperiments().some((experiment) => experiment.id === run.experimentId)) {
      setLogSeek({ ...seek, runId: run.id, visit: paneVisit.current.value + (here ? 0 : 1) });
    }
  });

  const openFileTab = (tab: FileViewDef, intent: TabOpenIntent) => {
    if (tab.line != null) setLineJump((value) => value + 1);
    files.open(tab, isFileTabOpen(tab));
    update({ fileTabs: withTab(stateRef.current.fileTabs, persistentFileTab(tab), true) });
    openContentTab(tab, intent);
  };
  const fileTab = (path: string, sessionId?: string, line?: number, exp?: string, ref?: string, displayBranch?: string) => {
    const tab = parseFilePath(path, project?.repoPath, sessionId, project?.artifactsDir ?? project?.filesDir, project?.slug);
    if (!tab) return null;
    if (tab.source !== "artifacts" && tab.source !== "abs") {
      const experiment = exp ? cachedExperiments().find((item) => item.id === exp || (exp.length >= 6 && item.id.startsWith(exp))) : undefined;
      tab.ref = ref ?? experiment?.branchName;
      if (!tab.ref) tab.branchLabel = displayBranch;
    }
    if (line != null) tab.line = line;
    return tab;
  };
  const openFile = useStableCallback((
    path: string, sessionId?: string, line?: number, exp?: string, ref?: string, intent: TabOpenIntent = "preview", displayBranch?: string,
  ) => {
    const tab = fileTab(path, sessionId, line, exp, ref, displayBranch);
    if (tab) openFileTab(tab, intent);
  });
  const isFileTabOpen = (file: FileViewDef) => stateRef.current.fileTabs.some((item) => sameFileTab(item, file));
  const openChatFile = useStableCallback((
    path: string, sessionId: string | undefined, line: number | undefined, exp: string | undefined, ref: string | undefined, intent: TabOpenIntent,
  ) => {
    const file = fileTab(path, sessionId, line, exp, ref);
    if (!file) return;
    const chatId = htmlPopover?.sessionId ?? sessionId;
    if (!chatId || line != null || !isHtmlFile(file.path)) {
      openFileTab(file, intent);
      return;
    }
    if (file.source === "artifacts" && sessionId !== activeSessionId) file.sessionId = sessionId;
    files.open(file, isFileTabOpen(file));
    setHtmlPopover({ file, sessionId: chatId });
  });
  const closeHtmlPopover = async () => {
    if (htmlPopover && (isFileTabOpen(htmlPopover.file) || await files.close(htmlPopover.file))) setHtmlPopover(null);
  };
  const moveHtmlPopoverToPanel = () => {
    if (htmlPopover) openFileTab(htmlPopover.file, "keepOpen");
  };
  const openArtifact = (path: string, editing = false) => {
    const tab: FileViewDef = { path, source: "artifacts" };
    if (editing) files.bufferOf(tab).setEditing(true);
    openFileTab(tab, "keepOpen");
  };

  const openPlan = useStableCallback((plan: string, sessionId: string, promptId: string, intent: TabOpenIntent = "preview") => {
    const tab = { kind: "plan" as const, sessionId, promptId, plan };
    update({ planTabs: withTab(stateRef.current.planTabs, tab, true) });
    openContentTab(tab, intent);
  });
  const openSubagent = useStableCallback((sessionId: string, spawnPartId: string, label?: string, intent: TabOpenIntent = "preview") => {
    const tab: SubagentViewDef = { kind: "subagent", sessionId, spawnPartId, label };
    update({ subagentTabs: withTab(stateRef.current.subagentTabs, tab) });
    openContentTab(tab, intent);
  });
  const openCode = (experimentId: string, branch: string, view: CodeView = "files", intent: TabOpenIntent = "preview") => {
    const existing = stateRef.current.codeTabs.find((tab) => tab.branch === branch);
    const tab: CodeTabDef = { code: true, experimentId, branch, view, toggled: existing?.toggled ?? new Set() };
    update({ codeTabs: withTab(stateRef.current.codeTabs, tab, true) });
    openContentTab(tab, intent);
  };
  const updateCode = (tab: CodeTabDef, patch: Partial<Pick<CodeTabDef, "view" | "toggled">>) => {
    update({ codeTabs: withTab(stateRef.current.codeTabs, { ...tab, ...patch }, true) });
    if (patch.view) navigatePane(tabPane({ ...tab, ...patch }));
  };

  const [sideComposerFocusNonce, setSideComposerFocusNonce] = useState(0);
  const focusSideComposer = () => setSideComposerFocusNonce((nonce) => nonce + 1);
  const openSide = (sessionId: string | null) => {
    const tab = { kind: "side" as const, sessionId };
    update({ sideTabs: withTab(stateRef.current.sideTabs, tab) });
    widenPanel();
    openContentTab(tab, "keepOpen");
  };
  const focusSide = useStableCallback((sessionId: string | null) => {
    focusSideComposer();
    openSide(sessionId);
  });
  useEffect(() => {
    const live = sessionsQuery.data;
    if (!live) return;
    for (const tab of sideTabs) if (tab.sessionId !== null && !live.some((item) => item.id === tab.sessionId)) void closeTab(tab);
  }, [sessionsQuery.data, sideTabs, closeTab]);

  const openSwarmTab = useStableCallback((swarmId: string, member: SwarmMember | null = null) => {
    const key = member ? `swarm:member:${member.sessionId}` : SWARM_BOARD_TAB;
    const tab = { key, swarmId, member };
    setSwarmTabs((prev) => {
      const rest = prev.filter((item) => item.swarmId !== swarmId || item.key !== key);
      return member ? [...rest, tab] : [tab, ...rest];
    });
    setHtmlPopover(null);
    setActiveSwarmTabKey(key);
    widenPanel();
  });
  const closeSwarmTab = useStableCallback((swarmId: string, key: string) => {
    setSwarmTabs((prev) => prev.filter((tab) => tab.swarmId !== swarmId || tab.key !== key));
    if (activeSwarmTab?.swarmId !== swarmId || activeSwarmTab.key !== key) return;
    setActiveSwarmTabKey(null);
    if (!pane) setPanelMax(false);
  });

  const contentTabs = new Map<string, ContentTab>();
  for (const tab of [...state.expTabs, ...fileTabs, ...state.planTabs, ...state.subagentTabs, ...sideTabs, ...codeTabs]) {
    contentTabs.set(rightTabKey(tab), tab);
  }
  const leadingTab = activeSessionId === DEMO_MAIN_SESSION_ID && demoOverviewLeading
    ? fileTabs.find((tab) => sameFileTab(tab, DEMO_OVERVIEW_TAB))
    : undefined;
  const visibleTabs: RightTab[] = [
    ...(leadingTab ? [leadingTab] : []),
    ...HOME_TABS.filter((tab) => state[`${tab}TabOpen` as const]),
    ...state.contentTabOrder.map((key) => contentTabs.get(key)).filter(isPresent).filter((tab) => tab !== leadingTab),
  ];
  const canSwitchTabs = panelOpen && mainView === "chat" && visibleTabs.length > 0;
  const focusVisibleTab = (tab: RightTab) => focusTab(tab, () => selectTab(tab));
  const cycleTab = (direction: number) => {
    const current = visibleTabs.findIndex((tab) => rightTabKey(tab) === rightTabKey(rightTab));
    focusVisibleTab(visibleTabs[(current + direction + visibleTabs.length) % visibleTabs.length]);
  };
  useHotkey(
    appHotkeys["tab.keepOpen"],
    () => promoteTab(rightTab),
    { enabled: previewTab !== null && rightTabKey(previewTab) === rightTabKey(rightTab), ignoreInputs: true },
  );
  useHotkeys([
    { hotkey: appHotkeys["tab.next"], callback: () => cycleTab(1) },
    { hotkey: appHotkeys["tab.previous"], callback: () => cycleTab(-1) },
    { hotkey: appHotkeys["tab.nextArrow"], callback: () => cycleTab(1) },
    { hotkey: appHotkeys["tab.previousArrow"], callback: () => cycleTab(-1) },
    ...tabJumpHotkeys.map((hotkey, index) => ({
      hotkey,
      callback: () => focusVisibleTab(visibleTabs[index]),
      options: { enabled: canSwitchTabs && index < visibleTabs.length },
    })),
  ], { enabled: canSwitchTabs, capture: true, preventDefault: "always", ignoreInputs: false });

  const restore = useStableCallback((next: RightPaneSessionState, saved: TaskWorkspace | undefined, restored: boolean) => {
    const { planTabs } = stateRef.current;
    update({
      ...next,
      planTabs: next.planTabs.map((tab) => ({ ...tab, plan: planTabs.find((item) => item.sessionId === tab.sessionId && item.promptId === tab.promptId)?.plan ?? "" })),
    });
    setDemoOverviewLeading(activeSessionId === DEMO_MAIN_SESSION_ID && next.fileTabs.some((tab) => sameFileTab(tab, DEMO_OVERVIEW_TAB)));
    files.restore(next.fileTabs, restored ? saved : undefined);
  });

  return {
    ...session,
    session,
    rightTab,
    activeTabKey,
    visibleTabs,
    files,
    bodyRef,
    pendingTabFocus,
    pendingViewFocus,
    logSeek: logSeek?.visit === paneVisit.current.value ? logSeek : null,
    takeLogSeek,
    subagentExpansionState,
    sideComposerFocusNonce,
    focusSideComposer,
    shownSwarmTabs,
    activeSwarmTab,
    setActiveSwarmTabKey,
    setSwarmTabs,
    setConsumedLine,
    update,
    setPanelMax,
    restore,
    widenPanel,
    selectTab,
    promoteTab,
    keepingOpen,
    closeTab,
    forgetTab,
    restartTerminal,
    openHomeTab,
    focusHomeTab,
    openExperiment,
    openExperimentNotes,
    selectRun,
    openRunPage,
    openRunLogs,
    openFile,
    openChatFile,
    htmlPopover,
    closeHtmlPopover,
    moveHtmlPopoverToPanel,
    openArtifact,
    openPlan,
    openSubagent,
    openCode,
    updateCode,
    openSide,
    focusSide,
    openSwarmTab,
    closeSwarmTab,
  };
}
