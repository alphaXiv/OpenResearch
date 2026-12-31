import type { ReactNode } from "react";
import { cn } from "./cn";

export function Collapse({ open, id, children }: { open: boolean; id?: string; children: ReactNode }) {
  return (
    <div
      id={id}
      className={cn(
        "grid transition-[grid-template-rows] duration-220 ease-[cubic-bezier(0.2,0.75,0.25,1)] motion-reduce:transition-none in-[[role=feed][aria-busy=true]]:transition-none",
        open ? "grid-rows-[1fr]" : "grid-rows-[0fr]",
      )}
      aria-hidden={!open}
      inert={!open}
    >
      {/* Containing block for absolutely-positioned descendants: `sr-only` spans in
          error rows would otherwise anchor to the scroll pane and stretch its
          scrollHeight far past the collapsed group (phantom scrollbar). */}
      <div className="relative min-h-0 overflow-hidden">{children}</div>
    </div>
  );
}
