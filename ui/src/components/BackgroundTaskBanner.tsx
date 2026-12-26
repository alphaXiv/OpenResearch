import { useMutate } from "@clo/react-mutation";
import { useQuery } from "@tanstack/react-query";
import { ChevronRight, CircleStop, Hourglass, SquareTerminal, Timer, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { fmtDuration, fmtNumber, type ChatSession } from "../api";
import { autoDir } from "../i18n";
import { m } from "../paraglide/messages.js";
import { mutStopBackgroundTask } from "../queries/chat";
import { useWorkspace } from "../workspace";
import { Button, IconButton } from "./ui";
import { errorText } from "../errorText";

type BackgroundTask = NonNullable<NonNullable<ChatSession["background"]>["tasks"]>[number];

function BackgroundTaskStop({ sessionId, taskId, nameId }: { sessionId: string; taskId: string; nameId?: string }) {
  const workspace = useWorkspace();
  const stop = useMutate(mutStopBackgroundTask);
  const labelId = useId();
  const error = stop.error === undefined ? null : errorText(stop.error);
  return (
    <>
      <Button
        size="small"
        variant="ghost"
        aria-labelledby={nameId ? `${labelId} ${nameId}` : undefined}
        disabled={stop.isPending}
        onClick={() => stop.run(workspace, sessionId, taskId)}
      >
        <CircleStop size={14} aria-hidden="true" />
        <span id={labelId}>{m.common_stop()}</span>
      </Button>
      {error && <span className="w-full text-accent-red" role="alert">{error}</span>}
    </>
  );
}

const taskName = (task: BackgroundTask) => task.name || (task.chat ? m.chat_untitled() : "");

type TaskActions = {
  sessionId: string;
  after: string | undefined;
  onWait: (task?: BackgroundTask) => void;
};

function TaskOutput({ sessionId, taskId }: { sessionId: string; taskId: string }) {
  const query = useQuery(useWorkspace().queries.getBackgroundTaskOutputQuery(sessionId, taskId));
  const output = useRef<HTMLPreElement>(null);
  const follow = useRef(true);
  useEffect(() => {
    const element = output.current;
    if (element && follow.current) element.scrollTop = element.scrollHeight;
  }, [query.data]);
  if (query.error) return <span role="alert" className="w-full text-accent-red">{errorText(query.error)}</span>;
  return (
    <pre
      ref={output}
      dir="auto"
      tabIndex={0}
      aria-label={m.chat_task_output()}
      onScroll={({ currentTarget }) => {
        follow.current = currentTarget.scrollHeight - currentTarget.scrollTop - currentTarget.clientHeight < 8;
      }}
      className="max-h-32 w-full overflow-auto whitespace-pre-wrap break-all rounded-sm bg-background p-2 font-mono text-xs"
    >
      {query.isPending ? m.common_loading() : query.data || m.chat_task_empty()}
    </pre>
  );
}

function TaskControls({ task, nameId, actions }: { task: BackgroundTask; nameId?: string; actions: TaskActions }) {
  const [expanded, setExpanded] = useState(false);
  const { sessionId, after, onWait } = actions;
  const selected = after === task.id;
  return (
    <>
      {!task.chat && (
        <Button size="small" variant="ghost" aria-describedby={nameId} aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
          <SquareTerminal size={14} aria-hidden="true" />
          {m.chat_task_output()}
        </Button>
      )}
      {!task.chat && (
        <Button size="small" variant="ghost" aria-describedby={nameId} aria-pressed={selected} onClick={() => onWait(selected ? undefined : task)}>
          <Timer size={14} aria-hidden="true" />
          {m.chat_task_wait()}
        </Button>
      )}
      <BackgroundTaskStop sessionId={sessionId} taskId={task.id} nameId={nameId} />
      {expanded && <TaskOutput sessionId={sessionId} taskId={task.id} />}
    </>
  );
}

export function TaskWait({ name, onClear }: { name: string; onClear: () => void }) {
  return (
    <div className="mb-2 flex min-w-0 items-center gap-1 text-sm text-subtext">
      <Timer size={14} className="shrink-0" aria-hidden="true" />
      <span role="status" className="truncate" title={name}>{m.chat_task_after({ name: autoDir(name) })}</span>
      <IconButton aria-label={m.chat_task_clear()} onClick={onClear}><X size={14} aria-hidden="true" /></IconButton>
    </div>
  );
}

export function BackgroundTaskBanner({ background, ...actions }: TaskActions & { background: NonNullable<ChatSession["background"]> }) {
  const [now, setNow] = useState(Date.now);
  const [open, setOpen] = useState(false);
  const nameId = useId();
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  const tasks = background.tasks ?? [];
  const elapsed = <span className="ms-auto shrink-0 tabular-nums text-subtext">{fmtDuration(now - background.since)}</span>;
  const icon = <Hourglass size={16} className="shrink-0 text-accent-blue" aria-hidden="true" />;
  const className = "mb-2.5 rounded-lg border border-border bg-accent-blue-subtle px-3 py-2 text-sm text-text";

  if (tasks.length > 1) {
    return (
      <details onToggle={(event) => setOpen(event.currentTarget.open)} className={`${className} [&[open]_.background-chevron]:rotate-90`}>
        <summary className="flex min-h-6 cursor-pointer list-none items-center gap-2 rounded-sm focus-visible:outline-2 focus-visible:outline-focus [&::-webkit-details-marker]:hidden">
          {icon}
          <span role="status" className="font-medium">{m.chat_status_background_tasks({ count: fmtNumber(tasks.length) })}</span>
          {elapsed}
          <ChevronRight size={14} className="background-chevron shrink-0 text-subtext" aria-hidden="true" />
        </summary>
        <div className="mt-2 flex max-h-48 flex-col gap-1 overflow-y-auto">
          {open && tasks.map((task, index) => {
            const name = taskName(task);
            const id = `${nameId}-${index}`;
            return (
              <div key={task.id} className="flex min-w-0 flex-wrap items-center gap-2 ps-6">
                <span id={id} className="min-w-0 flex-1 truncate" title={name}>{autoDir(name)}</span>
                <TaskControls task={task} nameId={name ? id : undefined} actions={actions} />
              </div>
            );
          })}
        </div>
      </details>
    );
  }

  const task = tasks.at(0);
  const name = task ? taskName(task) : "";
  return (
    <div className={`${className} flex min-w-0 flex-wrap items-center gap-2`}>
      {icon}
      <span role="status" className="shrink-0 font-medium">
        {background.count > 1 ? m.chat_status_background_tasks({ count: fmtNumber(background.count) }) : m.chat_status_background_task()}
      </span>
      {name && (
        <>
          <span aria-hidden="true">·</span>
          <span id={nameId} className="min-w-0 truncate text-subtext" title={name}>{autoDir(name)}</span>
        </>
      )}
      {elapsed}
      {task && <TaskControls key={task.id} task={task} nameId={name ? nameId : undefined} actions={actions} />}
    </div>
  );
}
