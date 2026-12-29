import { useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { mutSetEnvVar, mutDeleteEnvVar } from "@/mutations/settings";
import { Bot, Plus, Trash2, X } from "lucide-react";
import type { Project } from "@/api/api";
import type { EnvVarView, TrackioPreflight } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { autoDir, ltr } from "@/utils/i18n";
import { Badge, Button, IconButton, Input, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { SettingsCard } from "./SettingsCard";
import { SettingsNote } from "./SettingsNote";
import { ComputeDiagnostic } from "./ComputeDiagnostic";
import { PreflightBadge } from "./PreflightBadge";
import { envVarProvider } from "@/utils/agentProviders";
import { errorText } from "@/utils/errorText";
import { AddAgentDialog } from "./AddAgentDialog";

const HF_TOKEN_RE = /^hf_[A-Za-z0-9]{10,}$/;

function HfHintRow() {
  return (
    <tr>
      {/* colSpan tracks the EnvRow/AddVarRow column count */}
      <td colSpan={3}>
        <SettingsNote dir="auto">
          {m.settings_page_this_value_looks_like_a_hugging_face_token()}{" "}
          <code>HF_TOKEN</code>{m.settings_page_save_it_under_that_key_if_it_apos()}
        </SettingsNote>
      </td>
    </tr>
  );
}

const RECOMMENDED_ENV_KEYS = ["TINKER_API_KEY", "HF_TOKEN", "WANDB_API_KEY"];

function showEnvError(name: string, err: unknown) {
  const message = errorText(err);
  showAlert(message.includes(name) ? message : `${name}: ${message}`, "error");
}

function EnvDescription({ name, description, projectId }: { name: string; description: string; projectId?: string }) {
  const workspace = useWorkspace();

  const [value, setValue] = useState(description);
  // Reset during render: an effect would also rerun when a hidden machine is shown and erase the edit.
  const [shown, setShown] = useState(description);
  if (shown !== description) {
    setShown(description);
    setValue(description);
  }

  function save() {
    if (value.trim() === description) return;
    mutSetEnvVar.runWithOptions(workspace, { key: name, description: value.trim(), projectId }, {
      onError: (err) => { setValue(description); showEnvError(name, err); },
    });
  }

  return (
    <Input
      variant="inline"
      className="h-6 text-sm text-subtext"
      value={value}
      onChange={(e) => setValue(e.target.value)}
      onBlur={save}
      onKeyDown={(e) => {
        if (e.key === "Enter") e.currentTarget.blur();
        if (e.key === "Escape") setValue(description);
      }}
      placeholder={m.settings_env_add_description()}
      aria-label={m.settings_env_description_of({ name: ltr(name) })}
    />
  );
}

function EnvRow({
  name,
  entry,
  projectId,
  remote,
}: {
  name: string;
  entry: EnvVarView | undefined;
  projectId?: string;
  remote: boolean;
}) {
  const workspace = useWorkspace();
  const { showCustomDialog } = workspace.dialogs;
  const agentProvider = envVarProvider(name);

  const plain = entry?.value != null;
  const stored = entry?.value ?? "";
  const [value, setValue] = useState(stored);
  const [saving, setSaving] = useState(false);
  // Reset during render: an effect would also rerun when a hidden machine is shown and erase the edit.
  const [shownStored, setShownStored] = useState(stored);
  if (shownStored !== stored) {
    setShownStored(stored);
    setValue(stored);
  }
  const dirty = value.trim() !== stored;

  async function save() {
    // An unchanged plain row shows a cleaned value; resaving it would drop a token in the stored URL.
    if (!value.trim() || saving || (plain && !dirty)) return;
    setSaving(true);
    try {
      const saved = await mutSetEnvVar.runAsHeadlessPromise(workspace, { key: name, value: value.trim(), projectId }, {});
      const vars = projectId ? saved.projectVars : saved.vars;
      setValue(plain ? vars?.find((v) => v.key === name)?.value ?? "" : "");
    } catch (err) {
      showEnvError(name, err);
    } finally {
      setSaving(false);
    }
  }

  function remove() {
    if (saving) return;
    mutDeleteEnvVar.runWithOptions(workspace, name, projectId, { onError: (err) => showEnvError(name, err) });
  }

  function addAsAgent() {
    if (!agentProvider) return;
    showCustomDialog({
      component: AddAgentDialog,
      props: {
        remote,
        fromEnv: { provider: agentProvider, envKey: name, projectId },
        onCustomAcp: () => {},
        onEditAcp: () => {},
      },
      onConfirm: (added) => {
        if (added.name) showAlert(m.settings_env_added_agent({ name: autoDir(added.name) }), "info");
      },
      onCancel: "disable",
    });
  }

  return (
    <>
      <tr>
        <td>
          <div className="font-mono text-sm">{name}</div>
          {entry && <EnvDescription name={name} description={entry.description ?? ""} projectId={projectId} />}
        </td>
        <td className="text-base text-subtext">
          {entry && !plain ? (
            <>
              {entry.maskedValue}
              {entry.inProcessEnv && <Badge>{m.settings_page_overridden_by_env()}</Badge>}
            </>
          ) : (
            <Input
              variant="inline"
              className="text-base"
              type={plain ? "text" : "password"}
              value={value}
              onChange={(e) => setValue(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void save();
                }
                if (e.key === "Escape" && !saving) setValue(stored);
              }}
              placeholder={m.settings_page_value()}
              aria-label={m.a11y_value_for({ name: ltr(name) })}
              autoComplete={plain ? "off" : "new-password"}
              disabled={saving}
            />
          )}
          {plain && entry.inProcessEnv && <Badge>{m.settings_page_overridden_by_env()}</Badge>}
        </td>
        <td>
          {entry && !(plain && dirty && value.trim()) ? (
            <>
              {agentProvider && (
                <Tooltip interactive content={m.settings_env_add_as_agent()}>
                  <IconButton
                    aria-label={m.settings_env_add_as_agent_for({ name: ltr(name) })}
                    aria-haspopup="dialog"
                    onClick={addAsAgent}
                    disabled={saving}
                  >
                    <Bot size={14} />
                  </IconButton>
                </Tooltip>
              )}
              <Tooltip interactive content={m.a11y_delete_item({ name: ltr(name) })}>
                <IconButton
                  className="[&:hover:not(:disabled)]:text-accent-red"
                  aria-label={m.a11y_delete_item({ name: ltr(name) })}
                  onClick={remove}
                  disabled={saving}
                >
                  <Trash2 size={14} />
                </IconButton>
              </Tooltip>
            </>
          ) : (
            value.trim() && (
              <Button size="small" onClick={() => void save()} disabled={saving}>
                {saving ? m.common_saving() : m.common_save()}
              </Button>
            )
          )}
        </td>
      </tr>
      {!entry && name !== "HF_TOKEN" && HF_TOKEN_RE.test(value.trim()) && <HfHintRow />}
    </>
  );
}

function AddVarRow({ projectId, onDone }: { projectId?: string; onDone: () => void }) {
  const workspace = useWorkspace();

  const [key, setKey] = useState("");
  const [value, setValue] = useState("");
  const [saving, setSaving] = useState(false);

  async function save() {
    if (!key.trim() || !value.trim() || saving) return;
    setSaving(true);
    try {
      await mutSetEnvVar.runAsHeadlessPromise(workspace, { key: key.trim(), value: value.trim(), projectId }, {});
      onDone();
    } catch (err) {
      showEnvError(key.trim(), err);
    } finally {
      setSaving(false);
    }
  }

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Enter") {
      e.preventDefault();
      void save();
    }
    if (e.key === "Escape" && !saving) onDone();
  };

  return (
    <>
      <tr>
        <td>
          <Input
            autoFocus
            variant="inline"
            className="font-mono text-sm"
            type="text"
            value={key}
            onChange={(e) => setKey(e.target.value)}
            onKeyDown={onKeyDown}
            placeholder="MY_API_KEY"
            aria-label={m.settings_page_new_variable_key()}
            autoComplete="off"
            spellCheck={false}
            disabled={saving}
          />
        </td>
        <td>
          <Input
            variant="inline"
            className="text-base"
            type="password"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={onKeyDown}
            placeholder={m.settings_page_value()}
            aria-label={m.settings_page_new_variable_value()}
            autoComplete="new-password"
            disabled={saving}
          />
        </td>
        <td>
          <Button size="small"
            onClick={() => void save()}
            disabled={saving || !key.trim() || !value.trim()}
          >
            {saving ? m.common_saving() : m.common_save()}
          </Button>
          <Tooltip interactive content={m.settings_page_cancel()}>
            <IconButton
              aria-description={m.settings_page_cancel()}
              aria-label={m.settings_page_cancel_new_variable()}
              onClick={onDone}
              disabled={saving}
            >
              <X size={14} />
            </IconButton>
          </Tooltip>
        </td>
      </tr>
      {key.trim() !== "HF_TOKEN" && HF_TOKEN_RE.test(value.trim()) && <HfHintRow />}
    </>
  );
}

