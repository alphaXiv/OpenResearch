import { SettingsCommandTerminal } from "@/components/settings/SshConnectTerminal";
import type { useHomeTabs } from "@/hooks/useHomeTabs";
import { useWorkspace } from "@/hooks/useWorkspace";
import { showAlert } from "@/utils/showAlert";
import { ProjectTerminal } from "./ProjectTerminal";
import { TabBody } from "./TabBody";

export function TerminalTab({ projectId, activeSessionId, terminalId, active, setupRun, setSetupRun, terminalKey, terminalStartedFor, restartTerminal }: {
  projectId: string;
  activeSessionId: string | null;
  terminalId: string | null;
  active: boolean;
} & Pick<ReturnType<typeof useHomeTabs>, "setupRun" | "setSetupRun" | "terminalKey" | "terminalStartedFor" | "restartTerminal">) {
  const { readHarnesses } = useWorkspace().queries;
  return (
    <>
      {setupRun && (
        <TabBody className={active ? undefined : "hidden"}>
          <SettingsCommandTerminal
            key={setupRun.attempt}
            path={setupRun.path}
            label={setupRun.command}
            className="flex min-h-0 flex-1 flex-col"
            heightClass="min-h-0 flex-1"
            onComplete={() => void readHarnesses().catch(() => {})}
            onError={(error) => showAlert(error, "error")}
            onClose={() => setSetupRun(null)}
          />
        </TabBody>
      )}
      {/* Hidden rather than unmounted so the shell survives tab switches within the panel. */}
      {terminalId && terminalStartedFor !== null && terminalStartedFor === terminalKey && (
        <TabBody className={active && !setupRun ? undefined : "hidden"}>
          <ProjectTerminal
            key={terminalKey}
            projectId={projectId}
            sessionId={activeSessionId}
            terminalId={terminalId}
            active={active && !setupRun}
            onRestart={restartTerminal}
          />
        </TabBody>
      )}
    </>
  );
}
