import { useEffect, useState } from "react";
import type { ContextUsage } from "@/api/api.gen";

const COLD_COMPACT_MIN_TOKENS = 200_000;

export function useColdPromptCache(contextUsage: ContextUsage | null | undefined): boolean {
  const cacheWarmUntil = (contextUsage?.usedTokens ?? 0) >= COLD_COMPACT_MIN_TOKENS
    && contextUsage?.cacheTtlSecs && contextUsage.cacheWarmedAt
    ? contextUsage.cacheWarmedAt + contextUsage.cacheTtlSecs * 1000
    : null;
  const [cacheCold, setCacheCold] = useState(false);
  useEffect(() => {
    const wait = cacheWarmUntil === null ? null : cacheWarmUntil - Date.now();
    setCacheCold(wait !== null && wait <= 0);
    if (wait === null || wait <= 0) return undefined;
    const timer = window.setTimeout(() => setCacheCold(true), wait);
    return () => window.clearTimeout(timer);
  }, [cacheWarmUntil]);
  return cacheCold;
}
