import { useCallback, useContext, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useMachines } from "../machineSelection";
import { useWorkspace, WorkspaceContext, type Workspace } from "../workspace";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, Server, Trash2, X } from "lucide-react";

import type { RuntimeInfo, SshHost } from "../api";
import type { RemoteSessionInfo, SshPreflight } from "../api.gen";
import { createDialogs, type DialogContentProps } from "../dialog";
import { autoDir, ltr } from "../i18n";
import { getLocale } from "../paraglide/runtime.js";
import { m } from "../paraglide/messages.js";
import { mutAddComputeHost, mutAddRemoteHost } from "../queries/settings";
import { RemoteSetupBody, RemoteUpdateAction, RuntimeContext, usable } from "../RemoteRuntime";

import { StepBar } from "./AddAgentDialog";
import { ProgressBar } from "./ProgressBar";
import { AgentIconTile, BRAND_ICON } from "./AgentIcon";
import { MachineIconButton } from "./RemoteIcon";
import { forgetMachine } from "./RemoteStopDialog";
import { AgentList } from "./SettingsPage";
import { cn } from "./ui/cn";
import { SshConnectTerminal, SshTerminalTranscript } from "./SshConnectTerminal";
import { Badge, Button, DialogContent, DialogDescription, DialogTitle, IconButton, Input, Spinner, StatusIndicator, Tooltip } from "./ui";

interface RemoteHostDialogOptions {
  initialHost?: string;
  onboarding?: boolean;
  forCompute?: boolean;
  onConnected?: (session: RemoteSessionInfo, workspace: Workspace) => void;
}

export function showRemoteHostDialog(
  dialogs: ReturnType<typeof createDialogs>,
  options: RemoteHostDialogOptions = {},
) {
  dialogs.showCustomDialog({
    component: RemoteHostDialog,
    props: options,
    onConfirm: () => {},
    onCancel: "close",
  });
}

export function sshAddress(host: SshHost): string | null {
  const address = `${host.user ? `${host.user}@` : ""}${host.hostname ?? host.host}${host.port ? `:${host.port}` : ""}`;
  return address === host.host ? null : address;
}

export function sessionNeedsSetup(session: RemoteSessionInfo | null): boolean {
  if (!session) return false;
  if (session.status === "needsInstall" || session.status === "needsUpdate" || session.status === "needsLocalUpdate") return true;
  return session.status === "disconnected" && !session.canStartNewHost && (session.error !== null || session.repairCommand !== null);
}

type Step = "host" | "use" | "connect" | "agents";

const STEP_LABELS: Record<Step, () => string> = {
  host: m.remote_step_machine,
  use: m.remote_step_use,
  connect: m.remote_step_connect,
  agents: m.remote_step_agents,
};

type ComputeCheck =
  | { state: "running"; attempt: number }
  | { state: "done"; attempt: number; result: SshPreflight }
  | { state: "failed"; attempt: number; error: string };

function hostRowStatus(session: RemoteSessionInfo | null) {
  if (!session) return null;
  if (session.status === "connected") {
    return { tone: "success" as const, live: false, stale: false, label: m.remote_machine_connected() };
  }
  if (["connecting", "reconnecting", "applying", "restarting"].includes(session.status)) {
    return { tone: "info" as const, live: true, stale: false, label: m.remote_machine_connecting() };
  }
  if (sessionNeedsSetup(session)) {
    return { tone: "warning" as const, live: false, stale: false, label: m.remote_machine_needs_setup() };
  }
  return { tone: "neutral" as const, live: false, stale: true, label: m.remote_machine_disconnected() };
}

