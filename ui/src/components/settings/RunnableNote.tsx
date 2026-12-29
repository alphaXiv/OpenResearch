import { routePath } from "@/api/apiPath";
import { renderNote } from "@/components/chat/agentNote";
import { SettingsCommandTerminal } from "./SshConnectTerminal";
import { showAlert } from "@/utils/showAlert";
import type { CommandRun } from "@/hooks/useCommandRun";

const SETTINGS_COMMANDS = new Set(["gh auth login", "hf auth login", "claude auth status"]);

export function settingsCommandPath(command: string) {
  return SETTINGS_COMMANDS.has(command) ? `${routePath("settings.commands.run", null)}?command=${encodeURIComponent(command)}` : undefined;
}

export function RunnableNote({ note, className, disabled, resolve = settingsCommandPath, onRun }: {
  note: string | undefined;
  className: string;
  disabled: boolean;
  resolve?: (command: string) => string | undefined;
  onRun: (command: string, path: string) => void;
}) {
  if (!note) return null;
  return (
    <p className={className}>
      {renderNote(note, {
        canRun: (command) => !disabled && resolve(command) !== undefined,
        onRun: (command) => {
          const path = resolve(command);
          if (path) onRun(command, path);
        },
      })}
    </p>
  );
}

export function CommandRunTerminal({ run, onComplete, onClose }: {
  run: CommandRun | null;
  onComplete: () => void;
  onClose: () => void;
}) {
  if (!run) return null;
  return (
    <SettingsCommandTerminal
      key={`${run.command}-${run.attempt}`}
      path={run.path}
      label={run.command}
      onComplete={onComplete}
      onError={(error) => showAlert(error, "error")}
      onClose={onClose}
    />
  );
}
