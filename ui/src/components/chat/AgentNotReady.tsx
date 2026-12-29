import { useQuery } from "@tanstack/react-query";
import type { Harness } from "@/api/api";
import { harnessSetupPath } from "@/components/settings/SettingsPage";
import { Button } from "@/components/ui";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { autoDir } from "@/utils/i18n";
import { renderNote } from "./agentNote";

export function AgentNotReady({ activeHarness, agentName, composerSignIn, signInDisabled, onRunSetup }: {
  activeHarness: Harness;
  agentName: string | undefined;
  composerSignIn: (() => void) | undefined;
  signInDisabled: boolean;
  onRunSetup?: (command: string, path: string) => void;
}) {
  const { getHarnessSetupCommandsQuery } = useWorkspace().queries;
  const { data: setupCommands } = useQuery({ ...getHarnessSetupCommandsQuery(), enabled: !!onRunSetup });
  const setupPath = (command: string) => {
    const setup = setupCommands?.[activeHarness.id];
    if (activeHarness.id === "claude-code" && command === setup?.login && !activeHarness.loginEligible) return undefined;
    return harnessSetupPath(activeHarness, setup, command);
  };
  return (
    <div className={`composer-harness-warning text-subtext text-sm leading-normal border-b border-b-border-variant [&_strong]:text-accent-amber [&_strong]:font-medium [&_code]:font-mono [&_code]:text-text ${composerSignIn ? "p-1.5 ps-3" : "py-2 px-3"}`}>
      {composerSignIn ? (
        <div className="flex items-center gap-3">
          <span className="flex-1" role="status">{(activeHarness.id === "codex" && activeHarness.authEnvKey ? m.chat_codex_own_sign_in : m.chat_failure_signed_out)({ name: autoDir(agentName ?? activeHarness.name) })}</span>
          <Button type="button" size="small" variant="primary" className="shrink-0" onClick={composerSignIn} disabled={signInDisabled} aria-haspopup="dialog">
            {m.harness_setup_login()}
          </Button>
        </div>
      ) : activeHarness.catalogPending ? (
        <span>{activeHarness.name} — {m.onboarding_checking()}</span>
      ) : (
        <>
          <strong>{activeHarness.name} {m.chat_panel_is_unavailable()}</strong>{" "}
          {activeHarness.agentNote
            ? renderNote(activeHarness.agentNote, onRunSetup && {
              canRun: (command) => setupPath(command) !== undefined,
              onRun: (command) => {
                const path = setupPath(command);
                if (path) onRunSetup(command, path);
              },
            })
            : m.chat_recheck_setup()}
        </>
      )}
    </div>
  );
}
