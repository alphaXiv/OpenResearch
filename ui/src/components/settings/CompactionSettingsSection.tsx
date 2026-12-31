import { useEffect, useId, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { RotateCcw } from "lucide-react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutSetCompactionSettings } from "@/mutations/settings";
import type { CompactionSettingsPatch, CompactionSettingsView } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { autoDir } from "@/utils/i18n";
import { cn } from "@/components/ui/cn";
import { Button, IconButton, Input, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import { SettingsCard } from "./SettingsCard";
import { SettingsRow } from "./SettingsRow";
import { SettingsSection } from "./SettingsSection";

const COMPACTION_FIELDS = ["opencode", "codex", "claudeCode", "antigravity", "fallback"] as const;
type CompactionField = (typeof COMPACTION_FIELDS)[number];
type CompactionDraft = Record<CompactionField, string>;

function compactionDraft(settings: CompactionSettingsView): CompactionDraft {
  const value = (field: CompactionField) => settings.values[field] === settings.defaults[field] ? "" : String(settings.values[field]);
  return {
    opencode: value("opencode"),
    codex: value("codex"),
    claudeCode: value("claudeCode"),
    antigravity: value("antigravity"),
    fallback: value("fallback"),
  };
}

export function CompactionSettingsSection() {
  const workspace = useWorkspace();
  const settingsQuery = useQuery(workspace.queries.getCompactionSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const [draft, setDraft] = useState<CompactionDraft>({
    opencode: "",
    codex: "",
    claudeCode: "",
    antigravity: "",
    fallback: "",
  });
  const [dirtyFields, setDirtyFields] = useState<Set<CompactionField>>(new Set());
  const dirtyFieldsRef = useRef(dirtyFields);
  dirtyFieldsRef.current = dirtyFields;
  const syncedSettingsRef = useRef<CompactionSettingsView | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const formId = useId();
  const errorId = `${formId}-compaction-error`;

  useEffect(() => {
    const guard = workspace.compactionSettings;
    guard.dirty = dirtyFields.size > 0;
    guard.saving = saving;
    guard.discard = () => {
      setDirtyFields(new Set());
      setSaveError(null);
      if (settings) setDraft(compactionDraft(settings));
      guard.dirty = false;
    };
    return () => { guard.discard = undefined; };
  }, [workspace, dirtyFields, saving, settings]);

  useEffect(() => () => {
    workspace.compactionSettings.dirty = false;
    workspace.compactionSettings.saving = false;
    workspace.compactionSettings.discard = undefined;
  }, [workspace]);

  useEffect(() => {
    if (!settings) {
      syncedSettingsRef.current = null;
      return;
    }
    const previous = syncedSettingsRef.current;
    syncedSettingsRef.current = settings;
    const fresh = compactionDraft(settings);
    setDraft((current) => {
      let changed = false;
      const next = { ...current };
      for (const field of COMPACTION_FIELDS) {
        const valueChanged = !previous
          || previous.values[field] !== settings.values[field]
          || previous.defaults[field] !== settings.defaults[field];
        if (valueChanged && !dirtyFieldsRef.current.has(field) && next[field] !== fresh[field]) {
          next[field] = fresh[field];
          changed = true;
        }
      }
      return changed ? next : current;
    });
  }, [settings]);

  const labels: Record<CompactionField, string> = {
    opencode: m.settings_compaction_opencode(),
    codex: m.settings_compaction_codex(),
    claudeCode: m.settings_compaction_claude_code(),
    antigravity: m.settings_compaction_antigravity(),
    fallback: m.settings_compaction_fallback(),
  };
  const isInvalid = (field: CompactionField) => {
    const raw = draft[field].trim();
    return raw !== "" && (!/^\d+$/.test(raw) || Number(raw) < 1 || Number(raw) > 86_400);
  };
  const invalid = COMPACTION_FIELDS.some(isInvalid);
  const queryError = settingsQuery.error?.message ?? null;
  const error = saveError ?? queryError;
  const shownError = invalid ? m.settings_compaction_invalid() : error;

  const update = (field: CompactionField, value: string) => {
    setDraft((current) => ({ ...current, [field]: value }));
    setDirtyFields((current) => {
      const next = new Set(current);
      const raw = value.trim();
      const unchanged = settings && (raw === "" || /^\d+$/.test(raw)) && (raw === ""
        ? settings.values[field] === settings.defaults[field]
        : Number(raw) === settings.values[field]);
      if (unchanged) next.delete(field);
      else next.add(field);
      return next;
    });
    setSaveError(null);
  };

  const save = async () => {
    if (!settings || invalid || saving || dirtyFields.size === 0) return;
    const values = Object.fromEntries(
      COMPACTION_FIELDS.filter((field) => dirtyFields.has(field)).map((field) => {
        const raw = draft[field].trim();
        const parsed = raw === "" ? null : Number(raw);
        return [field, parsed === settings.defaults[field] ? null : parsed];
      }),
    ) as CompactionSettingsPatch;
    setSaving(true);
    setSaveError(null);
    try {
      const saved = await mutSetCompactionSettings.runAsHeadlessPromise(workspace, { values }, {});
      setDraft(compactionDraft(saved));
      setDirtyFields(new Set());
    } catch (error) {
      setSaveError(error instanceof Error ? error.message : String(error));
    } finally {
      setSaving(false);
    }
  };

  if (!settings) {
    return (
      <SettingsSection title={m.settings_compaction_heading()}>
        {queryError ? (
          <SettingsCard className="settings-card">
            <p className="m-0 text-sm text-accent-red whitespace-pre-wrap" role="alert">{queryError}</p>
          </SettingsCard>
        ) : (
          <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>
        )}
      </SettingsSection>
    );
  }

  return (
    <SettingsSection title={m.settings_compaction_heading()}>
      <p className="mt-0 mb-3 text-sm text-subtext">{m.settings_compaction_description()}</p>
      <SettingsCard className="settings-card">
        <form onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}>
          {COMPACTION_FIELDS.map((field) => {
            const label = labels[field];
            const inputId = `${formId}-${field}`;
            const fieldInvalid = isInvalid(field);
            const resetLabel = m.settings_compaction_reset_field({ field: autoDir(label) });
            const resetDisabled = saving || draft[field] === "";
            const unitId = `${inputId}-seconds`;
            const descriptionId = `${inputId}-description`;
            const describedBy = [
              fieldInvalid && shownError ? errorId : undefined,
              unitId,
              field === "fallback" ? descriptionId : undefined,
            ].filter((id) => id !== undefined).join(" ") || undefined;
            return (
              <SettingsRow
                key={field}
                className="flex-wrap gap-y-2"
                title={<label htmlFor={inputId}>{label}</label>}
                description={field === "fallback" ? <span id={descriptionId}>{m.settings_compaction_fallback_description()}</span> : undefined}
              >
                <div className="flex shrink-0 items-center gap-2">
                  <Input
                    id={inputId}
                    aria-invalid={fieldInvalid || undefined}
                    aria-describedby={describedBy}
                    type="text"
                    inputMode="numeric"
                    value={draft[field]}
                    placeholder={String(settings.defaults[field])}
                    onChange={(event) => update(field, event.target.value)}
                    disabled={saving}
                    className={cn("w-24 min-w-0", fieldInvalid && "border-accent-red focus:border-accent-red")}
                    autoComplete="off"
                  />
                  <span id={unitId} className="text-sm text-subtext">{m.settings_compaction_seconds()}</span>
                  <Tooltip interactive content={resetLabel} disabled={resetDisabled}>
                    <IconButton
                      type="button"
                      size="small"
                      aria-label={resetLabel}
                      disabled={resetDisabled}
                      onClick={() => update(field, "")}
                    >
                      <RotateCcw size={14} aria-hidden="true" />
                    </IconButton>
                  </Tooltip>
                </div>
              </SettingsRow>
            );
          })}
          {(invalid || error) && (
            <p id={errorId} className="mt-3 mb-0 text-sm text-accent-red whitespace-pre-wrap" role="alert">{shownError}</p>
          )}
          <div className="mt-3.5 flex justify-end border-t border-t-border-variant pt-3.5">
            <Button
              type="submit"
              variant="primary"
              aria-busy={saving}
              disabled={dirtyFields.size === 0 || saving || invalid}
            >
              {saving && <Spinner />}
              {m.common_save()}
            </Button>
          </div>
        </form>
      </SettingsCard>
    </SettingsSection>
  );
}
