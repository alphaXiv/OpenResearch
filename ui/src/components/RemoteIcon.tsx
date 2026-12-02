import type { ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useMutate } from "@clo/react-mutation";
import { Monitor } from "lucide-react";
import type { RemoteSessionInfo } from "../api";
import { autoDir } from "../i18n";
import { useMachines } from "../machineSelection";
import { m } from "../paraglide/messages.js";
import { mutUpdateRemote, mutUpdateUiState } from "../queries/settings";
import type { Workspace } from "../workspace";
import { AgentIconTile, IconPicker, IconPickerButton, type TILE_SIZES } from "./AgentIcon";
import { initialsMark } from "./ProjectIcon";
import { Button } from "./ui";
import { usable } from "../RemoteRuntime";

const MACHINE_TABS = ["icons", "emoji", "image"] as const;

export function RemoteIcon({ size = 16, className }: { size?: number; className?: string }) {
  return <Monitor size={size} className={className} aria-hidden="true" />;
}

/** A machine's settings, read only while it can answer; the last read stays while it can't. */
export function useMachineUiState(workspace: Workspace) {
  const session = useMachines().machines.find((machine) => machine.workspace === workspace)?.session;
  return useQuery({ ...workspace.queries.getUiStateQuery(), enabled: !session || usable(session.status) }).data;
}

/** The icon the user gave the machine, kept in its own settings; `fallback` until it has one. */
export function MachineIcon({ workspace, host, size = "xs", fallback }: {
  workspace: Workspace;
  host: string;
  size?: keyof typeof TILE_SIZES;
  fallback: ReactNode;
}) {
  const icon = useMachineUiState(workspace)?.machineIcon;
  return icon ? <AgentIconTile icon={icon} brand={initialsMark(host)} size={size} fill /> : fallback;
}

/** The machine's icon, opening a picker that saves to the machine; one too old to keep an icon offers its update instead. */
export function MachineIconButton({ workspace, owner, session, size, fallback }: {
  workspace: Workspace;
  size: keyof typeof TILE_SIZES;
  /** This computer's workspace, which installs updates on remotes. */
  owner: Workspace;
  session: RemoteSessionInfo;
  fallback: ReactNode;
}) {
  // Read afresh: the host may have been updated to one that keeps an icon since this was cached.
  const uiState = useQuery({ ...workspace.queries.getUiStateQuery(), refetchOnMount: "always" }).data;
  const save = useMutate(mutUpdateUiState);
  const update = useMutate(mutUpdateRemote);
  const { host } = session;
  const tile = <MachineIcon workspace={workspace} host={host} size={size} fallback={fallback} />;
  return (
    <IconPickerButton tile={tile} compact disabled={!uiState}>
      {uiState && "machineIcon" in uiState ? (
        <IconPicker
          value={uiState.machineIcon ?? undefined}
          brand={initialsMark(host)}
          brandLabel={m.icon_project_initials()}
          tabs={MACHINE_TABS}
          // Without the repo tab, no pick names a project file.
          onChange={(icon) => { if (!("file" in icon)) save.run(workspace, { machineIcon: icon }); }}
          onReset={() => save.run(workspace, { machineIcon: null })}
        />
      ) : (
        <div className="grid gap-3 text-sm text-subtext">
          <p className="m-0">{m.remote_icon_needs_update({ host: autoDir(host) })}</p>
          {session.updateAvailable && (
            <Button size="small" variant="primary" className="justify-self-start" disabled={update.isMutating} onClick={() => update.run(owner, session.id)}>
              {m.remote_update()}
            </Button>
          )}
        </div>
      )}
    </IconPickerButton>
  );
}
