import { useEffect, useState } from "react";
import { useMutate } from "@clo/react-mutation";
import { Gauge } from "lucide-react";
import { fmtDuration, type PlanUsage } from "@/api/api";
import type { PlanResets } from "@/api/api.gen";
import { fmtClock } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { mutSetChatLimitTimer } from "@/mutations/chat";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useSpendReset } from "@/components/settings/Usage";
import { Button } from "@/components/ui";
import { errorText } from "@/utils/errorText";

export function LimitBanner({ agent, resetAt, sessionId, stopped, queued, plan, retry, clear }: {
  agent: string;
  resetAt: number | null;
  sessionId?: string;
  stopped: boolean;
  queued: number;
  plan?: PlanUsage;
  retry?: { run: () => void; busy: boolean; recovering: boolean };
  clear?: { run: () => void; busy: boolean };
}) {
  const workspace = useWorkspace();
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (resetAt === null) return undefined;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [resetAt]);
  const timer = useMutate(mutSetChatLimitTimer);

  if (resetAt === null && !(stopped && queued > 0) && !retry) return null;
  const unknownReset = resetAt === null && !!retry;
  const wait = resetAt !== null && resetAt > now ? fmtDuration(resetAt - now) : null;
  const time = resetAt === null ? "" : fmtClock(resetAt);
  const waiting = queued > 0 || !!retry;
  const detail = unknownReset ? m.chat_limit_unknown_reset()
    : resetAt === null ? null
    : !waiting ? m.chat_limit_new_chat({ time })
    : stopped ? m.chat_limit_waits({ time })
    : m.chat_limit_continues({ time });
  const toggle = sessionId && waiting && !unknownReset && (resetAt === null
    ? { label: m.chat_limit_send_now(), stop: false }
    : { label: stopped ? m.chat_limit_start_timer() : m.chat_limit_stop_timer(), stop: !stopped });
  const resets = resetAt !== null && plan?.resets && plan.resets.available > 0 ? plan.resets : undefined;

  return (
    <div role="status" className="limit-banner mb-2.5 flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-border bg-accent-amber-subtle px-3 py-2 text-sm text-text">
      <Gauge size={16} className="shrink-0 text-accent-amber" aria-hidden="true" />
      <div className="min-w-0 flex-1 basis-48">
        <p className="m-0 font-medium">{resetAt === null && !retry ? m.chat_limit_back_waits() : m.chat_limit_title({ agent })}</p>
        {detail && <p className="m-0 text-subtext">{detail}</p>}
        {timer.error !== undefined && (
          <p role="alert" dir="auto" className="m-0 text-accent-red">{errorText(timer.error)}</p>
        )}
      </div>
      {(wait || resets || toggle || retry || clear) && (
        <div className="flex max-w-full flex-wrap items-center gap-2">
          {wait && <span className="tabular-nums text-subtext">{wait}</span>}
          {resets && plan && <UseReset plan={plan} resets={resets} />}
          {toggle && (
            <Button type="button" size="small" disabled={timer.isPending} onClick={() => timer.run(workspace, sessionId, toggle.stop)}>
              {toggle.label}
            </Button>
          )}
          {retry && (
            <Button type="button" size="small" disabled={timer.isPending || retry.busy} onClick={retry.run}>
              {retry.recovering ? m.chat_starting() : m.chat_try_again()}
            </Button>
          )}
          {clear && (
            <Button type="button" size="small" disabled={timer.isPending || clear.busy} onClick={clear.run}>
              {m.chat_try_again()}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

function UseReset({ plan, resets }: { plan: PlanUsage; resets: PlanResets }) {
  const spend = useSpendReset(plan, resets);
  return <Button type="button" size="small" variant="primary" onClick={spend}>{m.usage_reset_confirm()}</Button>;
}
