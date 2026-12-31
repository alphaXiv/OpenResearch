import { useContext, useEffect, useEffectEvent, useId, useRef, useState, type ReactNode } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";
import { useQuery } from "@tanstack/react-query";
import { mutSaveSlurmSettings, mutSaveRaySettings, mutSaveK8sSettings } from "@/mutations/settings";
import { RefreshCw } from "lucide-react";
import type { SlurmSettings } from "@/api/api";
import { FieldErrors } from "@/api/apiErrors";
import type { K8sSettings, RayPreflight, RaySettings, SlurmPreflight } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { OptionPicker } from "@/components/chat/ModelPicker";
import { SshConnectTerminal } from "./SshConnectTerminal";
import { Badge, Button, DialogActions, Input, LoadingRow, Spinner, Switch, Textarea } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { ComputeDiagnostic } from "./ComputeDiagnostic";
import { ConnectingBadge, NotCheckedBadge } from "./ConnectionBadge";
import { useSshMasterStatuses } from "@/hooks/useSshMasterStatuses";
import { errorText } from "@/utils/errorText";
import { PreflightBadge } from "./PreflightBadge";

function K8sHealthBadge({ s }: { s: K8sSettings }) {
  const p = s.preflight;
  if (!p.kubectlFound) return <Badge variant="error">{m.settings_page_kubectl_not_found()}</Badge>;
  if (!p.reachable) return <Badge variant="error">{m.settings_page_cluster_unreachable()}</Badge>;
  if (!p.canCreateJobs) return <Badge variant="error">{m.settings_page_no_job_create_permission()}</Badge>;
  if (!p.canPatchJobs) return <Badge variant="error">{m.settings_page_no_job_patch_permission()}</Badge>;
  return <Badge variant="success">{m.settings_page_connected()}</Badge>;
}

export function K8sSection({ onEditState }: { onEditState?: (state: { dirty: boolean; saving: boolean }) => void }) {
  const workspace = useWorkspace();
  const { getK8sSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;
  const formId = useId();

  const settingsQuery = useQuery(getK8sSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [context, setContext] = useState("");
  const [namespace, setNamespace] = useState("");
  const [saving, setSaving] = useState(false);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const previousSettings = useRef<K8sSettings | null>(null);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || (
      context === (previous.context ?? "") && namespace.trim() === previous.namespace
    ))) {
      setContext(settings.context ?? "");
      setNamespace(settings.namespace);
    }
  }, [settings, context, namespace]);

  const unchanged =
    settings !== null &&
    context === (settings.context ?? "") &&
    namespace.trim() === settings.namespace;
  const dirty = settings !== null && !unchanged;

  useEffect(() => {
    onEditState?.({ dirty, saving });
  }, [dirty, saving, onEditState]);

  async function checkAgain() {
    if (checking || saving || !unchanged) return;
    setChecking(true);
    try {
      await queryClient.query({ ...getK8sSettingsQuery(), staleTime: 0 });
    } catch (err) {
      showAlert(errorText(err), "error");
    } finally {
      setChecking(false);
    }
  }

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving || checking) return;
    setSaving(true);
    setError(null);
    try {
      const saved = await mutSaveK8sSettings.runAsHeadlessPromise(workspace, { context, namespace: namespace.trim() }, {});
      setContext(saved.context ?? "");
      setNamespace(saved.namespace);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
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
          <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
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
                variant="field"
                dropDown
                disabled={saving || checking}
                onSelect={setContext}
              />
            </label>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_page_namespace()}
              <Input
                type="text"
                value={namespace}
                disabled={saving || checking}
                onChange={(e) => setNamespace(e.target.value)}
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

