import { TONE_BG, type RunModel } from "../../runMonitor/model";
import { Tooltip } from "../ui";
import { cn } from "../ui/cn";

/**
 * The bar, always an underline: stages are segments. A page draws it as a `bar` in the flow, under its stages, where
 * each look the watcher took is a tick standing on it, a ring on a dotted stem, amber where it flagged something; with
 * `hover`, a tick shows what was said at that look.
 */
export function Rail({ model, kind, hover = false }: { model: RunModel; kind: "edge" | "thick" | "bar"; hover?: boolean }) {
  if (model.run.status === "done") return null;
  const { bar } = model;
  const ticks = kind === "bar" ? model.ticks : [];
  const fill = bar.frozen || model.settingUp ? "bg-subtext" : TONE_BG[model.tone];
  const mark = (flag: boolean) => (
    <span className={cn("group/tick flex h-full w-6 flex-col items-center", flag ? "text-mark-amber" : "text-subtext")}>
      <i className="size-[7px] shrink-0 rounded-full border-[1.5px] border-current bg-background group-hover/tick:bg-current" />
      <i className="w-px flex-1 bg-[repeating-linear-gradient(to_bottom,currentColor_0_1px,transparent_1px_3px)] opacity-60" />
    </span>
  );
  return (
    <div className={kind === "bar" ? "pointer-events-none" : "pointer-events-none absolute inset-x-0 bottom-0"}>
      {ticks.length > 0 && (
        <div className="relative h-4" aria-hidden="true">
          {ticks.map((tick) => (
            <span key={tick.id} className={cn("absolute inset-y-0 flex -translate-x-1/2 rtl:translate-x-1/2", hover && "pointer-events-auto", tick.flag && "z-[1]")} style={{ insetInlineStart: `${tick.at * 100}%` }}>
              {hover
                ? <Tooltip interactive content={tick.text}><span className="flex h-full cursor-default">{mark(tick.flag)}</span></Tooltip>
                : mark(tick.flag)}
            </span>
          ))}
        </div>
      )}
      <div
        className={cn("flex", kind === "bar" ? "h-1.5 gap-px overflow-hidden rounded-full" : kind === "thick" ? "h-1" : "h-[3px]")}
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={bar.whole === null ? undefined : Math.round(bar.whole * 100)}
        aria-valuetext={bar.label}
      >
        {bar.segments.map((segment, index) => (
          <span key={index} className="h-full bg-panel" style={{ width: `${segment.weight * 100}%` }}>
            {segment.fill !== null && <i className={cn("block h-full", fill)} style={{ width: `${segment.fill * 100}%` }} />}
          </span>
        ))}
      </div>
    </div>
  );
}
