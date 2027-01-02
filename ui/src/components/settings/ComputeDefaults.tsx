import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutUpdateProjectSettings, mutSetComputeDefault } from "@/mutations/settings";
import { ChevronDown } from "lucide-react";
import type { ComputeSettings, ComputeDefault, ComputeTargetId, Project } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { OptionPicker } from "@/components/ui/OptionPicker";
import { SettingsCard } from "./SettingsCard";
import { SettingsRow, SettingsRowDescription } from "./SettingsRow";
import { SettingsNote } from "./SettingsNote";
import { machineDefault, computeLabel } from "@/utils/computeTargets";
import { useTargetLabel, TargetLogo } from "./TargetLogo";
import { ProjectSettingRow } from "./ProjectSettingRow";
import { showSaveError } from "@/utils/showAlert";
import { errorText } from "@/utils/errorText";

const FLAVORED_TARGETS: ComputeTargetId[] = [
  "hf",
  "modal",
  "slurm",
  "ray",
  "vercel",
  "kaggle",
  "openresearch",
];
const FLAVOR_REQUIRED: ComputeTargetId[] = ["hf", "modal", "openresearch", "kaggle"];

const FLAVOR_SUGGESTIONS: Partial<Record<ComputeTargetId, string[]>> = {
  hf: ["cpu-basic", "t4-small", "a10g-small", "a10g-large", "a100-large", "h100", "h200"],
  modal: ["cpu", "t4", "l4", "a10g", "a100", "a100-80gb", "l40s", "h100", "h100:2"],
  slurm: ["cpu", "gpu", "h100:1", "h100:2", "a100:4"],
  ray: ["cpu", "cpu:2", "gpu", "gpu:1", "gpu:1,cpu:4", "gpu:1,mem:8GiB"],
  vercel: ["cpu", "cpu-1", "cpu-4", "cpu-8", "cpu-16", "cpu-32"],
  openresearch: ["h100_sxm", "h100_sxm:2", "cpu5c", "cpu5g", "cpu5m"],
};

const TARGET_USAGE: Partial<Record<ComputeTargetId, () => string>> = {
  tinker: m.compute_usage_tinker,
  hf: m.compute_usage_hf,
  modal: m.compute_usage_modal,
  openresearch: m.compute_usage_openresearch,
};

const CUSTOM_FLAVOR_ID = "__custom__";

function isCustomFlavor(backend: ComputeTargetId | typeof DEFAULT_TARGET_ID, flavor: string) {
  const suggestions = backend === DEFAULT_TARGET_ID ? undefined : FLAVOR_SUGGESTIONS[backend];
  return backend !== "kaggle" && Boolean(flavor && !(suggestions ?? []).includes(flavor));
}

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
      <SettingsCard>
        {project && <ProjectComputeDefault settings={settings} project={project} title={project.name} />}
        <SettingsRow className="items-start" title={m.settings_compute_all_projects()} description={m.settings_compute_all_projects_note()}>
          <div className="flex min-w-0 shrink-0 justify-end">
            <DestinationPicker settings={settings} value={machineDefault(settings)} label={m.settings_compute_all_projects()} onSave={saveMachine} />
          </div>
        </SettingsRow>
      </SettingsCard>
    </section>
  );
}

const DEFAULT_TARGET_ID = "__default__";

