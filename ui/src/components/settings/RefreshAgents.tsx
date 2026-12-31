import { RefreshCw } from "lucide-react";
import { m } from "@/paraglide/messages.js";
import type { useAgentRefresh } from "@/hooks/useAgentRefresh";
import { Button } from "@/components/ui";
import { cn } from "@/components/ui/cn";

export function RefreshAgents({ refresh, disabled, label = m.settings_page_refresh() }: {
  refresh: ReturnType<typeof useAgentRefresh>;
  disabled?: boolean;
  label?: string | null;
}) {
  if (label === null && refresh.isIdle) return null;

  return (
    <div className="flex flex-wrap items-center gap-2">
      {label !== null && <Button type="button" onClick={refresh.start} disabled={disabled || refresh.isPending} aria-busy={refresh.isPending}>
        <RefreshCw size={14} aria-hidden="true" className={cn("text-subtext", refresh.isPending && "motion-safe:animate-spin")} />{label}
      </Button>}
      <span role="status" className="text-sm text-subtext">
        {refresh.isPending ? m.common_checking() : refresh.isSuccess ? m.harness_refresh_complete() : null}
      </span>
      {refresh.error && <span role="alert" className="basis-full text-sm text-accent-red wrap-anywhere">{refresh.error.message}</span>}
    </div>
  );
}
