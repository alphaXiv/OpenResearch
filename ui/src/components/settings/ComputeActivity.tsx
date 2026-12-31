import { useEffect, useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { runActive, runDisplay } from "@/utils/runs/runDisplay";
import { ArrowLeft, ExternalLink, RefreshCw } from "lucide-react";
import { fmtDuration, fmtNumber, timeAgo, type Run } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { BackendBadge } from "./BackendLogos";
import { StatusBadge } from "@/components/runs/StatusBadge";
import { Button, IconButtonLink, LoadingRow, Spinner, Tooltip } from "@/components/ui";

function runtimeLabel(inst: Run): string {
  if (runActive(inst.status)) return fmtDuration(Date.now() - inst.createdAt);
  if (inst.endedAt) return fmtDuration(inst.endedAt - inst.createdAt);
  return "—";
}

function InstancesTable({ instances, emptyLabel }: { instances: Run[]; emptyLabel: string }) {
  if (instances.length === 0) {
    return <p className="instances-empty m-0 rounded-lg border border-border bg-background py-3.5 px-4 text-base text-subtext">{emptyLabel}</p>;
  }
  return (
    <div className="instances-table-wrap overflow-x-auto">
      <table className="runs-table w-full border-collapse bg-background text-base [&_th]:text-start [&_th]:text-text [&_th]:text-sm [&_th]:font-medium [&_th]:py-2 [&_th]:px-3 [&_th]:border-b [&_th]:border-b-border [&_th]:sticky [&_th]:top-0 [&_th]:bg-background [&_th]:z-1 [&_td]:py-2 [&_td]:px-3 [&_td]:border-b [&_td]:border-b-divider-faint [&_td]:whitespace-nowrap [&_tr:last-child_td]:border-b-0 [&_tr.clickable]:cursor-pointer [&_tr.clickable:hover_td]:bg-surface">
        <thead>
          <tr>
            <th>{m.settings_page_backend()}</th>
            <th>{m.settings_page_status()}</th>
            <th>{m.settings_page_started()}</th>
            <th>{m.settings_page_runtime()}</th>
          </tr>
        </thead>
        <tbody>
          {instances.map((inst) => {
            const url = typeof inst.backend?.url === "string" ? inst.backend.url : undefined;
            return (
              <tr key={inst.id}>
                <td>
                  <span className="backend-cell inline-flex items-center gap-0.5">
                    <BackendBadge backend={inst.backend} />
                    {url && (
                      <Tooltip interactive content={m.settings_page_open_job_page()}>
                        <IconButtonLink size="small"
                          href={url}
                          target="_blank"
                          rel="noreferrer"
                          aria-label={m.settings_page_open_job_page()}
                          onClick={(e) => e.stopPropagation()}
                        >
                          <ExternalLink size={12} />
                        </IconButtonLink>
                      </Tooltip>
                    )}
                  </span>
                </td>
                <td>
                  <StatusBadge {...runDisplay(inst)} className="flex" />
                </td>
                <td>{timeAgo(inst.createdAt)}</td>
                <td>{runtimeLabel(inst)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

export function ComputeActivity({ projectId, onViewHistory }: { projectId?: string; onViewHistory: () => void }) {
  const { listRunsQuery } = useWorkspace().queries;

  const query = useQuery({ ...listRunsQuery(projectId ?? ""), enabled: Boolean(projectId), subscribed: Boolean(projectId) });
  const instances = projectId ? query.data ?? (query.error ? [] : null) : [];
  const error = query.error?.message;
  const refreshing = query.isFetching;

  const [, setTick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => setTick((n) => n + 1), 30_000);
    return () => clearInterval(t);
  }, []);

  const load = () => { if (projectId) void query.refetch(); };

  const byRecent = (a: Run, b: Run) => b.createdAt - a.createdAt;
  const running = instances?.filter((i) => runActive(i.status)).sort(byRecent);
  const past = instances?.filter((i) => !runActive(i.status)).sort(byRecent);

  return (
    <section className="compute-activity [&_.count-badge]:inline-flex [&_.count-badge]:items-center [&_.count-badge]:justify-center [&_.count-badge]:min-w-4.5 [&_.count-badge]:h-4.5 [&_.count-badge]:py-0 [&_.count-badge]:px-1 [&_.count-badge]:rounded-md [&_.count-badge]:bg-surface [&_.count-badge]:border [&_.count-badge]:border-border [&_.count-badge]:text-xs [&_.count-badge]:font-medium [&_.count-badge]:text-text mt-5.5 mx-0 mb-8">
      <div className="compute-activity-head flex flex-wrap items-start justify-between gap-x-5 gap-y-2 mb-3.5 [&_h2]:flex [&_h2]:items-center [&_h2]:gap-2 [&_h2]:m-0 [&_h2]:text-lg [@media((max-width:_640px))]:items-stretch [@media((max-width:_640px))]:flex-col">
        <div>
          <h2>
            {m.settings_page_running_instances()}
            {running && running.length > 0 && <span className="count-badge">{running.length}</span>}
          </h2>
        </div>
        <div className="compute-activity-actions flex gap-2 flex-none [@media((max-width:_640px))]:justify-start">
          <Button size="small" onClick={load} disabled={refreshing}>
            <RefreshCw size={12} className={refreshing ? "animate-[spin_0.9s_linear_infinite]" : ""} /> {m.settings_page_refresh()}
          </Button>
          <Button size="small" onClick={onViewHistory}>
            {past?.length ? m.instances_view_history_count({ count: fmtNumber(past.length) }) : m.instances_view_history()}
          </Button>
        </div>
      </div>
      {error && <div className="error">{error}</div>}
      {!running || !past ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading()}
        </LoadingRow>
      ) : <InstancesTable instances={running} emptyLabel={projectId ? m.instances_nothing_running() : m.instances_select_project_runs()} />}
    </section>
  );
}

export function InstanceHistory({ projectId, onBack }: { projectId?: string; onBack: () => void }) {
  const { listRunsQuery } = useWorkspace().queries;

  const query = useQuery({ ...listRunsQuery(projectId ?? ""), enabled: Boolean(projectId), subscribed: Boolean(projectId) });
  const instances = projectId ? query.data ?? (query.error ? [] : null) : [];
  const error = query.error?.message;
  const refreshing = query.isFetching;
  const [, setTick] = useState(0);

  useEffect(() => {
    const timer = setInterval(() => setTick((tick) => tick + 1), 30_000);
    return () => clearInterval(timer);
  }, []);

  const load = () => { if (projectId) void query.refetch(); };

  return (
    <>
      <button type="button" className="settings-back inline-flex items-center gap-1.5 mt-0 mx-0 mb-4.5 text-subtext text-sm font-medium [&:hover]:text-text" onClick={onBack}>
        <ArrowLeft size={14} /> {m.settings_page_back_to_compute()}
      </button>
      <div className="settings-head-row flex items-center justify-between gap-2.5 [&_h2]:m-0">
        <h2>{m.settings_page_instance_history()}</h2>
        <Button size="small" onClick={load} disabled={refreshing}>
          <RefreshCw size={12} className={refreshing ? "animate-[spin_0.9s_linear_infinite]" : ""} /> {m.settings_page_refresh()}
        </Button>
      </div>
      {error && <div className="error">{error}</div>}
      {!instances ? (
        <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>
      ) : (
        <InstancesTable instances={[...instances].sort((a, b) => b.createdAt - a.createdAt)} emptyLabel={projectId ? m.instances_none_yet() : m.instances_select_project_history()} />
      )}
    </>
  );
}
