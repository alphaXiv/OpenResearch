import { autoDir, fmtClock } from "@/utils/i18n";
import type { RunDisplay } from "@/utils/runs/runDisplay";
import { statusLabel } from "@/utils/runs/runText";
import { m } from "@/paraglide/messages.js";
import { StatusIndicator, type StatusTone } from "@/components/ui";
import { cn } from "@/components/ui/cn";

export interface StatusStyle {
  tone: StatusTone;
  live: boolean;
}

const STATUS_STYLES: Record<string, StatusStyle> = {
  done: { tone: "success", live: false },
  failed: { tone: "danger", live: false },
  submitting: { tone: "info", live: true },
  running: { tone: "info", live: true },
  starting: { tone: "warning", live: true },
  cancelling: { tone: "caution", live: true },
  cancellation_pending: { tone: "warning", live: false },
  not_fully_stopped: { tone: "caution", live: false },
  cancelled: { tone: "caution", live: false },
  cancelled_unconfirmed: { tone: "caution", live: false },
  unreachable: { tone: "warning", live: false },
  needs_auth: { tone: "warning", live: false },
  unconfirmed: { tone: "caution", live: false },
  lost: { tone: "neutral", live: false },
  abandoned: { tone: "neutral", live: false },
  auto_stopped: { tone: "caution", live: false },
  revising: { tone: "accent", live: true },
  flagged: { tone: "warning", live: true },
  flagged_ended: { tone: "warning", live: false },
  idle: { tone: "neutral", live: false },
};

export function statusStyle(status: string): StatusStyle {
  return STATUS_STYLES[status] ?? STATUS_STYLES.idle;
}

export function StatusBadge({ status, stopping, waiting, stale = false, since = null, className }: { status: string; stopping?: RunDisplay["stopping"]; waiting?: string; stale?: boolean; since?: number | null; className?: string }) {
  const style = statusStyle(status);
  const text = statusLabel(status);
  const full = statusLabel(status, stopping);
  const note = waiting ? autoDir(waiting) : stale && since !== null ? m.status_last_seen({ time: fmtClock(since) }) : null;
  return (
    <StatusIndicator tone={style.tone} live={style.live} stale={stale} className={className}>
      <span className={cn("min-w-0 truncate", waiting && "max-w-80")} title={note ? `${full} · ${note}` : full}>
        {text}
        {waiting && <span className="font-normal text-subtext"> · {autoDir(waiting)}</span>}
      </span>
    </StatusIndicator>
  );
}
