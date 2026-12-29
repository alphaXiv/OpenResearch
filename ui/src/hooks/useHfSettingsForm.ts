import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutSaveHfToken, mutSaveHfNamespace } from "@/mutations/settings";

export function useHfSettingsForm() {
  const workspace = useWorkspace();
  const { getHfSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;

  const settingsQuery = useQuery(getHfSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [token, setToken] = useState("");
  const [saving, setSaving] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [namespaceSaving, setNamespaceSaving] = useState(false);
  const busy = saving || refreshing || namespaceSaving;

  async function chooseNamespace(id: string) {
    if (!settings?.username || busy) return;
    setNamespaceSaving(true);
    setError(null);
    try {
      await mutSaveHfNamespace.runAsHeadlessPromise(workspace, id === settings.username ? null : id, {});
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setNamespaceSaving(false);
    }
  }

  async function refresh() {
    if (busy || (!settings && !loadError)) return;
    setRefreshing(true);
    setError(null);
    try {
      await queryClient.query({ ...getHfSettingsQuery(), staleTime: 0 });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  async function saveToken() {
    if (!token.trim() || busy || (!settings && !loadError)) return;
    setSaving(true);
    setError(null);
    try {
      await mutSaveHfToken.runAsHeadlessPromise(workspace, token.trim(), {});
      setToken("");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return { settings, loadError, reload: () => void settingsQuery.refetch(), token, setToken, saving, refreshing, busy, error, chooseNamespace, refresh, saveToken };
}
