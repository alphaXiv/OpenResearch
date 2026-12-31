import { useEffect, useState } from "react";
import { SettingsCommandTerminal } from "@/components/settings/SshConnectTerminal";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import type { TaskRoute } from "@/hooks/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { showAlert } from "@/utils/showAlert";
import { ProjectTerminal } from "./ProjectTerminal";
import { TabBody } from "./TabBody";

export function TerminalTab({ route: { projectId, activeSessionId }, tabs: { rightTab, activeSwarmTab, terminalId, restartTerminal }, setup, onSetupClose }: {
  route: TaskRoute;
  tabs: RightPaneTabs;
  setup: { command: string; path: string; attempt: number } | null;
  onSetupClose: () => void;
}) {
  const { readHarnesses } = useWorkspace().queries;
  const terminalKey = activeSessionId ?? `project:${projectId}`;
  const [startedFor, setStartedFor] = useState<string | null>(null);
  useEffect(() => {
    if (rightTab === "terminal") setStartedFor(terminalKey);
    else setStartedFor((current) => (current === terminalKey ? current : null));
  }, [rightTab, terminalKey]);
  const shown = rightTab === "terminal" && !activeSwarmTab;

  return (
    <>
      {setup && (
        <TabBody className={shown ? undefined : "hidden"}>
          <SettingsCommandTerminal
            key={setup.attempt}
            path={setup.path}
            label={setup.command}
            className="flex min-h-0 flex-1 flex-col"
            heightClass="min-h-0 flex-1"
            onComplete={() => void readHarnesses().catch(() => {})}
            onError={(error) => showAlert(error, "error")}
            onClose={onSetupClose}
          />
        </TabBody>
      )}
      {/* Hidden rather than unmounted so the shell survives tab switches within the panel. */}
      {terminalId && startedFor === terminalKey && (
        <TabBody className={shown && !setup ? undefined : "hidden"}>
          <ProjectTerminal
            key={terminalKey}
            projectId={projectId}
            sessionId={activeSessionId}
            terminalId={terminalId}
            active={shown && !setup}
            onRestart={restartTerminal}
          />
        </TabBody>
      )}
    </>
  );
}
