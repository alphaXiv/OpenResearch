import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import type { DataDirValidation } from "@/api/api.gen";
import { useAction } from "./useAction";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { dismissDataDirMove, moveDataDir } from "@/mutations/settings";
import { ltr } from "@/utils/i18n";

export function useDataDirMove() {
  const workspace = useWorkspace();
  const { getDataDirQuery, dataDirMoveProgressQuery } = workspace.queries;

  const settingsQuery = useQuery(getDataDirQuery());
  const settings = settingsQuery.data ?? null;
  const [path, setPath] = useState("");
  const [validation, setValidation] = useState<DataDirValidation | null>(null);
  const progress = useQuery(dataDirMoveProgressQuery()).data;
  const lastMove = settings?.lastMove;
  const moving = Boolean(progress) || lastMove?.state === "moving";
  const ended = progress || lastMove?.state === "moving" ? null : lastMove;
  const [shownCurrent, setShownCurrent] = useState<string | null>(null);
  const [shownMove, setShownMove] = useState(ended?.state);
  const { busy, error, setError, run } = useAction();

  if (settings && settings.current !== shownCurrent) {
    setShownCurrent(settings.current);
    setPath(settings.current);
  }
  if (ended?.state !== shownMove) {
    setShownMove(ended?.state);
    if (ended?.state === "done") setValidation(null);
  }

  const trimmed = path.trim();
  const canMove = Boolean(trimmed) && trimmed !== settings?.current && !moving;

  function changePath(value: string) {
    setPath(value);
    setValidation(null);
  }

  function check() {
    setValidation(null);
    return run("check", async () => setValidation(await workspace.call("settings.dataDir.validate", null, { path: trimmed })));
  }

  function dismiss() {
    return run("dismiss", () => dismissDataDirMove(workspace));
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

  return { settings, loadError: settings ? null : settingsQuery.error?.message ?? null, path, changePath, canMove, checking: busy === "check", validation, moving, progress, ended, error, check, dismiss, confirmMove };
}
