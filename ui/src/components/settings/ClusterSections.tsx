import { useQuery, type QueryKey, type UseQueryOptions } from "@tanstack/react-query";
import { useContext, useEffect, useEffectEvent, useId, useRef, useState, type ReactNode } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";
import { mutSaveSlurmSettings, mutSaveRaySettings, mutSaveK8sSettings } from "@/mutations/settings";
import { RefreshCw } from "lucide-react";
import type { SlurmSettings } from "@/api/api";
import { FieldErrors } from "@/api/apiErrors";
import type { K8sSettings, RayPreflight, RaySettings, SlurmPreflight } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { OptionPicker } from "@/components/ui/OptionPicker";
import { SshConnectTerminal } from "./SshConnectTerminal";
import { Badge, Button, DialogActions, Input, LoadingRow, Spinner, Switch, Textarea } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { ComputeDiagnostic } from "./ComputeDiagnostic";
import { ConnectingBadge, NotCheckedBadge } from "./ConnectionBadge";
import { useAction } from "./useAction";
import { useSshConnectAttempt } from "./useSshConnectAttempt";
import { useSshMasterStatuses } from "./useSshMasterStatuses";
import { errorText } from "@/utils/errorText";
import { PreflightBadge } from "./PreflightBadge";

function useSettingsForm<T extends object, Draft extends Record<string, string | boolean>, Key extends QueryKey>(options: UseQueryOptions<T, Error, T, Key>, toDraft: (settings: T | null) => Draft, clean = (draft: Draft) => draft) {
  const query = useQuery(options);
  const settings = query.data ?? null;
  const [draft, setDraft] = useState(() => toDraft(null));
  const cleaned = clean(draft);
  const matches = (saved: T) => {
    const values = toDraft(saved);
    return Object.keys(values).every((key) => cleaned[key] === values[key]);
  };
  const show = (saved: T) => setDraft(toDraft(saved));

  const previousSettings = useRef<T | null>(null);
  const followSettings = useEffectEvent((saved: T) => {
    if (!previousSettings.current || matches(previousSettings.current)) show(saved);
  });
  useEffect(() => {
    if (settings) followSettings(settings);
    previousSettings.current = settings;
  }, [settings]);

  return {
    ...useAction<"save" | "check">(),
    settings,
    loadError: settings ? null : query.error?.message ?? null,
    draft,
    cleaned,
    unchanged: settings !== null && matches(settings),
    change: <Field extends keyof Draft>(field: Field, value: Draft[Field]) => setDraft((current) => ({ ...current, [field]: value })),
    show,
  };
}

function K8sHealthBadge({ s }: { s: K8sSettings }) {
  const p = s.preflight;
  if (!p.kubectlFound) return <Badge variant="error">{m.settings_page_kubectl_not_found()}</Badge>;
  if (!p.reachable) return <Badge variant="error">{m.settings_page_cluster_unreachable()}</Badge>;
  if (!p.canCreateJobs) return <Badge variant="error">{m.settings_page_no_job_create_permission()}</Badge>;
  if (!p.canPatchJobs) return <Badge variant="error">{m.settings_page_no_job_patch_permission()}</Badge>;
  return <Badge variant="success">{m.settings_page_connected()}</Badge>;
}

const k8sDraft = (saved: K8sSettings | null) => ({ context: saved?.context ?? "", namespace: saved?.namespace ?? "" });

