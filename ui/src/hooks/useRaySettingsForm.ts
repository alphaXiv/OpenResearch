import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import type { RayPreflight, RaySettings } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutSaveRaySettings } from "@/mutations/settings";

export function useRaySettingsForm() {
  const workspace = useWorkspace();
  const { rayPreflight } = workspace.api;

  const settingsQuery = useQuery(workspace.queries.getRaySettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [address, setAddress] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [test, setTest] = useState<"testing" | RayPreflight | null>(null);

  const previousSettings = useRef<RaySettings | null>(null);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || (address === (previous.address ?? "")))) {
      setAddress(settings.address ?? "");
    }
  }, [settings, address]);

  const unchanged = settings !== null && address === (settings.address ?? "");

  function changeAddress(value: string) {
    setAddress(value);
    setTest(null);
  }

  async function save() {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      const saved = await mutSaveRaySettings.runAsHeadlessPromise(workspace, { address }, {});
      setAddress(saved.address ?? "");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  async function runPreflight() {
    setTest("testing");
    try {
      setTest(await rayPreflight(address.trim() || undefined));
    } catch (err) {
      setTest({
        reachable: false,
        address: address.trim() || "(unknown)",
        rayVersion: null,
        error: err instanceof Error ? err.message : String(err),
      });
    }
  }

  return { settings, loadError, address, changeAddress, unchanged, saving, error, save, test, runPreflight };
}
