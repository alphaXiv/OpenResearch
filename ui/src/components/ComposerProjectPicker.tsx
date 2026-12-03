import { useContext, useRef, useState } from "react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { Menu } from "@base-ui/react/menu";
import { Popover } from "@base-ui/react/popover";
import { Check, ChevronDown, Import, MessageCircleDashed, Search, Server, Settings } from "lucide-react";
import type { Project, ProjectActivity, ProjectIcon } from "../api";
import { m } from "../paraglide/messages.js";
import { mutUpdateProject } from "../queries/projects";
import { useWorkspace, type Workspace } from "../workspace";
import { useMachines } from "../machineSelection";
import { ProjectIconButton, ProjectIconTile } from "./ProjectIcon";
import { MachineIcon } from "./RemoteIcon";
import { Button, IconButton, MENU_LABEL, MenuItem, Spinner, Tooltip, showAlert } from "./ui";

export interface MachineProjectGroup {
  id: string;
  key: string;
  label: string;
  workspace: Workspace | null;
  connected: boolean;
  projects: Project[];
  activity: ProjectActivity[];
}

function MachineGroupMark({ group }: { group: MachineProjectGroup }) {
  const { LocalIcon } = useMachines();
  const fallback = group.key === "local"
    ? <LocalIcon size={13} className="shrink-0 text-subtext" aria-hidden="true" />
    : <Server size={13} className="shrink-0 text-subtext" aria-hidden="true" />;
  return group.workspace
    ? <MachineIcon workspace={group.workspace} host={group.label} size="xs" fallback={fallback} />
    : fallback;
}

