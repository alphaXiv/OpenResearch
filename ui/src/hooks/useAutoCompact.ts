import { useEffect, useState } from "react";
import type { Chat } from "@/hooks/useChat";

const COLD_COMPACT_MIN_TOKENS = 200_000;

export type AutoCompact = ReturnType<typeof useAutoCompact>;

export function useAutoCompact({ activeId, openSession, busy }: Chat, available: boolean) {
  const usage = openSession?.contextUsage;
  const cacheWarmUntil = (usage?.usedTokens ?? 0) >= COLD_COMPACT_MIN_TOKENS && usage?.cacheTtlSecs && usage.cacheWarmedAt
    ? usage.cacheWarmedAt + usage.cacheTtlSecs * 1000
    : null;
  const [cacheCold, setCacheCold] = useState(false);
  useEffect(() => {
    const wait = cacheWarmUntil === null ? null : cacheWarmUntil - Date.now();
    setCacheCold(wait !== null && wait <= 0);
    if (wait === null || wait <= 0) return undefined;
    const timer = window.setTimeout(() => setCacheCold(true), wait);
    return () => window.clearTimeout(timer);
  }, [cacheWarmUntil]);
  const [fullContextSessionId, setFullContextSessionId] = useState<string | null>(null);
  const fullContext = fullContextSessionId === activeId;
  const offered = cacheCold && !busy && available;
  return {
    offered,
    fullContext,
    compactsNextTurn: offered && !fullContext,
    setFullContext: (full: boolean) => setFullContextSessionId(full ? activeId : null),
  };
}
