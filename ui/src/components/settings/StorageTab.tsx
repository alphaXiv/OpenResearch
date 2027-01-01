import { useDataDirMove } from "./useDataDirMove";
import type { DataDirSettings } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { fmtBytes, ltr } from "@/utils/i18n";
import { ProgressBar } from "@/components/ui/ProgressBar";
import { Button, LoadingRow, Spinner } from "@/components/ui";
import { TooltipIconButton } from "@/components/ui/TooltipIconButton";
import { X } from "lucide-react";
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
  const { settings, loadError, path, changePath, canMove, checking, validation, moving, progress, lastMove, error, check, dismiss, confirmMove } = useDataDirMove();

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

          {settings.source !== "env" && (
            <form className="mt-3.5 flex flex-col gap-2.5 font-sans text-sm text-text border-t border-t-border pt-3.5" onSubmit={(e) => { e.preventDefault(); confirmMove(); }}>
              <label className="flex flex-col gap-1 text-sm font-medium text-text">
                {m.settings_page_new_location()}
                <input
                  className="text-sm font-normal placeholder:text-subtext"
                  type="text"
                  value={path}
                  onChange={(e) => changePath(e.target.value)}
                  placeholder="/absolute/path/to/openresearch"
                  autoComplete="off"
                  spellCheck={false}
                  disabled={moving}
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

              {moving && (
                <ProgressBar
                  value={progress?.copied ?? 0}
                  max={progress?.total ?? 0}
                  label={progress ? movePhaseLabel(progress.phase) : m.storage_moving()}
                  caption={
                    progress && progress.total > 0 ? (
                      <span className="text-sm">
                        {fmtBytes(progress.copied)} / {fmtBytes(progress.total)}
                      </span>
                    ) : undefined
                  }
                />
              )}
              {lastMove?.state === "done" && (
                <SettingsNote role="status" className="flex items-start justify-between gap-2">
                  <span>
                    {m.settings_page_moved_orx_is_now_using_the_new_location()}
                    {lastMove.oldPathLeft && (
                      <>
                        {" "}
                        {m.settings_old_copy_left({ path: ltr(lastMove.oldPathLeft) })}
                      </>
                    )}
                  </span>
                  <TooltipIconButton type="button" label={m.settings_move_dismiss()} size="small" onClick={() => void dismiss()}><X size={14} /></TooltipIconButton>
                </SettingsNote>
              )}
              {lastMove?.state === "failed" && (
                <div role="alert" className="flex items-start justify-between gap-2 text-base text-accent-red">
                  <span className="whitespace-pre-wrap">{m.settings_page_move_failed()} {lastMove.error}</span>
                  <TooltipIconButton type="button" label={m.settings_move_dismiss()} size="small" onClick={() => void dismiss()}><X size={14} /></TooltipIconButton>
                </div>
              )}

              <div className="mt-1.5 flex justify-end gap-2.5">
                <Button
                  type="button"

                  onClick={() => void check()}
                  disabled={checking || !canMove}
                >
                  {checking ? m.common_checking() : m.settings_check()}
                </Button>
                <Button variant="primary"
                  type="submit"

                  disabled={!canMove}
                >
                  {moving ? m.storage_moving() : m.storage_move_here()}
                </Button>
              </div>
            </form>
          )}
        </SettingsCard>
      )}
    </>
  );
}
