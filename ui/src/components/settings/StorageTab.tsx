import { useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import type { DataDirMove } from "@/queries/settings";
import { moveDataDir } from "@/mutations/settings";
import type { DataDirSettings, DataDirValidation } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { fmtBytes, ltr } from "@/utils/i18n";
import { ProgressBar } from "@/components/ui/ProgressBar";
import { Button, LoadingRow, Spinner } from "@/components/ui";
import { errorText } from "@/utils/errorText";
import { SettingsCard } from "./SettingsCard";
import { SettingsNote } from "./SettingsNote";
import { KeyValueList, KeyValue } from "./KeyValueList";

const DATA_DIR_SOURCE_LABEL: Record<DataDirSettings["source"], () => string> = {
  env: m.storage_source_env,
  config: m.storage_source_saved,
  xdg: m.storage_source_xdg,
  default: m.storage_source_default,
};

const MOVE_PHASE_LABELS: Partial<Record<string, () => string>> = {
  preparing: m.storage_preparing,
  copying: m.storage_copying,
  verifying: m.storage_verifying,
  finalizing: m.storage_finalizing,
};
const movePhaseLabel = (phase: string) => MOVE_PHASE_LABELS[phase]?.() ?? phase;

export function StorageTab() {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const { getDataDirQuery, dataDirMoveQuery } = workspace.queries;
  const { call } = workspace;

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

  const envForced = settings?.source === "env";
  const trimmed = path.trim();
  const unchanged = trimmed === settings?.current;

  async function check() {
    if (checking || !trimmed) return;
    setChecking(true);
    setError(null);
    setValidation(null);
    try {
      setValidation(await call("settings.dataDir.validate", null, { path: trimmed }));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setChecking(false);
    }
  }

  function startMove(e: React.SubmitEvent) {
    e.preventDefault();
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

  return (
    <>
      <p className="mt-0 mx-0 mb-4.5 text-sm leading-relaxed text-subtext">
        {m.settings_storage_description()}
      </p>
      {loadError ? (
        <SettingsCard>
          <div className="text-base text-accent-red whitespace-pre-wrap">{loadError}</div>
        </SettingsCard>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading()}
        </LoadingRow>
      ) : (
        <SettingsCard>
          <div className="mb-3">
            <h3 className="mt-0 mb-2.5 text-base font-semibold text-text">{m.settings_page_data_directory()}</h3>
          </div>
          <KeyValueList>
            <KeyValue label={m.settings_page_current()}>{settings.current}</KeyValue>
            <KeyValue label={m.settings_page_source()}>{DATA_DIR_SOURCE_LABEL[settings.source]()}</KeyValue>
          </KeyValueList>

          {!envForced && (
            <form className="mt-3.5 flex flex-col gap-2.5 font-sans text-sm text-text border-t border-t-border pt-3.5" onSubmit={startMove}>
              <label className="flex flex-col gap-1 text-sm font-medium text-text">
                {m.settings_page_new_location()}
                <input
                  className="text-sm font-normal placeholder:text-subtext"
                  type="text"
                  value={path}
                  onChange={(e) => {
                    setPath(e.target.value);
                    setValidation(null);
                  }}
                  placeholder="/absolute/path/to/openresearch"
                  autoComplete="off"
                  spellCheck={false}
                  disabled={move.kind === "moving"}
                />
              </label>

              {validation && "treeBytes" in validation && validation.ok && (
                <SettingsNote>
                  {m.settings_page_ready_to_move()} {fmtBytes(validation.treeBytes)}
                  {validation.freeBytes != null && ` — ${m.storage_free_at_target({ size: ltr(fmtBytes(validation.freeBytes)) })}`}
                  {validation.sameFilesystem ? m.storage_same_disk() : ""}.
                </SettingsNote>
              )}
              {validation && ! validation.ok && "error" in validation && (
                <div className="text-base text-accent-red whitespace-pre-wrap">{validation.error}</div>
              )}
              {error && <div className="text-base text-accent-red whitespace-pre-wrap">{error}</div>}

              {move.kind === "moving" && (
                <ProgressBar
                  value={move.copied}
                  max={move.total}
                  label={movePhaseLabel(move.phase)}
                  caption={
                    move.total > 0 ? (
                      <span className="text-sm">
                        {fmtBytes(move.copied)} / {fmtBytes(move.total)}
                      </span>
                    ) : undefined
                  }
                />
              )}
              {move.kind === "done" && (
                <SettingsNote>
                  {m.settings_page_moved_orx_is_now_using_the_new_location()}
                  {move.oldPathLeft && (
                    <>
                      {" "}
                      {m.settings_old_copy_left({ path: ltr(move.oldPathLeft) })}
                    </>
                  )}
                </SettingsNote>
              )}
              {move.kind === "error" && <div className="text-base text-accent-red whitespace-pre-wrap">{m.settings_page_move_failed()} {move.message}</div>}

              <div className="mt-1.5 flex justify-end gap-2.5">
                <Button
                  type="button"

                  onClick={() => void check()}
                  disabled={checking || !trimmed || unchanged || move.kind === "moving"}
                >
                  {checking ? m.common_checking() : m.settings_check()}
                </Button>
                <Button variant="primary"
                  type="submit"

                  disabled={!trimmed || unchanged || move.kind === "moving"}
                >
                  {move.kind === "moving" ? m.storage_moving() : m.storage_move_here()}
                </Button>
              </div>
            </form>
          )}
        </SettingsCard>
      )}
    </>
  );
}
