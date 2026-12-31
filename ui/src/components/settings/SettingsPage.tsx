import { useMachines } from "@/hooks/useMachines";
import { Fragment, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace, WorkspaceContext, type Workspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";
import { createDialogs } from "@/components/ui/dialogs";
import { SkillsTab } from "./SkillsTab";
import { ProjectIconTile } from "@/components/projects/ProjectIcon";
import { useQuery } from "@tanstack/react-query";
import { navigateKeyboardRow } from "@/utils/keyboardNavigation";
import { ArrowLeft, Check, ChevronDown, Plug, Plus, Server } from "lucide-react";
import type { Project } from "@/api/api";
import { RuntimeContext, usable, useRuntime } from "@/components/layout/RemoteRuntime";
import { MachineIcon } from "./RemoteIcon";
import { machineStatus, MachineStatus } from "./MachineStatus";
import { showRemoteHostDialog } from "./RemoteHostDialog";
import { m } from "@/paraglide/messages.js";
import { autoDir } from "@/utils/i18n";
import { getLocale } from "@/paraglide/runtime.js";
import { Menu } from "@base-ui/react/menu";
import { Button, MENU_POPUP, MENU_SEPARATOR, MenuItem, Spinner } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { errorText } from "@/utils/errorText";
import { SettingsCard } from "./SettingsCard";
import { SettingsSection } from "./SettingsSection";
import { AgentsTab } from "./AgentsTab";
import { CompactionSettingsSection } from "./CompactionSettingsSection";
import { OpenResearchSection } from "./CloudSections";
import { ComputeTab } from "./ComputeTab";
import { EnvVarsSection } from "./EnvVarsSection";
import { AppearanceTab } from "./AppearanceTab";
import { UpdatesTab } from "./UpdatesTab";
import { TelemetryTab } from "./TelemetryTab";
import { GithubSettings, OverleafCard } from "./GitTab";
import { StorageTab } from "./StorageTab";
import { InstanceHistory } from "./ComputeActivity";
import { ProjectSettings } from "./ProjectSettings";

export type SettingsTab = import("@/utils/workspaceState").SettingsSection;
type Tab = SettingsTab;

const SETTINGS_TABS: { id: Tab; label: () => string; activeTabs: Tab[]; scope: "app" | "machine" }[] = [
  { id: "general", label: m.settings_page_general, activeTabs: ["general", "settings", "storage"], scope: "app" },
  { id: "appearance", label: m.settings_appearance_heading, activeTabs: ["appearance"], scope: "app" },
  { id: "agents", label: m.settings_page_harnesses, activeTabs: ["agents"], scope: "machine" },
  { id: "compute", label: m.settings_page_compute, activeTabs: ["compute", "openresearch", "instances"], scope: "machine" },
  { id: "integrations", label: m.settings_page_integrations, activeTabs: ["integrations"], scope: "machine" },
  { id: "environment", label: m.settings_page_environment, activeTabs: ["environment"], scope: "machine" },
];

export function SettingsHeader({ active, onSelect, onPreload, leading }: { active: Tab; onSelect: (tab: Tab) => void; onPreload?: (tab: Tab) => void; leading: ReactNode }) {
  return (
    <header className="mx-auto flex w-full max-w-readable shrink-0 flex-col gap-2 px-8 pt-8">
      <div className="flex items-center gap-2">
        {leading}
        <h1 tabIndex={-1} className="m-0 text-3xl font-semibold text-text">{m.settings_page_settings()}</h1>
      </div>
      <div
        role="tablist"
        aria-label={m.settings_page_settings()}
        className="flex items-center gap-1 overflow-x-auto border-b border-border py-1 [scrollbar-width:none]"
        onKeyDown={navigateKeyboardRow}
      >
        {SETTINGS_TABS.map((item, index) => {
          const selected = item.activeTabs.includes(active);
          const startsMachineGroup = index > 0 && item.scope === "machine" && SETTINGS_TABS[index - 1].scope === "app";
          return (
            <div key={item.id} className="contents">
              {startsMachineGroup && <span aria-hidden="true" className="mx-1 h-4 w-px shrink-0 bg-border-variant" />}
              <button
                type="button"
                role="tab"
                aria-selected={selected}
                tabIndex={selected ? 0 : -1}
                data-keyboard-horizontal-item
                className={cn("relative inline-flex h-9 shrink-0 items-center whitespace-nowrap rounded-md px-3 text-sm hover:text-text focus-visible:outline-2 focus-visible:outline-focus focus-visible:-outline-offset-2", selected ? "font-medium text-text after:absolute after:inset-x-3 after:-bottom-1.25 after:h-0.5 after:bg-text" : "text-subtext")}
                onMouseEnter={() => onPreload?.(item.id)}
                onFocus={() => onPreload?.(item.id)}
                onClick={() => onSelect(item.id)}
              >
                {item.label()}
              </button>
            </div>
          );
        })}
      </div>
    </header>
  );
}

function ScopedSettingsWorkspace({ workspace: target, children }: { workspace: Workspace; children: ReactNode }) {
  const activeWorkspace = useWorkspace();
  const activeRuntime = useRuntime();
  const same = target === activeWorkspace;
  const targetRuntimeQuery = useQuery({ ...target.queries.getRuntimeQuery(), enabled: !same });
  const [dialogs] = useState(() => createDialogs());
  const scoped = useMemo(() => (same ? activeWorkspace : { ...target, dialogs }), [same, activeWorkspace, target, dialogs]);
  useEffect(() => {
    if (same) return undefined;
    const guard = target.compactionSettings;
    activeWorkspace.compactionSettingsGuards.add(guard);
    return () => { activeWorkspace.compactionSettingsGuards.delete(guard); };
  }, [same, activeWorkspace, target]);
  if (same) return <>{children}</>;
  const targetRuntime = targetRuntimeQuery.data ?? activeRuntime;
  const { DialogManager } = dialogs;
  return (
    <WorkspaceContext value={scoped}>
      <RuntimeContext value={targetRuntime}>
        {children}
        <DialogManager />
      </RuntimeContext>
    </WorkspaceContext>
  );
}

type SettingsScope = "agents" | "compute" | "integrations" | "environment";

const MACHINE_SLOT = "\u0000";
const PROJECTS_SLOT = "\u0001";

function SettingsScopeBanner({ scope, projects }: {
  scope: SettingsScope;
  projects?: { value: string | null; choices: Project[]; onChange: (id: string | null) => void };
}) {
  const machines = useMachines();
  const { dialogs } = useWorkspace();
  const { portalContainer } = useContext(WorkspaceDomContext);
  if (machines.oneMachine && scope !== "environment") return null;

  const options = [
    { key: "local", host: null, workspace: machines.owner, session: null, connected: true },
    ...machines.savedHosts.map((saved) => {
      const session = machines.sessions.find((entry) => entry.host === saved.host) ?? null;
      const machine = machines.machines.find((entry) => entry.id === session?.id) ?? null;
      return {
        key: saved.host,
        host: saved.host,
        workspace: machine?.workspace ?? null,
        session,
        connected: session !== null && usable(session.status),
      };
    }),
  ];
  const selected = options.find((option) => option.host === machines.settingsMachine) ?? options[0];
  const mark = (option: typeof selected) => {
    const fallback = option.host === null
      ? <machines.LocalIcon size={14} className="shrink-0 text-subtext" aria-hidden="true" />
      : <Server size={14} className="shrink-0 text-subtext" aria-hidden="true" />;
    return option.workspace
      ? <MachineIcon workspace={option.workspace} host={machines.machineName(option.key)} size="xs" fallback={fallback} />
      : fallback;
  };
  const menuPopup = cn(MENU_POPUP, "max-h-(--available-height) w-64 max-w-(--available-width)");
  const menuItem = <MenuItem size="compact" className="min-h-8 justify-start gap-2 text-sm data-highlighted:bg-surface" />;
  const chip = "max-w-72 gap-1.5 font-medium";

  const machinePicker = (
    <Menu.Root modal={false}>
      <Menu.Trigger
        render={<Button size="small" className={chip} aria-label={m.settings_machine_choose({ machine: autoDir(machines.machineName(selected.key)) })} />}
      >
        {mark(selected)}
        <span dir="auto" className="min-w-0 truncate">{machines.machineName(selected.key)}</span>
        {!selected.connected && <span className="shrink-0 text-xs font-normal text-muted">{machineStatus(selected.session).label}</span>}
        <ChevronDown size={12} className="shrink-0 text-subtext" aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-50" side="bottom" align="start" sideOffset={6} collisionPadding={16}>
          <Menu.Popup className={menuPopup}>
            {options.map((option) => (
              <Menu.Item key={option.key} nativeButton render={menuItem} onClick={() => { void machines.setSettingsMachine(option.host); }}>
                {mark(option)}
                <span dir="auto" className="min-w-0 flex-1 truncate">{machines.machineName(option.key)}</span>
                {!option.connected && <span className="shrink-0 text-xs text-muted">{machineStatus(option.session).label}</span>}
                {option === selected && <Check size={14} className="shrink-0 text-subtext" aria-hidden="true" />}
              </Menu.Item>
            ))}
            <Menu.Separator className={MENU_SEPARATOR} />
            <Menu.Item
              nativeButton
              render={menuItem}
              onClick={() => showRemoteHostDialog(dialogs, { onConnected: (session) => { void machines.setSettingsMachine(session.host); } })}
            >
              <Plus size={14} className="shrink-0 text-subtext" aria-hidden="true" />
              <span className="min-w-0 flex-1 truncate">{m.settings_connect_more()}</span>
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );

  const chosenProject = projects?.choices.find((project) => project.id === projects.value) ?? null;
  const projectsLabel = chosenProject ? chosenProject.name : m.settings_compute_all_projects();
  const projectPicker = !projects ? (
    <Button size="small" className={chip} disabled>{projectsLabel}<ChevronDown size={12} className="shrink-0 text-subtext" aria-hidden="true" /></Button>
  ) : (
    <Menu.Root modal={false}>
      <Menu.Trigger render={<Button size="small" className={chip} aria-label={m.settings_env_choose_projects({ projects: autoDir(projectsLabel) })} />}>
        {chosenProject && <ProjectIconTile project={chosenProject} />}
        <span dir="auto" className="min-w-0 truncate">{projectsLabel}</span>
        <ChevronDown size={12} className="shrink-0 text-subtext" aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-50" side="bottom" align="start" sideOffset={6} collisionPadding={16}>
          <Menu.Popup className={menuPopup}>
            <Menu.Item nativeButton render={menuItem} onClick={() => projects.onChange(null)}>
              <span className="min-w-0 flex-1 truncate">{m.settings_compute_all_projects()}</span>
              {!chosenProject && <Check size={14} className="shrink-0 text-subtext" aria-hidden="true" />}
            </Menu.Item>
            {projects.choices.length > 0 && <Menu.Separator className={MENU_SEPARATOR} />}
            {projects.choices.map((project) => (
              <Menu.Item key={project.id} nativeButton render={menuItem} onClick={() => projects.onChange(project.id)}>
                <ProjectIconTile project={project} />
                <span dir="auto" className="min-w-0 flex-1 truncate">{project.name}</span>
                {project === chosenProject && <Check size={14} className="shrink-0 text-subtext" aria-hidden="true" />}
              </Menu.Item>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );

  const sentence = machines.oneMachine
    ? m.settings_scope_environment_projects({ projects: PROJECTS_SLOT })
    : scope === "environment"
      ? m.settings_scope_environment({ machine: MACHINE_SLOT, projects: PROJECTS_SLOT })
      : scope === "agents"
        ? m.settings_scope_agents({ machine: MACHINE_SLOT })
        : scope === "compute"
          ? m.settings_scope_compute({ machine: MACHINE_SLOT })
          : m.settings_scope_integrations({ machine: MACHINE_SLOT });
  const parts: ReactNode[] = [];
  let text = "";
  for (const char of sentence) {
    const slot = char === MACHINE_SLOT ? machinePicker : char === PROJECTS_SLOT ? projectPicker : null;
    if (slot === null) {
      text += char;
      continue;
    }
    parts.push(text, slot);
    text = "";
  }
  parts.push(text);

  return (
    <div className="mb-6 flex flex-wrap items-center gap-x-2 gap-y-1 rounded-lg border border-border bg-surface px-4 py-2.5 text-base text-text">
      {parts.map((part, index) => <Fragment key={index}>{part}</Fragment>)}
    </div>
  );
}

function DisconnectedMachineSettings({ host }: { host: string }) {
  const machines = useMachines();
  const workspace = useWorkspace();
  const session = machines.sessions.find((entry) => entry.host === host) ?? null;
  const [connecting, setConnecting] = useState(false);
  const status = machineStatus(session, connecting);

  const handleConnect = async () => {
    if (connecting) return;
    if (status.action) {
      showRemoteHostDialog(workspace.dialogs, { shown: session });
      return;
    }
    setConnecting(true);
    try {
      const shown = await machines.connectBackground(host);
      if (machineStatus(shown).action) showRemoteHostDialog(workspace.dialogs, { shown });
    } catch (error) {
      showAlert(errorText(error), "error");
    } finally {
      setConnecting(false);
    }
  };

  return (
    <SettingsCard>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 items-center gap-3">
          <span className="grid size-9 shrink-0 place-items-center rounded-md border border-border bg-surface text-subtext">
            <Server size={16} aria-hidden="true" />
          </span>
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <span dir="auto" className="truncate text-base font-medium text-text">{machines.machineName(host)}</span>
              <MachineStatus status={status} className="font-medium" />
            </div>
            <p className="mt-0.5 mb-0 text-sm text-subtext">
              {m.settings_machine_connect_description({ host: autoDir(machines.machineName(host)) })}
            </p>
          </div>
        </div>
        <Button type="button" variant="primary" disabled={connecting} onClick={() => void handleConnect()}>
          {connecting ? <Spinner /> : !status.action && <Plug size={14} aria-hidden="true" />}
          {status.action ?? m.settings_connect()}
        </Button>
      </div>
    </SettingsCard>
  );
}

export function SettingsView({ tab, project, onSelectTab, onProjectRemoved, remote = false }: {
  tab: Tab;
  project: Project | null;
  onSelectTab: (tab: Tab) => void;
  onProjectRemoved: () => void;
  remote?: boolean;
}) {
  const machines = useMachines();
  const activeWorkspace = useWorkspace();
  const showsGeneral = tab === "general" || tab === "settings" || tab === "storage";
  const showsAppearance = tab === "appearance";
  const isFunctional = tab === "agents" || tab === "compute" || tab === "openresearch" || tab === "instances" || tab === "integrations" || tab === "environment";
  const sectionRef = useRef<HTMLElement>(null);
  const [envProjectId, setEnvProjectId] = useState<string | null>(null);
  useLayoutEffect(() => {
    const section = sectionRef.current;
    const stack = section?.parentElement;
    if (!section || !stack) return undefined;
    const reveal = () => section.scrollIntoView({ block: "start" });
    const observer = new ResizeObserver(reveal);
    observer.observe(stack);
    reveal();
    const stop = () => observer.disconnect();
    const events = ["wheel", "touchstart", "pointerdown", "keydown"];
    for (const event of events) window.addEventListener(event, stop, { passive: true });
    return () => {
      stop();
      for (const event of events) window.removeEventListener(event, stop);
    };
  }, [tab, project?.id]);

  const ownerIsRemote = machines.oneMachine && remote;

  const targetHost = !machines.oneMachine ? machines.settingsMachine : null;
  const targetSession = targetHost ? machines.sessions.find((entry) => entry.host === targetHost) ?? null : null;
  const targetMachine = targetHost
    ? machines.machines.find((entry) => entry.id === targetSession?.id) ?? null
    : machines.machines.find((entry) => entry.id === "local") ?? null;
  const targetConnected = targetHost === null || Boolean(targetSession && targetMachine && usable(targetSession.status));
  const targetWorkspace = targetHost === null
    ? (!machines.oneMachine ? machines.owner : activeWorkspace)
    : targetMachine?.workspace ?? null;
  const targetRemote = targetHost !== null || ownerIsRemote;
  const targetProject = targetWorkspace === activeWorkspace ? project : null;

  const projectsWorkspace = (targetConnected ? targetWorkspace : null) ?? activeWorkspace;
  const listedProjects = useQuery(
    { ...projectsWorkspace.queries.listProjectsQuery(), enabled: tab === "environment" && targetConnected && targetWorkspace !== null },
    projectsWorkspace.queryClient,
  ).data;
  const envProjects = targetConnected && listedProjects
    ? listedProjects.filter((entry) => !entry.unnamed).sort((a, b) => a.name.localeCompare(b.name, getLocale()))
    : null;
  const envProject = envProjects?.find((entry) => entry.id === envProjectId) ?? null;
  const scope: SettingsScope = tab === "agents" || tab === "integrations" || tab === "environment" ? tab : "compute";

  return (
    <div className="settings-view max-w-readable my-0 mx-auto pt-4 px-8 pb-15 [&_h1]:mt-0 [&_h1]:mx-0 [&_h1]:mb-1.5 [&_h1]:text-3xl [&_>_.error]:text-accent-red [&_>_.error]:text-base [&_>_.error]:whitespace-pre-wrap [&_>_.error]:mt-0 [&_>_.error]:mx-0 [&_>_.error]:mb-3">
      {showsGeneral && (
        <ScopedSettingsWorkspace workspace={!machines.oneMachine ? machines.owner : activeWorkspace}>
          <div>
            {!ownerIsRemote && (
              <SettingsSection ref={tab === "storage" ? sectionRef : undefined} title={m.settings_page_storage()}>
                <StorageTab />
              </SettingsSection>
            )}
            <SettingsSection title={m.settings_page_usage_analytics()}>
              <TelemetryTab />
            </SettingsSection>
            {!ownerIsRemote && (
              <SettingsSection title={m.settings_page_updates()}>
                <UpdatesTab />
              </SettingsSection>
            )}
          </div>
        </ScopedSettingsWorkspace>
      )}
      {showsAppearance && <AppearanceTab />}
      {tab === "project" && project && <ProjectSettings key={project.id} project={project} onRemoved={onProjectRemoved} onOpenAgents={() => onSelectTab("agents")} />}
      {isFunctional && (
        <>
          <SettingsScopeBanner
            scope={scope}
            projects={envProjects ? { value: envProject?.id ?? null, choices: envProjects, onChange: setEnvProjectId } : undefined}
          />
          {!targetConnected || !targetWorkspace ? (
            targetHost && <DisconnectedMachineSettings host={targetHost} />
          ) : (
            <ScopedSettingsWorkspace key={targetWorkspace.identity} workspace={targetWorkspace}>
              {tab === "agents" && (
                <>
                  <p className="mt-0 mx-0 mb-5 text-base leading-relaxed text-text">{m.settings_agents_intro()}</p>
                  <div className="mt-4.5">
                    <SettingsSection>
                      <AgentsTab remote={targetRemote} />
                    </SettingsSection>
                    <CompactionSettingsSection />
                    <SettingsSection title={m.skills_tab_customize()}>
                      <p className="mt-0 mx-0 mb-5 text-base leading-relaxed text-text">{m.skills_overview_description()}</p>
                      <SkillsTab />
                    </SettingsSection>
                  </div>
                </>
              )}
              {tab === "integrations" && (
                <>
                  <p className="mt-0 mx-0 mb-5 text-base leading-relaxed text-text">{m.settings_integrations_intro()}</p>
                  <div className="mt-4.5">
                    <SettingsSection title={m.settings_page_git_hub_publishing()}>
                      <GithubSettings remote={targetRemote} />
                    </SettingsSection>
                    <SettingsSection title={m.settings_page_overleaf()}>
                      <OverleafCard />
                    </SettingsSection>
                  </div>
                </>
              )}
              {tab === "compute" && (
                <ComputeTab
                  project={targetProject}
                  onViewHistory={() => onSelectTab("instances")}
                  onOpenEnvironment={() => onSelectTab("environment")}
                  remote={targetRemote}
                />
              )}
              {tab === "openresearch" && (
                <>
                  <button type="button" className="settings-back mb-6 inline-flex items-center gap-2 text-sm font-medium text-subtext hover:text-text" onClick={() => onSelectTab("compute")}><ArrowLeft size={16} /> {m.settings_page_back_to_compute()}</button>
                  <h2>OpenResearch</h2>
                  <div className="mt-6 font-sans text-base text-text"><OpenResearchSection remote={targetRemote} /></div>
                </>
              )}
              {tab === "instances" && (
                <InstanceHistory projectId={targetProject?.id} onBack={() => onSelectTab("compute")} />
              )}
              {tab === "environment" && <EnvVarsSection key={envProject?.id} project={envProject} remote={targetRemote} />}
            </ScopedSettingsWorkspace>
          )}
        </>
      )}
    </div>
  );
}
