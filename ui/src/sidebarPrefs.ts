import { useSyncExternalStore } from "react";

export type SidebarGrouping = "projects" | "inbox";
export type WorkingPlace = "above" | "below" | "bottom";

const GROUPING_KEY = "sidebar-grouping";
const WORKING_PLACE_KEY = "sidebar-working-place";
const FIXED_ORDER_KEY = "sidebar-fixed-order";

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

function readFixedOrder(): boolean {
  try {
    return localStorage.getItem(FIXED_ORDER_KEY) === "true";
  } catch {
    return false;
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

function setFixedOrderPreference(next: boolean): void {
  try {
    localStorage.setItem(FIXED_ORDER_KEY, String(next));
  } catch {}
  notify();
}

export function useFixedOrder(): [boolean, (next: boolean) => void] {
  return [useSyncExternalStore(subscribe, readFixedOrder, () => false), setFixedOrderPreference];
}
