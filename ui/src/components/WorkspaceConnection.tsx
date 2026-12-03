import { useContext, useRef, useState, useSyncExternalStore, type PointerEvent, type ReactNode } from "react";
import { useMutate } from "@clo/react-mutation";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useWorkspace, type Workspace } from "../workspace";
import { useMachines } from "../machineSelection";
import { sessionNeedsSetup, showRemoteHostDialog, sshAddress } from "./RemoteHostDialog";
import { showEditMachineDialog } from "./EditMachineDialog";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { Menu } from "@base-ui/react/menu";
import { Popover } from "@base-ui/react/popover";

import {
  ChevronsUpDown,
  CircleArrowUp,
  CloudOff,
  Ellipsis,
  Pencil,
  Plug,
  Plus,
  Server,
  Settings,
  Trash2,
  Unplug,
  Wrench,
} from "lucide-react";
import type { RemoteSessionInfo, RemoteSessionStatus, RuntimeInfo, SshHost } from "../api";
import { autoDir, fmtNumber, ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { getLocale } from "../paraglide/runtime.js";
import { mutUpdateRemote } from "../queries/settings";
import { MachineIcon, RemoteIcon } from "./RemoteIcon";

import { disconnectMachine, forgetMachine } from "./RemoteStopDialog";
import { Button, IconButton, MenuItem, showAlert, Spinner, StatusIndicator, Tooltip } from "./ui";
import { cn } from "./ui/cn";
import { MachineGlance, RunningMenuSection, showFleetDialog, UsageLine } from "./machines/MachineViews";
import { useAgentMachine, useRunningEverywhere, type AgentMachine } from "./machines/usage";

const ITEM = "justify-start data-highlighted:bg-surface";
const ICON = "shrink-0 text-subtext";
const CHECKBOX = "m-0 size-4 shrink-0 cursor-pointer accent-primary focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2";

export function remoteConnection(status: RemoteSessionStatus) {
  if (status === "connected") return { state: "connected", label: m.remote_machine_connected() } as const;
  if (status === "updating") return { state: "updating", label: m.remote_machine_updating() } as const;
  if (status === "connecting" || status === "reconnecting" || status === "applying" || status === "restarting") return { state: "connecting", label: m.remote_machine_connecting() } as const;
  return { state: "disconnected", label: m.remote_machine_disconnected() } as const;
}

const canUpdate = (session: RemoteSessionInfo) =>
  session.updateAvailable && (session.status === "connected" || session.status === "needsUpdate");

function SessionStatus({ status, needsSetup = false }: { status: RemoteSessionStatus; needsSetup?: boolean }) {
  if (needsSetup) {
    return (
      <StatusIndicator tone="warning" className="shrink-0 text-xs font-normal text-subtext">
        {m.remote_machine_needs_setup()}
      </StatusIndicator>
    );
  }
  const { state, label } = remoteConnection(status);
  return (
    <StatusIndicator
      tone={state === "connected" ? "success" : state === "disconnected" ? "neutral" : "info"}
      live={state === "connecting" || state === "updating"}
      stale={state === "disconnected"}
      className="shrink-0 text-xs font-normal text-subtext"
    >
      {label}
    </StatusIndicator>
  );
}

export function useMachineState(runtime: RuntimeInfo) {
  const machines = useMachines();
  const { onConnectionChange, isConnected } = useWorkspace().events;
  const live = useSyncExternalStore(onConnectionChange, isConnected, isConnected);
  const activeSession = machines.sessions.find((session) => session.id === machines.activeId);
  const current = runtime.kind === "ssh" ? remoteConnection(activeSession?.status ?? runtime.session.status) : null;
  return { current, live };
}

function MachineRow({
  children,
  portalContainer,
  host,
  session,
  machineWorkspace,
  onCloseParent,
  agent,
}: {
  children: ReactNode;
  portalContainer: HTMLElement | undefined;
  host: SshHost | null;
  session: RemoteSessionInfo | null;
  machineWorkspace: Workspace | null;
  onCloseParent: () => void;
  agent: AgentMachine | null;
}) {
  const machines = useMachines();
  const workspace = useWorkspace();
  const update = useMutate(mutUpdateRemote);
  const [connecting, setConnecting] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const hoverTimer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const hoverTo = (open: boolean, delay: number) => (event: PointerEvent) => {
    if (event.pointerType !== "mouse") return;
    clearTimeout(hoverTimer.current);
    hoverTimer.current = setTimeout(() => setMenuOpen(open), delay);
  };

  const label = autoDir(machines.machineName(host ? host.host : "local"));
  const address = host ? (session?.user ? `${session.user}@${session.host}` : sshAddress(host) ?? host.host) : null;
  const version = session ? session.buildId ?? session.version : null;
  const needsSetup = sessionNeedsSetup(session);
  const attached = session !== null && session.status !== "disconnected";

  const closeAll = () => {
    setMenuOpen(false);
    onCloseParent();
  };

  const handleConnect = async () => {
    if (!host || connecting) return;
    setConnecting(true);
    try {
      const next = await machines.connectBackground(host.host);
      setMenuOpen(false);
      if (sessionNeedsSetup(next)) {
        onCloseParent();
        showRemoteHostDialog(workspace.dialogs, { initialHost: host.host });
      }
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setConnecting(false);
    }
  };

  const renameItem = (
    <Menu.Item
      nativeButton
      render={<MenuItem className={ITEM} />}
      onClick={() => {
        closeAll();
        showEditMachineDialog(workspace.dialogs, host);
      }}
    >
      <Pencil size={14} className={ICON} aria-hidden="true" />
      <span className="min-w-0 flex-1 truncate">{m.machine_rename_action()}</span>
    </Menu.Item>
  );

  return (
    <div
      className={cn("flex min-h-8 items-center gap-1 rounded-sm pe-0.5 hover:bg-surface", menuOpen && "bg-surface")}
      onPointerEnter={hoverTo(true, 250)}
      onPointerLeave={hoverTo(false, 200)}
    >
      {children}
      <Menu.Root open={menuOpen} onOpenChange={setMenuOpen} modal={false}>
        <Menu.Trigger
          render={
            <IconButton
              size="small"
              className="shrink-0 text-subtext hover:text-text"
              aria-label={m.machine_actions({ machine: label })}
            />
          }
        >
          <Ellipsis size={14} aria-hidden="true" />
        </Menu.Trigger>
        <Menu.Portal container={portalContainer}>
          <Menu.Positioner side="right" align="start" sideOffset={6} collisionPadding={8} className="z-120">
            <Menu.Popup
              data-machine-overflow-menu
              className="outline-none max-h-(--available-height) overflow-y-auto option-menu w-72 max-w-(--available-width) rounded-lg border border-border bg-background p-1.5 shadow-menu"
            >
              {agent && (
                <MachineCardItem
                  agent={agent}
                  onOpen={() => {
                    closeAll();
                    showFleetDialog(workspace.dialogs, { kind: "machine", machine: agent });
                  }}
                />
              )}
              {address && (
                <>
                  <Menu.Group>
                    <Menu.GroupLabel className="px-2 pt-1 pb-1 text-xs text-muted">
                      <span className="block truncate" dir="ltr">{address}</span>
                      {version && <span className="block truncate">OpenResearch {ltr(version)}</span>}
                    </Menu.GroupLabel>
                  </Menu.Group>
                  <Menu.Separator className="my-1 border-t border-border-variant" />
                </>
              )}
              {host && needsSetup ? (
                <Menu.Item
                  nativeButton
                  render={<MenuItem className={ITEM} />}
                  onClick={() => {
                    closeAll();
                    showRemoteHostDialog(workspace.dialogs, { initialHost: host.host });
                  }}
                >
                  <Wrench size={14} className={ICON} aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate">{m.remote_setup_action()}</span>
                </Menu.Item>
              ) : host && !attached ? (
                <>
                  <Menu.Item
                    nativeButton
                    render={<MenuItem className={ITEM} />}
                    closeOnClick={false}
                    disabled={connecting}
                    onClick={() => void handleConnect()}
                  >
                    <Plug size={14} className={ICON} aria-hidden="true" />
                    <span className="min-w-0 flex-1 truncate">{connecting ? m.remote_machine_connecting() : m.settings_connect()}</span>
                  </Menu.Item>
                  {renameItem}
                </>
              ) : (
                <>
                  <Menu.Item
                    nativeButton
                    render={<MenuItem className={ITEM} />}
                    onClick={() => {
                      closeAll();
                      machines.openMachineSettings(host ? host.host : null, "agents");
                    }}
                  >
                    <Settings size={14} className={ICON} aria-hidden="true" />
                    <span className="min-w-0 flex-1 truncate">{m.settings_page_settings()}</span>
                  </Menu.Item>
                  {session && canUpdate(session) && (
                    <Menu.Item
                      nativeButton
                      render={<MenuItem className={ITEM} />}
                      disabled={update.isMutating}
                      onClick={() => {
                        setMenuOpen(false);
                        update.run(machines.owner, session.id);
                      }}
                    >
                      <CircleArrowUp size={14} className="shrink-0 text-accent-blue" aria-hidden="true" />
                      <span className="min-w-0 flex-1 truncate">{m.remote_update()}</span>
                    </Menu.Item>
                  )}
                  {renameItem}
                  {session && machineWorkspace && (
                    <Menu.Item
                      nativeButton
                      render={<MenuItem className={ITEM} />}
                      onClick={() => {
                        closeAll();
                        disconnectMachine(workspace.dialogs, machines, machineWorkspace, session);
                      }}
                    >
                      <Unplug size={14} className={ICON} aria-hidden="true" />
                      <span className="min-w-0 flex-1 truncate">{m.remote_disconnect_action()}</span>
                    </Menu.Item>
                  )}
                </>
              )}
              {host && (
                <>
                  <Menu.Separator className="my-1 border-t border-border-variant" />
                  <Menu.Item
                    nativeButton
                    render={<MenuItem className={ITEM} />}
                    onClick={() => {
                      closeAll();
                      forgetMachine(workspace.dialogs, machines.owner, host.host, machineWorkspace, session);
                    }}
                  >
                    <Trash2 size={14} className={ICON} aria-hidden="true" />
                    <span className="min-w-0 flex-1 truncate">{m.remote_forget_machine()}</span>
                  </Menu.Item>
                </>
              )}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </div>
  );
}

function CornerConnectionMenu({ runtime, corner }: { runtime: RuntimeInfo; corner: boolean }) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const machines = useMachines();
  const workspace = useWorkspace();
  const label = machines.machineName(runtime.kind === "local" ? "local" : runtime.session.host);
  const { current, live } = useMachineState(runtime);
  const machine = autoDir(label);
  const offline = !corner && (current?.state === "disconnected" || !live);
  const session = runtime.kind === "ssh"
    ? machines.sessions.find((entry) => entry.id === runtime.session.id) ?? runtime.session
    : null;
  const outdated = session !== null && session.status === "connected" && session.updateAvailable;
  const status = offline ? m.remote_machine_disconnected()
    : current?.state === "connected" ? outdated ? m.remote_machine_update_available() : null
      : current?.label;
  const caption = offline ? null : status;
  const triggerName = status
    ? m.remote_machine_switcher_status({ machine, status })
    : m.remote_machine_switcher({ machine });
  const triggerShape = corner ? "gap-1.5 rounded-none px-2.5 py-1.5" : "h-9 flex-1 gap-2.5 rounded-md rounded-es-(--strip-corner) px-2";
  const triggerTone = corner
    ? current
      ? "border-accent-blue-border bg-accent-blue-subtle text-accent-blue-strong hover:border-accent-blue"
      : "border-border bg-background text-text hover:bg-surface"
    : offline ? "border-transparent text-accent-amber hover:bg-surface data-popup-open:bg-surface"
      : current ? "border-transparent bg-accent-blue-subtle text-accent-blue-strong"
        : "border-transparent text-text hover:bg-surface data-popup-open:bg-surface";

  const update = useMutate(mutUpdateRemote);
  const [open, setOpen] = useState(false);

  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Menu.Root
        open={open}
        onOpenChange={setOpen}
        modal={false}
      >
        <div className={corner ? "workspace-connection-corner fixed bottom-0 start-0 z-30" : "relative flex min-w-0 flex-1"}>
          <Menu.Portal container={portalContainer}>
            <Menu.Positioner side="top" align="start" sideOffset={6} collisionPadding={8} className="z-110">
              <Menu.Popup
                className="outline-none max-h-(--available-height) overflow-y-auto option-menu w-80 max-w-(--available-width) rounded-lg border border-border bg-background p-1.5 shadow-menu"
              >
                {runtime.kind === "ssh" && (
                  <Menu.Group>
                    <Menu.GroupLabel className="px-2 pt-1.5 pb-1 text-xs text-muted">
                      <span className="block truncate" dir="ltr">
                        {runtime.session.user ? `${runtime.session.user}@${runtime.session.host}` : runtime.session.host}
                      </span>
                      <span className="block truncate">
                        OpenResearch {ltr(runtime.session.buildId ?? runtime.session.version ?? runtime.version)}
                      </span>
                    </Menu.GroupLabel>
                    {canUpdate(runtime.session) && (
                      <Menu.Item
                        nativeButton
                        render={<MenuItem className={ITEM} />}
                        disabled={update.isMutating}
                        onClick={() => update.run(workspace, null)}
                      >
                        <CircleArrowUp size={14} className="shrink-0 text-accent-blue" aria-hidden="true" />
                        <span className="min-w-0 flex-1 truncate">{m.remote_update_on_machine({ machine: autoDir(label) })}</span>
                      </Menu.Item>
                    )}
                    <Menu.Item
                      nativeButton
                      render={<MenuItem className={ITEM} />}
                      onClick={() => {
                        setOpen(false);
                        disconnectMachine(workspace.dialogs, machines, workspace, runtime.session);
                      }}
                    >
                      <Unplug size={14} className={ICON} aria-hidden="true" />
                      {m.remote_disconnect_action()}
                    </Menu.Item>
                  </Menu.Group>
                )}
              </Menu.Popup>
            </Menu.Positioner>
          </Menu.Portal>
          <Tooltip interactive content={triggerName} className={corner ? "max-w-56" : "min-w-0 flex-1"}>
            <Menu.Trigger
              data-machine-switcher
              aria-label={triggerName}
              className={`flex min-w-0 items-center border text-start transition-[background,border-color] duration-120 ease-standard focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2 ${triggerShape} ${triggerTone}`}
            >
              {offline ? <CloudOff size={16} className="shrink-0" aria-hidden="true" />
                : current?.state === "connecting" || current?.state === "updating" ? <Spinner className={`${corner ? "size-3.5" : "size-4"} border-accent-blue-border border-t-accent-blue-strong`} />
                  : current?.state === "disconnected" ? <Unplug size={corner ? 14 : 16} className="shrink-0" aria-hidden="true" />
                    : runtime.kind === "ssh"
                      ? <MachineIcon workspace={workspace} host={label} size="xs" fallback={<RemoteIcon size={corner ? 14 : 16} className="shrink-0" />} />
                      : <MachineIcon workspace={workspace} host={label} size="xs" fallback={<machines.LocalIcon size={corner ? 14 : 16} className="shrink-0 text-subtext" aria-hidden="true" />} />}
              {corner ? (
                <span className="flex min-w-0 flex-col">
                  <span dir="auto" className="truncate text-sm leading-tight">{label}</span>
                  {caption && <span className="truncate text-xs leading-tight">{caption}</span>}
                </span>
              ) : (
                <>
                  <span data-machine-name className="flex min-w-0 flex-1 items-baseline gap-1">
                    <span dir="auto" className="min-w-0 truncate text-sm">{label}</span>
                    {caption && <span className="min-w-0 shrink-[100] truncate text-xs opacity-80 @max-[280px]:hidden">{caption}</span>}
                  </span>
                  <ChevronsUpDown size={12} className="shrink-0 opacity-60 @max-[250px]:hidden" aria-hidden="true" />
                </>
              )}
            </Menu.Trigger>
          </Tooltip>
        </div>
      </Menu.Root>
    </DirectionProvider>
  );
}

