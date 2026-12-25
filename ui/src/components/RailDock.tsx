import { useCallback, useContext, useLayoutEffect, useRef, useState, type CSSProperties, type PointerEvent, type ReactNode } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { formatForDisplay } from "@tanstack/react-hotkeys";
import { PanelLeft } from "lucide-react";
import { appHotkeys } from "../hotkeys";
import { holdUntilDrawn } from "../motion";
import { RAIL_DEFAULT_WIDTH, RAIL_MIN_WIDTH } from "../panelLayout";
import { m } from "../paraglide/messages.js";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { EscapeScope } from "./EscapeScope";
import { ResizeHandle } from "./ResizeHandle";
import { IconButton, Tooltip } from "./ui";

const EDGE_DWELL = 120;
const GRACE = 240;

export interface RailDockProps {
  open: boolean;
  mobile: boolean;
  covered: boolean;
  ready: boolean;
  width: number;
  maxWidth: number;
  onWidth: (width: number) => void;
  onToggle: () => void;
  children: ReactNode;
}

export function RailDock({ open, mobile, covered, ready, width, maxWidth, onWidth, onToggle, children }: RailDockProps) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const dockRef = useRef<HTMLDivElement>(null);
  const cornerRef = useRef<HTMLDivElement>(null);
  const timer = useRef(0);
  const [peeking, setPeeking] = useState(false);
  const shown = open || peeking;

  const peek = useCallback((next: boolean, delay: number) => {
    clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      const inUse = dockRef.current?.querySelector(":focus-visible, [data-popup-open]");
      if (!next && inUse) peek(false, GRACE);
      else setPeeking(next);
    }, delay);
  }, []);
  const zone = (delay: number) => ({
    onPointerEnter: ({ buttons, pointerType }: PointerEvent) => {
      if (!open && !mobile && buttons === 0 && pointerType !== "touch" && document.hasFocus()) peek(true, delay);
    },
    onPointerLeave: () => peek(false, GRACE),
  });
  useLayoutEffect(() => {
    if (!open && dockRef.current?.querySelector("[data-popup-open]")) {
      setPeeking(true);
      peek(false, GRACE);
    }
    return () => {
      clearTimeout(timer.current);
      setPeeking(false);
    };
  }, [open, mobile, peek]);

  useLayoutEffect(() => {
    for (const slide of document.getAnimations()) if (slide instanceof CSSTransition) slide.finish();
  }, [ready, mobile]);
  useLayoutEffect(holdUntilDrawn, [open, shown]);
  useLayoutEffect(() => {
    if (!shown && dockRef.current?.contains(document.activeElement)) cornerRef.current?.querySelector("button")?.focus();
  }, [shown]);

  const label = open ? m.header_hide_sidebar() : m.chat_panel_show_sidebar();
  const corner = (
    <div ref={cornerRef} {...zone(0)}
      className="rail-corner absolute start-0 top-0 z-46 flex h-12 items-center ps-2.5 pe-1 max-md:z-10 max-md:ps-1 mac-titlebar:fixed mac-titlebar:h-titlebar mac-titlebar:ps-titlebar-toggle">
      <Tooltip interactive content={`${label} (${formatForDisplay(appHotkeys["sidebar.toggle"].hotkey ?? [])})`} disabled={!open && !mobile} className="sidebar-toggle rounded-md">
        <IconButton aria-label={label} aria-expanded={open} onClick={onToggle}>
          <PanelLeft size={18} />
        </IconButton>
      </Tooltip>
    </div>
  );
  if (mobile) {
    return (
      <>
        {!covered && corner}
        <Dialog.Root open={open} onOpenChange={onToggle}>
          <Dialog.Portal container={portalContainer}>
            <Dialog.Backdrop className="fixed inset-0 z-70 bg-modal-backdrop" />
            <Dialog.Popup aria-modal="true" aria-label={m.chat_panel_show_sidebar()} className="mobile-rail-dialog fixed inset-y-0 start-0 z-80 outline-none">
              <aside className="session-rail relative flex h-full flex-col border-e border-e-border bg-background">
                {corner}
                {children}
              </aside>
            </Dialog.Popup>
          </Dialog.Portal>
        </Dialog.Root>
      </>
    );
  }

  const size = { "--rail": `${width}px` } as CSSProperties;

  return (
    <>
      <div ref={dockRef} data-docked={open ? "" : undefined} data-shown={shown ? "" : undefined} style={size} className="rail-dock">
        <aside inert={!shown} aria-hidden={!shown} {...zone(0)} style={size} className="session-rail flex flex-col bg-background">
          {children}
          {open && (
            <ResizeHandle label={m.sidebar_resize()} edge="end" size={width} min={RAIL_MIN_WIDTH} max={maxWidth}
              measure={() => width} onChange={(next) => onWidth(Math.min(next ?? RAIL_DEFAULT_WIDTH, maxWidth))} />
          )}
        </aside>
      </div>
      {!open && <div {...zone(EDGE_DWELL)} className="absolute inset-y-0 start-0 z-46 w-1.25" />}
      {corner}
      <EscapeScope enabled={peeking} exclusive={false} onEscape={() => setPeeking(false)} />
    </>
  );
}
