import type { PointerEvent as ReactPointerEvent } from "react";
import { useShell } from "@/components/sidebar/Shell";
import { m } from "@/paraglide/messages.js";
import { PANEL_MIN_WIDTH, panelMaxWidth } from "@/utils/panelLayout";

const FULLSCREEN_SNAP_SLOP = 80;
const FULLSCREEN_RESTORE_DRAG = 48;

export function RightPaneResizer({ panelMax, setPanelMax }: { panelMax: boolean; setPanelMax: (panelMax: boolean) => void }) {
  const { railDocked, railWidth, setPanelWidth } = useShell();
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
      const max = panelMaxWidth(window.innerWidth, railDocked ? railWidth : 0);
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

  return (
    <div
      className={`absolute start-0 top-0 bottom-0 w-1.5 z-30 [&:hover]:bg-resizer-hover [&:active]:bg-resizer-hover ${panelMax ? "cursor-e-resize" : "cursor-col-resize"}`}
      title={panelMax ? m.app_drag_to_restore_panel() : m.app_drag_to_resize_panel()}
      onPointerDown={resizePanel}
    />
  );
}
