import { useQuery } from "@tanstack/react-query";
import { Bot, Download, FolderInput, KeyRound, Server, Share2, SquareTerminal, type LucideIcon } from "lucide-react";
import { useEffect, useRef, type ReactNode } from "react";
import type { AfterQuit, PendingAgent, PendingRun, PendingSession, PendingWork } from "./api";
import type { SessionKind } from "./api.gen";
import { BackendLogo } from "./components/BackendLogos";
import { HarnessLogo } from "./components/HarnessLogo";
import { Button, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, MenuItem } from "./components/ui";
import type { createDialogs, DialogContentProps } from "./dialog";
import { harnessDisplayName } from "./modelSelection";
import { m } from "./paraglide/messages.js";
import type { Workspace } from "./workspace";
import { taskLocation } from "./workspaceState";

interface CloseRequest {
  work: PendingWork;
  minimizes: boolean;
}

type CloseAnswer = "background" | "quit";

const needsAppReasons: Record<string, () => string> = {
  local_job: m.close_pending_reason_local,
  tinker_job: m.close_pending_reason_tinker,
  vercel_job: m.close_pending_reason_vercel,
  openresearch_job: m.close_pending_reason_box,
  boxd_job: m.close_pending_reason_boxd,
};

function PendingRow({ icon, name, project, detail, disabled, onOpen }: {
  icon: ReactNode;
  name: string;
  project: string | null;
  detail?: string;
  disabled: boolean;
  onOpen?: () => void;
}) {
  const content = (
    <>
      <span className="flex h-5 shrink-0 items-center">{icon}</span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span dir="auto" className="wrap-anywhere">{name}</span>
        {detail && <span className="text-xs text-muted">{detail}</span>}
      </span>
      {project && <span dir="auto" className="max-w-40 shrink-0 text-muted wrap-anywhere">{project}</span>}
    </>
  );
  return (
    <li>
      {onOpen ? (
        <MenuItem className="items-start gap-2.5 text-text" disabled={disabled} onClick={onOpen}>
          {content}
        </MenuItem>
      ) : (
        <div className="flex min-h-8 items-start gap-2.5 px-2 py-1.5 text-sm text-text">{content}</div>
      )}
    </li>
  );
}

function agentRows(agents: PendingAgent[], disabled: boolean, go: (href: string) => void) {
  return agents.map((agent) => {
    const href = agent.sideParentId
      ? taskLocation(agent.projectId, agent.sideParentId, { kind: "side", sessionId: agent.sessionId })
      : taskLocation(agent.projectId, agent.sessionId);
    const untitled = agent.sideParentId ? m.side_chat_untitled() : m.chat_untitled();
    return (
      <PendingRow
        key={agent.sessionId}
        icon={<HarnessLogo harness={agent.harness} />}
        name={agent.title ?? untitled}
        project={agent.project ?? null}
        disabled={disabled}
        onOpen={() => go(href)}
      />
    );
  });
}

const sessionIcons: Record<SessionKind, LucideIcon> = {
  terminal: SquareTerminal,
  agentSetup: Bot,
  command: SquareTerminal,
  signIn: KeyRound,
  ssh: Server,
  share: Share2,
  import: Download,
  dataDirectoryMove: FolderInput,
};

function sessionName({ kind, detail }: PendingSession, agent: string): string {
  const named = detail ?? "";
  switch (kind) {
    case "terminal": return m.pending_session_terminal();
    case "command": return m.pending_session_command({ command: named });
    case "signIn": return m.pending_session_sign_in({ service: named });
    case "agentSetup": return m.pending_session_agent_setup({ agent });
    case "ssh": return m.pending_session_ssh({ host: named });
    case "share": return m.pending_session_share();
    case "import": return m.pending_session_import();
    case "dataDirectoryMove": return m.pending_session_data_move();
  }
}

