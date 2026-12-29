import { HotkeysProvider } from "@tanstack/react-hotkeys";
import { AppMenuBridge } from "./AppMenuBridge";
import { DesktopZoomControls } from "./DesktopZoomControls";
import { Toaster } from "@/components/ui";
import { WindowControls } from "./WindowControls";
import { WINDOWS_TITLEBAR } from "@/utils/desktopTitlebar";
import { appHotkeys } from "@/utils/hotkeys";
import { Machines } from "./Machines";

export function AppRoot() {
  return <>
    <HotkeysProvider appHotkeys={appHotkeys}>
      {"__ORX_DESKTOP__" in window && <AppMenuBridge />}
      <Machines />
      {WINDOWS_TITLEBAR && <WindowControls />}
    </HotkeysProvider>
    <Toaster />
    {"__ORX_DESKTOP__" in window && <DesktopZoomControls />}
  </>;
}
