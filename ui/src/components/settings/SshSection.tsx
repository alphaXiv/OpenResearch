import { useContext, useEffect, useRef, useState } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { mutRetryEngineHost } from "@/mutations/settings";
import { worstPerAlias } from "@/queries/engineHosts";
import { ChevronDown, Plus, Settings } from "lucide-react";
import { timeAgo } from "@/api/api";
import type { HostView, SshPreflight } from "@/api/api.gen";
import { showRemoteHostDialog } from "./RemoteHostDialog";
import { m } from "@/paraglide/messages.js";
import { fmtClock, ltr } from "@/utils/i18n";
import { SshConnectTerminal, SshTerminalTranscript } from "./SshConnectTerminal";
import { SshExecutionSettings, SshDefaultHost } from "./SshExecutionSettings";
import { showSshConfigDialog } from "./SshConfigDialog";
import { Badge, Button, LoadingRow, Spinner } from "@/components/ui";
import { CONNECTION_BADGE_IDLE_CLASS, CONNECTION_BADGE_CONNECTING_CLASS } from "./settingsClassNames";
import { useSshMasterStatuses } from "@/hooks/useSshMasterStatuses";

function EngineHostCell({ host }: { host: HostView }) {
  let badge = <Badge className="rounded-sm" variant="success">{m.settings_host_connected()}</Badge>;
  let note: string | null = null;

  if (host.status === "needs_auth") {
    badge = <Badge className="rounded-sm" variant="warning">{m.status_needs_auth()}</Badge>;
  } else if (host.status === "backoff") {
    badge = <Badge className="rounded-sm" variant="warning">{m.status_unreachable()}</Badge>;
    const since = fmtClock(host.sinceMs);
    note = host.nextRetryMs === null
      ? m.settings_host_since({ time: since })
      : m.settings_host_since_next_try({ time: since, next: fmtClock(host.nextRetryMs) });
  }

  return (
    <div className="flex flex-col items-start gap-1" role="status">
      {badge}
      {note && <span className="text-xs text-subtext">{note}</span>}
    </div>
  );
}

const ENGINE_HOST_SHOWN: ReadonlySet<HostView["status"]> = new Set(["live", "backoff", "needs_auth"]);

function HostTestCell({ test, connecting, masterRunning, containerFailed = false }: { test: Omit<SshPreflight, "container"> | undefined; connecting: boolean; masterRunning: boolean | null | undefined; containerFailed?: boolean }) {
  if (connecting)
    return (
      <span role="status">
        <Badge className={CONNECTION_BADGE_CONNECTING_CLASS}>{m.settings_connecting()}</Badge>
      </span>
    );
  if (test === undefined) return <Badge className={CONNECTION_BADGE_IDLE_CLASS}>{m.settings_page_not_checked()}</Badge>;
  const { missingTools } = test;
  const disconnected = test.reachable && test.toolsFound && masterRunning === false;
  const badge = !test.reachable || containerFailed ? (
    <Badge className="rounded-sm" variant="error">{m.settings_page_failed()}</Badge>
  ) : !test.toolsFound ? (
    <Badge className="rounded-sm" variant="error">
      {missingTools.length === 1 ? m.settings_needs_tool({ tool: ltr(missingTools[0]) }) : m.settings_needs_tools()}
    </Badge>
  ) : disconnected ? (
    <Badge className="rounded-sm" variant="warning">{m.settings_disconnected()}</Badge>
  ) : (
    <Badge className="rounded-sm" variant="success">{m.settings_page_ready()}</Badge>
  );
  return (
    <div className="flex items-center gap-4" role="status">
      {badge}
      {!disconnected && (
        <span className="ssh-tested-at whitespace-nowrap text-xs text-subtext">{timeAgo(test.testedAt)}</span>
      )}
    </div>
  );
}

