import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { fmtClock, fmtNumber, ltr } from "@/utils/i18n";
import type { RunDisplay, RunNotice } from "./runDisplay";

const STATUS_LABELS: Partial<Record<string, () => string>> = {
  done: m.status_done,
  failed: m.status_failed,
  submitting: m.status_submitting,
  running: m.status_running,
  starting: m.status_starting,
  cancelling: m.status_cancelling,
  cancellation_pending: m.status_cancellation_pending,
  cancelled: m.status_cancelled,
  not_fully_stopped: m.status_not_fully_stopped,
  cancelled_unconfirmed: m.status_cancelled_unconfirmed,
  unreachable: m.status_unreachable,
  needs_auth: m.status_needs_auth,
  unconfirmed: m.status_unconfirmed,
  lost: m.status_lost,
  abandoned: m.status_abandoned,
  auto_stopped: m.status_auto_stopped,
  revising: m.status_revising,
  flagged: m.status_flagged,
  flagged_ended: m.status_flagged,
  idle: m.status_idle,
};

export function statusLabel(s: string, stopping?: RunDisplay["stopping"]): string {
  if (stopping) {
    const plural = new Intl.PluralRules(getLocale()).select(stopping.count);
    const messages = {
      zero: m.status_stopping_zero,
      one: m.status_stopping_one,
      two: m.status_stopping_two,
      few: m.status_stopping_few,
      many: m.status_stopping_many,
      other: m.status_stopping_other,
    };
    return messages[plural]({ count: ltr(fmtNumber(stopping.count)), host: ltr(stopping.host) });
  }
  const localized = STATUS_LABELS[s];
  if (localized) return localized();
  return s.charAt(0).toUpperCase() + s.slice(1);
}

export function runNoticeCopy(notice: RunNotice, nextRetryMs: number | null, provider: string | null, figure = (value: string) => value): { lead: string; detail: string | null; next?: string; tone: "warning" | "caution" | "quiet" } {
  const authLead = provider === "k8s_job" ? m.run_notice_cluster_auth() : provider ? m.run_notice_provider_auth() : null;
  const host = (name: string | null) => ltr(name ?? m.run_notice_the_host());
  switch (notice.kind) {
    case "unreachable": {
      const lead = m.run_notice_unreachable({ host: host(notice.host), time: figure(fmtClock(notice.since)) });
      const retry = nextRetryMs === null ? "" : ` ${m.run_notice_retry_at({ time: ltr(fmtClock(nextRetryMs)) })}`;
      return { lead: lead + retry, detail: notice.cause, tone: "warning" };
    }
    case "needs_auth":
      return { lead: authLead ?? m.run_notice_needs_auth({ host: figure(host(notice.host)) }), detail: notice.cause, tone: "warning" };
    case "cancelling":
      return { lead: m.status_cancelling(), detail: null, tone: "caution" };
    case "cancel_pending":
      return notice.contact === "unreachable"
        ? { lead: m.status_cancellation_pending(), detail: `${m.run_notice_cancel_pending({ host: host(notice.host), time: fmtClock(notice.since) })} ${m.run_notice_cancel_pending_later()}`, tone: "warning" }
        : { lead: m.status_cancellation_pending(), detail: authLead ?? m.run_notice_cancel_pending_auth({ host: host(notice.host) }), tone: "warning" };
    case "unconfirmed_launch":
      return { lead: m.run_notice_unconfirmed_launch(), detail: notice.detail, tone: "caution" };
    case "cancel_pending_launch":
      return notice.detail
        ? { lead: m.status_cancellation_pending(), detail: notice.detail, next: m.run_notice_cancel_pending_launch_unknown(), tone: "caution" }
        : { lead: m.status_cancellation_pending(), detail: m.run_notice_cancel_pending_launch(), tone: "caution" };
    case "cancel_unconfirmed":
      return { lead: m.status_cancellation_pending(), detail: notice.detail, tone: "caution" };
    case "cancel_refused":
      return { lead: m.status_cancellation_pending(), detail: notice.detail, next: m.run_notice_cancel_refused(), tone: "caution" };
    case "not_fully_stopped":
      return { lead: statusLabel(notice.kind, notice), detail: null, tone: "caution" };
    case "cancelled_unconfirmed": {
      const detail = notice.unreadable.length
        ? m.run_notice_cancel_unreadable({ pids: ltr(notice.unreadable.join(", ")) })
        : m.run_notice_cancel_uncovered();
      return { lead: m.status_cancelled_unconfirmed(), detail, tone: "caution" };
    }
    case "unreconciled":
      return { lead: m.run_notice_unreconciled(), detail: notice.detail, tone: "caution" };
    case "log_pending":
      return { lead: m.run_notice_log_pending({ host: host(notice.host) }), detail: null, tone: "quiet" };
    case "log_failed":
      return { lead: m.run_notice_log_failed({ host: host(notice.host) }), detail: notice.cause, tone: "warning" };
    case "notice_failed":
      return { lead: m.run_notice_post_failed({ error: notice.error }), detail: null, tone: "warning" };
    case "abandoned":
      return {
        lead: notice.host ? m.run_notice_abandoned({ host: ltr(notice.host) }) : m.run_notice_abandoned_no_host(),
        detail: null,
        tone: "quiet",
      };
    default:
      return notice satisfies never;
  }
}
