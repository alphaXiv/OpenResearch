import { useSyncExternalStore } from "react";
import { syncDesktopAppearance } from "./desktopTitlebar";

export type ThemePreference = "system" | "light" | "dark";

const STORAGE_KEY = "orx:theme";

function readStoredPreference(): ThemePreference {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (stored === "light" || stored === "dark" || stored === "system") {
      return stored;
    }
  } catch {
  }
  return "system";
}

let preference: ThemePreference = readStoredPreference();
const listeners = new Set<() => void>();

function resolveTheme(pref: ThemePreference): "light" | "dark" {
  if (pref !== "system") return pref;
  return window.matchMedia("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
}

function applyResolvedTheme(): void {
  document.documentElement.dataset.theme = resolveTheme(preference);
  syncDesktopAppearance(preference);
}

export function setThemePreference(next: ThemePreference): void {
  preference = next;
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
  }
  applyResolvedTheme();
  for (const listener of listeners) listener();
}

export function getThemePreference(): ThemePreference {
  return preference;
}

window
  .matchMedia("(prefers-color-scheme: dark)")
  .addEventListener("change", () => {
    if (preference === "system") applyResolvedTheme();
  });

applyResolvedTheme();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function subscribeResolved(listener: () => void): () => void {
  const observer = new MutationObserver(listener);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  return () => observer.disconnect();
}

const COLORED_MARKDOWN_KEY = "orx:colored-markdown";

function readColoredMarkdown(): boolean {
  try {
    return localStorage.getItem(COLORED_MARKDOWN_KEY) === "on";
  } catch {
    return false;
  }
}

let coloredMarkdown = readColoredMarkdown();
document.documentElement.dataset.coloredMarkdown = coloredMarkdown ? "on" : "off";

export function useColoredMarkdown(): [boolean, (next: boolean) => void] {
  const value = useSyncExternalStore(
    subscribe,
    () => coloredMarkdown,
    () => false,
  );
  const set = (next: boolean) => {
    coloredMarkdown = next;
    try {
      localStorage.setItem(COLORED_MARKDOWN_KEY, next ? "on" : "off");
    } catch {
    }
    document.documentElement.dataset.coloredMarkdown = next ? "on" : "off";
    for (const listener of listeners) listener();
  };
  return [value, set];
}

export function useResolvedTheme(): "light" | "dark" {
  return useSyncExternalStore(
    subscribeResolved,
    () => (document.documentElement.dataset.theme === "dark" ? "dark" : "light"),
    () => "light",
  );
}

export function useThemePreference(): [
  ThemePreference,
  (next: ThemePreference) => void,
] {
  const value = useSyncExternalStore(
    subscribe,
    () => preference,
    () => preference,
  );
  return [value, setThemePreference];
}