function MachineCardItem({ agent, onOpen }: { agent: AgentMachine; onOpen: () => void }) {
  const sample = useAgentMachine(agent);
  if (!sample) return null;

  return (
    <>
      <Menu.Item
        nativeButton
        aria-label={m.metrics_on_machine({ machine: autoDir(agent.name) })}
        render={<button type="button" className="flex w-full cursor-pointer rounded-md border border-border-variant p-2.5 text-start outline-none data-highlighted:border-border-strong data-highlighted:bg-surface" />}
        onClick={onOpen}
      >
        <MachineGlance sample={sample} />
      </Menu.Item>
      <Menu.Separator className="my-1 border-t border-border-variant" />
    </>
  );
}

function MachineRowName({ agent, name }: { agent: AgentMachine | null; name: string }) {
  return (
    <span className="flex min-w-0 flex-1 flex-col">
      <span dir="auto" className="truncate text-sm text-text">{name}</span>
      {agent && <MachineUsageText agent={agent} />}
    </span>
  );
}

function MachineUsageText({ agent }: { agent: AgentMachine }) {
  const sample = useAgentMachine(agent);
  return sample && <UsageLine sample={sample} />;
}

function TriggerUsage({ agent }: { agent: AgentMachine }) {
  const sample = useAgentMachine(agent, { interval: 5_000 });
  return sample?.live ? <UsageLine sample={sample} gpus={sample.gpus.length === 1} /> : null;
}

