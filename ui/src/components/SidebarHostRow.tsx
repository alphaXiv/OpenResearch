import { ChevronRight, Server } from "lucide-react";
import { useState } from "react";
import { autoDir } from "../i18n";
import { useMachines } from "../machineSelection";
import { m } from "../paraglide/messages.js";
import { usable } from "../RemoteRuntime";
import type { SidebarRow } from "../sidebarLayout";
import { useWorkspace } from "../workspace";
import { sessionNeedsSetup, showRemoteHostDialog } from "./RemoteHostDialog";
import { MachineIcon } from "./RemoteIcon";
import { Button, showAlert, Tooltip } from "./ui";
import { remoteConnection } from "./WorkspaceConnection";

export function SidebarHostRow({ row, toggle }: { row: Extract<SidebarRow, { kind: "host" }>; toggle: () => void }) {
  const machines = useMachines();
  const { dialogs } = useWorkspace();
  const [connecting, setConnecting] = useState(false);
  const name = machines.machineName(row.host);
  const needsSetup = sessionNeedsSetup(row.session);
  const connection = remoteConnection(row.session?.status ?? "disconnected");
  const reachable = row.session !== null && usable(row.session.status);
  const setup = () => showRemoteHostDialog(dialogs, { initialHost: row.host });
  const reconnect = async () => {
    setConnecting(true);
    try {
      if (sessionNeedsSetup(await machines.connectBackground(row.host))) setup();
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setConnecting(false);
    }
  };
  const fallback = <Server size={14} className="shrink-0" aria-hidden="true" />;
  const label = <>
    {row.workspace ? <MachineIcon workspace={row.workspace} host={name} fallback={fallback} /> : fallback}
    <Tooltip interactive content={name} className="min-w-0 text-text"><span dir="auto" className="truncate">{name}</span></Tooltip>
  </>;
  const actionLabel = needsSetup ? m.remote_setup_action() : m.remote_reconnect();
  const canAct = needsSetup || connection.state === "disconnected";
  return (
    <div className="flex h-full min-w-0 items-center gap-2 rounded-md px-2.25 text-sm text-subtext">
      {reachable ? (
        <button data-sidebar-keyboard-row aria-expanded={!row.collapsed} onClick={toggle}
          className="flex h-full min-w-0 flex-1 items-center gap-2 rounded-md text-start font-medium hover:bg-hover-muted">
          {label}
          <ChevronRight size={14} aria-hidden="true" className={row.collapsed ? "shrink-0" : "shrink-0 rotate-90"} />
        </button>
      ) : <>
        <span className="flex min-w-0 flex-1 items-center gap-2">{label}</span>
        <span className="truncate text-xs" role="status" data-sidebar-keyboard-row={canAct ? undefined : ""}
          tabIndex={canAct ? undefined : -1}>
          {connecting ? m.remote_machine_connecting() : needsSetup ? m.remote_machine_needs_setup() : connection.label}
        </span>
        {canAct && (
          <Button data-sidebar-keyboard-row size="small" className="shrink-0" aria-disabled={connecting}
            aria-label={`${actionLabel} ${autoDir(name)}`}
            onClick={needsSetup ? setup : () => { if (!connecting) void reconnect(); }}>
            {actionLabel}
          </Button>
        )}
      </>}
    </div>
  );
}
