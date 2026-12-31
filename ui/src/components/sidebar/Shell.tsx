import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type Dispatch, type ReactNode, type SetStateAction } from "react";
import { useQuery } from "@tanstack/react-query";
import { useHotkey } from "@tanstack/react-hotkeys";
import type { RuntimeInfo } from "@/api/api";
import { appHotkeys } from "@/utils/hotkeys";
import { useMachines } from "@/hooks/useMachines";
import { RAIL_DEFAULT_WIDTH, clampRailWidth, initialPanelWidth, railWidthBesidePanel, sidebarFitsWithPanel } from "@/utils/panelLayout";
import { m } from "@/paraglide/messages.js";
import { RuntimeContext, usable } from "@/components/layout/RemoteRuntime";
import { useWorkspace } from "@/hooks/useWorkspace";
import { parseDestination } from "@/utils/workspaceState";
import { AnnouncementBanner } from "@/components/layout/AnnouncementBanner";
import { DesktopAppBanner } from "@/components/layout/DesktopAppBanner";
import { SidebarToggle } from "@/components/layout/Header";
import { OfflineBanner } from "@/components/layout/OfflineBanner";
import { UpdateBanner, useUpdateStatus } from "@/components/layout/UpdateBanner";
import { Sidebar } from "./Sidebar";

interface ShellLayout {
  windowWidth: number;
  railDocked: boolean;
  railWidth: number;
  panelWidth: number;
  setPanelWidth: Dispatch<SetStateAction<number>>;
  showRail: () => void;
  newChat: () => void;
  crowd: (closePanel: (() => void) | null) => void;
}

const ShellContext = createContext<ShellLayout | null>(null);

export function useShell() {
  const shell = useContext(ShellContext);
  if (!shell) throw new Error("The shell is not mounted");
  return shell;
}

