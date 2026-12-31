import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useMachines } from "@/hooks/useMachines";
import { machineStatus } from "@/components/settings/MachineStatus";
import { showRemoteHostDialog } from "@/components/settings/RemoteHostDialog";
import { WorkspaceConnection } from "./WorkspaceConnection";
import { useWorkspace, WorkspaceContext } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";

import {
  createContext,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Outlet, useLocation } from "@tanstack/react-router";
import { WifiOff } from "lucide-react";
import type { RuntimeInfo } from "@/api/api";
import type { RemoteInstallPathsInfo, RemoteSessionInfo, RemoteSessionStatus } from "@/api/api.gen";
import { autoDir, ltr } from "@/utils/i18n";
import { setLocale, useLocale } from "@/utils/locale";
import { m } from "@/paraglide/messages.js";
import { mutCreateScratchProject } from "@/mutations/projects";
import { mutApplyUpdate, mutDisconnectRemote, mutInstallRemote, mutReconnectRemote, mutStartRemoteHost, reportLocale } from "@/mutations/settings";
import { isLocale } from "@/paraglide/runtime.js";
import { setThemePreference } from "@/utils/theme";
import { taskLocation } from "@/utils/workspaceState";
import { Button, DialogActions, Input, Spinner } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";

import { useRestartApp, useUpdateStatus } from "./UpdateBanner";
import { ProgressBar } from "@/components/ui/ProgressBar";
import { CommandTerminal, isComplete } from "@/components/settings/SshConnectTerminal";

const REMOTE_FAVICON =
  `data:image/svg+xml,${encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect width="100" height="100" rx="8" fill="#3b82f6"/><path d="M15.375 16.782v63.843a4 4 0 0 0 4 4h63.843c3.564 0 5.348-4.309 2.829-6.828L22.203 13.953c-2.52-2.52-6.828-.735-6.828 2.829" fill="#fff"/></svg>')}`;

export const RuntimeContext = createContext<RuntimeInfo | null>(null);

export const usable = (status: RemoteSessionStatus) => status === "connected";

export const sessionPollMs = (...sessions: RemoteSessionInfo[]) =>
  sessions.some(({ status }) => status === "connecting" || status === "applying" || status === "restarting") ? 250 : 2_000;

function workspaceKey(runtime: RuntimeInfo): string {
  return runtime.kind === "local" ? "local" : `${runtime.session.id}:${runtime.session.installPaths?.database ?? ""}`;
}

interface RemoteConnection {
  phase: "reconnecting" | "lost";
  title: string;
  detail: string | null;
  action: string | null;
  act: () => Promise<void>;
}

const RemoteConnectionContext = createContext<RemoteConnection | null>(null);

export const useRemoteConnection = () => useContext(RemoteConnectionContext);

export function RemoteConnectionStrip() {
  const connection = useRemoteConnection();
  const [busy, setBusy] = useState(false);
  if (!connection) return null;

  const act = async () => {
    setBusy(true);
    try {
      await connection.act();
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setBusy(false);
    }
  }

  const label = (
    <>
      <WifiOff size={14} className="shrink-0" aria-hidden="true" />
      <span className="min-w-0 wrap-anywhere font-medium">{connection.title}</span>
      {connection.detail && <span className="min-w-0 flex-1 truncate text-subtext">{connection.detail}</span>}
    </>
  );
  const tab = "-mb-2 flex w-full items-center gap-2 rounded-t-lg border border-b-0 px-3 pt-1.5 pb-3.5 text-start text-sm";

  if (connection.action === null) {
    return <div role="status" className={`${tab} border-border bg-surface text-text`}>{label}</div>;
  }
  return (
    <button
      type="button"
      disabled={busy}
      onClick={() => void act()}
      className={`${tab} cursor-pointer text-text disabled:cursor-default ${connection.phase === "lost" ? "border-accent-amber bg-accent-amber-subtle" : "border-border bg-surface"}`}
    >
      {label}
      <span className="ms-auto flex shrink-0 items-center gap-1.5 font-medium">
        {busy && <Spinner />}
        {connection.action}
      </span>
    </button>
  );
}

export function useRuntime(): RuntimeInfo {
  const runtime = useContext(RuntimeContext);
  if (!runtime) throw new Error("Runtime is not connected");
  return runtime;
}

function setFavicon(remote: boolean) {
  const link = document.querySelector<HTMLLinkElement>('link[rel="icon"]');
  if (link) link.href = remote ? REMOTE_FAVICON : "/favicon.svg";
}

