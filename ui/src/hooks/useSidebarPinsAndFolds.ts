import { useState } from "react";
import type { RailSection } from "@/utils/sidebarLayout";

const PINNED_KEY = "sidebar-pinned-projects";
const COLLAPSED_KEY = "sidebar-collapsed-projects";

function readStrings(key: string, fallback = "[]"): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(key) ?? fallback);
    return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
  } catch { return []; }
}

export function useSidebarPinsAndFolds() {
  const [collapsedInbox, setCollapsedInbox] = useState<string[]>(() => readStrings("sidebar-inbox-collapsed", '["done"]'));
  const [pinnedProjects, setPinnedProjects] = useState<string[]>(() => readStrings(PINNED_KEY));
  const [collapsedProjects, setCollapsedProjects] = useState<string[]>(() => readStrings(COLLAPSED_KEY));
  const toggleCollapsed = (group: string) => {
    const next = collapsedProjects.includes(group) ? collapsedProjects.filter((id) => id !== group) : [...collapsedProjects, group];
    setCollapsedProjects(next);
    try { localStorage.setItem(COLLAPSED_KEY, JSON.stringify(next)); } catch {}
  };
  const togglePinned = (key: string) => {
    const next = pinnedProjects.includes(key) ? pinnedProjects.filter((id) => id !== key) : [...pinnedProjects, key];
    setPinnedProjects(next);
    try { localStorage.setItem(PINNED_KEY, JSON.stringify(next)); } catch {}
  };
  const setSectionCollapsed = (section: RailSection, collapsed: boolean) => {
    const next = collapsed ? [...collapsedInbox, section] : collapsedInbox.filter((id) => id !== section);
    setCollapsedInbox(next);
    try { localStorage.setItem("sidebar-inbox-collapsed", JSON.stringify(next)); } catch {}
  };
  return { collapsedInbox, pinnedProjects, collapsedProjects, toggleCollapsed, togglePinned, setSectionCollapsed };
}
