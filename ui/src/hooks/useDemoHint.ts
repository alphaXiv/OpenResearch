import { useEffect, useState } from "react";
import { DEMO_PROJECT_ID, DEMO_RUN_EXPERIMENT_PROMPT } from "@/api/api";
import { useWorkspace } from "./useWorkspace";

export function useDemoHint(projectId: string, draft: string) {
  const workspace = useWorkspace();
  const [demoHintDismissed, setDemoHintDismissed] = useState(false);
  useEffect(() => setDemoHintDismissed(false), [projectId, workspace]);
  const demoHintVisible =
    projectId === DEMO_PROJECT_ID && draft === DEMO_RUN_EXPERIMENT_PROMPT && !demoHintDismissed;
  return { demoHintVisible, dismissDemoHint: () => setDemoHintDismissed(true) };
}