export function ComposerProjectPicker({
  projects,
  activity,
  projectId,
  projectName,
  draftProject,
  machineGroups,
  currentMachineId,
  onSelect,
  onSelectMachineProject,
  onNewProject,
  onSelectMachineForNewProject,
  onConnectMachine,
  onImport,
  onOpenSettings,
  onOpenMachineProjectSettings,
}: {
  projects: Project[];
  activity: ProjectActivity[];
  projectId: string;
  projectName: string;
  draftProject?: Project;
  machineGroups?: MachineProjectGroup[];
  currentMachineId?: string;
  onSelect: (id: string) => void;
  onSelectMachineProject?: (machineId: string, projectId: string) => void;
  onNewProject: () => void;
  onSelectMachineForNewProject?: (group: MachineProjectGroup) => void;
  onConnectMachine?: (host: string) => Promise<void>;
  onImport: () => void;
  onOpenSettings: (project: Project) => void;
  onOpenMachineProjectSettings?: (machineId: string, project: Project) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const searchRef = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [filter, setFilter] = useState("");
  const [connectingHost, setConnectingHost] = useState<string | null>(null);

  const multiMachine = (machineGroups?.length ?? 0) > 1;
  const activeMachineId = currentMachineId ?? "local";
  const currentGroup = multiMachine
    ? machineGroups!.find((group) => group.id === activeMachineId) ?? machineGroups![0]
    : null;

  const sortGroupProjects = (groupProjects: Project[], groupActivity: ProjectActivity[], isCurrentMachine: boolean) => {
    const lastActivity = new Map(groupActivity.map((row) => [row.projectId, row.lastActivityAt]));
    return groupProjects
      .filter((project) => !project.unnamed)
      .sort((a, b) =>
        Number(isCurrentMachine && b.id === projectId) - Number(isCurrentMachine && a.id === projectId)
        || Math.max(lastActivity.get(b.id) ?? 0, b.updatedAt) - Math.max(lastActivity.get(a.id) ?? 0, a.updatedAt));
  };

  const current = projects.find((project) => project.id === projectId);
  const unnamed = current?.unnamed ?? false;
  const query = filter.trim().toLowerCase();

  const groupedMatches = multiMachine
    ? machineGroups!.map((group) => {
        const isCurrent = group.id === activeMachineId;
        const sorted = group.connected ? sortGroupProjects(group.projects, group.activity, isCurrent) : [];
        const matched = query
          ? sorted.filter((project) => project.name.toLowerCase().includes(query) || group.label.toLowerCase().includes(query))
          : sorted;
        return { group, isCurrent, matched };
      })
    : null;

  const singleMatches = !multiMachine
    ? (() => {
        const recent = sortGroupProjects(projects, activity, true);
        return query ? recent.filter((project) => project.name.toLowerCase().includes(query)) : recent;
      })()
    : [];

  const firstMatch = multiMachine
    ? groupedMatches!.flatMap(({ group, matched }) => matched.map((project) => ({ groupId: group.id, projectId: project.id })))[0] ?? null
    : singleMatches[0]
      ? { groupId: activeMachineId, projectId: singleMatches[0].id }
      : null;

  const anyMatches = multiMachine
    ? groupedMatches!.some(({ group, matched }) => matched.length > 0 || (!group.connected && (!query || group.label.toLowerCase().includes(query))))
    : singleMatches.length > 0;

  const choose = (action: () => void) => {
    setOpen(false);
    action();
  };

  const selectProject = (groupId: string, nextProjectId: string) => {
    if (multiMachine && groupId !== activeMachineId && onSelectMachineProject) {
      onSelectMachineProject(groupId, nextProjectId);
    } else {
      onSelect(nextProjectId);
    }
  };

  const openProjectSettings = (groupId: string, project: Project) => {
    if (multiMachine && groupId !== activeMachineId && onOpenMachineProjectSettings) {
      onOpenMachineProjectSettings(groupId, project);
    } else {
      onOpenSettings(project);
    }
  };

  const connectGroup = async (host: string) => {
    if (!onConnectMachine || connectingHost) return;
    setConnectingHost(host);
    try {
      await onConnectMachine(host);
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setConnectingHost(null);
    }
  };

  const moveFocus = (event: React.KeyboardEvent<HTMLElement>) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const stops = Array.from(event.currentTarget.querySelectorAll<HTMLElement>("input, [data-nav]"));
    const step = event.key === "ArrowDown" ? 1 : -1;
    stops[(stops.indexOf(document.activeElement as HTMLElement) + step + stops.length) % stops.length]?.focus();
  };

  const renderProjectRow = (project: Project, groupId: string, isCurrentMachine: boolean) => {
    const selected = isCurrentMachine && project.id === projectId;
    return (
      <div key={`${groupId}:${project.id}`} className="group/row relative">
        <MenuItem
          data-nav
          size="compact"
          className="min-h-8 justify-start gap-2.5 pe-9 text-sm"
          aria-current={selected || undefined}
          onClick={() => choose(() => selectProject(groupId, project.id))}
        >
          <ProjectIconTile project={project} size="xs" />
          <span className="min-w-0 flex-1 truncate">{project.name}</span>
          {selected && <Check size={14} aria-hidden="true" className="shrink-0 text-subtext" />}
        </MenuItem>
        <Tooltip interactive content={m.sidebar_project_settings()} className="absolute end-1 top-1/2 -translate-y-1/2 rounded-sm opacity-0 group-hover/row:opacity-100 group-focus-within/row:opacity-100">
          <IconButton
            size="small"
            className="text-subtext"
            aria-label={`${m.sidebar_project_settings()} · ${project.name}`}
            onClick={() => choose(() => openProjectSettings(groupId, project))}
          >
            <Settings size={14} />
          </IconButton>
        </Tooltip>
      </div>
    );
  };

  return <div className="relative mb-2 flex w-fit max-w-full flex-wrap items-center gap-1.5">
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Popover.Root open={open} onOpenChange={(next) => { setOpen(next); setFilter(""); }}>
        <Popover.Trigger render={<Button className="max-w-full gap-2 font-normal" />}>
          {draftProject ? <span className="truncate">{m.projects_home_new_project()}</span> : <>
            {current && <ProjectIconTile project={current} size="xs" />}
            <span className="truncate">{projectName}</span>
            {currentGroup && currentGroup.key !== "local" && (
              <span className="inline-flex shrink-0 items-center gap-1 rounded bg-surface px-1.5 py-0.5 text-xs text-subtext">
                <MachineGroupMark group={currentGroup} />
                <span dir="auto" className="max-w-28 truncate">{currentGroup.label}</span>
              </span>
            )}
          </>}
          <ChevronDown size={12} className="shrink-0 text-subtext" />
        </Popover.Trigger>
        <Popover.Portal container={portalContainer}>
          <Popover.Positioner className="z-50" positionMethod="fixed" side="top" align="start" sideOffset={8} collisionPadding={16}>
            <Popover.Popup initialFocus={searchRef} onKeyDown={moveFocus} aria-label={m.projects_home_projects()}
              className="flex max-h-(--available-height) w-80 max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-lg border border-border bg-background shadow-dropdown outline-none">
              <div className="flex shrink-0 items-center gap-2 border-b border-border-variant px-3">
                <Search size={14} aria-hidden="true" className="shrink-0 text-muted" />
                <input
                  ref={searchRef}
                  type="text"
                  value={filter}
                  aria-label={m.project_picker_search()}
                  placeholder={m.project_picker_search()}
                  autoComplete="off"
                  spellCheck={false}
                  className="min-w-0 flex-1 border-0 bg-transparent px-0 py-2.5 text-sm outline-none placeholder:text-muted"
                  onChange={(event) => setFilter(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key !== "Enter" || event.nativeEvent.isComposing || event.keyCode === 229 || !firstMatch) return;
                    event.preventDefault();
                    choose(() => selectProject(firstMatch.groupId, firstMatch.projectId));
                  }}
                />
              </div>
              <div className="min-h-0 flex-1 overflow-y-auto p-1">
                {multiMachine ? (
                  <>
                    {groupedMatches!.map(({ group, isCurrent, matched }) => {
                      const showDisconnected = !group.connected && (!query || group.label.toLowerCase().includes(query));
                      if (matched.length === 0 && !showDisconnected) return null;
                      return (
                        <div key={group.key} className="mb-1 last:mb-0">
                          <div className="flex items-center gap-1.5 px-2 pt-1.5 pb-1 text-xs font-medium text-muted">
                            <MachineGroupMark group={group} />
                            <span dir="auto" className="min-w-0 flex-1 truncate">{group.label}</span>
                          </div>
                          {showDisconnected ? (
                            <div className="flex items-center justify-between gap-2 px-2 py-1 text-xs text-subtext">
                              <span>{m.remote_machine_disconnected()}</span>
                              {onConnectMachine && (
                                <Button
                                  type="button"
                                  size="small"
                                  variant="ghost"
                                  disabled={connectingHost === group.key}
                                  onClick={() => void connectGroup(group.key)}
                                >
                                  {connectingHost === group.key && <Spinner />}
                                  {m.settings_connect()}
                                </Button>
                              )}
                            </div>
                          ) : (
                            matched.map((project) => renderProjectRow(project, group.id, isCurrent))
                          )}
                        </div>
                      );
                    })}
                    {!anyMatches && <div role="status" className="px-2 py-3 text-sm text-muted">{m.project_picker_no_matches()}</div>}
                  </>
                ) : (
                  <>
                    {!query && <div className={MENU_LABEL}>{m.chat_recents()}</div>}
                    {singleMatches.map((project) => renderProjectRow(project, activeMachineId, true))}
                    {singleMatches.length === 0 && <div role="status" className="px-2 py-3 text-sm text-muted">{m.project_picker_no_matches()}</div>}
                  </>
                )}
              </div>
              <div className="shrink-0 border-t border-border-variant p-1">
                <MenuItem data-nav className="justify-start gap-2.5" onClick={() => choose(() => unnamed ? onSelect(projectId) : onNewProject())}>
                  <span className="flex size-5 shrink-0 items-center justify-center text-subtext"><MessageCircleDashed size={16} aria-hidden="true" /></span>
                  <span className="min-w-0 flex-1 truncate">{m.projects_home_new_project()}</span>
                  {unnamed && <Check size={14} aria-hidden="true" className="shrink-0 text-subtext" />}
                </MenuItem>
              </div>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
      {draftProject && multiMachine && currentGroup && onSelectMachineForNewProject && (
        <DraftMachinePicker
          portalContainer={portalContainer}
          groups={machineGroups!}
          current={currentGroup}
          onSelect={onSelectMachineForNewProject}
        />
      )}
    </DirectionProvider>
    {draftProject && <>
      <ProjectIdentity key={draftProject.id} project={draftProject} />
      <Tooltip content={m.new_project_import_hint()}>
        <Button variant="ghost" className="gap-1.5 font-normal text-subtext" onClick={onImport}><Import size={14} />{m.new_project_import()}</Button>
      </Tooltip>
    </>}
  </div>;
}