const ENV_TABLE_CLASS_NAME = "env-table w-full table-fixed border-collapse text-base [&_td:first-child]:w-[32%] [&_td:first-child]:wrap-anywhere [&_.badge]:ms-2 [&_td]:h-12 [&_td]:pt-0 [&_td]:pe-2.5 [&_td]:pb-0 [&_td]:ps-0 [&_td]:align-middle [&_td]:border-b [&_td]:border-b-border-variant [&_tr:last-child_td]:border-b-0 [&_td:last-child]:w-29 [&_td:last-child]:whitespace-nowrap [&_td:last-child]:text-end [&_td[colspan]]:whitespace-normal [&_td[colspan]]:text-start [&_.icon-btn]:ms-2 [&_.icon-btn]:align-middle";

export function EnvVarsSection({ project, remote }: { project: Project | null; remote: boolean }) {
  const varsQuery = useQuery(useWorkspace().queries.getEnvVarsQuery(project?.id));
  const settings = varsQuery.data ?? null;
  const vars = settings?.vars ?? null;
  const projectVars = settings?.projectVars ?? [];
  const loadError = settings ? null : varsQuery.error?.message ?? null;
  const [adding, setAdding] = useState(false);

  const customKeys =
    vars === null ? [] : vars.map((v) => v.key).filter((k) => !RECOMMENDED_ENV_KEYS.includes(k));
  const names = [...RECOMMENDED_ENV_KEYS, ...customKeys];

  return (
    <>
      <div className="mb-4.5 flex items-center justify-between gap-4">
        <p className="m-0 text-base leading-relaxed text-text">
          {project ? m.settings_env_project_scope_note() : m.settings_env_scope_note()}
        </p>
        <Button size="small" className="shrink-0"
          onClick={() => setAdding(true)}
          disabled={adding || vars === null}
        >
          <Plus size={12} /> {m.settings_page_add_variable()}
        </Button>
      </div>
      <SettingsCard>
        {loadError ? (
          <div className="text-base text-accent-red whitespace-pre-wrap">{loadError}</div>
        ) : vars === null ? (
          <LoadingRow>
            <Spinner /> {m.settings_page_loading()}
          </LoadingRow>
        ) : project && projectVars.length === 0 && !adding ? (
          <p className="m-0 text-base text-subtext">{m.settings_env_project_empty()}</p>
        ) : (
          <table className={ENV_TABLE_CLASS_NAME}>
            <tbody>
              {project
                ? projectVars.map((entry) => <EnvRow key={entry.key} name={entry.key} entry={entry} projectId={project.id} remote={remote} />)
                : names.map((name) => <EnvRow key={name} name={name} entry={vars.find((v) => v.key === name)} remote={remote} />)}
              {adding && (
                <AddVarRow projectId={project?.id} onDone={() => setAdding(false)} />
              )}
            </tbody>
          </table>
        )}
        {!project && vars?.some((v) => v.key === "TRACKIO_SERVER_URL" || v.key === "TRACKIO_SPACE_ID") && (
          <TrackioCheck
            key={vars.filter((v) => v.key.startsWith("TRACKIO_")).map((v) => `${v.key}=${v.value ?? v.maskedValue}`).join()}
            space={vars.some((v) => v.key === "TRACKIO_SPACE_ID")}
          />
        )}
      </SettingsCard>
    </>
  );
}

