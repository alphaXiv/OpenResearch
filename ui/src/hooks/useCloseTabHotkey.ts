import { useSyncExternalStore } from "react";
import { useHotkey } from "@tanstack/react-hotkeys";
import type { SettingsTab } from "@/components/settings/SettingsPage";
import { appHotkeys } from "@/utils/hotkeys";
import { commandRegion, subscribeCommandRegion } from "@/utils/keyboardRegion";

export function useCloseTabHotkey({ mainView, activeSessionId, panelShown, selectMainView, onActiveSessionChange, closeActiveTab }: {
  mainView: "chat" | SettingsTab;
  activeSessionId: string | null;
  panelShown: boolean;
  selectMainView: (view: "chat") => void;
  onActiveSessionChange: (sessionId: null) => void;
  closeActiveTab: () => void;
}) {
  const focusedRegion = useSyncExternalStore(subscribeCommandRegion, commandRegion);
  useHotkey(appHotkeys["tab.close"], () => {
    const region = commandRegion();
    if (region === "left") {
      if (mainView !== "chat") selectMainView("chat");
      else if (activeSessionId) onActiveSessionChange(null);
      return;
    }
    if (region !== "right" || !panelShown) return;
    closeActiveTab();
  }, { enabled: focusedRegion === "right" ? panelShown : focusedRegion === "left" && (mainView !== "chat" || activeSessionId !== null) });
}
