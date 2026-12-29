import { useState } from "react";
import type { EnvSettings } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutSetEnvVar, mutDeleteEnvVar } from "@/mutations/settings";
import { showAlert } from "@/utils/showAlert";
import { errorText } from "@/utils/errorText";

function showEnvError(name: string, err: unknown) {
  const message = errorText(err);
  showAlert(message.includes(name) ? message : `${name}: ${message}`, "error");
}

export function useEnvVarWrites(projectId: string | undefined) {
  const workspace = useWorkspace();
  const [saving, setSaving] = useState(false);

  async function saveValue(key: string, value: string, onSaved: (saved: EnvSettings) => void) {
    if (saving) return;
    setSaving(true);
    try {
      onSaved(await mutSetEnvVar.runAsHeadlessPromise(workspace, { key, value, projectId }, {}));
    } catch (err) {
      showEnvError(key, err);
    } finally {
      setSaving(false);
    }
  }

  function saveDescription(key: string, description: string, onError: () => void) {
    mutSetEnvVar.runWithOptions(workspace, { key, description, projectId }, {
      onError: (err) => { onError(); showEnvError(key, err); },
    });
  }

  function remove(key: string) {
    if (saving) return;
    mutDeleteEnvVar.runWithOptions(workspace, key, projectId, { onError: (err) => showEnvError(key, err) });
  }

  return { saving, saveValue, saveDescription, remove };
}
