import { useEffect, useId, useRef, useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { confirmDeleteProject } from "@/components/projects/ProjectInfoCard";
import { useFileManagerLabel } from "@/hooks/useFileManagerLabel";
import { mutUpdateProject } from "@/mutations/projects";
import { ProjectIconButton } from "@/components/projects/ProjectIcon";
import { TARGET_LABELS, machineDefault } from "@/utils/computeTargets";
import { useQuery } from "@tanstack/react-query";
import { mutUpdateProjectSettings } from "@/mutations/settings";
import { type ComputeSettings, type ProjectSettingsEdit, type ProjectSettings, type Project, type ProjectIcon, reasoningFor } from "@/api/api";
import { selectionHarness } from "@/utils/chat/modelSelection";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { ModelPicker } from "@/components/chat/ModelPicker";
import { LIT_SOURCES, LitSourcesList, useProjectLitSources } from "@/components/chat/LitSourcesPicker";
import { LIT_SOURCE_NAME } from "@/components/projects/LitSourceLogo";
import { Button, Input, LoadingRow, Spinner } from "@/components/ui";
import { showAlert, showSaveError } from "@/utils/showAlert";
import { errorText } from "@/utils/errorText";
import { SettingsCard } from "./SettingsCard";
import { SettingsRow, SettingsRowDescription } from "./SettingsRow";
import { SettingsSection } from "./SettingsSection";
import { ProjectSettingRow } from "./ProjectSettingRow";
import { ProjectComputeDefault } from "./ComputeDefaults";
import { GitTab } from "./GitTab";

function DefaultedInput({ label, value, placeholder, onCommit }: { label: string; value: string; placeholder: string; onCommit: (value: string) => void }) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const commit = () => {
    if (draft.trim() !== value) onCommit(draft.trim());
  };
  return (
    <label className="flex flex-col gap-1 text-sm text-subtext">
      {label}
      <Input
        value={draft}
        placeholder={placeholder}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => { if (event.key === "Enter") commit(); }}
        autoComplete="off"
        spellCheck={false}
      />
    </label>
  );
}

const SLURM_FIELDS = [
  { key: "account", label: m.settings_page_account },
  { key: "partition", label: m.settings_page_partition },
  { key: "qos", label: m.settings_slurm_qos },
] as const;

function ProjectClusterDefaults({ compute, settings, save }: { compute: ComputeSettings; settings: ProjectSettings; save: (edit: ProjectSettingsEdit) => void }) {
  const { getSlurmSettingsQuery, getK8sSettingsQuery } = useWorkspace().queries;
  const own = settings.slurm ?? {};
  const { backend } = (compute.projectDefault ?? machineDefault(compute));
  const showSlurm = backend === "slurm" || Object.keys(own).length > 0;
  const showK8s = backend === "k8s" || settings.k8sNamespace !== undefined;
  const slurm = useQuery({ ...getSlurmSettingsQuery(), enabled: showSlurm });
  const k8s = useQuery({ ...getK8sSettingsQuery(), enabled: showK8s });

  const machineSlurm = SLURM_FIELDS.flatMap(({ key, label }) => slurm.data?.[key] ? [`${label()} ${slurm.data[key]}`] : []);
  return (
    <>
      {showSlurm && slurm.data && (
        <ProjectSettingRow
          title={TARGET_LABELS.slurm()}
          own={Object.keys(own).length > 0}
          defaultValue={machineSlurm.length > 0 ? new Intl.ListFormat(getLocale(), { type: "unit" }).format(machineSlurm) : m.settings_page_cluster_default()}
          onReset={() => save({ slurm: {} })}
        >
          <div className="flex w-72 max-w-full flex-col gap-2">
            {SLURM_FIELDS.map(({ key, label }) => (
              <DefaultedInput
                key={key}
                label={label()}
                value={own[key] ?? ""}
                placeholder={slurm.data[key] ?? m.settings_page_cluster_default()}
                onCommit={(value) => save({ slurm: { ...own, [key]: value || undefined } })}
              />
            ))}
          </div>
        </ProjectSettingRow>
      )}
      {showK8s && k8s.data && (
        <ProjectSettingRow
          title={TARGET_LABELS.k8s()}
          own={settings.k8sNamespace !== undefined}
          defaultValue={k8s.data.namespace}
          onReset={() => save({ k8sNamespace: null })}
        >
          <div className="w-72 max-w-full">
            <DefaultedInput
              label={m.settings_page_namespace()}
              value={settings.k8sNamespace ?? ""}
              placeholder={k8s.data.namespace}
              onCommit={(value) => save({ k8sNamespace: value || null })}
            />
          </div>
        </ProjectSettingRow>
      )}
    </>
  );
}

