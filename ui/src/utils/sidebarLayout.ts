import type { ChatSession, Project } from "@/api/api";
import type { RemoteSessionInfo, RemoteSessionStatus } from "@/api/api.gen";
import type { ShownRun } from "@/api/runMonitorTypes";
import type { Workspace } from "@/hooks/useWorkspace";

export type RailSection = "inbox" | "working" | "done";

export interface SidebarMachine {
  id: string;
  workspace: Workspace;
  host: string | null;
  status: RemoteSessionStatus | null;
  projects: Project[];
  runsBySession: Map<string, ShownRun[]>;
  error: string | null;
  retry: () => void;
}

export type InboxChat = { machine: SidebarMachine | null; project: Project; session: ChatSession };

export type SidebarRow =
  | { kind: "project"; machine?: SidebarMachine | null; project: Project; collapsed: boolean; busy: boolean }
  | { kind: "chat"; machine?: SidebarMachine | null; project: Project; session: ChatSession }
  | { kind: "section"; section: RailSection; collapsed: boolean; count: number }
  | { kind: "inbox"; section: "inbox" | "working"; machine: SidebarMachine | null; project: Project; session: ChatSession; swarm?: boolean }
  | { kind: "done"; machine: SidebarMachine | null; project: Project; session: ChatSession }
  | { kind: "machine"; machine: SidebarMachine; error: string }
  | { kind: "host"; host: string | null; workspace: Workspace | null; session: RemoteSessionInfo | null; collapsed: boolean }
  | { kind: "spacer"; height: number }
  | { kind: "more"; machine?: SidebarMachine | null; project: Project }
  | { kind: "status"; machine?: SidebarMachine | null; project: Project; pending: boolean; error: boolean; retry: () => void; empty?: string };

export const UNNAMED_GROUP = "unnamed";
export const sidebarGroup = (project: Project) => project.unnamed ? UNNAMED_GROUP : project.id;

export const machinePrefix = (machine: SidebarMachine | null | undefined) => (machine ? `${machine.id}\0` : "");
export const groupKey = (machine: SidebarMachine | null, project: Project) => `${machinePrefix(machine)}${sidebarGroup(project)}`;
export const pinKey = (machine: SidebarMachine | null, project: Project) => `${machinePrefix(machine)}${project.id}`;

export const sidebarRowKey = (row: SidebarRow) => row.kind === "chat" ? `${machinePrefix(row.machine)}${row.session.id}`
  : row.kind === "inbox" || row.kind === "done" ? `${machinePrefix(row.machine)}${row.session.id}`
  : row.kind === "machine" ? `machine:${row.machine.id}`
  : row.kind === "host" ? `host:${row.host ?? "local"}`
  : row.kind === "section" ? `section:${row.section}` : row.kind === "spacer" ? row.kind
  : row.kind === "status" ? `status:${machinePrefix(row.machine)}${row.project.id}:${row.empty ?? ""}`
  : `${row.kind}:${machinePrefix(row.machine)}${sidebarGroup(row.project)}`;

export const DONE_PREVIEW_HEIGHT = 32 * 5.5;

export const sidebarRowHeight = (row: SidebarRow) =>
  row.kind === "spacer" ? row.height : row.kind === "project" ? 36 : row.kind === "inbox" ? (row.swarm ? 70 : 50)
    : row.kind === "section" || row.kind === "done" ? 32 : 34;

export function fitSidebarRows(rows: SidebarRow[], height: number, activeId: string | null): SidebarRow[] {
  const selected = rows.find((row): row is Extract<SidebarRow, { kind: "chat" }> => row.kind === "chat" && row.session.id === activeId);
  const header = selected && rows.find((row) => row.kind === "project" && sidebarGroup(row.project) === sidebarGroup(selected.project));
  const fit = (candidates: SidebarRow[], available: number) => {
    const result: SidebarRow[] = [];
    let used = 0;
    for (const row of candidates) {
      if (used + sidebarRowHeight(row) > available) break;
      result.push(row);
      used += sidebarRowHeight(row);
    }
    const last = result.at(-1);
    if (last?.kind === "project" && !last.collapsed) result.pop();
    return result;
  };
  const visible = fit(rows, height);
  if (!selected || visible.includes(selected)) return visible;
  if (!header) return height < 34 ? visible : [...fit(rows.filter((row) => row !== selected), height - 34), selected];
  if (height < 70) return visible;
  return [
    ...fit(rows.filter((row) => !("project" in row) || sidebarGroup(row.project) !== sidebarGroup(selected.project)), height - 70),
    header,
    selected,
  ];
}
