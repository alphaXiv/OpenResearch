import { createContext, useContext } from "react";
import type { RemoteSessionInfo } from "./api";
import type { Workspace } from "./workspace";

export interface MachineSelection {
  owner: Workspace;
  activeId: string;
  sessions: RemoteSessionInfo[];
  /** Saved remotes, connected or not. */
  hosts: string[];
  /** Why the saved remotes couldn't be read; `hosts` is then empty, not known to be. */
  hostsError: string | null;
  canSwitch: boolean;
  /** Every machine with a workspace in this window, this computer first; `session` is null for this computer. */
  machines: { id: string; workspace: Workspace; session: RemoteSessionInfo | null }[];
  selectLocal: () => void;
  /** Starts or resumes the host's session and shows its workspace, at `href` when given. */
  connect: (host: string, href?: string) => Promise<void>;
  /** Shows `href` on the machine, connecting to its host first when it was disconnected. */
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
