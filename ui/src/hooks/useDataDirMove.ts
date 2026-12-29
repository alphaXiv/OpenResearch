import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import type { DataDirValidation } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import type { DataDirMove } from "@/queries/settings";
import { moveDataDir } from "@/mutations/settings";
import { ltr } from "@/utils/i18n";
import { errorText } from "@/utils/errorText";

export function useDataDirMove() {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const { getDataDirQuery, dataDirMoveQuery } = workspace.queries;
  const { validateDataDir } = workspace.api;

  const settingsOptions = getDataDirQuery();
  const settingsQuery = useQuery(settingsOptions);
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [path, setPath] = useState("");
  const [checking, setChecking] = useState(false);
  const [validation, setValidation] = useState<DataDirValidation | null>(null);
  const move: DataDirMove = useQuery(dataDirMoveQuery()).data ?? { kind: "idle" };
  const [shownCurrent, setShownCurrent] = useState<string | null>(null);
  const [shownMove, setShownMove] = useState(move.kind);
  const [error, setError] = useState<string | null>(null);

  if (settings && settings.current !== shownCurrent) {
    setShownCurrent(settings.current);
    setPath(settings.current);
  }
  if (move.kind !== shownMove) {
    setShownMove(move.kind);
    if (move.kind === "done") setValidation(null);
  }

  const trimmed = path.trim();
  const unchanged = trimmed === settings?.current;

  function changePath(value: string) {
    setPath(value);
    setValidation(null);
  }

  async function check() {
    if (checking || !trimmed) return;
    setChecking(true);
    setError(null);
    setValidation(null);
    try {
      setValidation(await validateDataDir(trimmed));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setChecking(false);
    }
  }

  function confirmMove() {
    if (move.kind === "moving" || !trimmed || unchanged) return;
    setError(null);
    showConfirmDialog({
      title: m.storage_move_here(),
      description: m.storage_move_confirm({ path: ltr(trimmed) }),
      confirmLabel: m.storage_move_here(),
      onCancel: "close",
      onConfirm: () => moveDataDir(workspace, trimmed, validation && "treeBytes" in validation ? validation.treeBytes : 0),
    });
  }

  return { settings, loadError, path, changePath, movable: Boolean(trimmed) && !unchanged && move.kind !== "moving", checking, validation, move, error, check, confirmMove };
}
