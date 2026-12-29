import { useEffect, useState } from "react";
import type { ComputeDefault, ComputeSettings, ComputeTargetId } from "@/api/api";
import { errorText } from "@/utils/errorText";

const FLAVORED_TARGETS: ComputeTargetId[] = [
  "hf",
  "modal",
  "slurm",
  "ray",
  "vercel",
  "openresearch",
];
const FLAVOR_REQUIRED: ComputeTargetId[] = ["hf", "modal", "openresearch"];

const FLAVOR_SUGGESTIONS: Partial<Record<ComputeTargetId, string[]>> = {
  hf: ["cpu-basic", "t4-small", "a10g-small", "a10g-large", "a100-large", "h100", "h200"],
  modal: ["cpu", "t4", "l4", "a10g", "a100", "a100-80gb", "l40s", "h100", "h100:2"],
  slurm: ["cpu", "gpu", "h100:1", "h100:2", "a100:4"],
  ray: ["cpu", "cpu:2", "gpu", "gpu:1", "gpu:1,cpu:4", "gpu:1,mem:8GiB"],
  vercel: ["cpu", "cpu-1", "cpu-4", "cpu-8", "cpu-16", "cpu-32"],
  openresearch: ["h100_sxm", "h100_sxm:2", "cpu5c", "cpu5g", "cpu5m"],
};

export const CUSTOM_FLAVOR_ID = "__custom__";

function isCustomFlavor(backend: ComputeTargetId | typeof DEFAULT_TARGET_ID, flavor: string) {
  const suggestions = backend === DEFAULT_TARGET_ID ? undefined : FLAVOR_SUGGESTIONS[backend];
  return Boolean(flavor && !(suggestions ?? []).includes(flavor));
}

export const DEFAULT_TARGET_ID = "__default__";

export function useDestinationDraft({ settings, value, onSave }: {
  settings: ComputeSettings;
  value: ComputeDefault | null;
  onSave: (target: ComputeDefault | null) => Promise<unknown>;
}) {
  const savedBackend: ComputeTargetId | typeof DEFAULT_TARGET_ID = value?.backend ?? DEFAULT_TARGET_ID;
  const savedFlavor = value?.flavor ?? "";
  const [backend, setBackend] = useState(savedBackend);
  const [flavor, setFlavor] = useState(savedFlavor);
  const [customFlavor, setCustomFlavor] = useState(isCustomFlavor(savedBackend, savedFlavor));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const picked = backend === DEFAULT_TARGET_ID ? null : backend;
  const flavored = picked !== null && FLAVORED_TARGETS.includes(picked);
  const flavorRequired = picked !== null && FLAVOR_REQUIRED.includes(picked);
  const flavorSuggestions = picked ? FLAVOR_SUGGESTIONS[picked] ?? [] : [];
  const unchanged =
    backend === savedBackend && (!flavored || flavor.trim() === savedFlavor);

  useEffect(() => {
    setBackend(savedBackend);
    setFlavor(savedFlavor);
    setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
  }, [savedBackend, savedFlavor]);

  async function save(nextBackend: ComputeTargetId | typeof DEFAULT_TARGET_ID, nextFlavor: string) {
    if (saving) return;
    const target = nextBackend === DEFAULT_TARGET_ID
      ? null
      : { backend: nextBackend, flavor: FLAVORED_TARGETS.includes(nextBackend) ? nextFlavor.trim() || null : null };
    if (target && FLAVOR_REQUIRED.includes(target.backend) && !target.flavor) return;
    setSaving(true);
    setError(null);
    try {
      await onSave(target);
    } catch (err) {
      setError(errorText(err));
      setBackend(savedBackend);
      setFlavor(savedFlavor);
      setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
    } finally {
      setSaving(false);
    }
  }

  function changeBackend(id: string) {
    if (id === DEFAULT_TARGET_ID) {
      setBackend(DEFAULT_TARGET_ID);
      setFlavor("");
      setCustomFlavor(false);
      if (savedBackend !== DEFAULT_TARGET_ID) void save(DEFAULT_TARGET_ID, "");
      return;
    }
    const next = settings.targets.find((candidate) => candidate.id === id);
    if (!next) return;
    setBackend(next.id);
    const nextFlavor = next.id === savedBackend ? savedFlavor : "";
    setFlavor(nextFlavor);
    setCustomFlavor(isCustomFlavor(next.id, nextFlavor));
    if (!FLAVOR_REQUIRED.includes(next.id)) void save(next.id, nextFlavor);
  }

  function changeFlavor(id: string) {
    if (id === CUSTOM_FLAVOR_ID) {
      setCustomFlavor(true);
      return;
    }
    setCustomFlavor(false);
    setFlavor(id);
    if (!flavorRequired || id) void save(backend, id);
  }

  const saveEdits = () => { if (!unchanged) void save(backend, flavor); };

  function leaveCustomFlavor() {
    if (flavorRequired && !flavor.trim()) {
      if (backend === savedBackend) {
        setFlavor(savedFlavor);
        setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
      }
      return;
    }
    saveEdits();
  }

  return {
    backend,
    picked,
    changeBackend,
    saving,
    error,
    saveEdits,
    flavor: {
      value: flavor,
      offered: flavored,
      required: flavorRequired,
      suggestions: flavorSuggestions,
      custom: customFlavor,
      change: changeFlavor,
      type: setFlavor,
      leaveCustom: leaveCustomFlavor,
      closeCustom: () => setCustomFlavor(false),
    },
  };
}