function ProjectDefaults({ project, onOpenAgents }: { project: Project; onOpenAgents: () => void }) {
  const workspace = useWorkspace();
  const { getComputeSettingsQuery, getProjectSettingsQuery, getUiStateQuery, getHarnessesQuery } = workspace.queries;

  const compute = useQuery(getComputeSettingsQuery(project.id));
  const settings = useQuery(getProjectSettingsQuery(project.id));
  const { data: uiState } = useQuery(getUiStateQuery());
  const { data: harnesses = [] } = useQuery(getHarnessesQuery());
  const lit = useProjectLitSources(project.id);
  const failed = compute.error ?? settings.error ?? lit.error;
  if (!compute.data || !settings.data || !lit.sources) {
    return failed
      ? <div className="text-base text-accent-red whitespace-pre-wrap">{failed.message}</div>
      : <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>;
  }

  const agent = settings.data.agent ?? null;
  const shownAgent = agent ?? uiState?.preferredAgent ?? null;
  const agentHarness = selectionHarness(harnesses, shownAgent);
  const reasoning = reasoningFor(agentHarness, shownAgent?.model);
  const machineSources = LIT_SOURCES.filter((source) => !lit.sources.machineOff.includes(source)).map((source) => LIT_SOURCE_NAME[source]);
  const save = (edit: ProjectSettingsEdit) =>
    mutUpdateProjectSettings.runAsHeadlessPromise(workspace, project.id, edit, {}).catch(showSaveError);
  return (
    <>
      <ProjectComputeDefault settings={compute.data} project={project} title={m.workspace_default_compute()} />
      <ProjectClusterDefaults compute={compute.data} settings={settings.data} save={(edit) => void save(edit)} />
      <ProjectSettingRow
        title={m.project_settings_agent_title()}
        own={agent !== null}
        defaultValue={m.project_settings_agent_last_used()}
        onReset={() => void save({ agent: null })}
      >
        <ModelPicker
          value={shownAgent}
          onSelect={(selection) => void save({ agent: selection })}
          onOpenSettings={onOpenAgents}
          reasoningChoices={agentHarness?.agentReady ? reasoning.choices : []}
          defaultReasoningId={reasoning.defaultId}
          onSelectReasoning={(id) => { if (shownAgent) void save({ agent: { ...shownAgent, reasoningLevel: id } }); }}
        />
      </ProjectSettingRow>
      <ProjectSettingRow
        title={m.project_settings_lit_title()}
        own={lit.sources.own}
        defaultValue={machineSources.length > 0 ? new Intl.ListFormat(getLocale(), { type: "conjunction" }).format(machineSources) : m.project_settings_lit_none()}
        onReset={() => void save({ disabledLitSources: null })}
      >
        <div className="w-56 rounded-lg border border-border p-1">
          <LitSourcesList
            disabled={lit.sources.disabled}
            onToggle={(source) => {
              const next = lit.sources.disabled.includes(source) ? lit.sources.disabled.filter((off) => off !== source) : [...lit.sources.disabled, source];
              const followsDefault = next.length === lit.sources.machineOff.length && next.every((off) => lit.sources.machineOff.includes(off));
              void save({ disabledLitSources: followsDefault ? null : next });
            }}
          />
        </div>
      </ProjectSettingRow>
    </>
  );
}