export function K8sSection({ onEditState }: { onEditState?: (state: { dirty: boolean; saving: boolean }) => void }) {
  const workspace = useWorkspace();
  const { getK8sSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;
  const formId = useId();

  const { settings, loadError, draft: { context, namespace }, cleaned, unchanged, change, show, busy, error, run } =
    useSettingsForm(getK8sSettingsQuery(), k8sDraft, (draft) => ({ ...draft, namespace: draft.namespace.trim() }));
  const saving = busy === "save";
  const checking = busy === "check";
  const dirty = settings !== null && !unchanged;

  useEffect(() => {
    onEditState?.({ dirty, saving });
  }, [dirty, saving, onEditState]);

  const checkAgain = () => run("check", () =>
    queryClient.query({ ...getK8sSettingsQuery(), staleTime: 0 }).catch((err: unknown) => showAlert(errorText(err), "error")));

  function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving || checking) return;
    void run("save", async () => show(await mutSaveK8sSettings.runAsHeadlessPromise(workspace, cleaned, {})));
  }

  return (
    <>
      {loadError ? (
        <p className="m-0 text-sm text-accent-red whitespace-pre-wrap break-words">{loadError}</p>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_checking_kubectl()}
        </LoadingRow>
      ) : (
        <>
          <dl className="m-0 flex items-center justify-between gap-4 text-sm">
            <dt className="text-subtext">{m.settings_page_status()}</dt>
            <dd className="m-0">
              {checking || saving ? (
                <Badge>{m.common_checking()}</Badge>
              ) : dirty ? (
                <Badge>{m.file_viewer_unsaved()}</Badge>
              ) : (
                <K8sHealthBadge s={settings} />
              )}
            </dd>
          </dl>
          {unchanged && !checking && !saving && settings.preflight.error && (
            <ComputeDiagnostic className="break-words">{settings.preflight.error}</ComputeDiagnostic>
          )}
          <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={submit}>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_page_context()}
              <OptionPicker
                choices={[
                  {
                    id: "",
                    label: settings.currentContext ? m.settings_kubectl_default_context({ context: ltr(settings.currentContext) }) : m.settings_kubectl_default(),
                  },
                  ...(context && !settings.contexts.includes(context)
                    ? [{ id: context, label: m.settings_not_in_kubeconfig({ context: ltr(context) }) }]
                    : []),
                  ...settings.contexts.map((item) => ({ id: item, label: item })),
                ]}
                value={context}
                disabled={saving || checking}
                onSelect={(id) => change("context", id)}
              />
            </label>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_page_namespace()}
              <Input
                type="text"
                value={namespace}
                disabled={saving || checking}
                onChange={(e) => change("namespace", e.target.value)}
                placeholder={m.settings_page_default()}
                autoComplete="off"
                spellCheck={false}
              />
            </label>
            {error && <p className="m-0 text-sm text-accent-red whitespace-pre-wrap break-words">{error}</p>}
            <DialogActions className="flex justify-end gap-2">
              <Button type="button" onClick={() => void checkAgain()} disabled={saving || checking || !unchanged}>
                <RefreshCw size={14} /> {checking ? m.common_checking() : m.settings_check_again()}
              </Button>
              <Button variant="primary" type="submit" form={formId} disabled={saving || checking || unchanged}>
                {saving ? m.common_saving() : m.common_save()}
              </Button>
            </DialogActions>
          </form>
        </>
      )}
    </>
  );
}

function SlurmTestBadge({ test, connecting, masterRunning }: { test: SlurmPreflight | null; connecting: boolean; masterRunning: boolean | null | undefined }) {
  if (connecting) return <ConnectingBadge />;
  if (test === null) return <NotCheckedBadge />;
  if (!test.reachable) return <Badge className="rounded-sm" variant="error">{m.settings_page_failed()}</Badge>;
  if (!test.slurmFound) return <Badge className="rounded-sm" variant="error">{m.settings_page_no_slurm_cli()}</Badge>;
  if (!test.toolsFound) return <Badge className="rounded-sm" variant="error">{m.settings_page_missing_bash_tar()}</Badge>;
  if (masterRunning === false) return <Badge className="rounded-sm" variant="warning">{m.settings_disconnected()}</Badge>;
  return <Badge className="rounded-sm" variant="success">{m.settings_page_ready()}</Badge>;
}

const SLURM_FIELDS_WITH_ERRORS = ["qos", "timeLimit", "mem", "sbatchArgs"];

const SBATCH_OPTION_EXAMPLE = "--rsc p=1:g=1";

function SlurmField({ className, children }: { className?: string; children: ReactNode }) {
  return <label className={cn("flex flex-col gap-1 text-sm font-medium text-text", className)}>{children}</label>;
}

const slurmDraft = (saved: SlurmSettings | null) => ({
  host: saved?.host ?? "",
  partition: saved?.partition ?? "",
  account: saved?.account ?? "",
  qos: saved?.qos ?? "",
  timeLimit: saved?.timeLimit ?? "",
  cpusPerTask: String(saved?.cpusPerTask ?? ""),
  mem: saved?.mem ?? "",
  sbatchArgs: saved?.sbatchArgs.join("\n") ?? "",
  requestOneTask: saved?.requestOneTask ?? true,
});

