import { useSyncExternalStore } from "react";

export type SidebarGrouping = "projects" | "inbox";
export type WorkingPlace = "above" | "below" | "bottom";

const GROUPING_KEY = "sidebar-grouping";
const INBOX_INTRO_KEY = "sidebar-inbox-intro";
const WORKING_PLACE_KEY = "sidebar-working-place";

function readGrouping(): SidebarGrouping | null {
  try {
    const stored = localStorage.getItem(GROUPING_KEY);
    return stored === "projects" || stored === "inbox" ? stored : null;
  } catch {
    return null;
  }
}

function readWorkingPlace(): WorkingPlace {
  try {
    const stored = localStorage.getItem(WORKING_PLACE_KEY);
    return stored === "above" || stored === "below" || stored === "bottom" ? stored : "above";
  } catch {
    return "above";
  }
}

const listeners = new Set<() => void>();
const notify = () => {
  for (const listener of listeners) listener();
};

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function hasStoredSidebarGrouping(): boolean {
  return readGrouping() !== null;
}

export function sidebarGroupingEverStored(): boolean {
  try {
    return localStorage.getItem(GROUPING_KEY) !== null;
  } catch {
    return true;
  }
}

export function skipInboxIntroForInboxUsers(): void {
  try {
    const stored = localStorage.getItem(GROUPING_KEY);
    if (stored && stored !== "projects" && !localStorage.getItem(INBOX_INTRO_KEY)) localStorage.setItem(INBOX_INTRO_KEY, "seen");
  } catch {}
}

export function markInboxIntroPendingUnlessSeen(): boolean {
  try {
    if (localStorage.getItem(INBOX_INTRO_KEY) === "seen") return false;
    localStorage.setItem(INBOX_INTRO_KEY, "pending");
    return true;
  } catch {
    return false;
  }
}

export function markInboxIntroSeen(): void {
  try {
    localStorage.setItem(INBOX_INTRO_KEY, "seen");
  } catch {}
}

function setSidebarGroupingPreference(next: SidebarGrouping): void {
  try {
    localStorage.setItem(GROUPING_KEY, next);
  } catch {}
  notify();
}

export function useSidebarGrouping(): [SidebarGrouping, (next: SidebarGrouping) => void] {
  const value = useSyncExternalStore<SidebarGrouping>(
    subscribe,
    () => readGrouping() ?? "inbox",
    () => "inbox",
  );
  return [value, setSidebarGroupingPreference];
}

function setWorkingPlacePreference(next: WorkingPlace): void {
  try {
    localStorage.setItem(WORKING_PLACE_KEY, next);
  } catch {}
  notify();
}

export function useWorkingPlace(): [WorkingPlace, (next: WorkingPlace) => void] {
  const value = useSyncExternalStore<WorkingPlace>(
    subscribe,
    readWorkingPlace,
    () => "above",
  );
  return [value, setWorkingPlacePreference];
}
