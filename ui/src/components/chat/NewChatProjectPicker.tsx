import type { Project, RuntimeInfo } from "@/api/api";
import type { ProjectActivity, RemoteSessionInfo } from "@/api/api.gen";
import { usable } from "@/components/layout/RemoteRuntime";
import { machineStatus } from "@/components/settings/MachineStatus";
import { showRemoteHostDialog } from "@/components/settings/RemoteHostDialog";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import { useMachines, type MachineSelection } from "@/hooks/useMachines";
import type { NewChat } from "@/hooks/useNewChat";
import { useWorkspace, type Workspace } from "@/hooks/useWorkspace";
import { mutCreateScratchProject } from "@/mutations/projects";
import { errorText } from "@/utils/errorText";
import { showAlert } from "@/utils/showAlert";
import { taskLocation } from "@/utils/workspaceState";
import { ComposerProjectPicker, type MachineProjectGroup } from "./ComposerProjectPicker";

const EMPTY_PROJECTS: Project[] = [];

const showError = (error: unknown) => showAlert(errorText(error), "error");

const projectSettingsLocation = (projectId: string) => `/projects/${encodeURIComponent(projectId)}/settings/project`;

export function NewChatProjectPicker({
  runtime, projects, activity, chat: { projectId }, composer: { draft, newProject, setNewProject }, newChat, projectName, machines, onImport,
}: {
  runtime: RuntimeInfo;
  projects: Project[];
  activity: ProjectActivity[];
  chat: Chat;
  composer: Composer;
  newChat: NewChat;
  projectName: string;
  machines: (MachineSelection["machines"][number] & { projects?: Project[]; activity?: ProjectActivity[] })[];
  onImport: (draft: string) => void;
}) {
  const workspace = useWorkspace();
  const machineSelection = useMachines();
  const showOn = (machine: string, href: string) => {
    machineSelection.open(machine, href).catch(showError);
  };
  const createProjectOn = (machineId: string, target: Workspace) => {
    void mutCreateScratchProject.runAsHeadlessPromise(target, {}).then((created) => {
      target.requests.newChat.send({ projectId: created.id, newProject: true });
      showOn(machineId, taskLocation(created.id, null));
    }).catch(showError);
  };
  const currentMachineId = runtime.kind === "ssh" ? runtime.session.id : "local";
  const machineGroup = (host: string | null, session: RemoteSessionInfo | null): MachineProjectGroup => {
    const key = host ?? "local";
    const id = session?.id ?? (host === null ? key : `host:${host}`);
    const machine = machines.find((machine) => machine.id === id);
    return {
      id,
      key,
      label: machineSelection.machineName(key),
      workspace: machine?.workspace ?? null,
      session,
      connected: (host === null || (session !== null && usable(session.status))) && machine !== undefined,
      projects: machine?.projects ?? EMPTY_PROJECTS,
      activity: machine?.activity ?? [],
    };
  };
  const machineGroups = machines.length > 0 ? [
    machineGroup(null, null),
    ...machineSelection.savedHosts.map((saved) =>
      machineGroup(saved.host, machineSelection.sessions.find((entry) => entry.host === saved.host) ?? null)),
  ] : undefined;
  return (
    <ComposerProjectPicker
      projects={projects}
      activity={activity}
      projectId={projectId}
      projectName={projectName}
      draftName={newProject ?? undefined}
      onDraftNameChange={setNewProject}
      machineGroups={machineGroups}
      currentMachineId={currentMachineId}
      onNewProject={newChat.startNewProject}
      onImport={() => onImport(draft)}
      onOpenSettings={(project) => showOn(currentMachineId, projectSettingsLocation(project.id))}
      onOpenMachineProjectSettings={(machineId, project) => showOn(machineId, projectSettingsLocation(project.id))}
      onSelect={newChat.startChatIn}
      onSelectMachineProject={(machineId, id) => {
        machines.find((machine) => machine.id === machineId)?.workspace.requests.newChat.send({ projectId: id, newProject: false });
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
          createProjectOn(group.id, group.workspace);
        } else {
          showRemoteHostDialog(workspace.dialogs, {
            shown: group.session,
            initialHost: group.key,
            onConnected: (session, remoteWorkspace) => createProjectOn(session.id, remoteWorkspace),
          });
        }
      }}
    />
  );
}
