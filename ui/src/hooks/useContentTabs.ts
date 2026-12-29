import { useCallback, useRef, type Dispatch, type RefObject, type SetStateAction } from "react";
import { isDemoProjectId, type FirstAction, type Run } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import type { LogSeek } from "@/api/logWindow";
import type { CodeView } from "@/components/files/CodeTab";
import type { ExperimentView } from "@/components/runs/DetailDrawer";
import type { PaneNavigation } from "@/hooks/usePaneNavigation";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import { sideChatPanelWidth } from "@/utils/panelLayout";
import type { TabOpenIntent } from "@/utils/tabPreview";
import {
  type ContentTab,
  type FileViewDef,
  sameExpTab,
  type PlanViewDef,
  type SubagentViewDef,
  type SideChatViewDef,
  type CodeTabDef,
  sameCodeTab,
  type RightTab,
  rightTabKey,
  tabPane,
  withoutTab,
} from "@/utils/workspaceTabs";

export function useContentTabs({ rightTab, paneVisit, tabs, navigation, experiments, runs, setPanelWidth, reportFirstAction }: {
  rightTab: RightTab;
  paneVisit: RefObject<{ value: number }>;
  tabs: RightPaneTabs;
  navigation: PaneNavigation;
  experiments: LocalExperiment[];
  runs: Run[];
  setPanelWidth: Dispatch<SetStateAction<number>>;
  reportFirstAction: (action: FirstAction) => void;
}) {
  const { navigationRef, navigatePane } = navigation;
  const {
    openRightTab, forgetRightTab, setLogSeek, expTabs, setExpTabs, planTabs, setPlanTabs,
    subagentTabs, setSubagentTabs, sideTabs, setSideTabs, codeTabs, setCodeTabs,
  } = tabs;
  const runsRef = useRef(runs);
  runsRef.current = runs;
  const experimentsRef = useRef(experiments);
  experimentsRef.current = experiments;
  const reportFirstActionRef = useRef(reportFirstAction);
  reportFirstActionRef.current = reportFirstAction;

  const openExperimentTab = useCallback((
    id: string,
    view: ExperimentView = "overview",
    intent: TabOpenIntent = "preview",
    runId?: string,
  ) => {
    reportFirstActionRef.current("open_experiment");
    const tab = { id, view };
    setExpTabs((prev) => (prev.some((t) => sameExpTab(t, tab)) ? prev : [...prev, tab]));
    if (view !== "overview" && isDemoProjectId(navigationRef.current.projectId)) {
      setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
    }
    openRightTab(tab, intent, runId);
  }, [navigationRef, openRightTab, setExpTabs, setPanelWidth]);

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
    [navigationRef, openExperimentTab, paneVisit, setLogSeek],
  );

  const openExperimentNotes = useCallback((
    experimentId: string,
    intent: TabOpenIntent = "preview",
  ) => {
    const matches = experimentsRef.current.filter(
      (experiment) => experiment.id === experimentId || experiment.id.startsWith(experimentId),
    );
    if (matches.length === 1) openExperimentTab(matches[0].id, "overview", intent);
  }, [openExperimentTab]);

  const closeContentTab = useCallback((tab: Exclude<ContentTab, FileViewDef>) => {
    const key = rightTabKey(tab);
    if (![...expTabs, ...planTabs, ...subagentTabs, ...sideTabs, ...codeTabs].some((item) => rightTabKey(item) === key)) return;
    setExpTabs((prev) => withoutTab(prev, key));
    setPlanTabs((prev) => withoutTab(prev, key));
    setSubagentTabs((prev) => withoutTab(prev, key));
    setSideTabs((prev) => withoutTab(prev, key));
    setCodeTabs((prev) => withoutTab(prev, key));
    forgetRightTab(tab, rightTabKey(rightTab) === key);
  }, [codeTabs, expTabs, forgetRightTab, planTabs, rightTab, setCodeTabs, setExpTabs, setPlanTabs, setSideTabs, setSubagentTabs, sideTabs, subagentTabs]);

  const openPlanTab = useCallback((
    plan: string,
    sessionId: string,
    promptId: string,
    intent: TabOpenIntent = "preview",
  ) => {
    const tab: PlanViewDef = { kind: "plan", sessionId, promptId, plan };
    setPlanTabs((prev) => {
      const idx = prev.findIndex((t) => t.promptId === promptId);
      if (idx === -1) return [...prev, tab];
      const next = prev.slice();
      next[idx] = tab;
      return next;
    });
    openRightTab(tab, intent);
  }, [openRightTab, setPlanTabs]);

  const openSubagentTab = useCallback((
    sessionId: string,
    spawnPartId: string,
    label?: string,
    intent: TabOpenIntent = "preview",
  ) => {
    const tab: SubagentViewDef = { kind: "subagent", sessionId, spawnPartId, label };
    setSubagentTabs((prev) =>
      prev.some((t) => t.spawnPartId === tab.spawnPartId) ? prev : [...prev, tab],
    );
    openRightTab(tab, intent);
  }, [openRightTab, setSubagentTabs]);

  const openSideTab = useCallback((sessionId: string | null) => {
    const tab: SideChatViewDef = { kind: "side", sessionId };
    setSideTabs((prev) => prev.some((t) => t.sessionId === sessionId) ? prev : [...prev, tab]);
    setPanelWidth((width) => Math.max(width, sideChatPanelWidth()));
    openRightTab(tab, "keepOpen");
  }, [openRightTab, setPanelWidth, setSideTabs]);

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
      setCodeTabs((prev) =>
        prev.some((tab) => sameCodeTab(tab, opened))
          ? prev.map((tab) =>
            sameCodeTab(tab, opened) ? { ...tab, experimentId, view } : tab,
          )
          : [...prev, opened],
      );
      openRightTab(opened, intent);
    },
    [openRightTab, setCodeTabs],
  );

  const updateCodeTab = useCallback(
    (tab: CodeTabDef, patch: Partial<Omit<CodeTabDef, "code" | "branch">>) => {
      setCodeTabs((prev) =>
        prev.map((item) => (sameCodeTab(item, tab) ? { ...item, ...patch } : item)),
      );
      if (patch.view) navigatePane(tabPane({ ...tab, ...patch }));
    },
    [navigatePane, setCodeTabs],
  );

  return {
    openExperimentTab,
    closeContentTab,
    openRunPage,
    openRunLogs,
    openExperimentNotes,
    openPlanTab,
    openSubagentTab,
    openSideTab,
    openCodeTabForExperiment,
    updateCodeTab,
  };
}

export type ContentTabs = ReturnType<typeof useContentTabs>;
