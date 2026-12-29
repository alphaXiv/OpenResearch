import { useRunLog } from "@/hooks/useRunLog";
import { ChevronFirst, ChevronLast, ChevronLeft, ChevronRight } from "lucide-react";
import { useState, type MouseEvent } from "react";
import type { Run } from "@/api/api";
import { fmtBytes, fmtClock, ltr } from "@/utils/i18n";
import { isKept, LOG_WINDOW, parsePosition, type LogSeek } from "@/api/logWindow";
import { m } from "@/paraglide/messages.js";
import { runActive, runApiProvider } from "@/utils/runs/runDisplay";
import { Button, IconButton, StatusIndicator } from "@/components/ui";

export function LogTerminal({ run, seek = null, onSeekTaken }: {
  run: Pick<Run, "id" | "status" | "contact" | "host" | "backend">;
  seek?: LogSeek | null;
  onSeekTaken?: (seek: LogSeek) => void;
}) {
  const [editing, setEditing] = useState(false);
  const { terminalRef, follower, view } = useRunLog(run, seek, onSeekTaken);

  const contactLost = run.contact !== null;
  const { len, kept, span, following, loading, unavailable, error, replaced } = view;
  const paged = len !== null && (len > LOG_WINDOW || !following);
  const live = runActive(run.status);

  function jumpFromBar(event: MouseEvent<HTMLButtonElement>) {
    if (len === null) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const fraction = (event.clientX - rect.left) / rect.width;
    follower.current?.goTo(Math.floor(len * fraction - LOG_WINDOW / 2));
  }

  const percent = (bytes: number) => len ? `${(bytes / len) * 100}%` : "0%";
  const atEnd = len !== null && span.end >= len;
  const provider = runApiProvider(run);
  const authMessage = provider === "k8s_job" ? m.run_notice_cluster_auth() : provider ? m.run_notice_provider_auth() : null;
  const unavailableHost = ltr(unavailable?.host ?? run.host ?? m.run_notice_the_host());
  const empty = span.end === span.start;
  const overlay = !empty
    ? null
    : unavailable
      ? unavailable.contact === "needs_auth"
        ? authMessage ?? m.log_unavailable_auth({ host: unavailableHost })
        : m.log_unavailable({ host: unavailableHost, time: fmtClock(unavailable.since) })
      : error ?? (loading && paged && !isKept(kept, span) && run.host ? m.log_loading_from({ host: ltr(run.host) }) : null);

  return (
    <div className="flex h-full w-full flex-col">
      {replaced && <p role="status" className="m-0 shrink-0 border-b border-border-variant bg-background px-3 py-1.5 text-xs text-subtext">{m.log_replaced_since_cited()}</p>}
      {paged && (
        <div className="shrink-0 bg-background text-xs text-subtext">
          <div className="flex items-center gap-1 border-b border-border-variant px-1.5 py-1">
            <IconButton size="small" aria-label={m.log_go_start()} data-tip={m.log_go_start()} data-tip-align="start" disabled={span.start === 0} onClick={() => follower.current?.goTo(0)}>
              <ChevronFirst size={14} />
            </IconButton>
            <IconButton size="small" aria-label={m.log_earlier()} data-tip={m.log_earlier()} disabled={span.start === 0} onClick={() => follower.current?.goTo(span.start - LOG_WINDOW)}>
              <ChevronLeft size={14} />
            </IconButton>
            {editing ? (
              <input
                autoFocus
                aria-label={m.log_go_to()}
                placeholder={m.log_go_to_placeholder()}
                className="h-6 w-32 rounded-sm border border-border bg-background px-1.5 text-xs text-text"
                onBlur={() => setEditing(false)}
                onKeyDown={(event) => {
                  if (event.key === "Escape") setEditing(false);
                  if (event.key !== "Enter") return;
                  const start = parsePosition(event.currentTarget.value, len);
                  if (start === null) return;
                  setEditing(false);
                  follower.current?.goTo(start);
                }}
              />
            ) : (
              <Button size="small" variant="ghost" className="h-6 px-1.5 text-xs tabular-nums" data-tip={m.log_go_to()} onClick={() => setEditing(true)}>
                {following ? m.log_position_end({ total: fmtBytes(len) }) : m.log_position({ start: fmtBytes(span.start), total: fmtBytes(len) })}
              </Button>
            )}
            <IconButton size="small" aria-label={m.log_later()} data-tip={m.log_later()} disabled={following || atEnd} onClick={() => follower.current?.goTo(span.end)}>
              <ChevronRight size={14} />
            </IconButton>
            <IconButton size="small" aria-label={m.log_go_end()} data-tip={m.log_go_end()} disabled={following} onClick={() => follower.current?.follow()}>
              <ChevronLast size={14} />
            </IconButton>
            <span className="flex-1" />
            {following
              ? live && (contactLost
                ? <span className="pe-1.5 text-accent-amber">{m.log_paused()}</span>
                : <StatusIndicator tone="info" live className="pe-1.5 text-xs font-normal text-subtext">{m.log_following()}</StatusIndicator>)
              : live && <Button size="small" variant="ghost" className="h-6 px-1.5 text-xs" onClick={() => follower.current?.follow()}>{m.log_follow()}</Button>}
          </div>
          <div className="px-2 py-1.5">
            <button
              type="button"
              aria-label={m.log_range()}
              className="relative block h-1.5 w-full overflow-hidden rounded-full bg-[repeating-linear-gradient(135deg,var(--color-border-variant)_0_3px,transparent_3px_6px)]"
              onClick={jumpFromBar}
            >
              {kept.map(([start, end]) => (
                <span key={start} className="absolute inset-y-0 bg-border" style={{ left: percent(start), width: percent(end - start) }} />
              ))}
              <span className="absolute inset-y-0 min-w-0.75 rounded-full bg-text" style={{ left: percent(span.start), width: percent(Math.max(span.end, span.start + LOG_WINDOW) - span.start) }} />
            </button>
          </div>
        </div>
      )}
      <div className="relative min-h-0 flex-1 py-3 px-4">
        <div ref={terminalRef} className="h-full w-full" />
        {overlay && (
          <div role="status" className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-terminal p-6 text-center text-sm text-muted">
            <p className="m-0 max-w-120">{overlay}</p>
            {unavailable && paged && (
              <div className="flex gap-2">
                <Button size="small" onClick={() => follower.current?.goTo(0)}>{m.log_go_start()}</Button>
                <Button size="small" onClick={() => follower.current?.follow()}>{m.log_go_end()}</Button>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
