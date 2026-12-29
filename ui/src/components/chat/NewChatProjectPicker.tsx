import type { UseQueryResult } from "@tanstack/react-query";
import type { Project, RuntimeInfo } from "@/api/api";
import type { ProjectActivity, RemoteSessionInfo } from "@/api/api.gen";
import { usable } from "@/components/layout/RemoteRuntime";
import { machineStatus } from "@/components/settings/MachineStatus";
import { showRemoteHostDialog } from "@/components/settings/RemoteHostDialog";
import { useMachines, type MachineSelection } from "@/hooks/useMachines";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutCreateScratchProject } from "@/mutations/projects";
import { showAlert } from "@/utils/showAlert";
import { taskLocation } from "@/utils/workspaceState";
import { ComposerProjectPicker, type MachineProjectGroup } from "./ComposerProjectPicker";

const EMPTY_PROJECTS: Project[] = [];

const projectSettingsLocation = (projectId: string) => `/projects/${encodeURIComponent(projectId)}/settings/project`;

export function NewChatProjectPicker({
  runtime, projects, activity, projectId, projectName, draftName, pickerMachines, pickerProjects, pickerActivity,
  onDraftNameChange, onNewProject, onImport, onSelect,
}: {
  runtime: RuntimeInfo;
  projects: Project[];
  activity: ProjectActivity[];
  projectId: string;
  projectName: string;
  draftName: string | undefined;
  pickerMachines: MachineSelection["machines"];
  pickerProjects: UseQueryResult<Project[]>[];
  pickerActivity: UseQueryResult<ProjectActivity[]>[];
  onDraftNameChange: (name: string | null) => void;
  onNewProject: () => void;
  onImport: () => void;
  onSelect: (projectId: string) => void;
}) {
  const workspace = useWorkspace();
  const machineSelection = useMachines();
  const showOn = (machine: string, href: string) => {
    machineSelection.open(machine, href).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
  };
  const currentMachineId = runtime.kind === "ssh" ? runtime.session.id : "local";
  const pickerGroup = (host: string | null, session: RemoteSessionInfo | null): MachineProjectGroup => {
    const key = host ?? "local";
    const id = session?.id ?? (host === null ? key : `host:${host}`);
    const index = pickerMachines.findIndex((machine) => machine.id === id);
    return {
      id,
      key,
      label: machineSelection.machineName(key),
      workspace: pickerMachines[index]?.workspace ?? null,
      session,
      connected: (host === null || (session !== null && usable(session.status))) && index >= 0,
      projects: pickerProjects[index]?.data ?? EMPTY_PROJECTS,
      activity: pickerActivity[index]?.data ?? [],
    };
  };
  const machineGroups = pickerMachines.length > 0 ? [
    pickerGroup(null, null),
    ...machineSelection.savedHosts.map((saved) =>
      pickerGroup(saved.host, machineSelection.sessions.find((entry) => entry.host === saved.host) ?? null)),
  ] : undefined;
  return (
    <ComposerProjectPicker
      projects={projects}
      activity={activity}
      projectId={projectId}
      projectName={projectName}
      draftName={draftName}
      onDraftNameChange={onDraftNameChange}
      machineGroups={machineGroups}
      currentMachineId={currentMachineId}
      onNewProject={onNewProject}
      onImport={onImport}
      onOpenSettings={(project) => showOn(currentMachineId, projectSettingsLocation(project.id))}
      onOpenMachineProjectSettings={(machineId, project) => showOn(machineId, projectSettingsLocation(project.id))}
      onSelect={onSelect}
      onSelectMachineProject={(machineId, id) => {
        pickerMachines.find((machine) => machine.id === machineId)?.workspace.requests.newChat.send({ projectId: id, newProject: false });
        showOn(machineId, taskLocation(id, null));
      }}
      onConnectMachine={async (host) => {
        const session = machineSelection.sessions.find((entry) => entry.host === host) ?? null;
        const shown = machineStatus(session).action ? session : await machineSelection.connectBackground(host);
        if (machineStatus(shown).action) showRemoteHostDialog(workspace.dialogs, { shown });
      }}
      onSelectMachineForNewProject={(group) => {
        if (group.id === currentMachineId) return;
        if (group.connected && group.workspace) {
          const target = group.workspace;
          void mutCreateScratchProject.runAsHeadlessPromise(target, {}).then((created) => {
            target.requests.newChat.send({ projectId: created.id, newProject: true });
            showOn(group.id, taskLocation(created.id, null));
          }).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
        } else {
          showRemoteHostDialog(workspace.dialogs, {
            shown: group.session,
            initialHost: group.key,
            onConnected: (session, remoteWorkspace) => {
              void mutCreateScratchProject.runAsHeadlessPromise(remoteWorkspace, {}).then((created) => {
                remoteWorkspace.requests.newChat.send({ projectId: created.id, newProject: true });
                showOn(session.id, taskLocation(created.id, null));
              }).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
            },
          });
        }
      }}
    />
  );
}
