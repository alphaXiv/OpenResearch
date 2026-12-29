import { useHotkey, useHotkeys } from "@tanstack/react-hotkeys";
import { appHotkeys } from "@/utils/hotkeys";

export function useOpenHomeTabHotkeys({ enabled, openExperiments, openFiles, openArtifacts, openTerminal }: {
  enabled: boolean;
  openExperiments: () => void;
  openFiles: () => void;
  openArtifacts: () => void;
  openTerminal: () => void;
}) {
  useHotkey(appHotkeys["experiments.open"], openExperiments, { enabled, requireReset: true, capture: true, ignoreInputs: false });
  const openWorkspaceShortcut = (event: KeyboardEvent, open: () => void) => {
    if (event.ctrlKey && !event.metaKey && event.target instanceof Element && event.target.closest(".xterm")) return;
    event.preventDefault();
    open();
  };
  useHotkeys([
    { hotkey: appHotkeys["files.open"], callback: (event) => openWorkspaceShortcut(event, openFiles) },
    { hotkey: appHotkeys["artifacts.open"], callback: (event) => openWorkspaceShortcut(event, openArtifacts) },
    { hotkey: appHotkeys["terminal.open"], callback: (event) => openWorkspaceShortcut(event, openTerminal) },
  ], { enabled, requireReset: true, capture: true, preventDefault: false, ignoreInputs: false });
}