function hasStoredPreference(key: string) {
  try {
    return localStorage.getItem(key) !== null;
  } catch {
    return false;
  }
}

function applyRemotePreferences(runtime: RuntimeInfo) {
  if (runtime.kind !== "ssh") return;
  const { theme, locale } = runtime.session.uiPreferences;
  if (
    !hasStoredPreference("orx:theme") &&
    (theme === "light" || theme === "dark" || theme === "system")
  ) {
    setThemePreference(theme);
  }
  if (!hasStoredPreference("orx:locale") && locale && isLocale(locale)) {
    setLocale(locale);
  }
}

function connectionPhase(session: RemoteSessionInfo, gatewayError: string | null, oneMachine: boolean): RemoteConnection["phase"] | null {
  if (gatewayError !== null) return "lost";
  if (session.status === "connecting" || session.status === "reconnecting" || session.status === "restarting") return "reconnecting";
  if (session.repairCommand !== null || (oneMachine && session.needsUser)) return null;
  return session.status === "disconnected" ? "lost" : null;
}

function GatewayUnavailable({ host, retry }: { host: string; retry: () => void }) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  return (
    <div className="flex h-full items-center justify-center bg-background p-6">
      <section className="w-full max-w-2xl rounded-xl border border-border bg-background p-7 shadow-modal">
        <h1 id={elementId("remote-setup-title")} className="m-0 text-2xl font-semibold text-text">
          {m.remote_disconnected_title({ host: autoDir(host) })}
        </h1>
        <p className="mt-2 mb-0 text-base text-text">{m.offline_banner_disconnected()}</p>
        <p className="mt-2 mb-0 text-sm text-subtext">{m.remote_gateway_unavailable()}</p>
        <div className="mt-6 flex justify-end border-t border-border-variant pt-5">
          <Button variant="primary" onClick={retry}>{m.remote_reconnect()}</Button>
        </div>
      </section>
    </div>
  );
}

export function DebugWithAgent({ host, error, variant = "primary", onStarted }: { host: string; error: string; variant?: "default" | "primary"; onStarted?: () => void }) {
  const machines = useMachines();
  const [busy, setBusy] = useState(false);

  async function debug() {
    const { owner } = machines;
    setBusy(true);
    try {
      const project = await mutCreateScratchProject.runAsHeadlessPromise(owner, {});
      owner.composers.seedComposer(project.id, m.remote_debug_prompt({ host, error }));
      owner.requests.newChat.send({ projectId: project.id, newProject: true });
      await machines.open("local", taskLocation(project.id, null));
      onStarted?.();
    } catch (failure) {
      showAlert(failure instanceof Error ? failure.message : String(failure), "error");
    } finally {
      setBusy(false);
    }
  }

  return (
    <Button variant={variant} disabled={busy} onClick={() => void debug()}>
      {busy && <Spinner />}
      {m.remote_debug_with_agent()}
    </Button>
  );
}

