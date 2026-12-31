import { Popover } from "@base-ui/react/popover";
import { ChevronUp, Clock, Pause, Play, RefreshCw } from "lucide-react";
import { useContext, useEffect, useState } from "react";
import type { SwarmDetail } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { useWorkspace } from "@/hooks/useWorkspace";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { Button } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { formatRemainingMs } from "@/utils/swarmConfig";

const INTERVAL_OPTIONS: readonly { label: string; ms: number }[] = [
  { label: "30m", ms: 30 * 60_000 },
  { label: "1h", ms: 60 * 60_000 },
  { label: "2h", ms: 120 * 60_000 },
];

export function DirectorCheckinBar({ detail }: { detail: SwarmDetail }) {
  const workspace = useWorkspace();
  const { portalContainer } = useContext(WorkspaceDomContext);
  const { swarm } = detail;
  const [open, setOpen] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 5_000);
    return () => window.clearInterval(timer);
  }, []);

  const isRunning = swarm.status === "running";
  const checkinIntervalMs = swarm.checkinIntervalMs ?? 3_600_000;
  const countdown = !isRunning
    ? swarm.status
    : swarm.checkinPaused
      ? m.swarm_director_paused()
      : swarm.nextCheckinAt
        ? formatRemainingMs(Math.max(0, swarm.nextCheckinAt - now))
        : formatRemainingMs(checkinIntervalMs);

  async function runAction(
    action: "now" | "pause" | "resume" | "set_interval",
    intervalMs?: number,
  ) {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await workspace.call("swarms.checkin", { id: swarm.id }, { action, intervalMs });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Popover.Root modal={false} open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        render={
          <Button
            type="button"
            size="small"
            variant="ghost"
            aria-label={m.swarm_director_interval_label()}
            className="h-7 shrink-0 gap-1.5 px-2 font-mono text-xs tabular-nums text-subtext [&:hover:not(:disabled)]:bg-hover-muted"
          />
        }
      >
        <Clock
          size={12}
          className={cn(
            "shrink-0",
            isRunning && !swarm.checkinPaused ? "text-accent-teal" : "text-muted",
          )}
          aria-hidden="true"
        />
        <span className="font-medium text-text">{countdown}</span>
        <ChevronUp size={11} className="text-muted" aria-hidden="true" />
      </Popover.Trigger>

      <Popover.Portal container={portalContainer}>
        <Popover.Positioner
          className="z-70"
          positionMethod="fixed"
          side="top"
          align="start"
          sideOffset={6}
          collisionPadding={8}
        >
          <Popover.Popup className="w-60 rounded-xl border border-border bg-background p-2 shadow-menu outline-none">
            <div className="flex flex-col gap-0.5">
              <button
                type="button"
                disabled={busy || !isRunning}
                onClick={() => {
                  setOpen(false);
                  void runAction("now");
                }}
                className="flex w-full cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs text-text transition-colors duration-120 ease-standard hover:bg-surface disabled:cursor-not-allowed disabled:opacity-50 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
              >
                <RefreshCw size={13} className={cn("shrink-0 text-accent-teal", busy && "animate-spin")} aria-hidden="true" />
                <span>{m.swarm_director_checkin_now()}</span>
              </button>
              <button
                type="button"
                disabled={busy || !isRunning}
                onClick={() => void runAction(swarm.checkinPaused ? "resume" : "pause")}
                className="flex w-full cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs text-text transition-colors duration-120 ease-standard hover:bg-surface disabled:cursor-not-allowed disabled:opacity-50 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus"
              >
                {swarm.checkinPaused ? (
                  <Play size={13} className="shrink-0 text-accent-green" aria-hidden="true" />
                ) : (
                  <Pause size={13} className="shrink-0 text-subtext" aria-hidden="true" />
                )}
                <span>
                  {swarm.checkinPaused ? m.swarm_director_resume_timer() : m.swarm_director_pause_timer()}
                </span>
              </button>
            </div>

            <div className="mt-2 border-t border-border-variant pt-2">
              <div className="mb-1 px-1.5 text-2xs font-medium text-muted">
                {m.swarm_director_interval_label()}
              </div>
              <div
                role="group"
                aria-label={m.swarm_director_interval_label()}
                className="flex items-center gap-1 px-1"
              >
                {INTERVAL_OPTIONS.map(({ label, ms }) => {
                  const selected = Math.abs(checkinIntervalMs - ms) < 30_000;
                  return (
                    <button
                      key={label}
                      type="button"
                      disabled={busy}
                      aria-pressed={selected}
                      onClick={() => void runAction("set_interval", ms)}
                      className={cn(
                        "flex-1 cursor-pointer rounded-md px-2 py-1 font-mono text-2xs font-medium transition-colors duration-120 ease-standard disabled:cursor-not-allowed disabled:opacity-50 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus",
                        selected
                          ? "bg-accent-teal-subtle text-ink-teal ring-1 ring-accent-teal-border"
                          : "bg-surface text-subtext hover:bg-hover-subtle hover:text-text",
                      )}
                    >
                      {label}
                    </button>
                  );
                })}
              </div>
            </div>

            {error && (
              <div role="alert" className="mt-1.5 px-1.5 text-2xs text-accent-red">
                {error}
              </div>
            )}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
