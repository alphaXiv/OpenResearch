import { useSyncExternalStore } from "react";
import { getLocale } from "./paraglide/runtime.js";

/** The local calendar day a moment falls on, so two moments on the same day share a key. */
export function dayKey(ms: number): string {
  const date = new Date(ms);
  return `${date.getFullYear()}-${date.getMonth() + 1}-${date.getDate()}`;
}

/** Whole days between two moments, counted on the local calendar rather than in 24-hour spans. */
function daysApart(from: number, to: number): number {
  const start = new Date(from);
  const end = new Date(to);
  const startDay = new Date(start.getFullYear(), start.getMonth(), start.getDate()).getTime();
  const endDay = new Date(end.getFullYear(), end.getMonth(), end.getDate()).getTime();
  return Math.round((endDay - startDay) / 86_400_000);
}

/** "today" and "yesterday" while the words still help, the full date once they don't. */
export function dayLabel(ms: number, now: number): string {
  const days = daysApart(ms, now);
  if (days <= 1) return new Intl.RelativeTimeFormat(getLocale(), { numeric: "auto" }).format(-days, "day");
  return new Intl.DateTimeFormat(getLocale(), { weekday: "long", day: "numeric", month: "long", year: "numeric" }).format(ms);
}

/** The hover timestamp: the hour alone today, the date ahead of it once the day has passed. */
export function hoverStamp(ms: number, now: number): string {
  const time = new Date(ms).toLocaleTimeString(getLocale(), { hour: "numeric", minute: "2-digit" });
  const days = daysApart(ms, now);
  if (days === 0) return time;

  const day = days === 1
    ? dayLabel(ms, now)
    : new Intl.DateTimeFormat(getLocale(), { year: "numeric", month: "2-digit", day: "2-digit" }).format(ms);
  return `${day} · ${time}`;
}

// --- the current day ---------------------------------------------------------
// A window left open overnight keeps rendering "today" until it wakes, so wake
// it: the next local midnight, and any time the window comes back to the front.

let today = Date.now();
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function refreshToday(): void {
  const next = Date.now();
  if (dayKey(next) === dayKey(today)) return;
  today = next;
  for (const listener of listeners) listener();
}

function scheduleMidnight(): void {
  const now = new Date();
  const next = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
  // A second past the boundary, so the callback never lands on yesterday's date.
  window.setTimeout(() => {
    refreshToday();
    scheduleMidnight();
  }, next.getTime() - now.getTime() + 1_000);
}

if (typeof window !== "undefined") {
  window.addEventListener("focus", refreshToday);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refreshToday();
  });
  scheduleMidnight();
}

/** The moment "today" was last confirmed, for labels and hover stamps that depend on it. */
export function useTodayMs(): number {
  return useSyncExternalStore(subscribe, () => today, () => today);
}
