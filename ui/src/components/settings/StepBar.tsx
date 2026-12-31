import { Check } from "lucide-react";
import { cn } from "@/components/ui/cn";

export function StepBar({ labels, current, disabled, onStep }: { labels: string[]; current: number; disabled: boolean; onStep: (index: number) => void }) {
  return (
    <ol className="m-0 mt-4 grid list-none auto-cols-fr grid-flow-col gap-1 rounded-xl border border-border bg-surface p-1">
      {labels.map((label, index) => {
        const done = index < current;
        return (
          <li key={index}>
            <button
              type="button"
              disabled={!done || disabled}
              aria-current={index === current ? "step" : undefined}
              onClick={() => onStep(index)}
              className={cn(
                "flex w-full items-center gap-2 rounded-lg border px-3 py-1.5 text-start text-sm outline-none focus-visible:outline-2 focus-visible:outline-focus disabled:cursor-default",
                index === current ? "border-border bg-background text-text" : "border-transparent",
                done ? "text-text [&:hover:not(:disabled)]:bg-hover-subtle" : index > current && "text-subtext",
              )}
            >
              <span className={cn(
                "grid size-5 shrink-0 place-items-center rounded-full text-xs font-medium",
                done ? "bg-primary text-background" : index === current ? "border border-primary text-primary" : "border border-border",
              )}>
                {done ? <Check size={12} strokeWidth={3} aria-hidden="true" /> : index + 1}
              </span>
              {label}
            </button>
          </li>
        );
      })}
    </ol>
  );
}
