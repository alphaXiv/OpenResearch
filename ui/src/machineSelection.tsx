import { createContext, useContext } from "react";
import type { RemoteSessionInfo } from "./api";
import type { Workspace } from "./workspace";

export interface MachineSelection {
  owner: Workspace;
  activeId: string;
  sessions: RemoteSessionInfo[];
  hosts: string[];
  hostsError: string | null;
  canSwitch: boolean;
  machines: { id: string; workspace: Workspace; session: RemoteSessionInfo | null }[];
  selectLocal: () => void;
  connect: (host: string, href?: string) => Promise<void>;
  open: (id: string, href: string) => Promise<void>;
}

export const MachineSelectionContext = createContext<MachineSelection | null>(
  null,
);
export function useMachines() {
  const machines = useContext(MachineSelectionContext);
  if (!machines) throw new Error("Machine switcher is unavailable");
  return machines;
}
