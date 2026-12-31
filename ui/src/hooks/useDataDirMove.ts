import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import type { DataDirValidation } from "@/api/api.gen";
import { useAction } from "@/hooks/useAction";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import type { DataDirMove } from "@/queries/settings";
import { moveDataDir } from "@/mutations/settings";
import { ltr } from "@/utils/i18n";

export function useDataDirMove() {
  const workspace = useWorkspace();
  const { getDataDirQuery, dataDirMoveQuery } = workspace.queries;

  const settingsQuery = useQuery(getDataDirQuery());
  const settings = settingsQuery.data ?? null;
  const [path, setPath] = useState("");
  const [validation, setValidation] = useState<DataDirValidation | null>(null);
  const move: DataDirMove = useQuery(dataDirMoveQuery()).data ?? { kind: "idle" };
  const [shownCurrent, setShownCurrent] = useState<string | null>(null);
  const [shownMove, setShownMove] = useState(move.kind);
  const { busy, error, setError, run } = useAction();

  if (settings && settings.current !== shownCurrent) {
    setShownCurrent(settings.current);
    setPath(settings.current);
  }
  if (move.kind !== shownMove) {
    setShownMove(move.kind);
    if (move.kind === "done") setValidation(null);
  }

  const trimmed = path.trim();
  const canMove = Boolean(trimmed) && trimmed !== settings?.current && move.kind !== "moving";

  function changePath(value: string) {
    setPath(value);
    setValidation(null);
  }

  function check() {
    setValidation(null);
    return run("check", async () => setValidation(await workspace.call("settings.dataDir.validate", null, { path: trimmed })));
  }

  function confirmMove() {
    if (!canMove) return;
    setError(null);
    workspace.dialogs.showConfirmDialog({
      title: m.storage_move_here(),
      description: m.storage_move_confirm({ path: ltr(trimmed) }),
      confirmLabel: m.storage_move_here(),
      onCancel: "close",
      onConfirm: () => moveDataDir(workspace, trimmed, validation && "treeBytes" in validation ? validation.treeBytes : 0),
    });
  }

  return { settings, loadError: settings ? null : settingsQuery.error?.message ?? null, path, changePath, canMove, checking: busy !== null, validation, move, error, check, confirmMove };
}
