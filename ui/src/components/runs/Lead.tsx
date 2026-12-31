import { TONE_INK, type RunModel } from "@/utils/runs/monitor/model";
import { cn } from "@/components/ui/cn";

export function Lead({ model, stop = false }: { model: RunModel; stop?: boolean }) {
  if (!model.lead) return null;
  const sizing = stop ? null : model.tone === "failed" || model.notice ? "shrink-0" : "min-w-0 shrink truncate";
  return <span className={cn("font-medium", TONE_INK[model.tone], sizing)}>{model.lead}{stop ? ". " : "\u00a0"}</span>;
}