export function RemoteSetupBody({
  session,
  embedded = false,
  startSignIn = false,
  onDebugStarted,
}: {
  session: RemoteSessionInfo;
  embedded?: boolean;
  startSignIn?: boolean;
  onDebugStarted?: () => void;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();
  const machines = useMachines();
  const name = autoDir(machines.machineName(session.host));

  const [paths, setPaths] = useState<RemoteInstallPathsInfo | null>(session.installPaths);
  const [busy, setBusy] = useState(false);
  const [repairTerminalOpen, setRepairTerminalOpen] = useState(false);
  const [copied, setCopied] = useState(false);

  const { state } = machineStatus(session);
  const needsSignIn = state === "needsSignIn";
  const hostKeyChanged = state === "hostKeyChanged";
  const [signIn, setSignIn] = useState(startSignIn ? { attempt: 1, failed: false } : null);
  const [previousState, setPreviousState] = useState(state);
  if (previousState !== state) {
    setPreviousState(state);
    if (!needsSignIn) setSignIn(null);
  }

  const installPathsRef = useRef(session.installPaths);
  installPathsRef.current = session.installPaths;
  useEffect(() => setPaths(installPathsRef.current), [
    session.installPaths?.binary,
    session.installPaths?.database,
    session.installPaths?.cache,
  ]);

  const settle = { onSettled: () => setBusy(false) };

  async function copyRepairCommand() {
    try {
      await navigator.clipboard.writeText(session.repairCommand ?? "");
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      setCopied(false);
      showAlert(m.file_tree_clipboard_unavailable(), "error");
    }
  }

  function install() {
    if (!paths) return;
    setBusy(true);
    mutInstallRemote.runWithOptions(workspace, paths, settle);
  }

  function reconnect() {
    setBusy(true);
    mutReconnectRemote.runWithOptions(workspace, settle);
  }

  function disconnect() {
    setBusy(true);
    mutDisconnectRemote.runWithOptions(workspace, settle);
  }

  function startNewHost() {
    setBusy(true);
    mutStartRemoteHost.runWithOptions(workspace, settle);
  }

  const installing = session.status === "applying" || busy;
  const needsInstall = session.status === "needsInstall";
  const needsUpdate = session.status === "needsUpdate";
  const needsLocalUpdate = session.status === "needsLocalUpdate";
  const showInstallPaths = paths && needsInstall;
  const working = ["connecting", "applying", "reconnecting", "restarting"].includes(session.status);
  const showRepair = session.status === "disconnected" && session.repairCommand !== null;
  const title = needsInstall
    ? m.remote_install_title()
    : needsUpdate
      ? m.remote_update_title()
      : needsLocalUpdate
        ? m.remote_local_update_title()
      : session.status === "applying"
        ? m.remote_applying_title({ host: name })
        : session.status === "restarting"
          ? m.remote_restarting_title({ host: name })
          : session.status === "reconnecting"
            ? m.remote_reconnecting_title({ host: name })
            : needsSignIn
              ? m.remote_sign_in_title({ host: name })
              : hostKeyChanged
                ? m.remote_host_key_changed_title({ host: name })
                : session.status === "disconnected"
                  ? session.error
                    ? m.remote_failed_title({ host: name })
                    : session.canStartNewHost
                      ? m.remote_host_stopped_title({ host: name })
                      : m.remote_disconnected_title({ host: name })
                  : m.remote_connecting_title({ host: name });
  const userDescription = needsSignIn
    ? m.remote_sign_in_description({ host: name })
    : hostKeyChanged ? m.remote_host_key_changed_description() : null;
  const description = userDescription ?? session.error ?? (session.canStartNewHost
    ? m.remote_host_stopped_description()
    : needsInstall
      ? m.remote_not_installed_description({
        user: ltr(session.user ?? ""),
        host: ltr(session.host),
      })
      : needsUpdate
        ? m.remote_update_protocol_description({ host: name })
        : session.status === "applying"
          ? m.remote_applying_description()
          : session.status === "restarting"
            ? m.remote_restarting_description()
            : session.status === "reconnecting"
              ? m.remote_reconnecting_description()
              : session.status === "disconnected"
                ? m.remote_disconnected_description()
                : m.remote_connecting_description());

  const debug = session.error !== null && !machines.oneMachine && (session.status === "disconnected" || needsInstall)
    ? <DebugWithAgent host={session.host} error={session.error} variant={needsSignIn ? "default" : "primary"} onStarted={onDebugStarted} />
    : null;
  const reconnectVariant = debug ? "default" : "primary";
  const actions = needsSignIn ? !busy && (!signIn || signIn.failed) && (
    <>
      {signIn && debug}
      <Button variant="primary" onClick={() => setSignIn({ attempt: (signIn?.attempt ?? 0) + 1, failed: false })}>
        {signIn ? m.chat_try_again() : m.settings_sign_in()}
      </Button>
    </>
  ) : hostKeyChanged ? (
    <Button variant="primary" disabled={busy} onClick={reconnect}>
      {busy && <Spinner />}
      {m.chat_try_again()}
    </Button>
  ) : session.status === "disconnected" ? (
    <>
      {showRepair && (
        <Button onClick={() => setRepairTerminalOpen(true)}>
          {m.remote_repair_run()}
        </Button>
      )}
      {session.canStartNewHost ? (
        <Button variant={reconnectVariant} disabled={busy} onClick={startNewHost}>
          {busy && <Spinner />}
          {session.error ? m.remote_reconnect() : m.remote_start_new_host()}
        </Button>
      ) : (
        <Button variant={reconnectVariant} disabled={busy} onClick={reconnect}>
          {busy && <Spinner />}
          {m.remote_reconnect()}
        </Button>
      )}
      {debug}
    </>
  ) : needsInstall && session.error ? (
    <>
      <Button variant={reconnectVariant} disabled={busy} onClick={reconnect}>
        {busy && <Spinner />}
        {m.remote_check_again()}
      </Button>
      {debug}
    </>
  ) : showInstallPaths ? (
    <Button variant="primary" disabled={installing} onClick={install}>
      {installing ? <><Spinner /> {m.remote_installing()}</> : m.settings_page_install()}
    </Button>
  ) : session.status === "connecting" || session.status === "reconnecting" || session.status === "restarting" ? (
    <>
      <Button disabled={busy} onClick={disconnect}>
        {m.remote_disconnect()}
      </Button>
      {session.needsUser && (
        <Button variant="primary" disabled={busy} onClick={() => {
          setSignIn({ attempt: 1, failed: false });
          reconnect();
        }}>
          {m.settings_sign_in()}
        </Button>
      )}
    </>
  ) : needsUpdate || needsLocalUpdate ? (
    <RemoteUpdateAction session={session} />
  ) : null;

  return (
    <>
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          {embedded ? (
            <h2 className="m-0 text-lg font-semibold text-text">{title}</h2>
          ) : (
            <h1 id={elementId("remote-setup-title")} className="m-0 text-2xl font-semibold text-text">
              {title}
            </h1>
          )}
          {working
            ? <div role="status"><ProgressBar label={description} /></div>
            : <p className={embedded ? "mt-1.5 mb-0 text-sm text-text" : "mt-2 mb-0 text-base text-text"}>{description}</p>}

          {hostKeyChanged && (
            <pre dir="ltr" className="mt-4 mb-0 whitespace-pre-wrap break-words rounded-md border border-border bg-surface px-3 py-2 font-mono text-xs text-text">
              {session.error}
            </pre>
          )}

          {showRepair && (
            <div className="mt-4">
              <div className="flex items-start gap-2">
                <code className="block min-w-0 flex-1 break-all rounded-md border border-border bg-surface px-3 py-2 font-mono text-xs text-text" dir="ltr">
                  {session.repairCommand}
                </code>
                <Button onClick={() => { void copyRepairCommand(); }}>
                  {copied ? m.remote_repair_copied() : m.remote_repair_copy()}
                </Button>
              </div>
              {repairTerminalOpen && (
                <div className="mt-2">
                  <CommandTerminal
                    path="/_orx/ssh/repair"
                    label={m.remote_repair_terminal()}
                    command={session.repairCommand ?? undefined}
                    frame="bare"
                    palette="app"
                    promptOnly
                    onComplete={(value) => {
                      if (!isComplete(value)) return false;
                      setRepairTerminalOpen(false);
                      reconnect();
                      return true;
                    }}
                    onError={(error) => {
                      setRepairTerminalOpen(false);
                      showAlert(error, "error");
                    }}
                  />
                </div>
              )}
            </div>
          )}
        </div>
      </div>

      {needsSignIn && signIn && (
        <CommandTerminal
          key={signIn.attempt}
          path={`/_orx/ssh/connect?${new URLSearchParams({ session: session.id })}`}
          label={m.settings_ssh_connection_terminal({ host: ltr(session.host) })}
          promptOnly
          onComplete={(value) => {
            if (!isComplete(value)) return false;
            setSignIn(null);
            reconnect();
            return true;
          }}
          onError={() => setSignIn({ ...signIn, failed: true })}
        />
      )}

      {showInstallPaths && (
        <div className="mt-5 grid gap-4 border-t border-border-variant pt-5">
          <p className="m-0 text-sm text-subtext">{m.remote_install_location()}</p>
          {([
            ["binary", m.remote_install_binary()],
            ["database", m.remote_install_database()],
          ] as const).map(([key, label]) => (
            <label key={key} className="grid gap-1 text-sm font-medium text-subtext">
              {label}
              <Input
                value={paths[key]}
                onChange={(event) => setPaths({ ...paths, [key]: event.target.value })}
                disabled={installing}
                dir="ltr"
              />
            </label>
          ))}
        </div>
      )}

      {actions && (
        <DialogActions className="mt-5 flex flex-wrap justify-end gap-2 border-t border-border-variant pt-5">
          {actions}
        </DialogActions>
      )}
    </>
  );
}

function RemoteUpdateAction({ session }: { session: RemoteSessionInfo }) {
  const workspace = useWorkspace();
  const machines = useMachines();
  const [busy, setBusy] = useState(false);
  const settle = { onSettled: () => setBusy(false) };
  const updating = machines.updating.has(session.id);

  if (session.status === "needsUpdate") {
    return (
      <Button variant="primary" disabled={updating} onClick={() => void machines.updateMachine(session)}>
        {updating ? <><Spinner /> {m.remote_updating()}</> : m.remote_update_host({ host: autoDir(machines.machineName(session.host)) })}
      </Button>
    );
  }

  const checkAgain = (
    <Button variant="primary" disabled={busy} onClick={() => {
      setBusy(true);
      mutReconnectRemote.runWithOptions(workspace, settle);
    }}>
      {busy && <Spinner />}
      {m.remote_check_again()}
    </Button>
  );
  if (machines.oneMachine) return checkAgain;
  return <WorkspaceContext value={machines.owner}><UpdateThisComputer host={session.host} checkAgain={checkAgain} /></WorkspaceContext>;
}

const RESUME_CONNECT = "orx:resume-connect";

export function takeResumedConnect(): string | null {
  const host = sessionStorage.getItem(RESUME_CONNECT);
  sessionStorage.removeItem(RESUME_CONNECT);
  return host;
}

function UpdateThisComputer({ host, checkAgain }: { host: string; checkAgain: ReactNode }) {
  const workspace = useWorkspace();
  const { status } = useUpdateStatus();
  const restart = useRestartApp(status);
  const [downloading, setDownloading] = useState(false);

  const download = status?.selfUpdates && !status.envDisabled && !status.restartRequired;
  useEffect(() => {
    if (!download) return;
    setDownloading(true);
    mutApplyUpdate.runWithOptions(workspace, { onSettled: () => setDownloading(false) });
  }, [download, workspace]);

  useEffect(() => {
    try {
      sessionStorage.setItem(RESUME_CONNECT, host);
    } catch (error) {
      console.error(`Could not remember to reconnect to ${host} after the restart`, error);
    }
    return () => sessionStorage.removeItem(RESUME_CONNECT);
  }, [host]);
  useEffect(() => {
    if (restart.error) showAlert(m.update_banner_restart_failed({ error: restart.error }), "error");
  }, [restart.error]);

  if (downloading) {
    return (
      <Button variant="primary" disabled>
        <Spinner />
        {status?.updateAvailable ? m.remote_update_downloading() : m.remote_update_checking()}
      </Button>
    );
  }
  if (!status?.restartRequired || !status.canRestart) return checkAgain;

  return (
    <Button variant="primary" disabled={restart.restarting} onClick={restart.restart}>
      {restart.restarting && <Spinner />}
      {restart.restarting ? m.update_banner_restarting() : m.remote_update_apply()}
    </Button>
  );
}

function RemoteSetup({
  runtime,
  overlay = false,
}: {
  runtime: Extract<RuntimeInfo, { kind: "ssh" }>;
  overlay?: boolean;
}) {
  return (
    <main className={overlay ? "w-full max-w-2xl" : "flex h-full items-center justify-center bg-background p-6"}>
      <section className="w-full max-w-2xl rounded-xl border border-border bg-background p-7 shadow-modal">
        <RemoteSetupBody key={runtime.session.id} session={runtime.session} />
      </section>
    </main>
  );
}

function RemoteOverlay({ children }: { children: ReactNode }) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => ref.current?.focus(), []);

  return (
    <div
      ref={ref}
      role="alertdialog"
      aria-modal="true"
      aria-labelledby={elementId("remote-setup-title")}
      tabIndex={-1}
      className="absolute inset-0 z-100 flex items-center justify-center bg-modal-backdrop p-6"
    >
      {children}
    </div>
  );
}

