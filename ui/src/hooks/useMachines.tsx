import { createContext, useContext } from "react";
import type { RegisteredRouter } from "@tanstack/react-router";
import type { LucideIcon } from "lucide-react";
import type { SshHost } from "@/api/api";
import type { RemoteSessionInfo } from "@/api/api.gen";
import type { SettingsSection } from "@/utils/workspaceState";
import type { Workspace } from "./useWorkspace";

export interface MachineSelection {
  owner: Workspace;
  openRoute: { machine: string; pathname: string };
  sessions: RemoteSessionInfo[];
  savedHosts: SshHost[];
  hosts: string[];
  machineName: (key: string) => string;
  LocalIcon: LucideIcon;
  hostsError: string | null;
  oneMachine: boolean;
  machines: { id: string; workspace: Workspace; router: RegisteredRouter; session: RemoteSessionInfo | null }[];
  hiddenMachines: ReadonlySet<string>;
  isMachineVisible: (key: string) => boolean;
  setMachineVisible: (key: string, visible: boolean) => Promise<void>;
  showAllMachines: () => void;
  settingsMachine: string | null;
  setSettingsMachine: (host: string | null) => Promise<boolean>;
  openMachineSettings: (host: string | null, section?: SettingsSection) => Promise<void>;
  connectBackground: (host: string, href?: string) => Promise<RemoteSessionInfo>;
  open: (id: string, href: string, replace?: boolean) => Promise<void>;
  updating: ReadonlySet<string>;
  updateMachine: (session: RemoteSessionInfo) => Promise<void>;
}

export const MachineSelectionContext = createContext<MachineSelection | null>(
  null,
);
export function useMachines() {
  const machines = useContext(MachineSelectionContext);
  if (!machines) throw new Error("Machines are unavailable");
  return machines;
}
