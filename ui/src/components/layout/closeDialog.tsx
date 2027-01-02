import { useQuery } from "@tanstack/react-query";
import { Bot, Download, FolderInput, Hourglass, KeyRound, Server, Share2, SquareTerminal, type LucideIcon } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import type { AfterQuit, PendingAgent, PendingRun, PendingSession, PendingWork, PendingWrite, RestartReq } from "@/api/api";
import { restartRefused, type SessionKind } from "@/api/api.gen";
import { BackendLogo } from "@/components/settings/BackendLogos";
import { HarnessLogo } from "@/components/settings/HarnessLogo";
import { Button, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, MenuItem, Spinner } from "@/components/ui";
import type { createDialogs, DialogContentProps } from "@/components/ui/dialogs";
import { harnessDisplayName } from "@/utils/chat/modelSelection";
import { m } from "@/paraglide/messages.js";
import type { Workspace } from "@/hooks/useWorkspace";
import { taskLocation } from "@/utils/workspaceState";

interface CloseRequest {
  work: PendingWork;
  minimizes: boolean;
}

declare global {
  interface WindowEventMap {
    "orx:close-request": CustomEvent<CloseRequest>;
  }
}

type CloseAnswer = "background" | "quit";

const needsAppReasons: Record<string, () => string> = {
  local_job: m.close_pending_reason_local,
  tinker_job: m.close_pending_reason_tinker,
  vercel_job: m.close_pending_reason_vercel,
  kaggle_job: m.kaggle_close,
  openresearch_job: m.close_pending_reason_box,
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

function AgentRow({ agent, detail, disabled, go }: { agent: PendingAgent; detail?: string; disabled: boolean; go: (href: string) => void }) {
  const untitled = agent.sideParentId ? m.side_chat_untitled() : m.chat_untitled();
  return (
    <PendingRow
      icon={<HarnessLogo harness={agent.harness} />}
      name={agent.title ?? untitled}
      project={agent.project ?? null}
      detail={detail}
      disabled={disabled}
      onOpen={() => go(taskLocation(agent.projectId, agent.sessionId))}
    />
  );
}

const agentRows = (agents: PendingAgent[], disabled: boolean, go: (href: string) => void) =>
  agents.map((agent) => <AgentRow key={agent.sessionId} agent={agent} disabled={disabled} go={go} />);

function PendingGroups({ groups }: { groups: { heading: string; rows: ReactNode[] }[] }) {
  return (
    <div className="-mx-3 mt-4 flex min-h-0 flex-col gap-4 overflow-y-auto px-1 pb-1">
      {groups.filter((group) => group.rows.length > 0).map((group) => (
        <section key={group.heading}>
          <h3 className="m-0 mb-1 px-2 text-xs font-medium text-subtext">{group.heading}</h3>
          <ul className="m-0 flex list-none flex-col p-0">{group.rows}</ul>
        </section>
      ))}
    </div>
  );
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
    default: return kind satisfies never;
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
  const finished = work?.agents.length === 0 && work.runs.length === 0 && sessions.length === 0;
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
  ];

  return (
    <DialogContent initialFocus={blocked ? backgroundRef : quitRef} className="flex max-h-[calc(100vh-2.5rem)] flex-col">
      <DialogHeader>
        <DialogTitle>{m.close_pending_title()}</DialogTitle>
        {blocked && <DialogDescription>{movingData(work) ? m.close_pending_blocked_move() : m.close_pending_blocked()}</DialogDescription>}
      </DialogHeader>
      <PendingGroups groups={groups} />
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

export function askBeforeClosing({ showCustomDialog }: ReturnType<typeof createDialogs>, { work, minimizes }: CloseRequest, { machine, open }: Machine) {
  if (asking) {
    window.ipc?.postMessage("close:asking");
    return;
  }
  asking = true;
  const { queryKey } = machine.queries.getPendingWorkQuery();
  machine.setScopedQueryData(queryKey, work);
  showCustomDialog({
    component: CloseDialogContent,
    props: { minimizes, machine, open },
    onConfirm: (choice) => window.ipc?.postMessage(`close:${choice}`),
    onCancel: () => window.ipc?.postMessage("close:cancel"),
  });
}

const writeNames: [RegExp, () => string][] = [
  [/ \/api\/runs$/, m.pending_write_run],
  [/ \/api\/projects(\/scratch)?$/, m.pending_write_project],
  [/\/(github|overleaf)(\/|$)/, m.pending_write_sync],
  [/\/latex$/, m.pending_write_latex],
  [/\/remote\/|preflight$| \/api\/compute\//, m.pending_write_connect],
];

const writeName = ({ request }: PendingWrite) => (writeNames.find(([pattern]) => pattern.test(request))?.[1] ?? m.pending_write_other)();

interface RestartStops {
  agents: PendingAgent[];
  sessions: PendingSession[];
}

const endsUnasked: SessionKind[] = ["command", "signIn", "agentSetup", "ssh"];

const asksFirst = (session: PendingSession) => !endsUnasked.includes(session.kind);

const heldByRestart = (work: PendingWork) => {
  const sessions = (work.sessions ?? []).filter((session) => session.kind !== "terminal");
  const stops: RestartStops = {
    agents: work.agents.filter((agent) => !agent.resumesAfterRestart),
    sessions: sessions.filter((session) => session.kind !== "dataDirectoryMove"),
  };
  return {
    stops,
    moves: sessions.filter((session) => session.kind === "dataDirectoryMove"),
    writes: work.writes ?? [],
  };
};

const needsConsent = ({ agents, sessions }: RestartStops) => [
  ...agents.map((agent) => agent.sessionId),
  ...sessions.filter(asksFirst).map(({ kind, projectId }) => `${kind} ${projectId}`),
];

const refusesRestart = (work: PendingWork, { stopAgents, stopSessions }: RestartReq) => {
  const { stops, moves, writes } = heldByRestart(work);
  return moves.length > 0 || writes.length > 0 || (stops.agents.length > 0 && !stopAgents) || (stops.sessions.length > 0 && !stopSessions);
};

function RestartDialogContent({ work: found, approved, machine, open, confirm, cancel, isDisabled }: DialogContentProps<RestartStops> & { work: PendingWork; approved: RestartStops } & Machine) {
  const work = useQuery({ ...machine.queries.getPendingWorkQuery(), gcTime: 0, refetchIntervalInBackground: true }, machine.queryClient).data ?? found;
  const { stops, moves, writes } = heldByRestart(work);
  const waiting = moves.length > 0 || writes.length > 0;
  const stopping = needsConsent(stops);
  const [agreed, setAgreed] = useState(() => needsConsent(approved));
  const current = agreed.filter((id) => stopping.includes(id));
  if (current.length < agreed.length) setAgreed(current);
  const applies = stopping.every((id) => current.includes(id));
  useEffect(() => {
    if (applies && !waiting) confirm(stops);
  });
  const go = (href: string) => {
    cancel();
    open(href);
  };

  const writeRow = (write: PendingWrite, index: number) => {
    const agent = work.agents.find((agent) => agent.sessionId === write.sessionId);
    const name = writeName(write);
    return agent
      ? <AgentRow key={index} agent={agent} detail={name} disabled={isDisabled} go={go} />
      : <PendingRow key={index} icon={<Hourglass size={16} className="block shrink-0 text-subtext" aria-hidden="true" />} name={name} project={null} disabled={isDisabled} />;
  };

  return (
    <DialogContent className="flex max-h-[calc(100vh-2.5rem)] flex-col">
      <DialogHeader>
        <DialogTitle>{m.close_pending_title()}</DialogTitle>
      </DialogHeader>
      <PendingGroups
        groups={[
          { heading: m.restart_pending_agents(), rows: agentRows(stops.agents, isDisabled, go) },
          { heading: m.restart_pending_tasks(), rows: sessionRows(stops.sessions.filter(asksFirst), machine, isDisabled, go) },
          { heading: m.restart_pending_waits(), rows: [...sessionRows(moves, machine, isDisabled, go), ...writes.map(writeRow)] },
        ]}
      />
      <DialogFooter>
        <Button onClick={cancel} disabled={isDisabled}>
          {m.common_cancel()}
        </Button>
        <Button variant="primary" disabled={isDisabled || applies} onClick={() => setAgreed(stopping)}>
          {applies && <Spinner />}
          {m.update_banner_restart()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

function askBeforeRestarting({ showCustomDialog }: ReturnType<typeof createDialogs>, work: PendingWork, approved: RestartStops, { machine, open }: Machine) {
  const { stops, moves, writes } = heldByRestart(work);
  const agreed = needsConsent(approved);
  if (moves.length === 0 && writes.length === 0 && needsConsent(stops).every((id) => agreed.includes(id))) return Promise.resolve(stops);
  return new Promise<RestartStops | null>((resolve) => {
    showCustomDialog({
      component: RestartDialogContent,
      props: { work, approved, machine, open },
      onConfirm: resolve,
      onCancel: () => resolve(null),
    });
  });
}

export async function restartOnceAgreed(dialogs: ReturnType<typeof createDialogs>, target: Machine, { restart, retired, setRestarting }: {
  restart: (stop: RestartReq) => Promise<unknown>;
  retired: () => boolean;
  setRestarting: (restarting: boolean) => void;
}): Promise<boolean> {
  const { queries, queryClient } = target.machine;
  const pendingWork = () => queryClient.query({ ...queries.getPendingWorkQuery(), staleTime: 0 }).catch(() => null);

  let work = await pendingWork();
  let approved: RestartStops = { agents: [], sessions: [] };
  let refused = false;
  for (;;) {
    if (retired()) return false;
    const stops = work ? await askBeforeRestarting(dialogs, work, approved, target) : approved;
    if (!stops || retired()) return false;
    approved = stops;
    setRestarting(true);
    const stop = { stopAgents: refused && stops.agents.length > 0, stopSessions: refused && stops.sessions.length > 0 };
    try {
      await restart(stop);
      return true;
    } catch (error) {
      if (!(error instanceof Error && error.message.startsWith(restartRefused))) throw error;
      work = await pendingWork();
      if (!work || (refused && !refusesRestart(work, stop))) throw error;
      refused = true;
      setRestarting(false);
    }
  }
}
