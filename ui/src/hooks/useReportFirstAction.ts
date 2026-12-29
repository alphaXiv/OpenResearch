import { useCallback, useEffect } from "react";
import { isDemoProjectId, type FirstAction } from "@/api/api";
import type { SettingsTab } from "@/components/settings/SettingsPage";
import { useWorkspace } from "@/hooks/useWorkspace";

export function useReportFirstAction(projectId: string, mainView: "chat" | SettingsTab) {
  const { captureUiEvent } = useWorkspace().api;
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
  useEffect(() => {
    if (mainView !== "chat") reportFirstAction("open_settings");
  }, [mainView, reportFirstAction]);
  return reportFirstAction;
}
