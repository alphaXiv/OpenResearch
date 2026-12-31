import { ChevronRight, Server } from "lucide-react";
import { useState } from "react";
import { autoDir } from "@/utils/i18n";
import { useMachines } from "@/hooks/useMachines";
import { m } from "@/paraglide/messages.js";
import { usable } from "@/components/layout/RemoteRuntime";
import type { SidebarRow } from "@/utils/sidebarLayout";
import { useWorkspace } from "@/hooks/useWorkspace";
import { machineStatus } from "@/components/settings/MachineStatus";
import { showRemoteHostDialog } from "@/components/settings/RemoteHostDialog";
import { MachineIcon } from "@/components/settings/RemoteIcon";
import { Button, Tooltip } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { canUpdate, MachineOverflowMenu, MachineUpdateButton } from "@/components/layout/WorkspaceConnection";

export function SidebarHostRow({ row, toggle }: { row: Extract<SidebarRow, { kind: "host" }>; toggle?: () => void }) {
  const machines = useMachines();
  const { dialogs } = useWorkspace();
  const [connecting, setConnecting] = useState(false);
  const { host } = row;
  const name = machines.machineName(host ?? "local");
  const { state, label: status, action } = machineStatus(row.session);
  const reachable = host === null || (row.session !== null && usable(row.session.status));
  const reconnect = async () => {
    if (host === null) return;
    setConnecting(true);
    try {
      const shown = await machines.connectBackground(host);
      if (machineStatus(shown).action) showRemoteHostDialog(dialogs, { shown });
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setConnecting(false);
    }
  };
  const fallback = host === null
    ? <machines.LocalIcon size={14} className="shrink-0" aria-hidden="true" />
    : <Server size={14} className="shrink-0" aria-hidden="true" />;
  const label = <>
    {row.workspace ? <MachineIcon workspace={row.workspace} host={name} fallback={fallback} /> : fallback}
    <Tooltip interactive content={name} className="min-w-0 text-text"><span dir="auto" className="truncate">{name}</span></Tooltip>
  </>;
  const actionLabel = action ?? m.remote_reconnect();
  const canAct = action !== null || state === "disconnected";
  const act = () => {
    if (action) showRemoteHostDialog(dialogs, { shown: row.session });
    else if (!connecting) void reconnect();
  };
  return (
    <div className="group/host flex h-full min-w-0 items-center gap-2 rounded-md px-2.25 text-sm text-subtext">
      {reachable ? <>
        {toggle ? (
          <button data-sidebar-keyboard-row aria-expanded={!row.collapsed} onClick={toggle}
            className="flex h-full min-w-0 flex-1 items-center gap-2 rounded-md text-start font-medium hover:bg-hover-muted">
            {label}
            <ChevronRight size={14} aria-hidden="true" className={row.collapsed ? "shrink-0" : "shrink-0 rotate-90"} />
          </button>
        ) : <span className="flex min-w-0 flex-1 items-center gap-2 font-medium">{label}</span>}
        {row.session && canUpdate(row.session) && <MachineUpdateButton session={row.session} name={name} keyboardRow={!toggle} />}
        <MachineOverflowMenu host={host} session={row.session} machineWorkspace={row.workspace}
          className="opacity-0 group-hover/host:opacity-100 group-focus-within/host:opacity-100 has-data-popup-open:opacity-100" />
      </> : <>
        <span className="flex min-w-21 flex-1 items-center gap-2">{label}</span>
        <span className="truncate text-xs" role="status" data-sidebar-keyboard-row={canAct ? undefined : ""}
          tabIndex={canAct ? undefined : -1}>
          {connecting ? m.remote_machine_connecting() : status}
        </span>
        {canAct && (
          <Button data-sidebar-keyboard-row size="small" className="shrink-0" aria-disabled={connecting}
            aria-label={`${actionLabel} ${autoDir(name)}`}
            onClick={act}>
            {actionLabel}
          </Button>
        )}
      </>}
    </div>
  );
}
