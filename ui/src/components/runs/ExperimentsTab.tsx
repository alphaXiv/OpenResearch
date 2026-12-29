import { useCallback, useContext, useMemo, type RefObject } from "react";
import { ArrowDownWideNarrow, Check, Filter, GitBranch } from "lucide-react";
import type { ChatSession, Run } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import { OptionPicker, type usePopover } from "@/components/chat/ModelPicker";
import type { CodeView } from "@/components/files/CodeTab";
import { IconButton, MenuItem, Tooltip } from "@/components/ui";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import type { useExperimentTableView } from "@/hooks/useExperimentTableView";
import { useScopedExperiments } from "@/hooks/useScopedExperiments";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutSetExperimentArchived, mutDeleteExperiment, mutCancelRun } from "@/mutations/projects";
import type { TabOpenIntent } from "@/utils/tabPreview";
import { archiveActionsByExperiment } from "./ArchiveMenu";
import type { ExperimentView } from "./DetailDrawer";
import { ExperimentsClimb, measureClimb } from "./ExperimentsClimb";
import { ExperimentsTable } from "./ExperimentsTable";

export function ExperimentsTab({ projectId, activeSessionId, sessions, experiments, runs, scope, setScope, scopeMenu, scopeTriggerRef, tableView, openExperimentTab, openCodeTabForExperiment }: {
  projectId: string;
  activeSessionId: string | null;
  sessions: ChatSession[] | undefined;
  experiments: LocalExperiment[];
  runs: Run[];
  scope: "agent" | "project";
  setScope: (scope: "agent" | "project") => void;
  scopeMenu: ReturnType<typeof usePopover>;
  scopeTriggerRef: RefObject<HTMLButtonElement | null>;
  tableView: ReturnType<typeof useExperimentTableView>;
  openExperimentTab: (id: string, view: ExperimentView, intent: TabOpenIntent, runId?: string) => void;
  openCodeTabForExperiment: (experimentId: string, branch: string, view: CodeView, intent: TabOpenIntent) => void;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const { open: scopeMenuOpen, setOpen: setScopeMenuOpen, ref: scopeMenuRef } = scopeMenu;
  const { showTableLineage, setShowTableLineage, tableOrder, setTableOrder, showArchivedExperiments, setShowArchivedExperiments } = tableView;
  const { allExperimentsAttributed, effectiveScope, scopedExperiments, visibleScopedExperiments, scopedRuns } = useScopedExperiments({
    activeSessionId, sessions, experiments, runs, scope, showArchivedExperiments,
  });
  const archiveActions = useMemo(() => archiveActionsByExperiment(experiments), [experiments]);
  const archiveExperiment = useCallback((id: string, direction: Parameters<typeof mutSetExperimentArchived.run>[2], archived: boolean) => {
    mutSetExperimentArchived.run(workspace, { id, projectId }, direction, archived);
  }, [workspace, projectId]);
  const deleteExperimentNode = useCallback(async (id: string) => {
    await mutDeleteExperiment.runAsHeadlessPromise(workspace, { id, projectId }, {});
  }, [workspace, projectId]);
  const cancelRun = useCallback(async (runId: string) => {
    await mutCancelRun.runAsHeadlessPromise(workspace, { id: runId, projectId }, {});
  }, [workspace, projectId]);
  const climb = useMemo(() => measureClimb(experiments.filter((experiment) => !experiment.archived), runs), [experiments, runs]);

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
              value={tableOrder}
              header={m.history_order()}
              title={m.history_order()}
              variant="bare"
              dropDown
              align="left"
              onSelect={(id) => {
                if (id === "lineage" || id === "oldest" || id === "newest") setTableOrder(id);
              }}
            />
          </Tooltip>
          <Tooltip interactive content={m.history_show_lineage()}>
            <IconButton
              size="small"
              active={showTableLineage && tableOrder === "lineage"}
              className="[&.active]:text-text"
              disabled={tableOrder !== "lineage"}
              aria-label={m.history_show_lineage()}
              aria-pressed={showTableLineage && tableOrder === "lineage"}
              onClick={() => setShowTableLineage((show) => !show)}
            >
              <GitBranch size={16} />
            </IconButton>
          </Tooltip>
          <div className="option-picker relative inline-flex" ref={scopeMenuRef}>
            <Tooltip interactive content={m.app_experiment_filter({ scope: effectiveScope === "agent" ? m.app_current_task() : m.app_entire_project() })}>
              <IconButton size="small"
                ref={scopeTriggerRef}
                className="experiment-scope-trigger"
                active={effectiveScope === "agent"}
                aria-label={m.app_filter_experiments()}
                aria-expanded={scopeMenuOpen}
                onClick={() => setScopeMenuOpen((open) => !open)}
              >
                <Filter size={16} strokeWidth={2.5} />
              </IconButton>
            </Tooltip>
            {scopeMenuOpen && (
              <div className="option-menu absolute bottom-[calc(100%_+_8px)] start-0 max-h-95 flex flex-col bg-background border border-border rounded-lg shadow-menu z-50 overflow-hidden min-w-47.5 p-1.5 [&.align-right]:start-auto [&.align-right]:end-0 [&.drop-down]:bottom-auto [&.drop-down]:top-[calc(100%_+_4px)] [&.session-menu]:start-auto [&.session-menu]:end-1.5 [&.session-menu]:top-[calc(100%_-_2px)] [&.session-menu]:min-w-35 drop-down experiment-scope-menu [&_.model-item]:whitespace-nowrap [&_.model-item:disabled]:text-muted [&_.model-item:disabled]:cursor-default [&_.model-item:disabled:hover]:bg-transparent">
                <MenuItem
                  aria-pressed={effectiveScope === "agent"}
                  aria-describedby={!activeSessionId || !allExperimentsAttributed ? elementId("experiment-scope-unavailable") : undefined}
                  disabled={!activeSessionId || !allExperimentsAttributed}
                  onClick={() => {
                    setScope("agent");
                    setScopeMenuOpen(false);
                  }}
                >
                  <span>{m.app_current_task()}</span>
                  {effectiveScope === "agent" && <Check size={14} />}
                </MenuItem>
                {(!activeSessionId || !allExperimentsAttributed) && (
                  <p id={elementId("experiment-scope-unavailable")} className="px-2 pb-1 text-xs text-muted">
                    {!activeSessionId ? m.app_open_task_to_filter() : m.app_filter_unavailable_unattributed()}
                  </p>
                )}
                <MenuItem
                  aria-pressed={effectiveScope === "project"}
                  onClick={() => {
                    setScope("project");
                    setScopeMenuOpen(false);
                  }}
                >
                  <span>{m.app_entire_project()}</span>
                  {effectiveScope === "project" && <Check size={14} />}
                </MenuItem>
                <div className="my-1 border-t border-border-variant" />
                <MenuItem
                  aria-pressed={showArchivedExperiments}
                  onClick={() => {
                    setShowArchivedExperiments((show) => !show);
                    setScopeMenuOpen(false);
                  }}
                >
                  <span>{m.app_show_archived_experiments()}</span>
                  {showArchivedExperiments && <Check size={14} />}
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
            onOpen={(experiment, intent) => {
              openExperimentTab(experiment.id, "overview", intent);
            }}
            onOpenLogs={(experiment, runId, intent) => {
              openExperimentTab(experiment.id, "terminal", intent, runId);
            }}
          />
        ) : (
          <ExperimentsTable
            showLineage={showTableLineage && tableOrder === "lineage"}
            order={tableOrder}
            archiveActions={archiveActions}
            runs={scopedRuns}
            emptyHint={
              !showArchivedExperiments && scopedExperiments.length > 0 && visibleScopedExperiments.length === 0
                ? m.tree_all_experiments_archived()
                : effectiveScope === "agent" && experiments.length > 0
                ? m.app_no_task_experiments()
                : undefined
            }
            experiments={visibleScopedExperiments}
            onOpen={(experiment, intent) => {
              openExperimentTab(experiment.id, "overview", intent);
            }}
            onOpenLogs={(experimentId, runId, intent) => {
              openExperimentTab(experimentId, "terminal", intent, runId);
            }}
            onOpenCode={(experimentId, intent) => {
              const experiment = experiments.find((item) => item.id === experimentId);
              if (experiment)
                openCodeTabForExperiment(
                  experiment.id,
                  experiment.branchName,
                  "files",
                  intent,
                );
            }}
            onArchive={archiveExperiment}
            onDelete={deleteExperimentNode}
            onCancel={cancelRun}
          />
        )}
      </div>
    </>
  );
}