function sessionRows(sessions: PendingSession[], machine: Workspace, disabled: boolean, go: (href: string) => void) {
  const harnesses = machine.queryClient.getQueryData(machine.queries.getHarnessesQuery().queryKey);
  return sessions.map((session, index) => {
    const { kind, detail, projectId } = session;
    const harness = kind === "agentSetup" ? harnesses?.find((entry) => entry.id === detail && !entry.profile) : undefined;
    const Icon = sessionIcons[kind];
    return (
      <PendingRow
        key={`${kind}-${index}`}
        icon={harness ? <HarnessLogo harness={harness.id} /> : <Icon size={16} className="block shrink-0 text-subtext" aria-hidden="true" />}
        name={sessionName(session, harness ? harnessDisplayName(harness) : detail ?? "")}
        project={session.project ?? null}
        disabled={disabled}
        onOpen={projectId ? () => go(taskLocation(projectId, null)) : undefined}
      />
    );
  });
}

const movingData = (work: PendingWork | undefined) => work?.sessions?.some((session) => session.kind === "dataDirectoryMove") ?? false;

interface Machine {
  machine: Workspace;
  open: (href: string) => void;
}

function CloseDialogContent({ minimizes, machine, open, confirm, cancel, isDisabled }: DialogContentProps<CloseAnswer> & Omit<CloseRequest, "work"> & Machine) {
  const live = useQuery({ ...machine.queries.getPendingWorkQuery(), gcTime: 0 }, machine.queryClient);
  const work = live.data;
  const quitRef = useRef<HTMLButtonElement>(null);
  const backgroundRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    asking = true;
    window.ipc?.postMessage("close:asking");
    return () => void (asking = false);
  }, []);

  const runs = (fate: AfterQuit) => work?.runs.filter((run) => run.afterQuit === fate) ?? [];
  const sessions = work?.sessions ?? [];
  const blocked = runs("needsApp").length > 0 || movingData(work);
  const finished = work !== undefined && work.agents.length === 0 && work.runs.length === 0 && sessions.length === 0;
  useEffect(() => {
    if (finished) cancel();
  }, [finished, cancel]);
  const go = (href: string) => {
    cancel();
    open(href);
  };

  const runRow = (run: PendingRun) => {
    const pane = { kind: "experiment", experimentId: run.experimentId, view: "overview", runId: run.runId } as const;
    const reason = run.afterQuit === "needsApp" ? needsAppReasons[run.backend ?? ""]?.() : undefined;
    return (
      <PendingRow
        key={run.runId}
        icon={<BackendLogo kind={run.backend ?? ""} />}
        name={run.name}
        project={run.project ?? null}
        detail={reason}
        disabled={isDisabled}
        onOpen={() => go(taskLocation(run.projectId, run.sessionId ?? null, pane))}
      />
    );
  };
  const groups = [
    { heading: m.close_pending_agents(), rows: agentRows(work?.agents ?? [], isDisabled, go) },
    { heading: m.close_pending_needs_open(), rows: runs("needsApp").map(runRow) },
    { heading: m.close_pending_continues(), rows: runs("continues").map(runRow) },
    { heading: m.close_pending_sessions(), rows: sessionRows(sessions, machine, isDisabled, go) },
  ].filter((group) => group.rows.length > 0);

  return (
    <DialogContent initialFocus={blocked ? backgroundRef : quitRef} className="flex max-h-[calc(100vh-2.5rem)] flex-col">
      <DialogHeader>
        <DialogTitle>{m.close_pending_title()}</DialogTitle>
        {blocked && <DialogDescription>{movingData(work) ? m.close_pending_blocked_move() : m.close_pending_blocked()}</DialogDescription>}
      </DialogHeader>
      {groups.length > 0 && (
        <div className="-mx-3 mt-4 flex min-h-0 flex-col gap-4 overflow-y-auto px-1 pb-1">
          {groups.map((group) => (
            <section key={group.heading}>
              <h3 className="m-0 mb-1 px-2 text-xs font-medium text-subtext">{group.heading}</h3>
              <ul className="m-0 flex list-none flex-col p-0">{group.rows}</ul>
            </section>
          ))}
        </div>
      )}
      <DialogFooter>
        <Button onClick={cancel} disabled={isDisabled}>
          {m.common_cancel()}
        </Button>
        <Button ref={backgroundRef} disabled={isDisabled} onClick={() => confirm("background")}>
          {minimizes ? m.close_pending_minimize() : m.close_pending_background()}
        </Button>
        <Button ref={quitRef} variant="primary" disabled={isDisabled} onClick={() => confirm("quit")}>
          {blocked ? m.close_pending_force_quit() : m.close_pending_quit()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

let asking = false;

export function askBeforeClosing({ showCustomDialog }: ReturnType<typeof createDialogs>, detail: unknown, { machine, open }: Machine) {
  if (asking) {
    window.ipc?.postMessage("close:asking");
    return;
  }
  asking = true;
  const { work, minimizes } = detail as CloseRequest;
  const { queryKey } = machine.queries.getPendingWorkQuery();
  machine.setScopedQueryData(queryKey, work);
  showCustomDialog({
    component: CloseDialogContent,
    props: { minimizes, machine, open },
    onConfirm: (choice) => window.ipc?.postMessage(`close:${choice}`),
    onCancel: () => window.ipc?.postMessage("close:cancel"),
  });
}

export interface RestartStops {
  agents: PendingAgent[];
  sessions: PendingSession[];
}

export const stoppedByRestart = (work: PendingWork): RestartStops => ({
  agents: work.agents.filter((agent) => !agent.resumesAfterRestart),
  sessions: (work.sessions ?? []).filter((session) => session.kind !== "terminal" && session.kind !== "dataDirectoryMove"),
});

const stopsNothing = ({ agents, sessions }: RestartStops) => agents.length === 0 && sessions.length === 0;

function RestartDialogContent({ stops: found, machine, open, confirm, cancel, isDisabled }: DialogContentProps<RestartStops> & { stops: RestartStops } & Machine) {
  const live = useQuery({ ...machine.queries.getPendingWorkQuery(), gcTime: 0 }, machine.queryClient);
  const stops = live.data ? stoppedByRestart(live.data) : found;
  const idle = stopsNothing(stops);
  useEffect(() => {
    if (idle) cancel();
  }, [idle, cancel]);
  const go = (href: string) => {
    cancel();
    open(href);
  };

  return (
    <DialogContent className="flex max-h-[calc(100vh-2.5rem)] flex-col">
      <DialogHeader>
        <DialogTitle>{stops.agents.length > 0 ? m.restart_pending_title() : m.close_pending_title()}</DialogTitle>
        <DialogDescription>{stops.agents.length > 0 ? m.restart_pending_description() : m.restart_pending_tasks_description()}</DialogDescription>
      </DialogHeader>
      <ul className="-mx-3 mt-4 flex min-h-0 list-none flex-col overflow-y-auto p-0 px-1 pb-1">
        {agentRows(stops.agents, isDisabled, go)}
        {sessionRows(stops.sessions, machine, isDisabled, go)}
      </ul>
      <DialogFooter>
        <Button onClick={cancel} disabled={isDisabled}>
          {m.common_cancel()}
        </Button>
        <Button variant="primary" disabled={isDisabled} onClick={() => confirm(stops)}>
          {m.update_banner_restart()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

export function askBeforeRestarting({ showCustomDialog }: ReturnType<typeof createDialogs>, stops: RestartStops, { machine, open }: Machine) {
  if (stopsNothing(stops)) return Promise.resolve(stops);
  return new Promise<RestartStops | null>((resolve) => {
    showCustomDialog({
      component: RestartDialogContent,
      props: { stops, machine, open },
      onConfirm: resolve,
      onCancel: () => resolve(null),
    });
  });
}
