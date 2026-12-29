import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import type { K8sSettings } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutSaveK8sSettings } from "@/mutations/settings";
import { showAlert } from "@/utils/showAlert";

export function useK8sSettingsForm() {
  const workspace = useWorkspace();
  const { getK8sSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;

  const settingsQuery = useQuery(getK8sSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [context, setContext] = useState("");
  const [namespace, setNamespace] = useState("");
  const [saving, setSaving] = useState(false);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const previousSettings = useRef<K8sSettings | null>(null);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || (
      context === (previous.context ?? "") && namespace.trim() === previous.namespace
    ))) {
      setContext(settings.context ?? "");
      setNamespace(settings.namespace);
    }
  }, [settings, context, namespace]);

  const unchanged =
    settings !== null &&
    context === (settings.context ?? "") &&
    namespace.trim() === settings.namespace;

  async function checkAgain() {
    if (checking || saving || !unchanged) return;
    setChecking(true);
    try {
      await queryClient.query({ ...getK8sSettingsQuery(), staleTime: 0 });
    } catch (err) {
      showAlert(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setChecking(false);
    }
  }

  async function save() {
    if (saving || checking) return;
    setSaving(true);
    setError(null);
    try {
      const saved = await mutSaveK8sSettings.runAsHeadlessPromise(workspace, { context, namespace: namespace.trim() }, {});
      setContext(saved.context ?? "");
      setNamespace(saved.namespace);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return { settings, loadError, context, setContext, namespace, setNamespace, unchanged, checking, saving, error, checkAgain, save };
}
