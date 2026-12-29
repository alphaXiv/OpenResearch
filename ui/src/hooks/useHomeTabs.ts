import { useCallback, useEffect, useState } from "react";
import type { FirstAction } from "@/api/api";
import type { SettingsTab } from "@/components/settings/SettingsPage";
import type { PaneNavigation } from "@/hooks/usePaneNavigation";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { errorText } from "@/utils/errorText";
import { ltr } from "@/utils/i18n";
import { showAlert } from "@/utils/showAlert";
import type { RightTab } from "@/utils/workspaceTabs";

export function useHomeTabs({ projectId, activeSessionId, mainView, panelOpen, rightTab, tabs, navigation, setActiveSwarmTabKey, reportFirstAction }: {
  projectId: string;
  activeSessionId: string | null;
  mainView: "chat" | SettingsTab;
  panelOpen: boolean;
  rightTab: RightTab;
  tabs: RightPaneTabs;
  navigation: PaneNavigation;
  setActiveSwarmTabKey: (key: string | null) => void;
  reportFirstAction: (action: FirstAction) => void;
}) {
  const { closeProjectTerminal } = useWorkspace().api;
  const { navigationRef, navigatePane } = navigation;
  const {
    selectRightTab, forgetRightTab, setExperimentsTabOpen, setFilesTabOpen, setArtifactsTabOpen,
    terminalTabOpen, setTerminalTabOpen, terminalId, setTerminalId,
  } = tabs;
  const [terminalStartedFor, setTerminalStartedFor] = useState<string | null>(null);
  const [setupRun, setSetupRun] = useState<{ command: string; path: string; attempt: number } | null>(null);

  const openExperimentsTab = useCallback((replace = false) => {
    if (replace && (!navigationRef.current.isTask || navigationRef.current.pane)) return;
    if (!replace) setActiveSwarmTabKey(null);
    reportFirstAction("open_experiment");
    setExperimentsTabOpen(true);
    navigatePane({ kind: "home", view: "experiments" }, replace);
  }, [navigationRef, navigatePane, reportFirstAction, setActiveSwarmTabKey, setExperimentsTabOpen]);

  const openArtifactsTab = useCallback(() => {
    setArtifactsTabOpen(true);
    selectRightTab("artifacts");
  }, [selectRightTab, setArtifactsTabOpen]);

  const openTerminalTab = useCallback(() => {
    setTerminalTabOpen(true);
    setTerminalId((current) => current ?? crypto.randomUUID());
    selectRightTab("terminal");
  }, [selectRightTab, setTerminalTabOpen, setTerminalId]);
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

  const openWorktreeTab = useCallback(() => {
    setFilesTabOpen(true);
    selectRightTab("files");
  }, [selectRightTab, setFilesTabOpen]);

  const endTerminal = useCallback((id: string) => {
    closeProjectTerminal(projectId, id).catch((error: unknown) =>
      showAlert(m.workspace_terminal_close_failed({ error: ltr(errorText(error)) }), "error"));
  }, [closeProjectTerminal, projectId]);
  const restartTerminal = useCallback(() => {
    if (terminalId) endTerminal(terminalId);
    setTerminalId(crypto.randomUUID());
  }, [terminalId, endTerminal, setTerminalId]);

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
    [forgetRightTab, rightTab, terminalId, endTerminal, setExperimentsTabOpen, setFilesTabOpen, setTerminalTabOpen, setTerminalId, setArtifactsTabOpen],
  );
  return {
    openExperimentsTab,
    openArtifactsTab,
    openWorktreeTab,
    openTerminalTab,
    closeHomeTab,
    runSetup,
    setupRun,
    setSetupRun,
    terminalKey,
    terminalStartedFor,
    restartTerminal,
  };
}
