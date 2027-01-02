import { WorkspaceEmptyState } from "@/components/layout/WorkspaceEmptyState";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { FlaskConical, CircleStop, FolderTree, Terminal } from "lucide-react";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { backendDetail, backendKind, fmtNumber, type Run } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import { runActive, runDisplay, runStoppable } from "@/utils/runs/runDisplay";
import { StatusBadge } from "./StatusBadge";
import { RunTiming } from "./RunTiming";
import { tabOpenGestureHandlers, type TabOpenIntent } from "@/utils/tabPreview";
import { IconButton, Tooltip } from "@/components/ui";
import { confirmStop } from "@/utils/runs/confirmStop";
import { useWorkspace } from "@/hooks/useWorkspace";
import { ArchiveMenu, type ArchiveActions } from "./ArchiveMenu";
import { Rail, type HistoryOrder, type Placed } from "./ExperimentLineage";
import { buildHistoryNodes, laneCount, layoutChronological, layoutLineage } from "@/utils/runs/experimentLineageModel";

const NO_HIGHLIGHT = new Set<string>();

export function ExperimentsTable({
  runs,
  experiments,
  showLineage,
  order,
  archiveActions,
  emptyHint,
  onOpen,
  onOpenLogs,
  onOpenCode,
  onArchive,
  onDelete,
  onCancel,
}: {
  runs: Run[];
  experiments: LocalExperiment[];
  showLineage: boolean;
  order: HistoryOrder;
  archiveActions: Map<string, ArchiveActions>;
  emptyHint?: string;
  onOpen: (experiment: LocalExperiment, intent: TabOpenIntent) => void;
  onOpenLogs: (experimentId: string, runId: string, intent: TabOpenIntent) => void;
  onOpenCode: (experimentId: string, intent: TabOpenIntent) => void;
  onArchive: (id: string, direction: "ancestors" | "descendants" | "only", archived: boolean) => void;
  onDelete: (id: string) => void | Promise<void>;
  onCancel: (runId: string) => Promise<void>;
}) {
  const { dialogs } = useWorkspace();
  const listRef = useRef<HTMLDivElement>(null);
  const [placed, setPlaced] = useState<Placed[]>([]);
  const rows = useMemo(() => {
    const group = { key: "table", title: "", nodes: buildHistoryNodes(experiments, runs) };
    return order === "lineage" ? layoutLineage(group) : layoutChronological(group, order === "newest");
  }, [experiments, runs, order]);
  const railWidth = 15 + 14 * laneCount(rows) + 8;
  const lastPlaced = placed.at(-1);

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return undefined;
    const elements = [...list.children].filter((child) => child instanceof HTMLDivElement);
    const measure = () => {
      setPlaced(rows.flatMap((row, index) => {
        const element = elements.at(index);
        if (!element) return [];
        const top = element.offsetTop;
        const height = element.offsetHeight;
        return [{ row, top, height, y: top + height / 2 }];
      }));
    };
    const observer = new ResizeObserver(measure);
    for (const element of elements) observer.observe(element);
    measure();
    return () => observer.disconnect();
  }, [rows]);
  const runsByExperiment = new Map<string, Run[]>();
  for (const run of runs) {
    const experimentRuns = runsByExperiment.get(run.experimentId);
    if (experimentRuns) experimentRuns.push(run);
    else runsByExperiment.set(run.experimentId, [run]);
  }
  for (const experimentRuns of runsByExperiment.values()) {
    experimentRuns.sort((a, b) => b.createdAt - a.createdAt);
  }

  if (rows.length === 0) {
    return (
      <WorkspaceEmptyState
        icon={FlaskConical}
        title={emptyHint ?? m.experiments_none_yet()}
        description={emptyHint ? undefined : m.experiments_empty_description()}
      />
    );
  }

  return (
    <div className="experiments-table-wrap absolute inset-0 overflow-auto bg-background @container">
      <div ref={listRef} data-keyboard-list className="experiments-table relative w-full text-sm bg-background" role="list" aria-label={m.experiments_table_experiments()}>
        {showLineage && <Rail placed={placed} height={lastPlaced ? lastPlaced.top + lastPlaced.height : 0} path={NO_HIGHLIGHT} selectedId={null} />}
        {rows.map((row) => {
          if (row.kind !== "experiment") return null;
          const { experiment } = row.node;
          const experimentRuns = runsByExperiment.get(experiment.id) ?? [];
          const latestRun = experimentRuns.at(0) ?? null;
          const liveRun = experimentRuns.find((run) => runActive(run.status));
          const logsRun = liveRun ?? latestRun;
          const archive = archiveActions.get(experiment.id);
          const display = logsRun ? runDisplay(logsRun) : { status: "idle" };

          return (
            <div
              key={experiment.id}
              style={{ paddingLeft: showLineage ? railWidth + 12 : 20 }}
              className="experiment-table-group grid min-h-11 grid-cols-[minmax(0,_1fr)_9.5rem_4rem_11.5rem_7.75rem] [grid-template-areas:'name_status_attempts_latest_actions'] items-center gap-x-3 gap-y-1 py-2 pe-3 border-b border-b-divider-subtle bg-background cursor-pointer [&:hover]:bg-surface [&:last-child]:border-b-0 @max-3xl:grid-cols-[minmax(0,_1fr)_auto] @max-3xl:[grid-template-areas:'name_actions'_'meta_meta']"
              role="listitem"
              onClick={() => onOpen(experiment, "preview")}
              onDoubleClick={() => onOpen(experiment, "keepOpen")}
              onAuxClick={(event) => {
                if (event.button !== 1) return;
                event.preventDefault();
                onOpen(experiment, "keepOpen");
              }}
            >
              <div className="experiment-table-name [grid-area:name] min-w-0">
                <button
                  type="button"
                  data-keyboard-item
                  className="experiment-table-title line-clamp-2 w-full overflow-hidden text-text font-medium text-start"
                  {...tabOpenGestureHandlers<HTMLButtonElement>((intent) =>
                    onOpen(experiment, intent),
                  { stopPropagation: true })}
                >
                  {experiment.title || experiment.slug}
                </button>
                {logsRun && backendKind(logsRun.backend) === "kaggle_job" && (
                  <div className="truncate text-xs text-subtext">
                    {m.kaggle_title()} · <bdi dir="ltr">{backendDetail(logsRun.backend)}</bdi>
                  </div>
                )}
                {experiment.archived && <span className="text-muted text-xs">{m.tree_archived()}</span>}
              </div>
              {/* Columns when wide; one full-width line under the title when narrow, clear of the actions. */}
              <div className="experiment-table-meta contents @max-3xl:flex @max-3xl:[grid-area:meta] @max-3xl:min-w-0 @max-3xl:items-center @max-3xl:gap-x-3">
                <div className="experiment-table-status [grid-area:status] min-w-0">
                  <StatusBadge {...display} className="max-w-full" />
                </div>
                <div className="experiment-run-summary [grid-area:attempts] flex items-center gap-2 whitespace-nowrap text-sm text-subtext">
                  <span>{experimentRuns.length === 1 ? m.experiments_one_run() : m.experiments_run_count({ count: fmtNumber(experimentRuns.length) })}</span>
                </div>
                <div className="experiment-table-latest [grid-area:latest] min-w-0 text-xs text-subtext">
                  {latestRun ? <RunTiming run={latestRun} className="grid grid-cols-[minmax(max-content,_6rem)_minmax(0,_1fr)] @max-lg:grid-cols-1" /> : "–"}
                </div>
              </div>
              <div
                className="experiment-table-actions [grid-area:actions] flex items-center justify-end gap-1"
                role="group"
                aria-label={m.a11y_actions_for({ name: experiment.title || experiment.slug })}
                onClick={(event) => event.stopPropagation()}
                onDoubleClick={(event) => event.stopPropagation()}
                onAuxClick={(event) => event.stopPropagation()}
              >
                <Tooltip interactive content={logsRun ? m.experiments_open_logs() : m.experiments_no_runs_yet()}>
                  <IconButton
                    size="small"
                    disabled={!logsRun}
                    aria-label={m.experiments_table_logs()}
                    {...tabOpenGestureHandlers<HTMLButtonElement>((intent) => {
                      if (logsRun) onOpenLogs(experiment.id, logsRun.id, intent);
                    }, { stopPropagation: true })}
                  >
                    <Terminal size={16} />
                  </IconButton>
                </Tooltip>
                <Tooltip interactive content={m.experiments_table_code()}>
                  <IconButton
                    size="small"
                    aria-label={m.a11y_browse_code_on({ branch: ltr(experiment.branchName) })}
                    {...tabOpenGestureHandlers<HTMLButtonElement>((intent) =>
                      onOpenCode(experiment.id, intent),
                    { stopPropagation: true })}
                  >
                    <FolderTree size={16} />
                  </IconButton>
                </Tooltip>
                {liveRun && runStoppable(liveRun) && (
                  <Tooltip interactive content={m.experiments_stop_run()}>
                    <IconButton
                      size="small"
                      variant="filled"
                      aria-label={m.common_stop()}
                      aria-haspopup="dialog"
                      onClick={() => confirmStop(dialogs, experiment.title || experiment.slug, () => onCancel(liveRun.id))}
                    >
                      <CircleStop size={16} />
                    </IconButton>
                  </Tooltip>
                )}
                {archive && (
                  <Tooltip interactive content={m.tree_archive_manage()}>
                    <ArchiveMenu
                      compact
                      id={experiment.id}
                      name={experiment.title || experiment.slug}
                      actions={archive}
                      onArchive={onArchive}
                      onDelete={onDelete}
                    />
                  </Tooltip>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