function DestinationPicker({ settings, value, fallback, label, onSave }: {
  settings: ComputeSettings;
  value: ComputeDefault | null;
  fallback?: ComputeDefault;
  label: string;
  onSave: (target: ComputeDefault | null) => Promise<unknown>;
}) {
  const savedBackend: ComputeTargetId | typeof DEFAULT_TARGET_ID = value?.backend ?? DEFAULT_TARGET_ID;
  const savedFlavor = value?.flavor ?? "";
  const [backend, setBackend] = useState(savedBackend);
  const [flavor, setFlavor] = useState(savedFlavor);
  const [customFlavor, setCustomFlavor] = useState(isCustomFlavor(savedBackend, savedFlavor));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const targetLabel = useTargetLabel();
  const target = settings.targets.find((candidate) => candidate.id === backend);
  const targetChoices = settings.targets
    .filter((candidate) => candidate.configured || candidate.id === savedBackend)
    .map((choice) => ({ id: choice.id, label: targetLabel(choice.id) }));
  const choices = fallback
    ? [{ id: DEFAULT_TARGET_ID, label: m.project_setting_default_choice({ value: computeLabel(fallback, targetLabel) }) }, ...targetChoices]
    : targetChoices;
  const picked = backend === DEFAULT_TARGET_ID ? null : backend;
  const flavored = picked !== null && FLAVORED_TARGETS.includes(picked);
  const flavorRequired = picked !== null && FLAVOR_REQUIRED.includes(picked);
  const workspace = useWorkspace();
  const kaggle = useQuery({ ...workspace.queries.getKaggleSettingsQuery(), enabled: picked === "kaggle" });
  const flavorSuggestions = picked === "kaggle"
    ? kaggle.data?.accounts.flatMap((profile) => profile.enabled.map((kind) => `${profile.username}:${kind}`)) ?? []
    : picked ? FLAVOR_SUGGESTIONS[picked] ?? [] : [];
  const unchanged =
    backend === savedBackend && (!flavored || flavor.trim() === savedFlavor);
  const destination = picked ? targetLabel(picked) : "";
  const usage = picked ? TARGET_USAGE[picked] : undefined;
  const helperText =
    saving
      ? m.settings_updating_default_destination()
      : flavorRequired && !flavor.trim()
        ? m.settings_flavor_unsaved({ destination })
        : backend === "ssh"
          ? m.settings_new_runs_use_ssh()
          : null;

  useEffect(() => {
    setBackend(savedBackend);
    setFlavor(savedFlavor);
    setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
  }, [savedBackend, savedFlavor]);

  async function save(nextBackend: ComputeTargetId | typeof DEFAULT_TARGET_ID, nextFlavor: string) {
    if (saving) return;
    const target = nextBackend === DEFAULT_TARGET_ID
      ? null
      : { backend: nextBackend, flavor: FLAVORED_TARGETS.includes(nextBackend) ? nextFlavor.trim() || null : null };
    if (target && FLAVOR_REQUIRED.includes(target.backend) && !target.flavor) return;
    setSaving(true);
    setError(null);
    try {
      await onSave(target);
    } catch (err) {
      setError(errorText(err));
      setBackend(savedBackend);
      setFlavor(savedFlavor);
      setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
    } finally {
      setSaving(false);
    }
  }

  function changeBackend(id: string) {
    if (id === DEFAULT_TARGET_ID) {
      setBackend(DEFAULT_TARGET_ID);
      setFlavor("");
      setCustomFlavor(false);
      if (savedBackend !== DEFAULT_TARGET_ID) void save(DEFAULT_TARGET_ID, "");
      return;
    }
    const next = settings.targets.find((candidate) => candidate.id === id);
    if (!next) return;
    setBackend(next.id);
    const nextFlavor = next.id === savedBackend ? savedFlavor : "";
    setFlavor(nextFlavor);
    setCustomFlavor(isCustomFlavor(next.id, nextFlavor));
    if (!FLAVOR_REQUIRED.includes(next.id)) void save(next.id, nextFlavor);
  }

  function changeFlavor(id: string) {
    if (id === CUSTOM_FLAVOR_ID) {
      setCustomFlavor(true);
      return;
    }
    setCustomFlavor(false);
    setFlavor(id);
    if (!flavorRequired || id) void save(backend, id);
  }

  return (
    <div className="w-72 max-w-full">
      <div>
        <form
          aria-label={label}
          className="flex flex-col gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (!unchanged) void save(backend, flavor);
          }}
        >
          <OptionPicker
            choices={choices}
            value={backend}
            disabled={saving}
            renderIcon={(choice) => {
              const id = choice.id === DEFAULT_TARGET_ID ? fallback?.backend : settings.targets.find((target) => target.id === choice.id)?.id;
              return id ? <TargetLogo id={id} size={16} /> : null;
            }}
            onSelect={changeBackend}
          />
          {flavored && (
            <div>
              {customFlavor ? (
                <div className="relative">
                  <input
                    className="h-9 w-full rounded-md border border-border bg-background py-0 pe-10 ps-3 font-sans text-sm text-text outline-none focus:border-focus-border focus:ring-3 focus:ring-focus-ring"
                    type="text"
                    value={flavor}
                    onChange={(event) => setFlavor(event.target.value)}
                    onBlur={() => {
                      if (flavorRequired && !flavor.trim()) {
                        if (backend === savedBackend) {
                          setFlavor(savedFlavor);
                          setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
                        }
                        return;
                      }
                      if (!unchanged) void save(backend, flavor);
                    }}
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
                    onClick={() => setCustomFlavor(false)}
                  >
                    <ChevronDown size={12} />
                  </button>
                </div>
              ) : (
                <OptionPicker
                  choices={[
                    {
                      id: "",
                      label: picked === "kaggle" ? m.kaggle_choose() : flavorRequired ? m.settings_choose_flavor() : m.settings_no_default_flavor(),
                    },
                    ...(flavor && !flavorSuggestions.includes(flavor)
                      ? [{ id: flavor, label: picked === "kaggle" ? ltr(flavor) : m.settings_custom_value({ value: ltr(flavor) }) }]
                      : []),
                    ...flavorSuggestions.map((suggestion) => ({
                      id: suggestion,
                      label: suggestion,
                    })),
                    ...(picked === "kaggle" ? [] : [{ id: CUSTOM_FLAVOR_ID, label: m.settings_page_custom_flavor_1c8a207() }]),
                  ]}
                  value={flavor}
                  disabled={saving}
                  onSelect={changeFlavor}
                />
              )}
            </div>
          )}
        </form>
        {error && <div className="mt-2.5">{error}</div>}
        {picked === "kaggle" && kaggle.error && <div role="alert">{kaggle.error.message}</div>}
        {target && (!target.configured || (picked === "kaggle" && kaggle.data && flavor && !flavorSuggestions.includes(flavor))) && (
          <SettingsNote className="mt-1 text-sm leading-relaxed text-text">
            {m.settings_page_this_saved_destination_is_not_configured_set_it()}
          </SettingsNote>
        )}
      </div>
      {helperText && <SettingsRowDescription>{helperText}</SettingsRowDescription>}
      {usage && <SettingsRowDescription>{usage()}</SettingsRowDescription>}
    </div>
  );
}
