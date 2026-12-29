import type { PointerEvent as ReactPointerEvent } from "react";
import { PANEL_MIN_WIDTH, panelMaxWidth } from "@/utils/panelLayout";

const FULLSCREEN_SNAP_SLOP = 80;
const FULLSCREEN_RESTORE_DRAG = 48;

export function usePanelResize({ panelMax, setPanelMax, setPanelWidth, sidebarWidth }: {
  panelMax: boolean;
  setPanelMax: (max: boolean) => void;
  setPanelWidth: (width: number) => void;
  sidebarWidth: number;
}) {
  const resizePanel = (e: ReactPointerEvent) => {
    e.preventDefault();
    const handle = e.currentTarget;
    handle.setPointerCapture(e.pointerId);
    const prevUserSelect = document.body.style.userSelect;
    document.body.style.userSelect = "none";
    const startedMaximized = panelMax;
    const startX = e.clientX;
    let restoredFromMax = false;
    function stop() {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      document.body.style.userSelect = prevUserSelect;
    }
    function onMove(ev: PointerEvent) {
      if (startedMaximized) {
        const distance = ev.clientX - startX;
        if (restoredFromMax || distance < FULLSCREEN_RESTORE_DRAG) return;
        restoredFromMax = true;
        setPanelMax(false);
        window.removeEventListener("pointermove", onMove);
        return;
      }
      const w = Math.round(window.innerWidth - ev.clientX);
      const max = panelMaxWidth(window.innerWidth, sidebarWidth);
      if (w > max + FULLSCREEN_SNAP_SLOP) {
        setPanelMax(true);
        return;
      }
      setPanelMax(false);
      const clamped = Math.min(Math.max(w, Math.min(PANEL_MIN_WIDTH, max)), max);
      setPanelWidth(clamped);
    }
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
  };
  return resizePanel;
}
