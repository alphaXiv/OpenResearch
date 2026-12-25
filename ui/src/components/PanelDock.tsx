import { HotkeysProvider } from "@tanstack/react-hotkeys";
import { memo, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { FOLD, holdUntilDrawn } from "../motion";
import { CHAT_MIN_SPACE, PANEL_MIN_WIDTH, initialPanelWidth } from "../panelLayout";
import { m } from "../paraglide/messages.js";
import { ResizeHandle } from "./ResizeHandle";
import { cn } from "./ui/cn";

const MAXIMIZE_SLOP = 80;

const slidesOf = (...parts: (Element | null)[]) => parts.flatMap((part) => part?.getAnimations() ?? []);

const Kept = memo(({ children }: { live: boolean; children: ReactNode }) => children, (_, { live }) => !live);

export function PanelDock({ bodyRef, open, maximized, scene, width, onWidth, onMaximized, panel, className, children }: {
  bodyRef: RefObject<HTMLDivElement | null>;
  open: boolean;
  maximized: boolean;
  scene: string | null;
  width: number;
  onWidth: (width: number) => void;
  onMaximized: (maximized: boolean) => void;
  panel: ReactNode;
  className?: string;
  children: ReactNode;
}) {
  const paneRef = useRef<HTMLElement>(null);
  const [mounted, setMounted] = useState(open);
  if (open && !mounted) setMounted(true);

  useLayoutEffect(() => {
    for (const slide of slidesOf(bodyRef.current, paneRef.current)) slide.finish();
  }, [scene, bodyRef]);
  useLayoutEffect(() => {
    if (open) return;
    let closing = true;
    void Promise.allSettled(slidesOf(bodyRef.current, paneRef.current).map(({ finished }) => finished)).then(() => {
      if (closing) setMounted(false);
    });
    return () => { closing = false; };
  }, [open, bodyRef]);
  useLayoutEffect(() => {
    const body = bodyRef.current;
    const pane = paneRef.current;
    if (!body || !pane || slidesOf(pane).length === 0) return;

    const room = body.clientWidth;
    const lands = !open ? pane.offsetWidth : maximized ? room : Math.min(width, room - CHAT_MIN_SPACE);
    const inside = lands - (pane.offsetWidth - pane.clientWidth);
    for (const tabBody of pane.querySelectorAll<HTMLElement>("[data-tab-body]")) {
      const laid = `${inside * (tabBody.offsetWidth / pane.clientWidth)}px`;
      tabBody.querySelector(":scope > [data-tab-view]")?.animate({ width: [laid, laid] }, FOLD.duration);
    }
    holdUntilDrawn();
  }, [open, maximized, width, bodyRef]);

  const resize = (next: number | null) => {
    const most = (bodyRef.current?.clientWidth ?? 0) - CHAT_MIN_SPACE;
    const wanted = next ?? initialPanelWidth();
    const covers = wanted > most + MAXIMIZE_SLOP;
    onMaximized(covers);
    if (!covers) onWidth(Math.min(wanted, most));
  };

  const size = { "--panel-size": `min(${width}px, 100% - ${CHAT_MIN_SPACE}px)` } as CSSProperties;

  return (
    <div ref={bodyRef} data-panel={!open ? undefined : maximized ? "max" : "open"} style={size} className={cn("workspace-body relative flex min-h-0 flex-1", className)}>
      {children}
      <aside ref={paneRef} aria-hidden={!open} inert={!open} style={size} className="right-pane absolute inset-y-0 z-40 flex flex-col border-s border-s-border bg-background">
        {mounted && (
          <HotkeysProvider scope={open ? undefined : "closing-panel"} enabled={open}>
            <Kept live={open}>{panel}</Kept>
          </HotkeysProvider>
        )}
        {open && (
          <div className={cn("max-md:hidden", maximized && "invisible")}>
            <ResizeHandle label={m.panel_resize()} edge="start" size={width} min={PANEL_MIN_WIDTH} measure={() => paneRef.current?.offsetWidth ?? width} onChange={resize} />
          </div>
        )}
      </aside>
    </div>
  );
}
