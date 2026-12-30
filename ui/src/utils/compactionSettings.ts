import { showAlert } from "@/utils/showAlert";
import type { createDialogs } from "@/components/ui/dialogs";
import { m } from "@/paraglide/messages.js";
import type { CompactionSettingsGuard, Workspace } from "@/hooks/useWorkspace";

export function compactionGuards(workspace: Workspace): CompactionSettingsGuard[] {
  return [workspace.compactionSettings, ...workspace.compactionSettingsGuards];
}

function confirmDiscard(
  showConfirmDialog: ReturnType<typeof createDialogs>["showConfirmDialog"],
): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    showConfirmDialog({
      title: m.settings_compaction_discard_title(),
      description: m.settings_compaction_discard_description(),
      confirmLabel: m.settings_compaction_discard_confirm(),
      cancelLabel: m.settings_compaction_discard_cancel(),
      destructive: true,
      onConfirm: () => resolve(true),
      onCancel: () => resolve(false),
    });
  });
}

export async function confirmCompactionDiscard(
  guards: Iterable<CompactionSettingsGuard>,
  showConfirmDialog: ReturnType<typeof createDialogs>["showConfirmDialog"],
  beforeDiscard?: () => Promise<boolean>,
): Promise<boolean> {
  const all = [...guards];
  if (all.some((guard) => guard.saving)) {
    showAlert(m.settings_compaction_saving_wait(), "warning", { id: "compaction-saving" });
    return false;
  }
  const dirty = all.some((guard) => guard.dirty);
  if (dirty && !await confirmDiscard(showConfirmDialog)) return false;
  if (beforeDiscard && !await beforeDiscard()) return false;
  if (dirty) for (const guard of all) guard.discard?.();
  return true;
}
