import { useQuery, type QueryKey, type UseQueryOptions } from "@tanstack/react-query";
import { useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";

export function useBackendCredentials<T, K extends QueryKey>(options: UseQueryOptions<T, Error, T, K>) {
  const { queryClient } = useWorkspace();
  const settingsQuery = useQuery(options);
  const settings = settingsQuery.data ?? null;
  const [actionError, setError] = useState<string | null>(null);
  const error = actionError ?? settingsQuery.error?.message ?? null;
  const [refreshing, setRefreshing] = useState(false);
  const checking = settingsQuery.isPending || refreshing;
  const [saving, setSaving] = useState(false);

  async function refresh() {
    if (checking || saving) return;
    setRefreshing(true);
    setError(null);
    try {
      await queryClient.query({ ...options, staleTime: 0 });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  async function save(write: () => Promise<void>) {
    if (checking || saving) return;
    setSaving(true);
    setError(null);
    try {
      await write();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return { settings, error, checking, saving, refresh, save };
}