function DraftMachinePicker({
  portalContainer,
  groups,
  current,
  onSelect,
}: {
  portalContainer: HTMLElement | undefined;
  groups: MachineProjectGroup[];
  current: MachineProjectGroup;
  onSelect: (group: MachineProjectGroup) => void;
}) {
  return (
    <Menu.Root modal={false}>
      <Tooltip interactive content={m.project_picker_machine_label()}>
        <Menu.Trigger
          render={<Button className="max-w-48 gap-1.5 font-normal" aria-label={m.project_picker_machine_label()} />}
        >
          <MachineGroupMark group={current} />
          <span dir="auto" className="min-w-0 truncate">{current.label}</span>
          <ChevronDown size={12} className="shrink-0 text-subtext" />
        </Menu.Trigger>
      </Tooltip>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-50" side="top" align="start" sideOffset={8} collisionPadding={16}>
          <Menu.Popup className="outline-none max-h-(--available-height) overflow-y-auto option-menu w-64 max-w-(--available-width) rounded-lg border border-border bg-background p-1 shadow-dropdown">
            <div className={MENU_LABEL}>{m.project_picker_machine_label()}</div>
            {groups.map((group) => (
              <Menu.Item
                key={group.key}
                nativeButton
                render={<MenuItem size="compact" className="min-h-8 justify-start gap-2 text-sm data-highlighted:bg-surface" />}
                onClick={() => onSelect(group)}
              >
                <MachineGroupMark group={group} />
                <span dir="auto" className="min-w-0 flex-1 truncate">{group.label}</span>
                {!group.connected && <span className="shrink-0 text-xs text-muted">{m.remote_machine_disconnected()}</span>}
                {group.key === current.key && <Check size={14} aria-hidden="true" className="shrink-0 text-subtext" />}
              </Menu.Item>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

function ProjectIdentity({ project }: { project: Project }) {
  const workspace = useWorkspace();
  const saved = project.unnamed ? "" : project.name;
  const [name, setName] = useState(saved);

  const update = (changes: { name?: string; icon?: ProjectIcon | null }) =>
    mutUpdateProject.runAsHeadlessPromise(workspace, project.id, changes, {}).catch((error: unknown) => {
      setName(saved);
      showAlert(error instanceof Error ? error.message : String(error), "error");
    });
  const commitName = () => {
    const next = name.trim();
    if (next === saved) return;
    if (next) void update({ name: next });
    else setName(saved);
  };

  return (
    <div className="flex h-8 min-w-0 items-center gap-1.5 rounded-md border border-border bg-background ps-1.5 pe-2.5 focus-within:border-muted">
      <ProjectIconButton compact project={project} name={name} onChange={(icon) => void update({ icon })} />
      <input
        value={name}
        aria-label={m.new_project_name_placeholder()}
        placeholder={m.new_project_name_placeholder()}
        autoComplete="off"
        spellCheck={false}
        className="h-full w-52 min-w-0 rounded-none border-0 bg-transparent p-0 text-sm text-text shadow-none outline-none placeholder:text-muted"
        onChange={(event) => setName(event.target.value)}
        onBlur={commitName}
        onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }}
      />
    </div>
  );
}
