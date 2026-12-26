import { loadDictionary } from "./dictionaries";
import { useSyncExternalStore } from "react";
import {
  getLocale,
  isLocale,
  localStorageKey,
  overwriteGetLocale,
  setLocale as setParaglideLocale,
  type Locale,
} from "./paraglide/runtime.js";

const listeners = new Set<() => void>();

let active = getLocale();
overwriteGetLocale(() => active);
let choice = 0;

async function changeLanguage(next: Locale, persist: boolean) {
  const version = ++choice;
  if (next === active) {
    if (persist) void setParaglideLocale(next, { reload: false });
    return;
  }
  try {
    await loadDictionary(next);
    if (version !== choice) return;
    if (persist) void setParaglideLocale(next, { reload: false });
    active = next;
    document.documentElement.lang = next;
    for (const listener of listeners) listener();
  } catch (error) {
    if (version !== choice) return;
    const { showAlert } = await import("./components/ui/Toast");
    showAlert(error instanceof Error ? error.message : String(error), "error");
  }
}

export function setLocale(next: Locale) {
  void changeLanguage(next, true);
}

window.addEventListener("storage", (event) => {
  if (event.key === localStorageKey && isLocale(event.newValue)) void changeLanguage(event.newValue, false);
});

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useLocale(): Locale {
  return useSyncExternalStore(subscribe, getLocale, getLocale);
}
