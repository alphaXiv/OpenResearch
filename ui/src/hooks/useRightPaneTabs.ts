import { useCallback, useMemo, useRef, useState, type RefObject } from "react";
import { useHotkey } from "@tanstack/react-hotkeys";
import { DEMO_MAIN_SESSION_ID, DEMO_OVERVIEW_ARTIFACT } from "@/api/api";
import type { LogSeek } from "@/api/logWindow";
import type { WorktreeView } from "@/components/files/WorktreeTab";
import type { FileViewState } from "@/hooks/useFileViewState";
import type { OpenedContentFocus } from "@/hooks/useOpenedContentFocus";
import type { PaneNavigation } from "@/hooks/usePaneNavigation";
import { appHotkeys } from "@/utils/hotkeys";
import { closeTab, openTab, type TabOpenIntent } from "@/utils/tabPreview";
import type { TaskWorkspace } from "@/utils/workspaceState";
import {
  type ExpViewDef,
  type FileViewDef,
  sameFileTab,
  fileScrollKey,
  persistentRightTab,
  type PlanViewDef,
  type SubagentViewDef,
  type SideChatViewDef,
  type CodeTabDef,
  type RightTab,
  type ContentTab,
  rightTabKey,
  withoutTab,
  isPresent,
  type RightPaneSessionState,
  initialRightPaneSessionState,
  tabPane,
} from "@/utils/workspaceTabs";

export function useRightPaneTabs({ activeSessionId, rightTab, paneVisit, selectedRunId, panelOpen, navigation, focus, files, setActiveSwarmTabKey }: {
  activeSessionId: string | null;
  rightTab: RightTab;
  paneVisit: RefObject<{ value: number }>;
  selectedRunId: string | null;
  panelOpen: boolean;
  navigation: PaneNavigation;
  focus: OpenedContentFocus;
  files: FileViewState;
  setActiveSwarmTabKey: (key: string | null) => void;
}) {
  const { navigationRef, navigatePane, setRightTab, closePanel } = navigation;
  const { bodyRef, pendingTabFocus, pendingViewFocus } = focus;
  const { forgetFile, restoreFiles } = files;
  const [tabHistory, setTabHistory] = useState<RightTab[]>([]);
  const [logSeek, setLogSeek] = useState<(LogSeek & { runId: string; visit: number }) | null>(null);
  const openLogSeek = logSeek?.visit === paneVisit.current.value ? logSeek : null;
  const takeLogSeek = useCallback((taken: LogSeek) => setLogSeek((current) => current === taken ? null : current), []);
  const [experimentsTabOpen, setExperimentsTabOpen] = useState(false);
  const [filesTabOpen, setFilesTabOpen] = useState(false);
  const [artifactsTabOpen, setArtifactsTabOpen] = useState(false);
  const [terminalTabOpen, setTerminalTabOpen] = useState(false);
  const [terminalId, setTerminalId] = useState<string | null>(null);
  const [expTabs, setExpTabs] = useState<ExpViewDef[]>([]);
  const [fileTabs, setFileTabs] = useState<FileViewDef[]>([]);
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
  const [scope, setScope] = useState<"agent" | "project">("project");
  const [demoOverviewLeading, setDemoOverviewLeading] = useState(false);
  const currentRightPaneStateRef = useRef<RightPaneSessionState>(initialRightPaneSessionState());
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
    const { projectId, activeSessionId } = navigationRef.current;
    if (projectId && "path" in tab) forgetFile(fileScrollKey(projectId, activeSessionId, tab));
    const next = tabHistoryRef.current.filter((item) => rightTabKey(item) !== key);
    tabHistoryRef.current = next;
    setTabHistory(next);
  }, [navigationRef, forgetFile]);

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
  }, [setActiveSwarmTabKey, setRightTab]);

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
  }, [setActiveSwarmTabKey, pendingTabFocus, pendingViewFocus, retireRightTab, setContentTabOrder, setPreviewTab, navigatePane]);

  const promoteRightTab = useCallback((tab: RightTab) => {
    const { current } = previewTabRef;
    if (current && rightTabKey(current) === rightTabKey(tab)) setPreviewTab(null);
  }, [setPreviewTab]);

  const openFromRightTab = useCallback(
    (host: RightTab, open: () => void) => {
      promoteRightTab(host);
      open();
    },
    [promoteRightTab],
  );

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
    const fallback = contentState.fallbackKey
      ? next.find((item) => rightTabKey(item) === contentState.fallbackKey)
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
  }, [setContentTabOrder, setPreviewTab, setRightTab, closePanel, bodyRef, pendingTabFocus]);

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
  }), [rightTab, tabHistory, experimentsTabOpen, filesTabOpen, artifactsTabOpen, terminalTabOpen, terminalId, expTabs, fileTabs, planTabs, subagentTabs, sideTabs, codeTabs, contentTabOrder, previewTab, filesView, filesToggled, selectedRunId, scope, panelOpen, panelMax]);
  currentRightPaneStateRef.current = rightPaneState;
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
    setScope(state.scope);
    setPanelMax(state.panelMax);
    setDemoOverviewLeading(navigationRef.current.activeSessionId === DEMO_MAIN_SESSION_ID && state.fileTabs.some((tab) => sameFileTab(tab, { path: DEMO_OVERVIEW_ARTIFACT, source: "artifacts" })));
    restoreFiles(state.fileTabs, saved, restored);
  }, [setContentTabOrder, setPreviewTab, navigationRef, restoreFiles]);

  const onboardingOverviewTab =
    activeSessionId === DEMO_MAIN_SESSION_ID && demoOverviewLeading
      ? fileTabs.find(
        (tab) =>
          sameFileTab(tab, {
            path: DEMO_OVERVIEW_ARTIFACT,
            source: "artifacts",
          }),
      )
      : undefined;
  const leadingFileTabs = onboardingOverviewTab ? [onboardingOverviewTab] : [];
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
    .filter(isPresent);
  const homeTabs = [
    { id: "files" as const, open: filesTabOpen },
    { id: "terminal" as const, open: terminalTabOpen },
    { id: "artifacts" as const, open: artifactsTabOpen },
    { id: "experiments" as const, open: experimentsTabOpen },
  ].filter((tab) => tab.open);
  const visibleRightTabs: RightTab[] = [...leadingFileTabs, ...homeTabs.map((tab) => tab.id), ...orderedContentTabs];

  return {
    rightPaneState,
    currentRightPaneStateRef,
    applyWorkspace,
    visibleRightTabs,
    previewTab,
    selectRightTab,
    openRightTab,
    promoteRightTab,
    openFromRightTab,
    forgetRightTab,
    openLogSeek,
    setLogSeek,
    takeLogSeek,
    setExperimentsTabOpen,
    setFilesTabOpen,
    setArtifactsTabOpen,
    terminalTabOpen,
    setTerminalTabOpen,
    terminalId,
    setTerminalId,
    expTabs,
    setExpTabs,
    fileTabs,
    setFileTabs,
    planTabs,
    setPlanTabs,
    subagentTabs,
    setSubagentTabs,
    getSubagentExpansionState,
    sideTabs,
    setSideTabs,
    codeTabs,
    setCodeTabs,
    filesView,
    setFilesView,
    filesToggled,
    setFilesToggled,
    scope,
    setScope,
    panelMax,
    setPanelMax,
    setDemoOverviewLeading,
  };
}

export type RightPaneTabs = ReturnType<typeof useRightPaneTabs>;
