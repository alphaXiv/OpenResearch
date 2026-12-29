import { useCallback, useEffect, useRef, type RefObject } from "react";
import { isDemoProjectId, type Project } from "@/api/api";
import type { UiState } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutUpdateUiState } from "@/mutations/settings";

export type DemoWelcomeChoice = "explore_demo" | "create_project" | "dismiss";

export function useDemoWelcome({ projectId, projects, uiState, tourCompletedRef, focusComposer, showDemoWelcome }: {
  projectId: string;
  projects: Project[] | null;
  uiState: UiState | null;
  tourCompletedRef: RefObject<boolean | undefined>;
  focusComposer: () => void;
  showDemoWelcome: (close: (choice: DemoWelcomeChoice) => Promise<void>) => void;
}) {
  const workspace = useWorkspace();
  const { captureUiEvent } = workspace.api;
  const onboarded = uiState?.onboardingCompleted ?? false;
  const closeDemoWelcome = useCallback(async (choice: DemoWelcomeChoice) => {
    const firstClose = tourCompletedRef.current === false;
    await mutUpdateUiState.runAsHeadlessPromise(workspace, { tourCompleted: true }, {});
    if (firstClose) captureUiEvent({ name: "demo_welcome_choice", choice });
    if (choice === "explore_demo") focusComposer();
  }, [workspace, captureUiEvent, focusComposer, tourCompletedRef]);
  const showDemoWelcomeRef = useRef(showDemoWelcome);
  showDemoWelcomeRef.current = showDemoWelcome;
  const demoWelcomeShown = useRef(false);

  useEffect(() => {
    if (!projectId || !isDemoProjectId(projectId) || !onboarded) return;
    if (!projects?.some((project) => project.id === projectId)) return;
    if (uiState?.tourCompleted) return;
    if (demoWelcomeShown.current) return;
    demoWelcomeShown.current = true;
    showDemoWelcomeRef.current(closeDemoWelcome);
  }, [projectId, projects, onboarded, uiState?.tourCompleted, closeDemoWelcome]);
}
