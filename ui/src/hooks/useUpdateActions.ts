import { useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutSetReleaseChannel, mutSetAutoUpdate, mutApplyUpdate } from "@/mutations/settings";

export type UpdateActionRunner = (which: "apply" | "cli", action: () => Promise<unknown>) => Promise<void>;

export function useUpdateActions() {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const [busy, setBusy] = useState<"apply" | "cli" | null>(null);
  const [error, setError] = useState<string | null>(null);

  const run: UpdateActionRunner = async (which, action) => {
    setBusy(which);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  const showError = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  const applyUpdate = () => run("apply", () => mutApplyUpdate.runAsHeadlessPromise(workspace, {}));

  const setAutoUpdate = (on: boolean) => {
    setError(null);
    mutSetAutoUpdate.runWithOptions(workspace, on, { onError: showError });
  };

  const switchToStable = () => {
    setError(null);
    mutSetReleaseChannel.runWithOptions(workspace, "stable", { onError: showError });
  };

  const confirmCanary = () => showConfirmDialog({
    title: m.settings_canary_confirm_title(),
    description: m.settings_canary_confirm_description(),
    confirmLabel: m.settings_canary_confirm_action(),
    onCancel: "close",
    onConfirm: async () => {
      setError(null);
      await mutSetReleaseChannel.runAsHeadlessPromise(workspace, "canary", {});
    },
  });

  return { busy, error, run, applyUpdate, setAutoUpdate, switchToStable, confirmCanary };
}
