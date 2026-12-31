import { useState } from "react";

function readStrings(key: string, fallback: string): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(key) ?? fallback);
    return Array.isArray(stored) ? stored.filter((id: unknown): id is string => typeof id === "string") : [];
  } catch { return []; }
}

export function useStoredStrings(key: string, fallback = "[]") {
  const [strings, setStrings] = useState(() => readStrings(key, fallback));
  const toggle = (value: string) => {
    const next = strings.includes(value) ? strings.filter((item) => item !== value) : [...strings, value];
    setStrings(next);
    try { localStorage.setItem(key, JSON.stringify(next)); } catch {}
  };
  return [strings, toggle] as const;
}
