import { useSyncExternalStore } from "react";

export function savedSwitch(key: string, initial: boolean, apply: (on: boolean) => void) {
  const listeners = new Set<() => void>();
  let on = initial;
  try {
    const saved = localStorage.getItem(key);
    if (saved) on = saved === "on";
  } catch {}
  apply(on);

  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  };

  const set = (next: boolean) => {
    on = next;
    try {
      localStorage.setItem(key, next ? "on" : "off");
    } catch {}
    apply(on);
    for (const listener of listeners) listener();
  };

  return function useSavedSwitch(): [boolean, (next: boolean) => void] {
    return [useSyncExternalStore(subscribe, () => on), set];
  };
}