function TrackioCheck({ space }: { space: boolean }) {
  const { trackioPreflight } = useWorkspace().api;

  const [test, setTest] = useState<"testing" | TrackioPreflight | null>(null);

  async function runPreflight() {
    setTest("testing");
    try {
      setTest(await trackioPreflight());
    } catch (err) {
      setTest({ reachable: false, version: null, writeAccess: null, spaceStage: null, error: errorText(err) });
    }
  }

  const result = test === null || test === "testing" ? null : test;
  const details = result
    ? [
        result.version && m.settings_trackio_version({ version: ltr(result.version) }),
        result.spaceStage && result.spaceStage !== "RUNNING" && m.settings_trackio_space_stage({ stage: ltr(result.spaceStage) }),
        result.writeAccess === true && (space ? m.settings_trackio_hf_write_ok() : m.settings_trackio_write_ok()),
        result.writeAccess === false && (space ? m.settings_trackio_hf_write_rejected() : m.settings_trackio_write_rejected()),
      ].filter(Boolean)
    : [];
  return (
    <div className="mt-3">
      <div className="flex items-center gap-2.5">
        <Button type="button" size="small" onClick={() => void runPreflight()} disabled={test === "testing"}>
          {m.settings_trackio_test()}
        </Button>
        <PreflightBadge test={test} />
      </div>
      {details.length > 0 && <p className="m-0 mt-2 text-sm text-subtext">{details.join(" · ")}</p>}
      {result?.error && <ComputeDiagnostic>{result.error}</ComputeDiagnostic>}
    </div>
  );
}
