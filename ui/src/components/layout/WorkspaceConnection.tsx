import { useContext, useRef, useState, useSyncExternalStore, type PointerEvent, type ReactNode, type RefObject } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace, type Workspace } from "@/hooks/useWorkspace";
import { useMachines } from "@/hooks/useMachines";
import { machineStatus, MachineStatus } from "@/components/settings/MachineStatus";
import { showRemoteHostDialog, sshAddress } from "@/components/settings/RemoteHostDialog";
import { showEditMachineDialog } from "@/components/settings/EditMachineDialog";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { Menu } from "@base-ui/react/menu";
import { Popover } from "@base-ui/react/popover";

import {
  CircleArrowUp,
  Ellipsis,
  Info,
  KeyRound,
  Pencil,
  Plug,
  Plus,
  Server,
  Settings,
  Trash2,
  Unplug,
  Wrench,
} from "lucide-react";
import type { RuntimeInfo } from "@/api/api";
import type { RemoteSessionInfo, UpdateStatus } from "@/api/api.gen";
import { autoDir, fmtNumber, ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { MachineIcon, RemoteIcon } from "@/components/settings/RemoteIcon";
import { useUpdateStatus } from "./UpdateBanner";

import { disconnectMachine, forgetMachine } from "@/components/settings/RemoteStopDialog";
import { Button, IconButton, MenuItem, Spinner, Tooltip } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { cn } from "@/components/ui/cn";
import { MachineGlance, RunningMenuSection, showFleetDialog, UsageLine } from "@/components/settings/MachineViews";
import { usageBlocked, useActiveRuns, useAgentMachines, useComputeGroups, useMachineSample, type AgentMachine } from "@/utils/usage";

const ITEM = "justify-start data-highlighted:bg-surface";
const ICON = "shrink-0 text-subtext";
const CHECKBOX = "m-0 size-4 shrink-0 cursor-pointer accent-primary focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2";

export const canUpdate = (session: RemoteSessionInfo | null) => session?.status === "needsUpdate" || (session?.status === "connected" && session.canUpdate);

export const withAppUpdate = (session: RemoteSessionInfo, app: UpdateStatus | null | undefined): RemoteSessionInfo =>
  app?.releaseChannelsAvailable && (app.restartRequired || app.updateAvailable) ? { ...session, canUpdate: true } : session;

export function MachineUpdateButton({ session, name, keyboardRow = false }: { session: RemoteSessionInfo; name: string; keyboardRow?: boolean }) {
  const machines = useMachines();
  const updating = machines.updating.has(session.id);
  const label = updating ? m.remote_updating() : m.remote_update();
  return (
    <Tooltip interactive content={m.remote_machine_update_available()} className="shrink-0">
      <Button size="small" data-sidebar-keyboard-row={keyboardRow ? "" : undefined} aria-disabled={updating}
        aria-label={`${label} ${autoDir(name)}`} onClick={() => void machines.updateMachine(session)}>
        {label}
      </Button>
    </Tooltip>
  );
}

export function MachineOverflowMenu({
  host,
  session,
  machineWorkspace,
  onCloseParent,
  className,
  anchor,
  open,
  onOpenChange,
}: {
  host: string | null;
  session: RemoteSessionInfo | null;
  machineWorkspace: Workspace | null;
  onCloseParent?: () => void;
  className?: string;
  anchor?: RefObject<HTMLDivElement | null>;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const machines = useMachines();
  const workspace = useWorkspace();
  const [connecting, setConnecting] = useState(false);
  const [ownOpen, setOwnOpen] = useState(false);
  const menuOpen = open ?? ownOpen;
  const setMenuOpen = onOpenChange ?? setOwnOpen;
  const agents = useAgentMachines();
  const agent = machineWorkspace && (host === null || session) ? agents.of(machineWorkspace) : null;

  const saved = host === null ? null : machines.savedHosts.find((entry) => entry.host === host) ?? { host };
  const label = autoDir(machines.machineName(host ?? "local"));
  const address = saved ? (session?.user ? `${session.user}@${session.host}` : sshAddress(saved) ?? saved.host) : null;
  const version = session ? session.buildId ?? session.version : null;
  const { state, action } = machineStatus(session);
  const ActionIcon = state === "needsSignIn" ? KeyRound : state === "needsSetup" ? Wrench : Info;
  const attached = session !== null && session.status !== "disconnected";

  const closeAll = () => {
    setMenuOpen(false);
    onCloseParent?.();
  };

  const handleConnect = async () => {
    if (!saved || connecting) return;
    setConnecting(true);
    try {
      const next = await machines.connectBackground(saved.host);
      setMenuOpen(false);
      if (machineStatus(next).action) {
        onCloseParent?.();
        showRemoteHostDialog(workspace.dialogs, { shown: next });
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
        showEditMachineDialog(workspace.dialogs, saved);
      }}
    >
      <Pencil size={14} className={ICON} aria-hidden="true" />
      <span className="min-w-0 flex-1 truncate">{m.machine_rename_action()}</span>
    </Menu.Item>
  );

  return (
    <Menu.Root open={menuOpen} onOpenChange={setMenuOpen} modal={false}>
      <Tooltip interactive content={m.machine_actions({ machine: label })} className={cn("shrink-0", className)}>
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
      </Tooltip>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner
          anchor={anchor}
          side="right"
          align="start"
          sideOffset={6}
          collisionPadding={8}
          className="z-120"
        >
          <Menu.Popup
            data-machine-overflow-menu
            className="outline-none max-h-(--available-height) overflow-y-auto option-menu w-72 max-w-(--available-width) rounded-lg border border-border bg-background p-1.5 shadow-menu"
          >
            {agent && (
              <MachineCardItem
                agent={agent}
                onOpen={() => {
                  closeAll();
                  showFleetDialog(workspace.dialogs, { kind: "machine", machine: agent.id });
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
            {saved && action ? (
              <>
                <Menu.Item
                  nativeButton
                  render={<MenuItem className={ITEM} />}
                  onClick={() => {
                    closeAll();
                    showRemoteHostDialog(workspace.dialogs, { shown: session });
                  }}
                >
                  <ActionIcon size={14} className={ICON} aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate">{action}</span>
                </Menu.Item>
                {renameItem}
              </>
            ) : saved && !attached ? (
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
                    machines.openMachineSettings(host, "agents");
                  }}
                >
                  <Settings size={14} className={ICON} aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate">{m.settings_page_settings()}</span>
                </Menu.Item>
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
            {saved && (
              <>
                <Menu.Separator className="my-1 border-t border-border-variant" />
                <Menu.Item
                  nativeButton
                  render={<MenuItem className={ITEM} />}
                  onClick={() => {
                    closeAll();
                    forgetMachine(workspace.dialogs, machines.owner, saved.host, machineWorkspace, session);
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
  );
}

function MachineRow({ children, action, menu }: { children: ReactNode; action?: ReactNode; menu: Omit<Parameters<typeof MachineOverflowMenu>[0], "anchor" | "open" | "onOpenChange"> }) {
  const [open, setOpen] = useState(false);
  const buttons = useRef<HTMLDivElement>(null);
  const hoverTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const hoverTo = (next: boolean, delay: number) => (event: PointerEvent) => {
    if (event.pointerType !== "mouse") return;
    clearTimeout(hoverTimer.current);
    hoverTimer.current = setTimeout(() => setOpen(next), delay);
  };

  return (
    <div
      className={cn("flex min-h-8 items-center gap-1 rounded-sm pe-0.5 hover:bg-surface", open && "bg-surface")}
      onPointerEnter={hoverTo(true, 250)}
      onPointerLeave={hoverTo(false, 200)}
    >
      {children}
      <div ref={buttons} className="flex shrink-0 items-center gap-1">
        {action}
        <MachineOverflowMenu {...menu} anchor={buttons} open={open} onOpenChange={setOpen} />
      </div>
    </div>
  );
}

function MachineCardItem({ agent, onOpen }: { agent: AgentMachine; onOpen: () => void }) {
  const sample = useMachineSample(agent);
  if (!sample || usageBlocked(agent)) return null;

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
  const sample = useMachineSample(agent);
  return sample && !usageBlocked(agent) && <UsageLine sample={sample} />;
}

function KaggleMachines({ agent, onOpen }: { agent: AgentMachine; onOpen: () => void }) {
  const { dialogs } = useWorkspace();
  const compute = useComputeGroups(agent, true);
  const groups = compute.groups.filter((group) => group.backend === "kaggle");
  if (!groups.length) return null;
  return (
    <div role="group" aria-label={m.kaggle_title()} className="mt-1 flex flex-col gap-0.5 border-t border-border-variant pt-1">
      <span className="truncate px-2 py-1 text-xs font-medium text-subtext">{m.kaggle_title()}{agent.session && ` · ${agent.name}`}</span>
      {groups.map((group) => {
        const sample = group.machines.at(0);
        return (
          <button
            key={group.key}
            type="button"
            className="flex min-w-0 flex-col gap-0.5 rounded-sm px-2 py-1.5 text-start hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus"
            onClick={() => {
              onOpen();
              showFleetDialog(dialogs, sample
                ? { kind: "machine", machine: agent.id, key: sample.key }
                : { kind: "group", machine: agent.id, group: group.key });
            }}
          >
            <span className="max-w-full truncate text-sm text-text" dir="ltr">{group.name}</span>
            {sample?.hardware && <span className="max-w-full truncate text-xs text-subtext">{sample.hardware}</span>}
            {sample ? <UsageLine sample={sample} /> : <span className="text-xs text-subtext">{group.gap ?? m.metrics_loading()}</span>}
          </button>
        );
      })}
    </div>
  );
}

function MenuRunning({ agents, onOpen }: { agents: AgentMachine[]; onOpen: () => void }) {
  const workspace = useWorkspace();
  const runs = useActiveRuns(agents, true);
  return (
    <>
      {agents.map((agent) => <KaggleMachines key={agent.id} agent={agent} onOpen={onOpen} />)}
      <RunningMenuSection runs={runs} dialogs={workspace.dialogs} onOpen={onOpen} />
    </>
  );
}

export function WorkspaceConnection({ runtime, inline = false }: { runtime: RuntimeInfo; inline?: boolean }) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const machines = useMachines();
  const workspace = useWorkspace();
  const label = machines.machineName(runtime.kind === "local" ? "local" : runtime.session.host);
  const current = runtime.kind === "ssh" ? machineStatus(runtime.session) : null;
  const caption = current?.state === "connected" ? null : current?.label;
  const triggerName = m.machine_actions({ machine: autoDir(label) });
  const { status: app } = useUpdateStatus(false);
  const session = runtime.kind === "ssh" ? withAppUpdate(runtime.session, app) : null;
  const [open, setOpen] = useState(false);
  const agent = useAgentMachines().of(workspace);
  const icon = current?.state === "connecting" ? <Spinner className="size-3.5 border-accent-blue-border border-t-accent-blue-strong" />
    : caption ? <Unplug size={14} className="shrink-0" aria-hidden="true" />
      : runtime.kind === "ssh"
        ? <MachineIcon workspace={workspace} host={label} size="xs" fallback={<RemoteIcon size={14} className="shrink-0" />} />
        : <MachineIcon workspace={workspace} host={label} size="xs" fallback={<machines.LocalIcon size={14} className="shrink-0 text-subtext" aria-hidden="true" />} />;

  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Menu.Root open={open} onOpenChange={setOpen} modal={false}>
        <div className={inline ? "flex shrink-0" : "fixed bottom-0 start-0 z-30"}>
          <Menu.Portal container={portalContainer}>
            <Menu.Positioner side="top" align="start" sideOffset={6} collisionPadding={8} className="z-110">
              <Menu.Popup
                className="outline-none max-h-(--available-height) overflow-y-auto option-menu w-80 max-w-(--available-width) rounded-lg border border-border bg-background p-1.5 shadow-menu"
              >
                <MachineCardItem
                  agent={agent}
                  onOpen={() => {
                    setOpen(false);
                    showFleetDialog(workspace.dialogs, { kind: "machine", machine: agent.id });
                  }}
                />
                <MenuRunning agents={[agent]} onOpen={() => setOpen(false)} />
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
                    {session && canUpdate(session) && (
                      <Menu.Item
                        nativeButton
                        render={<MenuItem className={ITEM} />}
                        disabled={machines.updating.has(session.id)}
                        onClick={() => {
                          setOpen(false);
                          void machines.updateMachine(session);
                        }}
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
          <Tooltip interactive content={triggerName} className={inline ? "shrink-0" : "max-w-56"}>
            {inline ? (
              <Menu.Trigger render={<IconButton className="relative size-9 text-subtext" aria-label={triggerName} />}>
                {icon}
                {caption && <span aria-hidden="true" className="absolute end-0.5 top-0.5 size-1.5 rounded-full bg-accent-amber" />}
              </Menu.Trigger>
            ) : (
              <Menu.Trigger
                aria-label={triggerName}
                className={cn(
                  "flex min-w-0 items-center gap-1.5 rounded-none border px-2.5 py-1.5 text-start transition-[background,border-color] duration-120 ease-standard focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2",
                  current ? "border-accent-blue-border bg-accent-blue-subtle text-accent-blue-strong hover:border-accent-blue" : "border-border bg-background text-text hover:bg-surface",
                )}
              >
                {icon}
                <span className="flex min-w-0 flex-col">
                  <span dir="auto" className="truncate text-sm leading-tight">{label}</span>
                  {caption && <span className="truncate text-xs leading-tight">{caption}</span>}
                </span>
              </Menu.Trigger>
            )}
          </Tooltip>
        </div>
      </Menu.Root>
    </DirectionProvider>
  );
}

export function MachinesMenu() {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const machines = useMachines();
  const workspace = useWorkspace();
  const localEvents = machines.owner.events;
  const localLive = useSyncExternalStore(localEvents.onConnectionChange, localEvents.isConnected, localEvents.isConnected);
  const [open, setOpen] = useState(false);
  const [connectingHosts, setConnectingHosts] = useState<ReadonlySet<string>>(() => new Set());

  const allKeys = ["local", ...machines.hosts];
  const filtered = allKeys.some((key) => !machines.isMachineVisible(key));
  const localVisible = machines.isMachineVisible("local");
  const visibleRemotes = machines.hosts
    .filter((host) => machines.isMachineVisible(host) && !connectingHosts.has(host))
    .map((host) => machines.sessions.find((session) => session.host === host) ?? null);
  const states = visibleRemotes.map((session) => machineStatus(session).state);
  const signInCount = states.filter((state) => state === "needsSignIn").length;
  const setupCount = states.filter((state) => state === "needsSetup").length;
  const plural = new Intl.PluralRules(getLocale());
  const signInMessage = plural.select(signInCount) === "one" ? m.machines_need_sign_in_one : m.machines_need_sign_in_other;
  const setupMessage = plural.select(setupCount) === "one" ? m.machines_need_setup_one : m.machines_need_setup_other;
  const urgentStatus = localVisible && !localLive ? m.remote_machine_disconnected()
    : signInCount > 0 ? signInMessage({ count: fmtNumber(signInCount) })
      : states.includes("hostKeyChanged") ? m.remote_machine_host_key_changed()
        : null;
  const status = urgentStatus ?? (setupCount > 0 ? setupMessage({ count: fmtNumber(setupCount) })
    : visibleRemotes.some(canUpdate) ? m.remote_machine_update_available()
      : null);
  const triggerName = status ? m.machines_menu_status({ status }) : m.machines_popover_label();

  const openSetup = (shown: RemoteSessionInfo | null) => {
    setOpen(false);
    showRemoteHostDialog(workspace.dialogs, { shown });
  };

  const toggleMachine = async (key: string, session: RemoteSessionInfo | null, nextVisible: boolean) => {
    if (nextVisible && session?.status === "disconnected" && session.needsUser) openSetup(session);
    const needsConnect = nextVisible && key !== "local" && (!session || (session.status === "disconnected" && !session.needsUser));
    if (needsConnect) setConnectingHosts((prev) => new Set(prev).add(key));
    try {
      await machines.setMachineVisible(key, nextVisible);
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
  };

  const serverIcon = <Server size={14} className={ICON} aria-hidden="true" />;
  const localIcon = <machines.LocalIcon size={14} className={ICON} aria-hidden="true" />;
  const agents = useAgentMachines();
  const [localAgent] = agents.all;

  return (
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
      <Tooltip interactive content={triggerName} className="shrink-0">
        <Popover.Trigger
          render={<IconButton className="relative size-9 text-subtext" active={filtered} aria-label={triggerName} />}
        >
          <RemoteIcon size={17} className="text-subtext" />
          {status && <span aria-hidden="true" className={cn("absolute end-0.5 top-0.5 size-1.5 rounded-full", urgentStatus ? "bg-accent-amber" : "bg-accent-blue")} />}
        </Popover.Trigger>
      </Tooltip>
      <Popover.Portal container={portalContainer}>
        <Popover.Positioner side="top" align="end" sideOffset={6} collisionPadding={8} collisionAvoidance={{ fallbackAxisSide: "none" }} className="z-110">
          <Popover.Popup
            aria-label={m.machines_popover_label()}
            className="outline-none max-h-(--available-height) overflow-y-auto option-menu w-max min-w-[min(20rem,var(--available-width))] max-w-[min(24rem,var(--available-width))] rounded-lg border border-border bg-background p-1.5 shadow-menu"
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
              <MachineRow menu={{ host: null, session: null, machineWorkspace: machines.owner, onCloseParent: () => setOpen(false) }}>
                <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 py-1.5 ps-2 pe-1 select-none">
                  <input
                    type="checkbox"
                    checked={localVisible}
                    aria-label={m.machines_toggle_visibility({ machine: autoDir(machines.machineName("local")) })}
                    onChange={(event) => void toggleMachine("local", null, event.target.checked)}
                    className={CHECKBOX}
                  />
                  <MachineIcon workspace={machines.owner} host={machines.machineName("local")} size="xs" fallback={localIcon} />
                  <MachineRowName agent={localAgent} name={machines.machineName("local")} />
                  {!localLive && <MachineStatus status={machineStatus(null)} />}
                </label>
              </MachineRow>
              {machines.savedHosts.map((saved) => {
                const session = machines.sessions.find((entry) => entry.host === saved.host) ?? null;
                const machine = machines.machines.find((entry) => entry.id === session?.id) ?? null;
                const connecting = connectingHosts.has(saved.host);
                const name = machines.machineName(saved.host);
                const agent = agents.all.find((entry) => session && entry.id === session.id) ?? null;
                const machineState = machineStatus(session, connecting);
                const signInLabel = m.remote_sign_in_title({ host: autoDir(name) });
                const outdated = machineState.state === "connected" && canUpdate(session) ? session : null;
                const action = machineState.state === "needsSignIn" ? (
                  <Tooltip interactive content={signInLabel} className="shrink-0">
                    <IconButton
                      size="small"
                      className="shrink-0 text-mark-amber"
                      aria-label={signInLabel}
                      onClick={() => openSetup(session)}
                    >
                      <KeyRound size={14} aria-hidden="true" />
                    </IconButton>
                  </Tooltip>
                ) : outdated && <MachineUpdateButton session={outdated} name={name} />;
                return (
                  <MachineRow
                    key={saved.host}
                    action={action}
                    menu={{ host: saved.host, session, machineWorkspace: machine?.workspace ?? null, onCloseParent: () => setOpen(false) }}
                  >
                    <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 py-1.5 ps-2 pe-1 select-none">
                      <input
                        type="checkbox"
                        checked={machines.isMachineVisible(saved.host)}
                        disabled={connecting}
                        aria-label={m.machines_toggle_visibility({ machine: autoDir(name) })}
                        onChange={(event) => void toggleMachine(saved.host, session, event.target.checked)}
                        className={CHECKBOX}
                      />
                      {machine
                        ? <MachineIcon workspace={machine.workspace} host={name} size="xs" fallback={serverIcon} />
                        : serverIcon}
                      <MachineRowName agent={agent} name={name} />
                      {!outdated && <MachineStatus status={machineState} />}
                    </label>
                  </MachineRow>
                );
              })}
            </div>
            <MenuRunning agents={agents.all} onOpen={() => setOpen(false)} />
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
    </Popover.Root>
  );
}