function ScopedRemoteWorkspace({
  workspace: target,
  session,
  pollRuntime,
  onRuntimeSession,
  children,
}: {
  workspace: Workspace;
  session: RemoteSessionInfo;
  pollRuntime: boolean;
  onRuntimeSession?: (session: RemoteSessionInfo) => void;
  children: ReactNode;
}) {
  const [dialogs] = useState(() => createDialogs());
  const scoped = useMemo(() => ({ ...target, dialogs }), [target, dialogs]);
  const runtimeQuery = useQuery({
    ...target.queries.getRuntimeQuery(),
    refetchInterval: pollRuntime ? 2_000 : false,
    refetchIntervalInBackground: pollRuntime,
  });
  const liveSession = runtimeQuery.data?.kind === "ssh" ? runtimeQuery.data.session : session;

  useEffect(() => {
    if (runtimeQuery.data?.kind === "ssh") onRuntimeSession?.(runtimeQuery.data.session);
  }, [runtimeQuery.data, onRuntimeSession]);

  const activeRuntime = useContext(RuntimeContext);
  const runtime: RuntimeInfo = runtimeQuery.data ?? {
    kind: "ssh",
    version: liveSession.version ?? "",
    buildChannel: activeRuntime?.buildChannel ?? "production",
    session: liveSession,
  };
  const { DialogManager } = dialogs;
  return (
    <WorkspaceContext value={scoped}>
      <RuntimeContext value={runtime}>
        {children}
        <DialogManager />
      </RuntimeContext>
    </WorkspaceContext>
  );
}

