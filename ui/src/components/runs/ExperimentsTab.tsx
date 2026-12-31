import { useContext, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowDownWideNarrow, Check, Filter, GitBranch } from "lucide-react";
import { OptionPicker, usePopover } from "@/components/chat/ModelPicker";
import { IconButton, MenuItem, Tooltip } from "@/components/ui";
import { EscapeScope } from "@/components/ui/EscapeScope";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import type { TaskRoute } from "@/hooks/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutCancelRun, mutDeleteExperiment, mutSetExperimentArchived } from "@/mutations/projects";
import { m } from "@/paraglide/messages.js";
import { mainChatId } from "@/utils/chat/delegates";
import { archiveActionsByExperiment } from "./ArchiveMenu";
import type { HistoryOrder } from "./ExperimentLineage";
import { ExperimentsClimb, measureClimb } from "./ExperimentsClimb";
import { ExperimentsTable } from "./ExperimentsTable";

export type ExperimentsViewState = ReturnType<typeof useExperimentsView>;

export function useExperimentsView() {
  return useState<{ order: HistoryOrder; lineage: boolean; archived: boolean }>({ order: "lineage", lineage: false, archived: false });
}

export function ExperimentsTab({ route: { projectId, activeSessionId, sessionsQuery }, tabs, viewState: [view, setView] }: {
  route: TaskRoute;
  tabs: RightPaneTabs;
  viewState: ExperimentsViewState;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const experimentsQuery = useQuery(workspace.queries.listExperimentsQuery(projectId));
  const experiments = useMemo(() => experimentsQuery.data ?? [], [experimentsQuery.data]);
  const runsQuery = useQuery(workspace.queries.listRunsQuery(projectId));
  const runs = useMemo(() => runsQuery.data ?? [], [runsQuery.data]);
  const showLineage = view.lineage && view.order === "lineage";
  const triggerRef = useRef<HTMLButtonElement>(null);
  const { open, setOpen, ref: menuRef } = usePopover(triggerRef);
  const scopeUnavailable = !activeSessionId ? m.app_open_task_to_filter()
    : experiments.some((experiment) => !experiment.chatSessionId) ? m.app_filter_unavailable_unattributed() : null;
  const scope = scopeUnavailable ? "project" : tabs.scope;
  const scopedExperiments = useMemo(() => {
    if (scope !== "agent") return experiments;
    const sessions = sessionsQuery.data ?? [];
    return experiments.filter(({ chatSessionId: owner }) => owner && (mainChatId(sessions, owner) ?? owner) === activeSessionId);
  }, [experiments, scope, sessionsQuery.data, activeSessionId]);
  const visibleExperiments = useMemo(
    () => scopedExperiments.filter((experiment) => view.archived || !experiment.archived),
    [scopedExperiments, view.archived],
  );
  const scopedRuns = useMemo(() => {
    if (scope !== "agent") return runs;
    const mine = new Set(scopedExperiments.map((experiment) => experiment.id));
    return runs.filter((run) => mine.has(run.experimentId));
  }, [runs, scopedExperiments, scope]);
  const archiveActions = useMemo(() => archiveActionsByExperiment(experiments), [experiments]);
  const climb = useMemo(() => measureClimb(experiments.filter((experiment) => !experiment.archived), runs), [experiments, runs]);
  const choose = (apply: () => void) => () => {
    apply();
    setOpen(false);
  };

  return (
    <>
      {!climb && <div className="pane-toolbar flex shrink-0 flex-wrap items-center gap-2 bg-background px-3 pt-2.5 pb-2">
        <div className="experiments-toolbar-controls flex w-full items-center gap-1">
          <Tooltip interactive content={m.history_order()}>
            <OptionPicker
              triggerIcon={<ArrowDownWideNarrow size={16} />}
              choices={[
                { id: "lineage", label: m.history_lineage() },
                { id: "oldest", label: m.history_order_oldest() },
                { id: "newest", label: m.history_order_newest() },
              ]}
              value={view.order}
              header={m.history_order()}
              title={m.history_order()}
              variant="bare"
              dropDown
              align="left"
              onSelect={(id) => {
                if (id === "lineage" || id === "oldest" || id === "newest") setView((current) => ({ ...current, order: id }));
              }}
            />
          </Tooltip>
          <Tooltip interactive content={m.history_show_lineage()}>
            <IconButton
              size="small"
              active={showLineage}
              className="[&.active]:text-text"
              disabled={view.order !== "lineage"}
              aria-label={m.history_show_lineage()}
              aria-pressed={showLineage}
              onClick={() => setView((current) => ({ ...current, lineage: !current.lineage }))}
            >
              <GitBranch size={16} />
            </IconButton>
          </Tooltip>
          <div className="option-picker relative inline-flex" ref={menuRef}>
            <Tooltip interactive content={m.app_experiment_filter({ scope: scope === "agent" ? m.app_current_task() : m.app_entire_project() })}>
              <IconButton size="small"
                ref={triggerRef}
                className="experiment-scope-trigger"
                active={scope === "agent"}
                aria-label={m.app_filter_experiments()}
                aria-expanded={open}
                onClick={() => setOpen((current) => !current)}
              >
                <Filter size={16} strokeWidth={2.5} />
              </IconButton>
            </Tooltip>
            {open && (
              <div className="option-menu absolute bottom-[calc(100%_+_8px)] start-0 max-h-95 flex flex-col bg-background border border-border rounded-lg shadow-menu z-50 overflow-hidden min-w-47.5 p-1.5 [&.align-right]:start-auto [&.align-right]:end-0 [&.drop-down]:bottom-auto [&.drop-down]:top-[calc(100%_+_4px)] [&.session-menu]:start-auto [&.session-menu]:end-1.5 [&.session-menu]:top-[calc(100%_-_2px)] [&.session-menu]:min-w-35 drop-down experiment-scope-menu [&_.model-item]:whitespace-nowrap [&_.model-item:disabled]:text-muted [&_.model-item:disabled]:cursor-default [&_.model-item:disabled:hover]:bg-transparent">
                <MenuItem
                  aria-pressed={scope === "agent"}
                  aria-describedby={scopeUnavailable ? elementId("experiment-scope-unavailable") : undefined}
                  disabled={scopeUnavailable !== null}
                  onClick={choose(() => tabs.update({ scope: "agent" }))}
                >
                  <span>{m.app_current_task()}</span>
                  {scope === "agent" && <Check size={14} />}
                </MenuItem>
                {scopeUnavailable && (
                  <p id={elementId("experiment-scope-unavailable")} className="px-2 pb-1 text-xs text-muted">
                    {scopeUnavailable}
                  </p>
                )}
                <MenuItem
                  aria-pressed={scope === "project"}
                  onClick={choose(() => tabs.update({ scope: "project" }))}
                >
                  <span>{m.app_entire_project()}</span>
                  {scope === "project" && <Check size={14} />}
                </MenuItem>
                <div className="my-1 border-t border-border-variant" />
                <MenuItem
                  aria-pressed={view.archived}
                  onClick={choose(() => setView((current) => ({ ...current, archived: !current.archived })))}
                >
                  <span>{m.app_show_archived_experiments()}</span>
                  {view.archived && <Check size={14} />}
                </MenuItem>
              </div>
            )}
          </div>
        </div>
      </div>}
      <div className="pane-content flex-1 min-h-0 relative bg-background">
        {climb ? (
          <ExperimentsClimb
            measured={climb}
            onOpen={(experiment, intent) => tabs.openExperiment(experiment.id, "overview", intent)}
            onOpenLogs={(experiment, runId, intent) => tabs.openExperiment(experiment.id, "terminal", intent, runId)}
          />
        ) : (
          <ExperimentsTable
            showLineage={showLineage}
            order={view.order}
            archiveActions={archiveActions}
            runs={scopedRuns}
            emptyHint={
              !view.archived && scopedExperiments.length > 0 && visibleExperiments.length === 0
                ? m.tree_all_experiments_archived()
                : scope === "agent" && experiments.length > 0
                ? m.app_no_task_experiments()
                : undefined
            }
            experiments={visibleExperiments}
            onOpen={(experiment, intent) => tabs.openExperiment(experiment.id, "overview", intent)}
            onOpenLogs={(experimentId, runId, intent) => tabs.openExperiment(experimentId, "terminal", intent, runId)}
            onOpenCode={(experimentId, intent) => {
              const experiment = experiments.find((item) => item.id === experimentId);
              if (experiment) tabs.openCode(experiment.id, experiment.branchName, "files", intent);
            }}
            onArchive={(id, direction, archived) => mutSetExperimentArchived.run(workspace, { id, projectId }, direction, archived)}
            onDelete={async (id) => { await mutDeleteExperiment.runAsHeadlessPromise(workspace, { id, projectId }, {}); }}
            onCancel={async (id) => { await mutCancelRun.runAsHeadlessPromise(workspace, { id, projectId }, {}); }}
          />
        )}
      </div>
      <EscapeScope enabled={open} onEscape={() => { setOpen(false); triggerRef.current?.focus(); }} />
    </>
  );
}
