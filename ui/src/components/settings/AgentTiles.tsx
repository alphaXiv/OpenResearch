import type { ReactNode } from "react";
import { Laptop, Link2, Plus } from "lucide-react";
import { BrandMark, HarnessLogo } from "./HarnessLogo";
import { cn } from "@/components/ui/cn";
import type { AgentTile } from "@/utils/agentProviders";

export function TileMark({ tile, size }: { tile: AgentTile; size: number }) {
  if ("brand" in tile.mark) return <BrandMark brand={tile.mark.brand} size={size} />;
  if ("harness" in tile.mark) return <HarnessLogo harness={tile.mark.harness} logo={tile.mark.logo} size={size} />;
  if ("letter" in tile.mark) {
    return <span aria-hidden="true" className="grid shrink-0 place-items-center font-semibold leading-none" style={{ width: size, height: size, fontSize: size * 0.75 }}>{tile.mark.letter}</span>;
  }
  if (tile.mark.icon === "custom") return <Plus size={size} className="shrink-0" aria-hidden="true" />;
  if (tile.mark.icon === "local") return <Laptop size={size} className="shrink-0" aria-hidden="true" />;
  return <Link2 size={size} className="shrink-0" aria-hidden="true" />;
}

export type Choice = {
  key: string;
  name: string;
  blurb?: string;
  mark: ReactNode;
  unavailable?: boolean;
  select: () => void;
};

export function ChoiceGrid({ choices, columns, featured = false }: { choices: Choice[]; columns: 2 | 3 | 4; featured?: boolean }) {
  return (
    <div className={cn("grid gap-2", columns === 4 ? "grid-cols-2 sm:grid-cols-4" : columns === 3 ? "grid-cols-1 sm:grid-cols-3" : "grid-cols-1 sm:grid-cols-2")}>
      {choices.map((choice) => (
        <button
          key={choice.key}
          type="button"
          aria-disabled={choice.unavailable || undefined}
          onClick={() => { if (!choice.unavailable) choice.select(); }}
          className={cn(
            "flex w-full items-center gap-3 rounded-lg border border-border bg-background p-3 text-start text-sm outline-none hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus focus-visible:outline-offset-2 aria-disabled:cursor-not-allowed aria-disabled:opacity-50",
            featured ? "min-h-16" : "min-h-12",
          )}
        >
          {choice.mark}
          <span className="flex min-w-0 flex-col">
            <span className="font-medium">{choice.name}</span>
            {choice.blurb && <span className="text-xs text-subtext">{choice.blurb}</span>}
          </span>
        </button>
      ))}
    </div>
  );
}
