import { useEffect, useState } from "react";
import { Clock, Pencil, TriangleAlert, X } from "lucide-react";
import { Button, Tooltip } from "@/components/ui";
import { EscapeScope } from "@/components/ui/EscapeScope";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { QueuedMessageControls } from "@/hooks/useQueuedMessages";
import { m } from "@/paraglide/messages.js";
import { queuedRetryLabel } from "@/utils/chat/chatRecovery";
import { autoDir, fmtClock } from "@/utils/i18n";
import { isImeKey } from "@/utils/imeKey";

export function QueuedMessages({ chat: { activeId, queued, paused }, queue, agent: { usageLimit, limitTimerStopped, limitTurn }, canSteerTurn }: {
  chat: Chat;
  queue: QueuedMessageControls;
  agent: AgentChoice;
  canSteerTurn: boolean;
}) {
  const { parked, editingQueued, setEditingQueued } = queue;
  const nextRetryAt = queued.reduce<number | null>((earliest, item) => {
    if (item.dispatchState !== "retrying" || typeof item.nextRetryAt !== "number") return earliest;
    return earliest === null ? item.nextRetryAt : Math.min(earliest, item.nextRetryAt);
  }, null);
  const [clock, setClock] = useState(() => Date.now());
  useEffect(() => {
    if (nextRetryAt === null) return undefined;
    setClock(Date.now());
    if (nextRetryAt <= Date.now()) return undefined;
    const timer = window.setInterval(() => {
      const current = Date.now();
      setClock(current);
      if (current >= nextRetryAt) window.clearInterval(timer);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [nextRetryAt]);
  const waiting = limitTimerStopped || (Boolean(limitTurn) && !usageLimit);
  const canStartPaused = paused && !usageLimit && !waiting;
  const firstBlockedQueueIndex = parked.findIndex((item) => item.dispatchState === "blocked");
  if (parked.length === 0) return null;
  return (
    <div className="composer-queued flex flex-col gap-1 mb-2.5">
      {parked.map((q, index) => {
        const canSendNow = q.dispatchState === "queued" && ((canSteerTurn && q.canSteer === true) || canStartPaused);
        const editing = editingQueued?.sessionId === activeId && editingQueued.id === q.id ? editingQueued : null;
        return (
        <div
          key={q.id}
          className="queued-chip flex flex-wrap items-center gap-x-2 gap-y-1 py-1.5 px-2.5 text-sm text-subtext bg-background border border-border rounded-sm"
          title={q.error ? `${q.text}\n\n${q.error}` : q.text}
        >
          {q.dispatchState === "blocked"
            ? <TriangleAlert size={14} className="shrink-0 text-accent-amber" />
            : <Clock size={14} className="shrink-0 text-muted" />}
          {editing ? (
            <>
              <textarea
                dir="auto"
                autoFocus
                rows={1}
                aria-label={m.chat_edit_queued_message()}
                value={editing.text}
                onFocus={(event) => event.currentTarget.setSelectionRange(event.currentTarget.value.length, event.currentTarget.value.length)}
                onChange={(event) => setEditingQueued({ ...editing, text: event.target.value })}
                onBlur={queue.commitEdit}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !event.shiftKey && !isImeKey(event.nativeEvent)) {
                    event.preventDefault();
                    event.currentTarget.blur();
                  }
                }}
                className="min-w-0 flex-1 resize-none field-sizing-content max-h-40 rounded-sm border border-focus-border bg-background px-1.5 py-0.5 text-sm text-text outline-none"
              />
              <EscapeScope onEscape={() => setEditingQueued(null)} />
            </>
          ) : (
            <span className="flex-1 overflow-hidden text-ellipsis whitespace-nowrap text-text">
              {q.text}
            </span>
          )}
          {q.dispatchState !== "blocked" && !canSendNow && !editing && (
            <span className="shrink-0 text-sm text-muted">
              {q.dispatchState === "retrying" ? queuedRetryLabel(q.nextRetryAt, clock)
                : waiting ? m.chat_queued_waiting()
                : usageLimit ? m.chat_queued_sends_at({ time: fmtClock(usageLimit.resetAt) })
                : m.chat_queued()}
            </span>
          )}
          {q.dispatchState === "blocked" ? (
            <>
              <button
                onClick={() => queue.retry(q.id)}
                aria-label={m.a11y_retry_queued_message({ text: q.text })}
                className="shrink-0 px-1.5 py-0.5 border border-border rounded-sm text-sm text-text bg-background cursor-pointer [&:hover]:border-border-hover-strong"
              >
                {m.app_retry()}
              </button>
              <button
                onClick={() => queue.remove(q.id)}
                aria-label={m.a11y_remove_queued_message({ text: q.text })}
                className="shrink-0 px-1.5 py-0.5 border-0 text-sm text-muted bg-transparent cursor-pointer [&:hover]:text-text"
              >
                {m.chat_panel_remove()}
              </button>
              {index === firstBlockedQueueIndex && index < parked.length - 1 && (
                <span className="basis-full ps-5 text-sm text-muted">
                  {m.chat_panel_later_queued_messages_will_wait_until_this_is()}
                </span>
              )}
            </>
          ) : (
            editing ? null : <>
              {activeId && q.dispatchState === "queued" && q.canEdit === true && (
                <Tooltip interactive content={m.chat_edit_queued_message()}>
                  <button
                    type="button"
                    aria-label={m.a11y_edit_queued_message({ text: autoDir(q.text) })}
                    onClick={() => setEditingQueued({ sessionId: activeId, id: q.id, original: q.text, text: q.text })}
                    className="shrink-0 inline-flex items-center justify-center w-4 h-4 p-0 border-0 rounded-full text-muted bg-transparent cursor-pointer [&:hover]:text-text"
                  >
                    <Pencil size={12} />
                  </button>
                </Tooltip>
              )}
              {canSendNow && (
                <Button
                  type="button"
                  size="compact"
                  onClick={() => queue.sendNow(q.id)}
                  aria-label={m.a11y_send_queued_now({ text: autoDir(q.text) })}
                >
                  {m.chat_queued_send_now()}
                </Button>
              )}
              <button
                title={m.chat_panel_remove_queued_message()}
                aria-label={m.chat_panel_remove_queued_message()}
                onClick={() => queue.remove(q.id)}
                className="shrink-0 inline-flex items-center justify-center w-4 h-4 p-0 border-0 rounded-full text-muted cursor-pointer [&:hover]:bg-text [&:hover]:text-background"
              >
                <X size={12} />
              </button>
            </>
          )}
        </div>
        );
      })}
    </div>
  );
}