function RemoteHostDialog({
  initialHost,
  onboarding: resumedOnboarding = false,
  forCompute = false,
  onConnected,
  confirm,
  cancel,
  isDisabled,
}: DialogContentProps<void> & RemoteHostDialogOptions) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const suggestionsId = useId();
  const bodyRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const machines = useMachines();
  const workspace = useWorkspace();
  const { dialogs } = workspace;
  const { owner } = machines;
  const { getSshSettingsQuery, listRemoteHostsQuery, listRemoteSessionsQuery } = owner.queries;

  const hostsQuery = useQuery(listRemoteHostsQuery(), owner.queryClient);
  const sessionsQuery = useQuery(listRemoteSessionsQuery(), owner.queryClient);
  const sshConfigQuery = useQuery(getSshSettingsQuery(), owner.queryClient);
  const computeHostsQuery = useQuery(workspace.queries.getSshSettingsQuery(), workspace.queryClient);
  const hosts = hostsQuery.data ?? null;
  const sessions = sessionsQuery.data ?? [];
  const sessionByHost = useMemo(
    () => new Map((sessionsQuery.data ?? []).map((session) => [session.host, session])),
    [sessionsQuery.data],
  );
  const suggestions = (sshConfigQuery.data?.hosts ?? [])
    .filter((host) => !hosts?.some((saved) => saved.host === host.host));

  const computeMachine = machines.machines.find((entry) => entry.workspace.identity === workspace.identity);
  const computeSession = machines.sessions.find((entry) => entry.id === computeMachine?.id) ?? null;

  const [step, setStep] = useState<Step>(() => {
    if (!initialHost) return "host";
    const existing = sessions.find((entry) => entry.host === initialHost);
    return existing && usable(existing.status) ? "agents" : "connect";
  });
  const [selectedHost, setSelectedHost] = useState<string | null>(initialHost ?? null);
  const [typed, setTyped] = useState<string | null>(null);
  const [viaUse, setViaUse] = useState(false);
  const [useAgents, setUseAgents] = useState(!forCompute);
  const [useCompute, setUseCompute] = useState(forCompute);
  const [keepMatched, setKeepMatched] = useState(true);
  const [agentsWereAdded, setAgentsWereAdded] = useState<boolean | null>(null);
  const [computeCheck, setComputeCheck] = useState<ComputeCheck | null>(null);
  const [command, setCommand] = useState("");
  const [addingHost, setAddingHost] = useState(false);
  const [addError, setAddError] = useState<string | null>(null);
  const [connecting, setConnecting] = useState(false);
  const [connectError, setConnectError] = useState<string | null>(null);
  const [latestSession, setLatestSession] = useState<RemoteSessionInfo | null>(() =>
    initialHost ? sessions.find((entry) => entry.host === initialHost) ?? null : null,
  );
  const [retriedInteractiveError, setRetriedInteractiveError] = useState<string | null>(null);
  const [onboarding, setOnboarding] = useState(resumedOnboarding);

  const connectAttempt = useRef(0);
  const autoStartedInitial = useRef(false);

  const chosen = selectedHost ?? typed;
  const savedAsMachine = Boolean(chosen && hosts?.some((host) => host.host === chosen));
  const savedForCompute = Boolean(chosen && computeHostsQuery.data?.hosts.some((host) => host.host === chosen && host.saved));
  const connectsAgents = useAgents && (!(agentsWereAdded ?? savedAsMachine) || !useCompute);
  const agentsPath = !viaUse || (step === "use" ? connectsAgents : computeCheck === null);
  const liveSession = selectedHost && agentsPath
    ? sessionByHost.get(selectedHost) ?? (latestSession?.host === selectedHost ? latestSession : null)
    : null;
  const remoteMachine = liveSession
    ? machines.machines.find((entry) => entry.id === liveSession.id) ?? null
    : null;
  if (!onboarding && liveSession?.status === "needsInstall") setOnboarding(true);

  const startConnect = useCallback(async (host: string) => {
    const attempt = ++connectAttempt.current;
    setSelectedHost(host);
    setStep("connect");
    setConnecting(true);
    setConnectError(null);
    setRetriedInteractiveError(null);
    try {
      const session = await machines.connectBackground(host);
      if (connectAttempt.current !== attempt) return;
      setLatestSession(session);
    } catch (error) {
      if (connectAttempt.current !== attempt) return;
      setConnectError(error instanceof Error ? error.message : String(error));
    } finally {
      if (connectAttempt.current === attempt) setConnecting(false);
    }
  }, [machines]);

  useEffect(() => {
    if (!initialHost || autoStartedInitial.current) return;
    autoStartedInitial.current = true;
    const existing = sessionByHost.get(initialHost) ?? null;
    if (!existing || (existing.status === "disconnected" && !sessionNeedsSetup(existing))) {
      void startConnect(initialHost);
    }
  }, [initialHost, sessionByHost, startConnect]);

  useEffect(() => {
    if (isDisabled || step !== "connect" || connecting || !liveSession || !remoteMachine || !usable(liveSession.status)) return;
    if (onboarding) {
      setStep("agents");
      return;
    }
    onConnected?.(liveSession, remoteMachine.workspace);
    confirm();
  }, [isDisabled, step, connecting, liveSession, remoteMachine, onboarding, onConnected, confirm]);

  useEffect(() => {
    if (step !== "agents" || !liveSession) return;
    if (!usable(liveSession.status)) {
      setStep("connect");
    }
  }, [step, liveSession]);

  const handleRuntimeSession = useCallback((next: RemoteSessionInfo) => {
    setLatestSession((prev) => (prev?.host === next.host || prev === null ? next : prev));
    const sessionsKey = owner.queries.listRemoteSessionsQuery().queryKey;
    owner.setScopedQueryData(sessionsKey, (current) =>
      current?.some((entry) => entry.id === next.id)
        ? current.map((entry) => (entry.id === next.id ? next : entry))
        : current,
    );
  }, [owner]);

  function chooseSavedHost(host: string) {
    setAddError(null);
    setConnectError(null);
    setRetriedInteractiveError(null);
    setViaUse(false);
    setTyped(null);
    setSelectedHost(host);
    const existing = sessionByHost.get(host) ?? null;
    setLatestSession(existing);
    if (existing && usable(existing.status) && machines.machines.some((entry) => entry.id === existing.id)) {
      setStep("agents");
      return;
    }
    if (existing && (sessionNeedsSetup(existing) || ["connecting", "reconnecting", "applying", "restarting"].includes(existing.status))) {
      setStep("connect");
      return;
    }
    void startConnect(host);
  }

  function chooseUse(host: string | null, value: string | null) {
    const key = host ?? value;
    setAddError(null);
    setConnectError(null);
    setSelectedHost(host);
    setTyped(value);
    setAgentsWereAdded(null);
    setUseAgents(!forCompute || Boolean(hosts?.some((saved) => saved.host === key)));
    setUseCompute(forCompute || Boolean(computeHostsQuery.data?.hosts.some((saved) => saved.host === key && saved.saved)));
    setViaUse(true);
    setStep("use");
  }

  function submitNewHost(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const value = command.trim();
    if (!value || busy) return;
    chooseUse(null, value);
  }

  async function addAndConnect() {
    const input = typed ?? selectedHost;
    if (!input || busy || (!useAgents && !useCompute)) return;
    setAddingHost(true);
    setAddError(null);
    setAgentsWereAdded(agentsWereAdded ?? savedAsMachine);
    try {
      let host = selectedHost;
      if (useAgents && !savedAsMachine) {
        host = await mutAddRemoteHost.runAsHeadlessPromise(owner, { command: input, keepMatched }, {});
        setOnboarding(true);
      }
      if (useCompute && !savedForCompute) {
        const savedMachine = hosts?.find((saved) => saved.host === selectedHost);
        const computeInput = typed ?? (computeSession ? savedMachine?.command ?? input : input);
        host = await mutAddComputeHost.runAsHeadlessPromise(workspace, computeInput, {});
      }
      const added = host ?? input;
      setTyped(null);
      setCommand("");
      if (connectsAgents) {
        void startConnect(added);
        return;
      }
      connectAttempt.current++;
      setSelectedHost(added);
      setStep("connect");
      setComputeCheck((current) => ({ state: "running", attempt: (current?.attempt ?? 0) + 1 }));
    } catch (error) {
      setAddError(error instanceof Error ? error.message : String(error));
    } finally {
      setAddingHost(false);
    }
  }

  function leaveConnect() {
    connectAttempt.current++;
    setConnecting(false);
    setConnectError(null);
    setRetriedInteractiveError(null);
    setComputeCheck(null);
  }

  function backTo(target: Step) {
    if (target === "host") {
      leaveConnect();
      setViaUse(false);
      setStep("host");
    } else if (target === "use") {
      leaveConnect();
      setStep("use");
    }
  }

  function finish() {
    if (liveSession && remoteMachine && usable(liveSession.status)) {
      onConnected?.(liveSession, remoteMachine.workspace);
    }
    confirm();
  }

  const steps: Step[] = ["host", ...(viaUse ? ["use" as const] : []), "connect", ...(agentsPath ? ["agents" as const] : [])];
  const stepIndex = steps.indexOf(step);
  const busy = isDisabled || addingHost || connecting;
  const serverTile = <span className="grid size-8 place-items-center text-subtext"><Server size={16} aria-hidden="true" /></span>;
  const savedHost = selectedHost ? hosts?.find((entry) => entry.host === selectedHost) ?? null : null;
  const address = selectedHost
    ? (liveSession?.user ? `${liveSession.user}@${liveSession.host}` : savedHost ? sshAddress(savedHost) ?? savedHost.host : selectedHost)
    : null;
  const shownName = selectedHost ? autoDir(machines.machineName(selectedHost)) : typed ? ltr(typed) : "";
  const computeMachineName = computeSession ? autoDir(machines.machineName(computeSession.host)) : null;
  const checkResult = computeCheck?.state === "done" ? computeCheck.result : null;
  const computeReady = Boolean(checkResult?.reachable && checkResult.toolsFound);
  const missingTools = checkResult?.missingTools ?? [];

  const useOptions = [
    {
      key: "agents",
      checked: useAgents,
      added: savedAsMachine,
      set: setUseAgents,
      title: m.remote_use_agents(),
      detail: m.remote_use_agents_detail(),
    },
    {
      key: "compute",
      checked: useCompute,
      added: savedForCompute,
      set: setUseCompute,
      title: m.remote_use_compute(),
      detail: computeMachineName ? m.remote_use_compute_detail_on({ machine: computeMachineName }) : m.remote_use_compute_detail(),
    },
  ];

  return (
    <DialogContent
      initialFocus={step === "host" ? inputRef : bodyRef}
      className="relative flex max-h-[min(44rem,calc(100vh-2.5rem))] w-180 max-w-full flex-col overflow-hidden p-0 text-text"
      aria-labelledby={elementId("remote-host-dialog-title")}
    >
      <div className="shrink-0 border-b border-border px-6 pt-5 pb-4">
        <IconButton className="absolute end-3.5 top-3.5" aria-label={m.remote_dialog_close()} onClick={cancel} disabled={isDisabled}>
          <X size={16} />
        </IconButton>
        <DialogTitle id={elementId("remote-host-dialog-title")} className="m-0 flex items-center gap-2 pe-8 text-xl font-medium">
          {step === "host" ? (forCompute ? m.compute_add_ssh_machine() : m.remote_dialog_title()) : (
            <>
              <Server size={18} className="shrink-0 text-subtext" aria-hidden="true" />
              <span dir="auto" className="truncate">{shownName}</span>
            </>
          )}
        </DialogTitle>
        {step === "host" ? (
          <DialogDescription className="mt-1.5 pe-8 leading-normal">{m.ssh_machine_description()}</DialogDescription>
        ) : (
          <StepBar
            labels={steps.map((entry) => STEP_LABELS[entry]())}
            current={stepIndex}
            disabled={busy}
            onStep={(target) => backTo(steps[target])}
          />
        )}
      </div>

      <div ref={bodyRef} tabIndex={-1} className="min-h-0 flex-1 overflow-y-auto outline-none">
        {step === "host" && (
          <>
            <div className="px-6 pt-4 pb-4">
              <form className="flex gap-2" onSubmit={submitNewHost}>
                <Input
                  ref={inputRef}
                  value={command}
                  disabled={busy}
                  onChange={(event) => setCommand(event.target.value)}
                  placeholder={m.remote_add_placeholder()}
                  aria-label={m.remote_add_label()}
                  list={suggestionsId}
                  autoComplete="off"
                  autoCapitalize="off"
                  spellCheck={false}
                />
                <datalist id={suggestionsId}>
                  {suggestions.map((host) => <option key={host.host} value={host.host} />)}
                </datalist>
                <Button type="submit" variant="primary" disabled={busy || !command.trim()}>
                  {m.onboarding_continue()}
                </Button>
              </form>
            </div>

            <div className="border-t border-border-variant p-2">
              {hostsQuery.error ? (
                <p role="alert" className="m-3 text-sm text-accent-red">{hostsQuery.error.message}</p>
              ) : hosts === null ? (
                <div className="flex items-center gap-2 p-3 text-sm text-subtext"><Spinner /> {m.remote_hosts_loading()}</div>
              ) : hosts.length === 0 ? (
                <p className="m-3 text-sm text-subtext">{m.remote_hosts_empty()}</p>
              ) : (
                <ul className="m-0 list-none p-0">
                  {hosts.map((host) => {
                    const session = sessionByHost.get(host.host) ?? null;
                    const machine = machines.machines.find((entry) => entry.id === session?.id);
                    const name = machines.machineName(host.host);
                    const rowAddress = sshAddress(host) ?? (name === host.host ? null : host.host);
                    const status = hostRowStatus(session);
                    return (
                      <li key={host.host} className="group flex items-center gap-1 ps-1">
                        {session && machine && usable(session.status) ? (
                          <MachineIconButton key={`${session.version} ${session.buildId}`} workspace={machine.workspace} host={name} size="md" fallback={serverTile} />
                        ) : (
                          <Tooltip content={m.remote_icon_connect_first()} className="shrink-0">{serverTile}</Tooltip>
                        )}
                        <Button
                          variant="ghost"
                          className="h-auto min-w-0 flex-1 justify-start py-2 text-base font-normal"
                          disabled={busy}
                          onClick={() => forCompute ? chooseUse(host.host, null) : chooseSavedHost(host.host)}
                        >
                          <span className="min-w-0 flex-1 text-start">
                            <span dir="auto" className="block truncate">{name}</span>
                            {rowAddress && <span className="block truncate text-sm text-subtext" dir="ltr">{rowAddress}</span>}
                          </span>
                          {status && (
                            <StatusIndicator
                              tone={status.tone}
                              live={status.live}
                              stale={status.stale}
                              className="shrink-0 text-xs font-normal text-subtext"
                            >
                              {status.label}
                            </StatusIndicator>
                          )}
                        </Button>
                        <Tooltip interactive content={m.remote_forget_host({ host: autoDir(name) })}>
                          <IconButton
                            className="opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                            aria-label={m.remote_forget_host({ host: autoDir(name) })}
                            disabled={busy}
                            onClick={() => forgetMachine(dialogs, owner, host.host, machine?.workspace ?? null, session)}
                          >
                            <Trash2 size={14} />
                          </IconButton>
                        </Tooltip>
                      </li>
                    );
                  })}
                </ul>
              )}
            </div>
          </>
        )}

        {step === "use" && (
          <div className="space-y-2 px-6 py-5">
            {useOptions.map((option) => (
              <label
                key={option.key}
                className={cn(
                  "flex items-start gap-3 rounded-lg border border-border px-4 py-3",
                  option.added || busy ? "cursor-default" : "cursor-pointer hover:bg-surface",
                )}
              >
                <input
                  type="checkbox"
                  checked={option.checked}
                  disabled={option.added || busy}
                  onChange={(event) => option.set(event.target.checked)}
                  className="mt-0.75 size-4 shrink-0 cursor-pointer accent-primary disabled:cursor-default"
                />
                <span className="min-w-0 flex-1">
                  <span className="flex flex-wrap items-center gap-2 text-sm font-medium text-text">
                    {option.title}
                    {option.added && <Badge size="small">{m.remote_use_added()}</Badge>}
                  </span>
                  <span className="mt-0.5 block text-sm text-subtext">{option.detail}</span>
                </span>
              </label>
            ))}
            {useAgents && !savedAsMachine && (
              <label className={cn("flex items-start gap-3 rounded-lg border border-border px-4 py-3", busy ? "cursor-default" : "cursor-pointer hover:bg-surface")}>
                <input
                  type="checkbox"
                  checked={keepMatched}
                  disabled={busy}
                  onChange={(event) => setKeepMatched(event.target.checked)}
                  className="mt-0.75 size-4 shrink-0 cursor-pointer accent-primary disabled:cursor-default"
                />
                <span className="min-w-0 flex-1">
                  <span className="block text-sm font-medium text-text">{m.remote_keep_matched()}</span>
                  <span className="mt-0.5 block text-sm text-subtext">{m.remote_keep_matched_detail()}</span>
                </span>
              </label>
            )}
            {addError && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{addError}</p>}
          </div>
        )}

        {step === "connect" && selectedHost && !agentsPath && (
          <div className="space-y-4 px-6 py-5">
            {computeCheck?.state === "running" ? (
              <>
                <div role="status">
                  <ProgressBar label={m.remote_connecting_title({ host: shownName })} />
                </div>
                <SshConnectTerminal
                  key={computeCheck.attempt}
                  host={selectedHost}
                  backend="ssh"
                  onComplete={(complete) => {
                    if (complete.backend !== "ssh") return;
                    setComputeCheck({ state: "done", attempt: computeCheck.attempt, result: complete.result });
                  }}
                  onError={(error) => setComputeCheck({ state: "failed", attempt: computeCheck.attempt, error })}
                />
              </>
            ) : computeReady ? (
              <p role="status" className="m-0 text-sm text-text">{m.ssh_use_ready({ host: shownName })}</p>
            ) : computeCheck && (
              <>
                {checkResult?.reachable && !checkResult.toolsFound ? (
                  <p role="alert" className="m-0 text-sm text-accent-red">
                    {m.ssh_use_missing_tools({ host: shownName, tools: new Intl.ListFormat(getLocale()).format(missingTools.map(ltr)) })}
                  </p>
                ) : (
                  <>
                    <p role="alert" className="m-0 text-sm text-accent-red">{m.remote_failed_title({ host: shownName })}</p>
                    {(computeCheck.state === "failed" ? computeCheck.error : checkResult?.error) && (
                      <SshTerminalTranscript host={selectedHost} transcript={computeCheck.state === "failed" ? computeCheck.error : checkResult?.error ?? ""} />
                    )}
                  </>
                )}
                <div className="flex justify-end">
                  <Button
                    variant="primary"
                    disabled={busy}
                    onClick={() => setComputeCheck({ state: "running", attempt: computeCheck.attempt + 1 })}
                  >
                    {m.app_retry()}
                  </Button>
                </div>
              </>
            )}
          </div>
        )}

        {step === "connect" && selectedHost && agentsPath && (
          <div className="px-6 py-5">
            {connecting ? (
              <div role="status">
                <ProgressBar label={m.remote_connecting_title({ host: shownName })} />
              </div>
            ) : connectError ? (
              <div className="space-y-4">
                <p role="alert" className="m-0 text-sm text-accent-red">{connectError}</p>
                <div className="flex justify-end">
                  <Button variant="primary" disabled={busy} onClick={() => void startConnect(selectedHost)}>
                    {m.app_retry()}
                  </Button>
                </div>
              </div>
            ) : liveSession && remoteMachine ? (
              <ScopedRemoteWorkspace
                key={remoteMachine.workspace.identity}
                workspace={remoteMachine.workspace}
                session={liveSession}
                pollRuntime
                onRuntimeSession={handleRuntimeSession}
              >
                <RemoteSetupBody
                  session={liveSession}
                  embedded
                  retriedInteractiveError={retriedInteractiveError}
                  setRetriedInteractiveError={setRetriedInteractiveError}
                />
              </ScopedRemoteWorkspace>
            ) : (
              <div role="status">
                <ProgressBar label={m.remote_connecting_title({ host: shownName })} />
              </div>
            )}
          </div>
        )}

        {step === "agents" && selectedHost && liveSession && remoteMachine && (
          <ScopedRemoteWorkspace
            key={remoteMachine.workspace.identity}
            workspace={remoteMachine.workspace}
            session={liveSession}
            pollRuntime={false}
          >
            <div className="space-y-5 px-6 py-5">
              <div className="flex items-center gap-3.5 rounded-lg border border-border-variant bg-surface/50 px-3.5 py-3">
                <MachineIconButton
                  key={`${liveSession.version} ${liveSession.buildId}`}
                  workspace={remoteMachine.workspace}
                  host={machines.machineName(selectedHost)}
                  size="lg"
                  fallback={<AgentIconTile icon={BRAND_ICON} brand={(size) => <Server size={size} aria-hidden="true" />} size="lg" />}
                />
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span dir="auto" className="truncate text-sm font-medium text-text">{machines.machineName(selectedHost)}</span>
                    <StatusIndicator tone="success" className="text-xs text-subtext">
                      {m.remote_machine_connected()}
                    </StatusIndicator>
                  </div>
                  <p className="mt-0.5 mb-0 truncate text-xs text-subtext" dir="ltr">
                    {address}
                    {(liveSession.buildId ?? liveSession.version) && ` · OpenResearch ${liveSession.buildId ?? liveSession.version}`}
                  </p>
                </div>
              </div>

              <div>
                <h2 className="m-0 text-base font-medium text-text">
                  {m.remote_agents_title({ host: shownName })}
                </h2>
                <p className="mt-1 mb-0 text-sm text-subtext">
                  {m.remote_agents_description({ host: shownName })}
                </p>
                <AgentList remote={false} host={machines.machineName(selectedHost)} />
              </div>
            </div>
          </ScopedRemoteWorkspace>
        )}
      </div>

      <div className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-2 border-t border-border px-6 py-3">
        {stepIndex > 0 && (
          <Button variant="ghost" onClick={() => backTo(steps[stepIndex - 1] === "connect" ? steps[stepIndex - 2] : steps[stepIndex - 1])} disabled={busy}>
            <ArrowLeft size={14} aria-hidden="true" />
            {m.onboarding_back()}
          </Button>
        )}
        <div className="ms-auto flex gap-2">
          {step === "use" ? (
            <>
              <Button onClick={cancel} disabled={isDisabled}>{m.common_cancel()}</Button>
              <Button variant="primary" onClick={() => void addAndConnect()} disabled={busy || (!useAgents && !useCompute)}>
                {addingHost && <Spinner />}
                {m.settings_connect()}
              </Button>
            </>
          ) : step === "agents" || (step === "connect" && computeReady) ? (
            <Button variant="primary" onClick={finish} disabled={isDisabled}>{m.status_done()}</Button>
          ) : step === "connect" && liveSession && remoteMachine && (liveSession.status === "needsUpdate" || liveSession.status === "needsLocalUpdate") ? (
            <ScopedRemoteWorkspace
              key={remoteMachine.workspace.identity}
              workspace={remoteMachine.workspace}
              session={liveSession}
              pollRuntime={false}
            >
              <RemoteUpdateAction session={liveSession} />
            </ScopedRemoteWorkspace>
          ) : (
            <Button onClick={cancel} disabled={isDisabled}>{m.tour_close()}</Button>
          )}
        </div>
      </div>
    </DialogContent>
  );
}
