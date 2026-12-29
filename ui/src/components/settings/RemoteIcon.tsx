import type { ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useMutate } from "@clo/react-mutation";
import { Monitor } from "lucide-react";
import { useMachines } from "@/hooks/useMachines";
import { m } from "@/paraglide/messages.js";
import { mutUpdateUiState } from "@/mutations/settings";
import type { Workspace } from "@/hooks/useWorkspace";
import { AgentIconTile, IconPicker, IconPickerButton, type TILE_SIZES } from "./AgentIcon";
import { initialsMark } from "@/components/projects/ProjectIcon";
import { usable } from "@/components/layout/RemoteRuntime";

const MACHINE_TABS = ["icons", "emoji", "image"] as const;

export function RemoteIcon({ size = 16, className }: { size?: number; className?: string }) {
  return <Monitor size={size} className={className} aria-hidden="true" />;
}

export function useMachineUiState(workspace: Workspace) {
  const session = useMachines().machines.find((machine) => machine.workspace === workspace)?.session;
  return useQuery({ ...workspace.queries.getUiStateQuery(), enabled: !session || usable(session.status) }).data;
}

export function MachineIcon({ workspace, host, size = "xs", fallback }: {
  workspace: Workspace;
  host: string;
  size?: keyof typeof TILE_SIZES;
  fallback: ReactNode;
}) {
  const icon = useMachineUiState(workspace)?.machineIcon;
  return icon ? <AgentIconTile icon={icon} brand={initialsMark(host)} size={size} fill /> : fallback;
}

export function MachineIconButton({ workspace, host, size, fallback }: {
  workspace: Workspace;
  size: keyof typeof TILE_SIZES;
  host: string;
  fallback: ReactNode;
}) {
  const uiState = useQuery({ ...workspace.queries.getUiStateQuery(), refetchOnMount: "always" }).data;
  const save = useMutate(mutUpdateUiState);
  const tile = <MachineIcon workspace={workspace} host={host} size={size} fallback={fallback} />;
  return (
    <IconPickerButton tile={tile} compact={size !== "lg"} disabled={!uiState}>
      <IconPicker
        value={uiState?.machineIcon ?? undefined}
        brand={initialsMark(host)}
        brandLabel={m.icon_project_initials()}
        tabs={MACHINE_TABS}
        onChange={(icon) => { if (!("file" in icon)) save.run(workspace, { machineIcon: icon }); }}
        onReset={() => save.run(workspace, { machineIcon: null })}
      />
    </IconPickerButton>
  );
}
