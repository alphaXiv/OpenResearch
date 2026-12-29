import { CUSTOM_FLAVOR_ID, DEFAULT_TARGET_ID, useDestinationDraft } from "@/hooks/useDestinationDraft";
import { useWorkspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";
import { mutUpdateProjectSettings, mutSetComputeDefault } from "@/mutations/settings";
import { ChevronDown } from "lucide-react";
import type { ComputeSettings, ComputeDefault, ComputeTargetId, Project } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { OptionPicker } from "@/components/chat/ModelPicker";
import { SETTINGS_CARD_CLASS_NAME, SETTINGS_NOTE_CLASS_NAME, PROJECT_DEFAULT_ROW_CLASS_NAME } from "./settingsClassNames";
import { machineDefault, computeLabel } from "@/utils/computeTargets";
import { useTargetLabel, TargetLogo } from "./TargetLogo";
import { ProjectSettingRow } from "./ProjectSettingRow";
import { showSaveError } from "@/utils/showAlert";

const TARGET_USAGE: Partial<Record<ComputeTargetId, () => string>> = {
  tinker: m.compute_usage_tinker,
  hf: m.compute_usage_hf,
  modal: m.compute_usage_modal,
  openresearch: m.compute_usage_openresearch,
};

export function ProjectComputeDefault({ settings, project, title }: { settings: ComputeSettings; project: Project; title: string }) {
  const workspace = useWorkspace();
  const targetLabel = useTargetLabel();
  const own = settings.projectDefault ?? null;
  const fallback = machineDefault(settings);
  const save = (compute: ComputeDefault | null) =>
    mutUpdateProjectSettings.runAsHeadlessPromise(workspace, project.id, { compute }, {});
  return (
    <ProjectSettingRow title={title} own={own !== null} defaultValue={computeLabel(fallback, targetLabel)} onReset={() => void save(null).catch(showSaveError)}>
      <DestinationPicker settings={settings} value={own} fallback={fallback} label={title} onSave={save} />
    </ProjectSettingRow>
  );
}

export function DefaultComputeSection({ settings, project }: { settings: ComputeSettings; project: Project | null }) {
  const workspace = useWorkspace();
  const saveMachine = (target: ComputeDefault | null) =>
    mutSetComputeDefault.runAsHeadlessPromise(workspace, { backend: target?.backend ?? null, flavor: target?.flavor ?? null }, {});
  return (
    <section className="mb-8">
      <h2 className="mt-0 mx-0 mb-2 text-lg">{m.settings_page_default_destination()}</h2>
      <div className={SETTINGS_CARD_CLASS_NAME}>
        {project && <ProjectComputeDefault settings={settings} project={project} title={project.name} />}
        <div className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "items-start")}>
          <div className="min-w-0">
            <div className="project-default-title text-base font-medium">{m.settings_compute_all_projects()}</div>
            <p>{m.settings_compute_all_projects_note()}</p>
          </div>
          <div className="flex min-w-0 shrink-0 justify-end">
            <DestinationPicker settings={settings} value={machineDefault(settings)} label={m.settings_compute_all_projects()} onSave={saveMachine} />
          </div>
        </div>
      </div>
    </section>
  );
}

function DestinationPicker({
  settings,
  value,
  fallback,
  label,
  onSave,
}: {
  settings: ComputeSettings;
  value: ComputeDefault | null;
  fallback?: ComputeDefault;
  label: string;
  onSave: (target: ComputeDefault | null) => Promise<unknown>;
}) {
  const draft = useDestinationDraft({ settings, value, onSave });
  const { backend, picked, saving, error, flavor } = draft;
  const targetLabel = useTargetLabel();
  const target = settings.targets.find((candidate) => candidate.id === backend);
  const targetChoices = settings.targets
    .filter((candidate) => candidate.configured || candidate.id === (value?.backend ?? DEFAULT_TARGET_ID))
    .map((choice) => ({ id: choice.id, label: targetLabel(choice.id) }));
  const choices = fallback
    ? [{ id: DEFAULT_TARGET_ID, label: m.project_setting_default_choice({ value: computeLabel(fallback, targetLabel) }) }, ...targetChoices]
    : targetChoices;
  const destination = picked ? targetLabel(picked) : "";
  const usage = picked ? TARGET_USAGE[picked] : undefined;
  const helperText =
    saving
      ? m.settings_updating_default_destination()
      : flavor.required && !flavor.value.trim()
        ? m.settings_flavor_unsaved({ destination })
        : backend === "ssh"
          ? m.settings_new_runs_use_ssh()
          : null;

  return (
    <div className="w-72 max-w-full">
      <div>
        <form
          aria-label={label}
          className="flex flex-col gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            draft.saveEdits();
          }}
        >
          <OptionPicker
            choices={choices}
            value={backend}
            variant="field"
            dropDown
            disabled={saving}
            renderIcon={(choice) => {
              const id = choice.id === DEFAULT_TARGET_ID ? fallback?.backend : settings.targets.find((target) => target.id === choice.id)?.id;
              return id ? <TargetLogo id={id} size={16} /> : null;
            }}
            onSelect={draft.changeBackend}
          />
          {flavor.offered && (
            <div>
              {flavor.custom ? (
                <div className="relative">
                  <input
                    className="h-9 w-full rounded-md border border-border bg-background py-0 pe-10 ps-3 font-sans text-sm text-text outline-none focus:border-focus-border focus:ring-3 focus:ring-focus-ring"
                    type="text"
                    value={flavor.value}
                    onChange={(event) => flavor.type(event.target.value)}
                    onBlur={flavor.leaveCustom}
                    placeholder={m.settings_page_custom_flavor()}
                    autoFocus
                    autoComplete="off"
                    spellCheck={false}
                    disabled={saving}
                  />
                  <button
                    type="button"
                    className="absolute inset-y-0 end-0 inline-flex w-9 items-center justify-center text-muted hover:text-text"
                    aria-label={m.settings_page_choose_a_preset_flavor()}
                    title={m.settings_page_choose_a_preset_flavor()}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={flavor.closeCustom}
                  >
                    <ChevronDown size={12} />
                  </button>
                </div>
              ) : (
                <OptionPicker
                  choices={[
                    {
                      id: "",
                      label: flavor.required ? m.settings_choose_flavor() : m.settings_no_default_flavor(),
                    },
                    ...(flavor.value && !flavor.suggestions.includes(flavor.value)
                      ? [{ id: flavor.value, label: m.settings_custom_value({ value: ltr(flavor.value) }) }]
                      : []),
                    ...flavor.suggestions.map((suggestion) => ({
                      id: suggestion,
                      label: suggestion,
                    })),
                    { id: CUSTOM_FLAVOR_ID, label: m.settings_page_custom_flavor_1c8a207() },
                  ]}
                  value={flavor.value}
                  variant="field"
                  dropDown
                  disabled={saving}
                  onSelect={flavor.change}
                />
              )}
            </div>
          )}
        </form>
        {error && <div className="error mt-2.5">{error}</div>}
        {target && !target.configured && (
          <p className={SETTINGS_NOTE_CLASS_NAME}>
            {m.settings_page_this_saved_destination_is_not_configured_set_it()}
          </p>
        )}
      </div>
      {helperText && <p className="mt-2 mb-0 text-sm leading-relaxed text-subtext">{helperText}</p>}
      {usage && <p className="mt-1 mb-0 text-sm leading-relaxed text-subtext">{usage()}</p>}
    </div>
  );
}