export function SlurmSection() {
  const formId = useId();
  const { id: elementId } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();

  const settingsQuery = useQuery(workspace.queries.getSlurmSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [host, setHost] = useState("");
  const [partition, setPartition] = useState("");
  const [account, setAccount] = useState("");
  const [qos, setQos] = useState("");
  const [timeLimit, setTimeLimit] = useState("");
  const [cpusPerTask, setCpusPerTask] = useState("");
  const [mem, setMem] = useState("");
  const [sbatchArgs, setSbatchArgs] = useState("");
  const [requestOneTask, setRequestOneTask] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [fieldErrors, setFieldErrors] = useState<Partial<Record<string, string[]>>>({});
  const [test, setTest] = useState<SlurmPreflight | null>(null);
  const [connecting, setConnecting] = useState(false);
  const [connectionFailed, setConnectionFailed] = useState(false);
  const [connectionAttempt, setConnectionAttempt] = useState(0);
  const readyHost = host && test?.reachable && test.slurmFound && test.toolsFound ? [host] : [];
  const [masterRunning, markMasterRunning] = useSshMasterStatuses(readyHost);

  function connect() {
    setConnectionFailed(false);
    setConnectionAttempt((attempt) => attempt + 1);
    setConnecting(true);
  }

  const showSaved = (s: SlurmSettings) => {
    setHost(s.host ?? "");
    setPartition(s.partition ?? "");
    setAccount(s.account ?? "");
    setQos(s.qos ?? "");
    setTimeLimit(s.timeLimit ?? "");
    setCpusPerTask(s.cpusPerTask === null ? "" : String(s.cpusPerTask));
    setMem(s.mem ?? "");
    setSbatchArgs(s.sbatchArgs.join("\n"));
    setRequestOneTask(s.requestOneTask);
  };
  const sbatchArgList = sbatchArgs.split("\n").map((line) => line.trim()).filter(Boolean);
  const edited = (field: string, set: (value: string) => void) => (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    set(e.target.value);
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
  const matchesSaved = (s: SlurmSettings) =>
    host === (s.host ?? "")
    && partition.trim() === (s.partition ?? "")
    && account.trim() === (s.account ?? "")
    && qos.trim() === (s.qos ?? "")
    && timeLimit.trim() === (s.timeLimit ?? "")
    && cpusPerTask.trim() === (s.cpusPerTask === null ? "" : String(s.cpusPerTask))
    && mem.trim() === (s.mem ?? "")
    && sbatchArgList.join("\n") === s.sbatchArgs.join("\n")
    && requestOneTask === s.requestOneTask;
  const launchOptions = settings?.sbatchArgs !== undefined;

  const previousSettings = useRef<SlurmSettings | null>(null);
  const editsMatch = useEffectEvent(matchesSaved);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || editsMatch(previous))) showSaved(settings);
  }, [settings]);

  const unchanged = settings !== null && matchesSaved(settings);

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    setError(null);
    setFieldErrors({});
    try {
      showSaved(await mutSaveSlurmSettings.runAsHeadlessPromise(workspace, {
        host,
        partition: partition.trim(),
        account: account.trim(),
        timeLimit: timeLimit.trim(),
        cpusPerTask: Number(cpusPerTask.trim()) || 0,
        mem: mem.trim(),
        ...(launchOptions && { qos: qos.trim(), sbatchArgs: sbatchArgList, requestOneTask }),
      }, {}));
    } catch (err) {
      if (err instanceof FieldErrors) {
        setFieldErrors(err.fields);
        if (Object.keys(err.fields).some((field) => !SLURM_FIELDS_WITH_ERRORS.includes(field))) setError(err.message);
        return;
      }
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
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
          <form id={formId} className="mt-6 flex flex-col gap-2.5 font-sans text-sm text-text first:mt-0" onSubmit={(e) => void submit(e)}>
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
                  variant="field"
                  dropDown
                  disabled={saving || connecting}
                  onSelect={(id) => {
                    setHost(id);
                    setTest(null); // a badge earned by cluster A must not vouch for cluster B
                    setConnecting(false);
                    setConnectionFailed(false);
                  }}
                />
              </SlurmField>
            </div>
            <div className="mt-1.5 flex flex-wrap items-center justify-end gap-2.5">
              <Button
                type="button"
                onClick={() => {
                  if (connecting && !connectionFailed) {
                    setConnectionFailed(false);
                    setConnecting(false);
                  } else {
                    connect();
                  }
                }}
                disabled={!host}
                aria-describedby={!host ? elementId("slurm-login-node-hint") : undefined}
              >
                {connecting
                  ? connectionFailed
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
                  connecting={connecting && !connectionFailed}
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
                    value={partition}
                    onChange={(e) => setPartition(e.target.value)}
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
                    value={account}
                    onChange={(e) => setAccount(e.target.value)}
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
                      value={qos}
                      onChange={edited("qos", setQos)}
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
                    value={timeLimit}
                    onChange={edited("timeLimit", setTimeLimit)}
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
                    value={cpusPerTask}
                    onChange={(e) => setCpusPerTask(e.target.value)}
                    placeholder={m.settings_slurm_cpus_placeholder()}
                    autoComplete="off"
                  />
                </SlurmField>
                <SlurmField>
                  {m.settings_slurm_memory()}
                  <Input
                    className="placeholder:text-subtext"
                    type="text"
                    value={mem}
                    onChange={edited("mem", setMem)}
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
                      onChange={edited("sbatchArgs", setSbatchArgs)}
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
                        setRequestOneTask(!requestOneTask);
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
              key={connectionAttempt}
              host={host}
              backend="slurm"
              onComplete={(complete) => {
                if (complete.backend !== "slurm") return;
                setTest(complete.result);
                markMasterRunning(host);
                setConnectionFailed(false);
                setConnecting(false);
              }}
              onError={(error) => {
                setConnectionFailed(true);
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

export function RaySection() {
  const formId = useId();
  const workspace = useWorkspace();
  const { call } = workspace;

  const settingsQuery = useQuery(workspace.queries.getRaySettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [address, setAddress] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [test, setTest] = useState<"testing" | RayPreflight | null>(null);
  const preflight = test !== null && test !== "testing" ? test : null;

  const previousSettings = useRef<RaySettings | null>(null);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || (address === (previous.address ?? "")))) {
      setAddress(settings.address ?? "");
    }
  }, [settings, address]);

  const unchanged = settings !== null && address === (settings.address ?? "");

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      const saved = await mutSaveRaySettings.runAsHeadlessPromise(workspace, { address }, {});
      setAddress(saved.address ?? "");
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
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
          <form id={formId} className="mt-3.5 flex flex-col gap-2.5 font-sans text-sm text-text border-t border-t-border pt-3.5" onSubmit={(e) => void submit(e)}>
            <label className="flex flex-col gap-1 text-sm font-medium text-text">
              {m.settings_page_jobs_dashboard_url()}
              <Input
                className="placeholder:text-subtext"
                type="text"
                value={address}
                onChange={(e) => {
                  setAddress(e.target.value);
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