const cleanSlurmDraft = (draft: ReturnType<typeof slurmDraft>) => ({
  ...draft,
  partition: draft.partition.trim(),
  account: draft.account.trim(),
  qos: draft.qos.trim(),
  timeLimit: draft.timeLimit.trim(),
  cpusPerTask: draft.cpusPerTask.trim(),
  mem: draft.mem.trim(),
  sbatchArgs: draft.sbatchArgs.split("\n").map((line) => line.trim()).filter(Boolean).join("\n"),
});

export function SlurmSection() {
  const formId = useId();
  const { id: elementId } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();

  const { settings, loadError, draft, cleaned, unchanged, change, show, busy, error, run } =
    useSettingsForm(workspace.queries.getSlurmSettingsQuery(), slurmDraft, cleanSlurmDraft);
  const { host, sbatchArgs, requestOneTask } = draft;
  const saving = busy === "save";
  const [fieldErrors, setFieldErrors] = useState<Partial<Record<string, string[]>>>({});
  const [test, setTest] = useState<SlurmPreflight | null>(null);
  const connection = useSshConnectAttempt();
  const connecting = connection.host !== null;
  const readyHost = host && test?.reachable && test.slurmFound && test.toolsFound ? [host] : [];
  const [masterRunning, markMasterRunning] = useSshMasterStatuses(readyHost);

  const edited = (field: Exclude<keyof typeof draft, "requestOneTask">) => (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    change(field, e.target.value);
    setFieldErrors(({ [field]: _, ...rest }) => rest);
  };
  const errorId = (field: string) => elementId(`slurm-${field}-error`);
  const fieldError = (field: string) =>
    fieldErrors[field] && (
      <span id={errorId(field)} className="text-sm font-normal text-accent-red">
        {fieldErrors[field].map((message) => <span key={message} className="block">{message}</span>)}
      </span>
    );
  const describedBy = (field: string, hint?: string) => ({
    "aria-invalid": fieldErrors[field] ? true : undefined,
    "aria-describedby": [fieldErrors[field] && errorId(field), hint].filter(Boolean).join(" ") || undefined,
  });
  const launchOptions = settings?.sbatchArgs !== undefined;

  function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving) return;
    setFieldErrors({});
    void run("save", async () => {
      const { qos, sbatchArgs, requestOneTask, cpusPerTask, ...launch } = cleaned;
      try {
        show(await mutSaveSlurmSettings.runAsHeadlessPromise(workspace, {
          ...launch,
          cpusPerTask: Number(cpusPerTask) || 0,
          ...(launchOptions && { qos, sbatchArgs: sbatchArgs.split("\n").filter(Boolean), requestOneTask }),
        }, {}));
      } catch (err) {
        if (err instanceof FieldErrors) setFieldErrors(err.fields);
        if (!(err instanceof FieldErrors) || Object.keys(err.fields).some((field) => !SLURM_FIELDS_WITH_ERRORS.includes(field))) throw err;
      }
    });
  }

  return (
    <>
      {loadError ? (
        <div>{loadError}</div>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading_slurm_settings()}
        </LoadingRow>
      ) : (
        <>
          {!connecting && test?.error && <ComputeDiagnostic>{test.error}</ComputeDiagnostic>}
          <form id={formId} className="mt-6 flex flex-col gap-2.5 font-sans text-sm text-text first:mt-0" onSubmit={submit}>
            <div className="max-w-xl">
              <SlurmField>
                {m.settings_page_login_node()}
                <OptionPicker
                  choices={[
                    { id: "", label: m.settings_page_not_set_pass_host_per_launch() },
                    ...(host && !settings.hosts.some((item) => item.host === host)
                      ? [{ id: host, label: `${host} (not in ~/.ssh/config)` }]
                      : []),
                    ...settings.hosts.map((item) => ({ id: item.host, label: item.host })),
                  ]}
                  value={host}
                  disabled={saving || connecting}
                  onSelect={(id) => {
                    change("host", id);
                    setTest(null); // a badge earned by cluster A must not vouch for cluster B
                    connection.stop();
                  }}
                />
              </SlurmField>
            </div>
            <div className="mt-1.5 flex flex-wrap items-center justify-end gap-2.5">
              <Button
                type="button"
                onClick={() => {
                  if (connecting && !connection.failed) connection.stop();
                  else connection.connect(host);
                }}
                disabled={!host}
                aria-describedby={!host ? elementId("slurm-login-node-hint") : undefined}
              >
                {connecting
                  ? connection.failed
                    ? m.app_retry()
                    : m.settings_page_cancel()
                  : test
                    ? m.settings_reconnect()
                    : m.settings_connect()}
              </Button>
              {!host && <span id={elementId("slurm-login-node-hint")} className="text-sm text-subtext">{m.settings_pick_login_node()}</span>}
              <span role="status">
                <SlurmTestBadge
                  test={test}
                  connecting={connecting && !connection.failed}
                  masterRunning={masterRunning[host]}
                />
              </span>
            </div>
            <div className="mt-5 border-t border-border pt-5">
              <div className="grid grid-cols-2 gap-2.5">
                <SlurmField>
                  {m.settings_page_partition()}
                  <Input
                    className="placeholder:text-subtext"
                    type="text"
                    list={elementId("slurm-partitions")}
                    value={draft.partition}
                    onChange={edited("partition")}
                    placeholder={m.settings_page_cluster_default()}
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <datalist id={elementId("slurm-partitions")}>
                    {test?.partitions.map((p) => <option key={p} value={p} />)}
                  </datalist>
                </SlurmField>
                <SlurmField>
                  {m.settings_page_account()}
                  <Input
                    className="placeholder:text-subtext"
                    type="text"
                    value={draft.account}
                    onChange={edited("account")}
                    placeholder={m.settings_page_cluster_default()}
                    autoComplete="off"
                    spellCheck={false}
                  />
                </SlurmField>
              </div>
              <div className="mt-3 grid grid-cols-2 gap-2.5">
                {launchOptions && (
                  <SlurmField>
                    {m.settings_slurm_qos()}
                    <Input
                      className="placeholder:text-subtext"
                      type="text"
                      value={draft.qos}
                      onChange={edited("qos")}
                      placeholder={m.settings_page_cluster_default()}
                      autoComplete="off"
                      spellCheck={false}
                      {...describedBy("qos")}
                    />
                    {fieldError("qos")}
                  </SlurmField>
                )}
                <SlurmField>
                  {m.settings_page_time_limit()}
                  <Input
                    className="placeholder:text-subtext"
                    type="text"
                    value={draft.timeLimit}
                    onChange={edited("timeLimit")}
                    placeholder={m.settings_page_cluster_default_e_g_4h_30m()}
                    autoComplete="off"
                    spellCheck={false}
                    {...describedBy("timeLimit")}
                  />
                  {fieldError("timeLimit")}
                </SlurmField>
              </div>
              <div className="mt-3 grid grid-cols-2 gap-2.5">
                <SlurmField>
                  {m.settings_slurm_cpus_per_job()}
                  <Input
                    className="placeholder:text-subtext"
                    type="number"
                    min={1}
                    value={draft.cpusPerTask}
                    onChange={edited("cpusPerTask")}
                    placeholder={m.settings_slurm_cpus_placeholder()}
                    autoComplete="off"
                  />
                </SlurmField>
                <SlurmField>
                  {m.settings_slurm_memory()}
                  <Input
                    className="placeholder:text-subtext"
                    type="text"
                    value={draft.mem}
                    onChange={edited("mem")}
                    placeholder={m.settings_slurm_memory_placeholder()}
                    autoComplete="off"
                    spellCheck={false}
                    {...describedBy("mem")}
                  />
                  {fieldError("mem")}
                </SlurmField>
              </div>
              {launchOptions && (
                <>
                  <SlurmField className="mt-3">
                    {m.settings_slurm_extra_options()}
                    <Textarea
                      className="font-mono"
                      rows={Math.max(2, sbatchArgs.split("\n").length)}
                      value={sbatchArgs}
                      onChange={edited("sbatchArgs")}
                      placeholder={SBATCH_OPTION_EXAMPLE}
                      autoComplete="off"
                      spellCheck={false}
                      {...describedBy("sbatchArgs", elementId("slurm-sbatch-options-hint"))}
                    />
                    {fieldError("sbatchArgs")}
                    <span id={elementId("slurm-sbatch-options-hint")} className="text-sm font-normal text-subtext">
                      {m.settings_slurm_sbatch_options_hint({ directive: ltr("#SBATCH") })}
                    </span>
                  </SlurmField>
                  <div className="mt-3 flex items-center justify-between gap-6">
                    <div className="flex flex-col gap-1">
                      <span id={elementId("slurm-one-task")} className="font-medium">{m.settings_slurm_one_task()}</span>
                      <span id={elementId("slurm-one-task-hint")} className="text-sm text-subtext">
                        {m.settings_slurm_one_task_hint({ option: ltr("--ntasks=1") })}
                      </span>
                    </div>
                    <Switch
                      type="button"
                      checked={requestOneTask}
                      aria-labelledby={elementId("slurm-one-task")}
                      aria-describedby={elementId("slurm-one-task-hint")}
                      onClick={() => {
                        change("requestOneTask", !requestOneTask);
                        setFieldErrors(({ sbatchArgs: _, ...rest }) => rest);
                      }}
                    />
                  </div>
                </>
              )}
            </div>
            {error && <div className="text-base text-accent-red whitespace-pre-wrap">{error}</div>}
            <DialogActions className="mt-1.5 flex justify-end gap-2.5">
              <Button variant="primary" type="submit" form={formId} disabled={saving || unchanged || connecting}>
                {saving ? m.common_saving() : m.common_save()}
              </Button>
            </DialogActions>
          </form>
          {connecting && (
            <SshConnectTerminal
              key={connection.attempt}
              host={host}
              backend="slurm"
              onComplete={(complete) => {
                if (complete.backend !== "slurm") return;
                setTest(complete.result);
                markMasterRunning(host);
                connection.stop();
              }}
              onError={(error) => {
                connection.fail();
                setTest({
                  reachable: false,
                  slurmFound: false,
                  toolsFound: false,
                  partitions: [],
                  error,
                });
              }}
            />
          )}
        </>
      )}
    </>
  );
}

