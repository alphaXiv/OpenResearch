import { useEffect, useState } from "react";
import type { WorkspaceEvents } from "./workspace";

const TITLE_REVEAL_CLEAR_MS = 1000;

export function useTitleReveals(onChatEvent: WorkspaceEvents["onChatEvent"]): ReadonlyMap<string, number> {
  const [reveals, setReveals] = useState<ReadonlyMap<string, number>>(new Map());
  useEffect(() => {
    const seen = new Map<string, string | null>();
    const timers = new Set<number>();
    const unsubscribe = onChatEvent((event) => {
      if (event.type !== "session") return;
      const { id, title, titleSource } = event.session;
      const known = seen.has(id);
      const changed = seen.get(id) !== title;
      seen.set(id, title);
      if (!known || !changed || titleSource !== "generated") return;
      setReveals((current) => new Map(current).set(id, (current.get(id) ?? 0) + 1));
      const timer = window.setTimeout(() => {
        timers.delete(timer);
        setReveals((current) => {
          if (!current.has(id)) return current;
          const next = new Map(current);
          next.delete(id);
          return next;
        });
      }, TITLE_REVEAL_CLEAR_MS);
      timers.add(timer);
    });
    return () => {
      unsubscribe();
      timers.forEach((timer) => window.clearTimeout(timer));
    };
  }, [onChatEvent]);
  return reveals;
}