export function Shell({ runtime, children }: { runtime: RuntimeInfo | null; children: ReactNode }) {
  const machines = useMachines();
  const workspace = useWorkspace();
  const { globalWorkspaceWriter, getRememberedGlobalWorkspace } = workspace.persistence;
  const uiState = useQuery({ ...workspace.queries.getUiStateQuery(), enabled: runtime !== null }).data ?? null;
  const { status: updateStatus } = useUpdateStatus(runtime?.kind === "local");

  const { openRoute } = machines;
  const destination = parseDestination(openRoute.pathname);
  const sidebarShown = runtime !== null && (runtime.kind === "local"
    || usable(runtime.session.status)
    || Boolean(destination?.projectId && !runtime.session.needsUser));
  const needsSidebarToggle = !destination?.projectId && destination?.kind !== "settings";

  const [windowWidth, setWindowWidth] = useState(() => window.innerWidth);
  const [railOpen, setRailOpen] = useState(true);
  const [railWidth, setRailWidth] = useState(RAIL_DEFAULT_WIDTH);
  const [panelWidth, setPanelWidth] = useState(initialPanelWidth);
  const [mobileRailOpen, setMobileRailOpen] = useState(false);
  const [crowding, setCrowding] = useState<{ close: () => void } | null>(null);
  const [preferencesLoaded, setPreferencesLoaded] = useState(false);
  const mobile = windowWidth < 768;
  const railTemporarilyHidden = crowding !== null && !sidebarFitsWithPanel(windowWidth, railWidth);
  const railVisible = sidebarShown && (mobile ? mobileRailOpen : railOpen && !railTemporarilyHidden);
  const newChatRef = useRef(() => {});

  useEffect(() => {
    if (!uiState || preferencesLoaded) return;
    const prefs = getRememberedGlobalWorkspace() ?? uiState.workspace;
    if (prefs) {
      setRailOpen(prefs.railOpen);
      setPanelWidth(prefs.panelWidth);
      if (prefs.railWidth) setRailWidth(clampRailWidth(prefs.railWidth));
    }
    setPreferencesLoaded(true);
  }, [uiState, preferencesLoaded, getRememberedGlobalWorkspace]);
  useEffect(() => {
    if (preferencesLoaded) globalWorkspaceWriter.save({ railOpen, panelWidth, railWidth }, 250);
  }, [preferencesLoaded, railOpen, panelWidth, railWidth, globalWorkspaceWriter]);

  useEffect(() => { setMobileRailOpen(false); }, [mobile, openRoute.machine, openRoute.pathname]);

  const rootRef = useRef<HTMLDivElement>(null);
  const focusAfterRailChange = useRef<"rail" | "show" | Element | null>(null);
  const lastFocused = useRef<Element | null>(null);
  useEffect(() => {
    const rememberFocus = (event: FocusEvent) => { lastFocused.current = event.target instanceof Element ? event.target : null; };
    document.addEventListener("focusin", rememberFocus);
    return () => document.removeEventListener("focusin", rememberFocus);
  }, []);
  useLayoutEffect(() => {
    if (!railVisible && lastFocused.current?.closest(".session-rail") && !lastFocused.current.isConnected
      && document.activeElement === document.body) focusAfterRailChange.current = "show";
    const pendingFocus = focusAfterRailChange.current;
    if (pendingFocus && pendingFocus !== "show" && railVisible) {
      if (pendingFocus === "rail" || (document.activeElement === document.body && pendingFocus === lastFocused.current && !pendingFocus.isConnected)) {
        const buttons = rootRef.current?.querySelectorAll<HTMLElement>(".session-rail button, .session-rail a");
        [...(buttons ?? [])].find((button) => button.getClientRects().length > 0
          && getComputedStyle(button).visibility !== "hidden")?.focus();
      }
      focusAfterRailChange.current = null;
    } else if (focusAfterRailChange.current === "show" && !railVisible) {
      const buttons = rootRef.current?.querySelectorAll<HTMLElement>("button[aria-label]");
      [...(buttons ?? [])].find((button) => button.getAttribute("aria-label") === m.chat_panel_show_sidebar()
        && button.getClientRects().length > 0 && getComputedStyle(button).visibility !== "hidden")?.focus();
      focusAfterRailChange.current = null;
    }
  }, [railVisible]);
  useEffect(() => {
    const onResize = () => {
      const focused = document.activeElement;
      if (railOpen && railTemporarilyHidden && sidebarFitsWithPanel(window.innerWidth, railWidth)
        && focused?.closest(".chat-pane") && focused.getAttribute("aria-label") === m.chat_panel_show_sidebar()) {
        focusAfterRailChange.current = focused;
      } else if (focusAfterRailChange.current && typeof focusAfterRailChange.current !== "string") {
        focusAfterRailChange.current = null;
      }
      setWindowWidth(window.innerWidth);
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [railOpen, railTemporarilyHidden, railWidth]);

  const showRail = useCallback(() => {
    if (mobile) {
      setMobileRailOpen(true);
      return;
    }
    focusAfterRailChange.current = "rail";
    setRailOpen(true);
    if (railTemporarilyHidden) crowding.close();
  }, [mobile, railTemporarilyHidden, crowding]);
  const hideRail = () => {
    focusAfterRailChange.current = "show";
    if (mobile) setMobileRailOpen(false);
    else setRailOpen(false);
  };
  const toggleSidebar = () => {
    if (mobile) setMobileRailOpen(!mobileRailOpen);
    else if (railVisible) setRailOpen(false);
    else showRail();
  };
  useHotkey(appHotkeys["sidebar.toggle"], toggleSidebar, { enabled: sidebarShown, requireReset: true, capture: true });
  useHotkey(appHotkeys["settings.open"], () => machines.openMachineSettings(null, "general"), { enabled: sidebarShown, requireReset: true, capture: true });
  useHotkey(appHotkeys["compute.open"], () => machines.openMachineSettings(null, "compute"), { enabled: sidebarShown, requireReset: true, capture: true });
  useEffect(() => {
    window.ipc?.postMessage(`menu:state:${JSON.stringify({ "sidebar.toggle": { checked: railVisible } })}`);
  }, [railVisible]);

  const resizeRail = (e: React.PointerEvent) => {
    e.preventDefault();
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.userSelect = "none";
    const direction = getComputedStyle(handle).direction === "rtl" ? -1 : 1;
    const startX = e.clientX;
    const startWidth = railWidth;
    const panelBesideRail = crowding !== null;
    function stop() {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      document.body.style.userSelect = prevUserSelect;
    }
    function onMove(ev: PointerEvent) {
      const width = clampRailWidth(startWidth + direction * (ev.clientX - startX));
      setRailWidth(panelBesideRail ? Math.min(width, railWidthBesidePanel(window.innerWidth)) : width);
    }
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
  };

  const crowd = useCallback((close: (() => void) | null) => setCrowding(close && { close }), []);
  const newChat = useCallback(() => newChatRef.current(), []);
  const layout = useMemo<ShellLayout>(() => ({
    windowWidth,
    railDocked: railVisible && !mobile,
    railWidth,
    panelWidth,
    setPanelWidth,
    showRail,
    newChat,
    crowd,
  }), [windowWidth, railVisible, mobile, railWidth, panelWidth, showRail, newChat, crowd]);

  return (
    <ShellContext value={layout}>
      <div ref={rootRef} className="app relative flex h-full flex-col max-md:pt-[env(safe-area-inset-top)]">
        {sidebarShown && <div className="titlebar-sidebar-toggle absolute start-titlebar-toggle top-0 z-10 hidden h-[calc(44px/min(1,var(--desktop-page-zoom,1)))] items-center mac-titlebar:flex">
          <SidebarToggle open={railVisible} onClick={toggleSidebar} />
        </div>}
        {runtime?.kind === "local" && <OfflineBanner hasSidebar={sidebarShown} />}
        {runtime?.kind === "local" && <UpdateBanner status={updateStatus} hasSidebar={sidebarShown} />}
        {runtime?.kind === "local" && <AnnouncementBanner hasSidebar={sidebarShown} />}
        {/* Pointing at the desktop app is noise on the dev server. */}
        {runtime && !import.meta.env.DEV && <DesktopAppBanner />}
        <div className="app-body relative flex min-h-0 flex-1">
          {sidebarShown && needsSidebarToggle && (mobile || !railVisible) && (
            <div className="absolute start-2 top-2 z-10 mac-titlebar:hidden">
              <SidebarToggle open={false} onClick={showRail} />
            </div>
          )}
          {sidebarShown && (
            <RuntimeContext value={runtime}>
              <Sidebar
                runtime={runtime}
                visible={railVisible}
                mobile={mobile}
                width={railWidth}
                onResize={resizeRail}
                onCollapse={hideRail}
                onCloseMobile={() => setMobileRailOpen(false)}
                newChatRef={newChatRef}
              />
            </RuntimeContext>
          )}
          <div className="relative min-w-0 flex-1">{children}</div>
        </div>
      </div>
    </ShellContext>
  );
}