function MenuRunning({ agents, onOpen }: { agents: AgentMachine[]; onOpen: () => void }) {
  const workspace = useWorkspace();
  const runs = useRunningEverywhere(agents, true);
  return <RunningMenuSection runs={runs} dialogs={workspace.dialogs} onOpen={onOpen} />;
}

export function WorkspaceConnection({
  runtime,
  corner = false,
}: {
  runtime: RuntimeInfo;
  corner?: boolean;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const machines = useMachines();
  const workspace = useWorkspace();
  const localEvents = machines.owner.events;
  const localLive = useSyncExternalStore(localEvents.onConnectionChange, localEvents.isConnected, localEvents.isConnected);
  const [open, setOpen] = useState(false);
  const [connectingHosts, setConnectingHosts] = useState<ReadonlySet<string>>(() => new Set());

  if (corner || !machines.canSwitch) {
    return <CornerConnectionMenu runtime={runtime} corner={corner} />;
  }

  const allKeys = ["local", ...machines.hosts];
  const visibleKeys = allKeys.filter((key) => machines.isMachineVisible(key));
  const hasRemotes = machines.hosts.length > 0;
  const filtered = hasRemotes && visibleKeys.length < allKeys.length;
  const localVisible = machines.isMachineVisible("local");

  const visibleRemotes = machines.hosts
    .filter((host) => machines.isMachineVisible(host) && !connectingHosts.has(host))
    .map((host) => machines.sessions.find((session) => session.host === host) ?? null);
  const anyConnecting = connectingHosts.size > 0 || visibleRemotes.some((session) => {
    if (!session) return false;
    const { state } = remoteConnection(session.status);
    return state === "connecting" || state === "updating";
  });
  const anyUpdate = visibleRemotes.some((session) => session !== null && canUpdate(session));
  const setupCount = visibleRemotes.filter(sessionNeedsSetup).length;
  const disconnectedCount = visibleRemotes.filter((session) => !sessionNeedsSetup(session) && (!session || session.status === "disconnected")).length;
  const plural = new Intl.PluralRules(getLocale());
  const setupMessage = plural.select(setupCount) === "one" ? m.machines_need_setup_one : m.machines_need_setup_other;
  const disconnectedMessage = plural.select(disconnectedCount) === "one" ? m.machines_disconnected_one : m.machines_disconnected_other;
  const localOffline = localVisible && !localLive;

  const onlyKey = visibleKeys.length === 1 ? visibleKeys[0] : null;
  const onlySession = onlyKey && onlyKey !== "local"
    ? machines.sessions.find((session) => session.host === onlyKey) ?? null
    : null;
  const onlyMachine = onlyKey === "local"
    ? machines.owner
    : onlySession
      ? machines.machines.find((entry) => entry.id === onlySession.id)?.workspace ?? null
      : null;

  const localAgent: AgentMachine = { id: "local", name: machines.machineName("local"), workspace: machines.owner, session: null };
  const remoteAgents = machines.sessions.flatMap((session): AgentMachine[] => {
    const machine = machines.machines.find((entry) => entry.id === session.id);
    return machine ? [{ id: session.id, name: machines.machineName(session.host), workspace: machine.workspace, session }] : [];
  });
  const triggerAgent = !hasRemotes || onlyKey === "local"
    ? localAgent
    : remoteAgents.find((agent) => agent.id === onlySession?.id) ?? null;

  const label = !hasRemotes
    ? machines.machineName("local")
    : visibleKeys.length === allKeys.length
      ? m.machines_all()
      : visibleKeys.length === 0
        ? m.machines_none_shown()
        : onlyKey
          ? machines.machineName(onlyKey)
          : m.machines_filtered_count({ shown: visibleKeys.length, total: allKeys.length });

  const attention = localOffline
    ? null
    : setupCount > 0
      ? { tone: "warning" as const, label: setupMessage({ count: fmtNumber(setupCount) }) }
      : !anyConnecting && disconnectedCount > 0
        ? { tone: "neutral" as const, label: disconnectedMessage({ count: fmtNumber(disconnectedCount) }) }
        : null;

  const caption = localOffline || attention
    ? null
    : anyConnecting
      ? m.remote_machine_connecting()
      : anyUpdate
        ? m.remote_machine_update_available()
        : null;

  const status = localOffline ? m.remote_machine_disconnected() : attention?.label ?? caption;
  const triggerName = status
    ? m.remote_machine_switcher_status({ machine: autoDir(label), status })
    : m.remote_machine_switcher({ machine: autoDir(label) });

  const triggerTone = localOffline
    ? "border-transparent text-accent-amber hover:bg-surface data-popup-open:bg-surface"
    : filtered
      ? "border-transparent bg-accent-blue-subtle text-accent-blue-strong"
      : "border-transparent text-text hover:bg-surface data-popup-open:bg-surface";

  const toggleMachine = async (key: string, nextVisible: boolean) => {
    if (nextVisible && key !== "local") {
      const existing = machines.sessions.find((session) => session.host === key);
      const needsConnect = !existing || existing.status === "disconnected";
      if (needsConnect) {
        setConnectingHosts((prev) => new Set(prev).add(key));
      }
      try {
        await machines.setMachineVisible(key, true);
      } catch (error) {
        showAlert(error instanceof Error ? error.message : String(error), "error");
      } finally {
        if (needsConnect) {
          setConnectingHosts((prev) => {
            const next = new Set(prev);
            next.delete(key);
            return next;
          });
        }
      }
      return;
    }
    await machines.setMachineVisible(key, nextVisible);
  };

  const serverIcon = <Server size={14} className={ICON} aria-hidden="true" />;
  const localIcon = <machines.LocalIcon size={14} className={ICON} aria-hidden="true" />;

  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Popover.Root
        open={open}
        onOpenChange={(next, details) => {
          if (!next && details.event instanceof Event && details.event.target instanceof Element && details.event.target.closest("[data-machine-overflow-menu]")) {
            return;
          }
          setOpen(next);
        }}
        modal={false}
      >
        <div className="relative flex min-w-0 flex-1">
          <Popover.Portal container={portalContainer}>
            <Popover.Positioner side="top" align="start" sideOffset={6} collisionPadding={8} collisionAvoidance={{ fallbackAxisSide: "none" }} className="z-110">
              <Popover.Popup
                aria-label={m.machines_popover_label()}
                className="outline-none max-h-(--available-height) overflow-y-auto option-menu w-80 max-w-(--available-width) rounded-lg border border-border bg-background p-1.5 shadow-menu"
              >
                <div className="flex items-center justify-between gap-2 px-2 pt-1 pb-1">
                  <span className="text-xs font-medium text-subtext">{m.machines_show_in_sidebar()}</span>
                  {filtered && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="small"
                      className="h-6 px-1.5 text-xs font-normal text-subtext hover:text-text"
                      onClick={machines.showAllMachines}
                    >
                      {m.machines_show_all()}
                    </Button>
                  )}
                </div>
                <div role="group" aria-label={m.machines_show_in_sidebar()} className="flex flex-col gap-0.5">
                  <MachineRow
                    portalContainer={portalContainer}
                    host={null}
                    session={null}
                    machineWorkspace={machines.owner}
                    onCloseParent={() => setOpen(false)}
                    agent={localAgent}
                  >
                    <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 py-1.5 ps-2 pe-1 select-none">
                      <input
                        type="checkbox"
                        checked={localVisible}
                        aria-label={m.machines_toggle_visibility({ machine: autoDir(machines.machineName("local")) })}
                        onChange={(event) => void toggleMachine("local", event.target.checked)}
                        className={CHECKBOX}
                      />
                      <MachineIcon workspace={machines.owner} host={machines.machineName("local")} size="xs" fallback={localIcon} />
                      <MachineRowName agent={localAgent} name={machines.machineName("local")} />
                    </label>
                  </MachineRow>
                  {machines.savedHosts.map((saved) => {
                    const session = machines.sessions.find((entry) => entry.host === saved.host) ?? null;
                    const machine = machines.machines.find((entry) => entry.id === session?.id) ?? null;
                    const visible = machines.isMachineVisible(saved.host);
                    const connecting = connectingHosts.has(saved.host);
                    const status: RemoteSessionStatus = connecting ? "connecting" : (session?.status ?? "disconnected");
                    const needsSetup = !connecting && sessionNeedsSetup(session);
                    const outdated = session !== null && canUpdate(session);
                    const name = machines.machineName(saved.host);
                    const agent = remoteAgents.find((entry) => entry.id === session?.id) ?? null;
                    return (
                      <MachineRow
                        key={saved.host}
                        portalContainer={portalContainer}
                        host={saved}
                        session={session}
                        machineWorkspace={machine?.workspace ?? null}
                        onCloseParent={() => setOpen(false)}
                        agent={agent}
                      >
                        <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 py-1.5 ps-2 pe-1 select-none">
                          <input
                            type="checkbox"
                            checked={visible}
                            disabled={connecting}
                            aria-label={m.machines_toggle_visibility({ machine: autoDir(name) })}
                            onChange={(event) => void toggleMachine(saved.host, event.target.checked)}
                            className={CHECKBOX}
                          />
                          {machine
                            ? <MachineIcon workspace={machine.workspace} host={name} size="xs" fallback={serverIcon} />
                            : serverIcon}
                          <MachineRowName agent={agent} name={name} />
                          {outdated && (
                            <Tooltip content={m.remote_machine_update_available()} className="shrink-0 text-accent-blue">
                              <CircleArrowUp size={13} aria-hidden="true" />
                            </Tooltip>
                          )}
                          <SessionStatus status={status} needsSetup={needsSetup} />
                        </label>
                      </MachineRow>
                    );
                  })}
                </div>
                <MenuRunning agents={[localAgent, ...remoteAgents]} onOpen={() => setOpen(false)} />
                {machines.hostsError && (
                  <p role="alert" className="m-0 px-2 py-1.5 text-xs text-accent-red">{machines.hostsError}</p>
                )}
                <div className="my-1 border-t border-border-variant" />
                <MenuItem
                  type="button"
                  className={ITEM}
                  onClick={() => {
                    setOpen(false);
                    showRemoteHostDialog(workspace.dialogs);
                  }}
                >
                  <Plus size={14} className={ICON} aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate">{m.remote_dialog_title()}</span>
                </MenuItem>
              </Popover.Popup>
            </Popover.Positioner>
          </Popover.Portal>
          <Tooltip interactive content={triggerName} className="min-w-0 flex-1">
            <Popover.Trigger
              data-machine-switcher
              aria-label={triggerName}
              className={cn(
                "flex h-9 min-w-0 flex-1 items-center gap-2.5 rounded-md rounded-es-(--strip-corner) border px-2 text-start transition-[background,border-color] duration-120 ease-standard focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2",
                triggerTone,
              )}
            >
              {localOffline ? (
                <CloudOff size={16} className="shrink-0" aria-hidden="true" />
              ) : anyConnecting ? (
                <Spinner className="size-4 border-accent-blue-border border-t-accent-blue-strong" />
              ) : onlyKey === "local" || !hasRemotes ? (
                <MachineIcon workspace={machines.owner} host={label} size="xs" fallback={<machines.LocalIcon size={16} className="shrink-0 text-subtext" aria-hidden="true" />} />
              ) : onlyKey && onlyMachine ? (
                <MachineIcon workspace={onlyMachine} host={label} size="xs" fallback={<RemoteIcon size={16} className="shrink-0" />} />
              ) : (
                <RemoteIcon size={16} className={cn("shrink-0", !filtered && "text-subtext")} />
              )}
              {attention ? (
                <span data-machine-name className="flex min-w-0 flex-1 flex-col leading-tight">
                  <span dir="auto" className="min-w-0 truncate text-sm">{label}</span>
                  <StatusIndicator tone={attention.tone} stale={attention.tone === "neutral"} className="min-w-0 text-xs font-normal text-subtext">
                    <span className="min-w-0 truncate">{attention.label}</span>
                  </StatusIndicator>
                </span>
              ) : (
                <span className="flex min-w-0 flex-1 flex-col leading-tight">
                  <span data-machine-name className="flex min-w-0 items-baseline gap-1">
                    <span dir="auto" className="min-w-0 truncate text-sm">{label}</span>
                    {caption && <span className="min-w-0 shrink-[100] truncate text-xs opacity-80 @max-[280px]:hidden">{caption}</span>}
                  </span>
                  {triggerAgent && <TriggerUsage agent={triggerAgent} />}
                </span>
              )}
              <ChevronsUpDown size={12} className="shrink-0 opacity-60 @max-[250px]:hidden" aria-hidden="true" />
            </Popover.Trigger>
          </Tooltip>
        </div>
      </Popover.Root>
    </DirectionProvider>
  );
}