function useReportLocale(connected: boolean) {
  const workspace = useWorkspace();
  const locale = useLocale();
  useEffect(() => {
    const report = new AbortController();
    if (connected) void reportLocale(workspace, locale, report.signal);
    return () => report.abort();
  }, [workspace, locale, connected]);
}

export function RuntimeRoot() {
  const machines = useMachines();
  const workspace = useWorkspace();
  const { getRuntimeQuery } = workspace.queries;
  const { replaceWorkspace } = workspace;

  const launchPlaceholder = useLocation({ select: (location) => location.pathname === "/remote-launch" });
  const everConnected = useRef(false);
  const preferencesApplied = useRef(false);
  const previousWorkspace = useRef<string | null>(null);

  const runtimeQuery = useQuery({
    ...getRuntimeQuery(),
    enabled: !launchPlaceholder,
    refetchInterval: ({ state: { status, data } }) =>
      status === "error" ? 2_000 : data?.kind === "ssh" && sessionPollMs(data.session),
    refetchIntervalInBackground: true,
  });
  const runtime = runtimeQuery.data ?? null;
  const error = runtimeQuery.error?.message ?? null;
  useReportLocale(!launchPlaceholder && (runtime?.kind === "local" ||
    (runtime?.kind === "ssh" && usable(runtime.session.status))));
  useEffect(() => {
    if (launchPlaceholder) return;
    const next = runtimeQuery.data;
    if (!next) return;
    const nextWorkspace = workspaceKey(next);
    if (previousWorkspace.current !== null && previousWorkspace.current !== nextWorkspace && everConnected.current) {
      replaceWorkspace();
      return;
    }
    previousWorkspace.current = nextWorkspace;
    if (next.kind === "ssh") {
      if (!preferencesApplied.current) {
        preferencesApplied.current = true;
        applyRemotePreferences(next);
      }
      if (usable(next.session.status)) everConnected.current = true;
    }
  }, [launchPlaceholder, runtimeQuery.data, runtimeQuery.error, replaceWorkspace]);

  useEffect(() => {
    const remote = runtime?.kind === "ssh";
    setFavicon(remote);
    if (remote && !everConnected.current) {
      document.title = "OpenResearch";
    }
  }, [runtime]);

  if (launchPlaceholder) return <Outlet />;
  if (!runtime) {
    return (
      <main className="flex h-full items-center justify-center gap-3 bg-background text-base text-text">
        {error
          ? <><span>{error}</span><Button onClick={() => void runtimeQuery.refetch()}>{m.app_retry()}</Button></>
          : <Spinner />}
      </main>
    );
  }
  if (runtime.kind === "local") return <RuntimeContext value={runtime}><Outlet /></RuntimeContext>;
  const keepWorkspace = everConnected.current &&
    workspace.queryClient.getQueryData(workspace.queries.listProjectsQuery().queryKey) !== undefined &&
    workspace.queryClient.getQueryData(workspace.queries.getUiStateQuery().queryKey) !== undefined;
  if (!keepWorkspace && (!usable(runtime.session.status) || error !== null)) {
    return error
      ? <><GatewayUnavailable host={machines.machineName(runtime.session.host)} retry={() => void runtimeQuery.refetch()} />{machines.oneMachine && <WorkspaceConnection runtime={runtime} />}</>
      : <><RemoteSetup runtime={runtime} />{machines.oneMachine && <WorkspaceConnection runtime={runtime} />}</>;
  }
  const { session } = runtime;
  const phase = connectionPhase(session, error, machines.oneMachine);
  const showOverlay = phase === null && !usable(session.status);

  const name = { host: autoDir(machines.machineName(session.host)) };
  const status = machineStatus(session);
  const stalledLogin = phase === "reconnecting" && session.needsUser === "signIn";
  const actionLabel = stalledLogin ? m.settings_sign_in() : status.action;
  const setupAction = error === null && !machines.oneMachine ? actionLabel : null;
  const connection: RemoteConnection | null = phase && {
    phase,
    title: phase === "reconnecting" ? m.remote_reconnecting_title(name)
      : error !== null ? m.remote_disconnected_title(name)
        : status.state === "needsSignIn" ? m.remote_sign_in_needed_title(name)
          : status.state === "hostKeyChanged" ? m.remote_host_key_changed_title(name)
            : status.state === "failed" ? m.remote_failed_title(name)
              : m.remote_disconnected_title(name),
    detail: phase === "lost" ? error ?? (session.needsUser ? null : session.error) : null,
    action: stalledLogin ? actionLabel : phase === "reconnecting" ? null : setupAction ?? m.app_retry(),
    act: async () => {
      if (stalledLogin || !setupAction) {
        if (error !== null) await runtimeQuery.refetch();
        else if (session.canStartNewHost) await mutStartRemoteHost.runAsHeadlessPromise(workspace, {});
        else await mutReconnectRemote.runAsHeadlessPromise(workspace, {});
      }
      if (setupAction) showRemoteHostDialog(machines.owner.dialogs, { shown: session, signIn: stalledLogin || undefined });
    },
  };
  return (
    <div className="relative h-full">
      <div className="h-full" inert={showOverlay}>
        <RuntimeContext value={runtime}>
          <RemoteConnectionContext value={connection}><Outlet /></RemoteConnectionContext>
        </RuntimeContext>
      </div>
      {showOverlay && (
        <RemoteOverlay>
          <RemoteSetup runtime={runtime} overlay />
          {machines.oneMachine && <WorkspaceConnection runtime={runtime} />}
        </RemoteOverlay>
      )}
    </div>
  );
}