export function SshSection() {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const { useEngineHosts, getSshSettingsQuery } = workspace.queries;
  const { hostConnect } = workspace.requests;
  const { testSshExecution } = workspace.api;
  const { dialogs } = workspace;

  const hostsOptions = getSshSettingsQuery();
  const hostsQuery = useQuery(hostsOptions);
  const hosts = hostsQuery.data?.hosts ?? (hostsQuery.isError ? [] : null);
  const [tests, setTests] = useState<Partial<Record<string, SshPreflight>>>({});
  const [drafts, setDrafts] = useState<Partial<Record<string, string | null>>>({});
  const activeAttempt = useRef(0);
  const [probing, setProbing] = useState(false);
  const [expandedHosts, setExpandedHosts] = useState<Record<string, boolean>>({});
  const [connectingHost, setConnectingHost] = useState<string | null>(null);
  const [connectionFailed, setConnectionFailed] = useState(false);
  const [connectionAttempt, setConnectionAttempt] = useState(0);
  const checkedHosts = hosts
    ?.filter((host) => {
      const test = tests[host.host] ?? host.lastTest;
      return test?.reachable && test.toolsFound;
    })
    .map((host) => host.host) ?? [];
  const [masterRunning, markMasterRunning] = useSshMasterStatuses(checkedHosts);
  const engineHosts = useEngineHosts();
  const engineByAlias = worstPerAlias(engineHosts ?? []);
  const [busyHost, setBusyHost] = useState<string | null>(null);
  const [hostError, setHostError] = useState<{ host: string; message: string } | null>(null);

  function connect(host: string) {
    activeAttempt.current += 1;
    setProbing(false);
    setConnectionFailed(false);
    setConnectionAttempt((attempt) => attempt + 1);
    setConnectingHost(host);
    setExpandedHosts((expanded) => ({ ...expanded, [host]: true }));
  }

  useEffect(() => {
    const take = () => {
      const host = hostConnect.take();
      if (!host) return;
      connect(host);
      requestAnimationFrame(() => document.getElementById(elementId(`ssh-host-${host}`))?.scrollIntoView({ block: "center" }));
    };
    take();
    return hostConnect.onSent(take);
  }, [hostConnect, elementId]);

  async function hostAction(host: string, action: () => Promise<void>) {
    setBusyHost(host);
    setHostError(null);
    try {
      await action();
    } catch (error) {
      setHostError({ host, message: error instanceof Error ? error.message : String(error) });
    } finally {
      setBusyHost(null);
    }
  }

  const retry = (host: string) => hostAction(host, async () => { await mutRetryEngineHost.runAsHeadlessPromise(workspace, host, {}); });

  const test = (host: string, reference: string | null) => hostAction(host, async () => {
    const result = await testSshExecution(host, reference?.trim() || null);
    setTests((tests) => ({ ...tests, [host]: result }));
  });

  function cancelConnect() {
    activeAttempt.current += 1;
    setProbing(false);
    setConnectionFailed(false);
    setConnectingHost(null);
  }

  function toggle(host: string, open: boolean) {
    setExpandedHosts((expanded) => ({ ...expanded, [host]: !open }));
  }

  return (
    <>
      {hostsQuery.error && <p className="text-sm text-accent-red">{hostsQuery.error.message}</p>}
      <div className="mb-4 flex flex-wrap items-center gap-2">
        <Button onClick={() => showRemoteHostDialog(dialogs, { forCompute: true })} aria-haspopup="dialog">
          <Plus size={14} />{m.compute_add_ssh_machine()}
        </Button>
        <Button variant="ghost" onClick={() => showSshConfigDialog(dialogs)}>
          <Settings size={14} /> {m.ssh_configure_hosts()}
        </Button>
      </div>
      {hostsQuery.data && <div className="mb-3"><SshDefaultHost settings={hostsQuery.data} /></div>}
      {hosts === null ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_reading_ssh_config()}
        </LoadingRow>
      ) : hosts.length === 0 ? (
        <p className="settings-empty mt-1 mx-0 mb-0 text-base text-subtext">{m.ssh_no_hosts()}</p>
      ) : (
        <div className="border-y border-border-variant divide-y divide-border-variant">
          {hosts.map((h) => {
            const draft = drafts[h.host];
            const reference = draft === undefined ? h.container ?? null : draft;
            const executionTest = tests[h.host];
            const containerTest = reference !== null && executionTest?.container?.reference === reference.trim()
              ? executionTest : undefined;
            const hostTest = reference !== null ? containerTest
              : executionTest?.container ? h.lastTest : executionTest ?? h.lastTest;
            const containerError = containerTest?.container?.error;
            const containerFailed = containerTest?.container?.ready === false;
            const connectionError = hostTest?.error || containerError;
            const connecting = connectingHost === h.host;
            const engine = engineByAlias.get(h.host);
            const engineShown = !connecting && engine !== undefined && ENGINE_HOST_SHOWN.has(engine.status)
              && !(engine.status === "live" && executionTest) ? engine : null;
            const keyHost = engine?.class === "key";
            const keyAction = !keyHost || engineShown?.status === "needs_auth" ? null : engineShown?.status === "backoff" ? "retry" : "test";
            const open = expandedHosts[h.host] ?? false;
            const hasTerminal = connecting || Boolean(connectionError);
            const address =
              `${h.user ? `${h.user}@` : ""}${h.hostname ?? h.host}${h.port ? `:${h.port}` : ""}`;
            return (
              <div key={h.host} id={elementId(`ssh-host-${h.host}`)} data-ssh-host={h.host}>
                <div
                  className="flex items-center gap-3 py-3"
                >
                  <div className="flex min-w-0 flex-1 items-center gap-2.5">
                    <div className="min-w-0">
                      <div className="truncate text-base font-medium text-text" title={h.host}>{h.host}</div>
                      <div className="mt-1 truncate text-sm text-subtext" title={address}>{address}</div>
                    </div>
                  </div>
                  <div className="grid flex-none grid-cols-[8.5rem_5rem] items-center gap-x-12">
                    <div className="flex items-center gap-2 text-start">
                      {engineShown
                        ? <EngineHostCell host={engineShown} />
                        : <HostTestCell test={hostTest} connecting={connecting && !connectionFailed} masterRunning={keyHost ? undefined : masterRunning[h.host]} containerFailed={containerFailed} />}
                      {hasTerminal && (
                        <button
                          type="button"
                          className="flex-none inline-flex items-center p-0.5 rounded-sm [&:hover]:bg-panel"
                          aria-expanded={open}
                          aria-label={open ? m.a11y_collapse_item({ name: ltr(h.host) }) : m.a11y_expand_item({ name: ltr(h.host) })}
                          onClick={(event) => {
                            event.stopPropagation();
                            toggle(h.host, open);
                          }}
                        >
                          <ChevronDown
                            size={18}
                            className={`text-muted transition-transform duration-120 ease-standard${open ? " rotate-180" : ""}`}
                          />
                        </button>
                      )}
                    </div>
                    {keyAction ? (
                      <Button size="small" type="button" className="justify-self-end" disabled={busyHost === h.host} onClick={() => void (keyAction === "retry" ? retry(h.host) : test(h.host, reference))}>
                        {keyAction === "retry" ? m.app_retry() : m.settings_host_test()}
                      </Button>
                    ) : (
                      <Button size="small"
                        type="button"
                        variant={engineShown?.status === "needs_auth" ? "primary" : "default"}
                        className="justify-self-end"
                        onClick={(event) => {
                          event.stopPropagation();
                          if (connecting && !connectionFailed) cancelConnect();
                          else connect(h.host);
                        }}
                        disabled={!connecting && ((connectingHost !== null && !connectionFailed) || (reference !== null && !reference.trim()))}
                      >
                        {connecting
                          ? connectionFailed
                            ? m.app_retry()
                            : m.settings_page_cancel()
                          : engineShown?.status === "needs_auth"
                            ? m.settings_connect()
                            : hostTest?.reachable === false || containerFailed
                              ? m.app_retry()
                              : hostTest
                                ? m.settings_reconnect()
                                : m.settings_connect()}
                      </Button>
                    )}
                  </div>
                </div>
                {hostError?.host === h.host && <p role="alert" className="m-0 pb-3 text-sm text-accent-red">{hostError.message}</p>}
                <SshExecutionSettings host={h} connecting={connecting && !connectionFailed} reference={reference}
                  onChange={(value) => {
                    if (connecting) cancelConnect();
                    setDrafts((drafts) => ({ ...drafts, [h.host]: value }));
                    setTests((tests) => {
                      const next = { ...tests };
                      delete next[h.host];
                      return next;
                    });
                  }} />
                {hasTerminal && (open || connecting) && (
                  <div className={`border-t border-t-border-variant py-3${open ? "" : " hidden"}`}>
                    {!connecting && connectionError && (
                      <SshTerminalTranscript host={h.host} transcript={connectionError} />
                    )}
                    {connecting && !probing && (
                      <SshConnectTerminal
                        key={connectionAttempt}
                        host={h.host}
                        backend="ssh"
                        active={open}
                        onComplete={(complete) => {
                          if (complete.backend !== "ssh") return;
                          markMasterRunning(h.host);
                          const attempt = activeAttempt.current;
                          if (reference === null) {
                            setTests((tests) => ({ ...tests, [h.host]: { ...complete.result, container: null } }));
                            setConnectionFailed(false);
                            setConnectingHost(null);
                            return;
                          }
                          setProbing(true);
                          void testSshExecution(h.host, reference.trim()).then((result) => {
                            if (activeAttempt.current !== attempt) return;
                            setTests((tests) => ({ ...tests, [h.host]: {
                              ...result,
                              container: result.container ?? { reference: reference.trim(), ready: false, error: result.error ?? null },
                            } }));
                          }).catch((error: unknown) => {
                            if (activeAttempt.current !== attempt) return;
                            setTests((tests) => ({ ...tests, [h.host]: {
                              ...complete.result,
                              container: { reference: reference.trim(), ready: false, error: error instanceof Error ? error.message : String(error) },
                            } }));
                          }).finally(() => {
                            if (activeAttempt.current !== attempt) return;
                            setProbing(false);
                            setConnectionFailed(false);
                            setConnectingHost(null);
                          });
                        }}
                        onError={(error) => {
                          setConnectionFailed(true);
                          setTests((tests) => ({
                            ...tests,
                            [h.host]: {
                              container: reference === null ? null : { reference: reference.trim(), ready: false, error },
                              reachable: false,
                              toolsFound: false,
                              missingTools: [],
                              error,
                              testedAt: Date.now(),
                            },
                          }));
                        }}
                      />
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </>
  );
}