const rayDraft = (saved: RaySettings | null) => ({ address: saved?.address ?? "" });

export function RaySection() {
  const formId = useId();
  const workspace = useWorkspace();
  const { call } = workspace;

  const { settings, loadError, draft: { address }, unchanged, change, show, busy, error, run } =
    useSettingsForm(workspace.queries.getRaySettingsQuery(), rayDraft);
  const saving = busy === "save";
  const [test, setTest] = useState<"testing" | RayPreflight | null>(null);
  const preflight = test !== null && test !== "testing" ? test : null;

  function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving) return;
    void run("save", async () => show(await mutSaveRaySettings.runAsHeadlessPromise(workspace, { address }, {})));
  }

  async function runPreflight() {
    setTest("testing");
    try {
      setTest(await call("settings.rayPreflight", null, { address: address.trim() || null }));
    } catch (err) {
      setTest({
        reachable: false,
        address: address.trim() || "(unknown)",
        rayVersion: null,
        error: errorText(err),
      });
    }
  }

  return (
    <>
      {loadError ? (
        <div>{loadError}</div>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading_ray_settings()}
        </LoadingRow>
      ) : (
        <>
          {preflight?.error && <ComputeDiagnostic>{preflight.error}</ComputeDiagnostic>}
          <form id={formId} className="mt-3.5 flex flex-col gap-2.5 font-sans text-sm text-text border-t border-t-border pt-3.5" onSubmit={submit}>
            <label className="flex flex-col gap-1 text-sm font-medium text-text">
              {m.settings_page_jobs_dashboard_url()}
              <Input
                className="placeholder:text-subtext"
                type="text"
                value={address}
                onChange={(e) => {
                  change("address", e.target.value);
                  setTest(null);
                }}
                placeholder="http://127.0.0.1:8265"
                autoComplete="off"
                spellCheck={false}
              />
            </label>
            <p className="m-0 text-sm text-subtext">
              {m.settings_page_effective_url()}: {ltr(settings.resolvedAddress)} · {m.settings_page_source()}: {settings.source}
            </p>
            {error && <div className="text-base text-accent-red whitespace-pre-wrap">{error}</div>}
            <DialogActions className="mt-1.5 flex items-center justify-end gap-2.5">
              <PreflightBadge test={test} />
              <Button type="button" onClick={() => void runPreflight()} disabled={test === "testing"}>
                {m.settings_page_test_connection()}
              </Button>
              <Button variant="primary" type="submit" form={formId} disabled={saving || unchanged}>
                {saving ? m.common_saving() : m.common_save()}
              </Button>
            </DialogActions>
            {preflight?.reachable && preflight.rayVersion && (
              <p className="m-0 text-sm text-subtext">
                {m.settings_page_ray_version()}: {preflight.rayVersion}
              </p>
            )}
          </form>
        </>
      )}
    </>
  );
}
