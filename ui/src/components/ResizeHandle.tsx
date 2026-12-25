import { useLayoutEffect, useRef, useState } from "react";
import { m } from "../paraglide/messages.js";
import { cn } from "./ui/cn";

const KEYBOARD_STEP = 24;

export function ResizeHandle({
  label,
  edge = "top",
  size,
  min,
  max = Number.POSITIVE_INFINITY,
  measure,
  onChange,
}: {
  label: string;
  edge?: "top" | "start" | "end";
  size: number | null;
  min: number;
  max?: number;
  measure: () => number;
  onChange: (size: number | null) => void;
}) {
  const [measured, setMeasured] = useState<number | null>(null);
  const measureNow = useRef(measure);
  measureNow.current = measure;
  useLayoutEffect(() => {
    if (size === null) setMeasured(measureNow.current());
  }, [size]);
  const resizeBy = (start: number, delta: number) => {
    const next = Math.round(Math.min(Math.max(start + delta, min), max));
    onChange(next);
    setMeasured(next);
  };

  const top = edge === "top";
  const rightward = (edge === "end") !== (document.documentElement.dir === "rtl");
  const [shrink, grow] = top ? ["ArrowDown", "ArrowUp"] : rightward ? ["ArrowLeft", "ArrowRight"] : ["ArrowRight", "ArrowLeft"];
  const outward = ({ clientX, clientY }: { clientX: number; clientY: number }) => top ? -clientY : rightward ? clientX : -clientX;

  return (
    <div
      role="separator"
      aria-orientation={top ? "horizontal" : "vertical"}
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={Number.isFinite(max) ? Math.round(max) : undefined}
      aria-valuenow={Math.round(Math.min(measured ?? size ?? min, max))}
      title={m.chat_resize_composer_hint()}
      tabIndex={0}
      className={cn("absolute touch-none outline-none", top
        ? "group/resize inset-x-0 -top-1.5 z-3 flex h-3 cursor-row-resize items-center justify-center"
        : "resize-bar inset-y-0 z-20 w-2 cursor-col-resize", edge === "start" && "-start-1", edge === "end" && "-end-1")}
      onPointerDown={(event) => {
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        const from = outward(event);
        const start = measure();
        const move = (moveEvent: PointerEvent) => resizeBy(start, outward(moveEvent) - from);
        const stop = () => {
          window.removeEventListener("pointermove", move);
          window.removeEventListener("pointerup", stop);
          window.removeEventListener("pointercancel", stop);
        };
        window.addEventListener("pointermove", move);
        window.addEventListener("pointerup", stop);
        window.addEventListener("pointercancel", stop);
      }}
      onFocus={() => setMeasured(measure())}
      onDoubleClick={() => onChange(null)}
      onKeyDown={(event) => {
        if (event.key === shrink || event.key === grow) {
          event.preventDefault();
          resizeBy(measure(), event.key === grow ? KEYBOARD_STEP : -KEYBOARD_STEP);
        } else if (event.key === "Home") {
          event.preventDefault();
          onChange(null);
        }
      }}
    >
      {top && <span className="h-1 w-10 rounded-full bg-muted opacity-0 transition-opacity group-hover/resize:opacity-100 group-focus-visible/resize:opacity-100 group-active/resize:opacity-100" />}
    </div>
  );
}