export function ProjectSettings({ project, onRemoved, onOpenAgents }: { project: Project; onRemoved: () => void; onOpenAgents: () => void }) {
  const workspace = useWorkspace();
  const revealLabel = useFileManagerLabel();
  const nameId = useId();
  const deleteRef = useRef<HTMLButtonElement>(null);

  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = draft ?? project.name;
  const trimmed = name.trim();
  const changed = trimmed !== "" && trimmed !== project.name;

  const rename = () => {
    if (!changed || saving) return;
    setSaving(true);
    setError(null);
    mutUpdateProject.runWithOptions(workspace, project.id, { name: trimmed }, {
      onSuccessUi: () => setDraft(null),
      onError: (err) => setError(errorText(err)),
      onSettled: () => setSaving(false),
    });
  };
  const setIcon = (icon: ProjectIcon | null) => {
    setError(null);
    mutUpdateProject.runWithOptions(workspace, project.id, { icon }, {
      onError: (err) => setError(errorText(err)),
    });
  };
  const reveal = () => {
    void workspace.api.revealFileInManager(project.id, ".").catch((err: unknown) => showAlert(errorText(err), "error"));
  };

  return (
    <>
      <h1 tabIndex={-1}>{m.sidebar_project_settings()}</h1>
      <div className="mt-4.5">
        <SettingsSection>
          <SettingsCard>
            <SettingsRow className="flex-wrap gap-y-2">
              <form className="contents" onSubmit={(event) => { event.preventDefault(); rename(); }}>
                <label htmlFor={nameId} className="text-base font-medium">{m.new_project_form_project_name()}</label>
                <div className="flex min-w-0 flex-1 items-center justify-end gap-2">
                  <ProjectIconButton project={project} name={name} onChange={setIcon} disabled={saving} />
                  <Input id={nameId} value={name} disabled={saving} onChange={(event) => setDraft(event.target.value)} className="w-72 min-w-0" />
                  <Button type="submit" disabled={!changed || saving}>{saving && <Spinner />}{m.common_save()}</Button>
                </div>
              </form>
            </SettingsRow>
            {error && <p role="alert" className="mt-2 mb-0 text-sm text-accent-red">{error}</p>}
            <SettingsRow>
              <div className="min-w-0">
                <div className="text-base font-medium">{m.sidebar_source_folder()}</div>
                <SettingsRowDescription dir="auto" className="break-all">{project.repoPath}</SettingsRowDescription>
              </div>
              <Button type="button" className="shrink-0" onClick={reveal}>{revealLabel}</Button>
            </SettingsRow>
          </SettingsCard>
        </SettingsSection>
        <SettingsSection title={m.project_settings_defaults_heading()}>
          <p className="mt-0 mb-3 text-base leading-relaxed text-text">{m.project_settings_defaults_note()}</p>
          <SettingsCard><ProjectDefaults project={project} onOpenAgents={onOpenAgents} /></SettingsCard>
        </SettingsSection>
        <SettingsSection title={m.settings_page_git_hub_publishing()}>
          <SettingsCard className="mt-3 [&>:first-child]:mt-0"><GitTab project={project} /></SettingsCard>
        </SettingsSection>
        <SettingsSection>
          <SettingsCard>
            <SettingsRow>
              <div className="text-base font-medium">{m.projects_home_delete_project_action()}</div>
              <Button type="button" variant="danger" ref={deleteRef} className="shrink-0" onClick={() => confirmDeleteProject(workspace, project, deleteRef, onRemoved)}>
                {m.projects_home_delete_project_action()}
              </Button>
            </SettingsRow>
          </SettingsCard>
        </SettingsSection>
      </div>
    </>
  );
}
