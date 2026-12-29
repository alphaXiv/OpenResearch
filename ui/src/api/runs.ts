import { routePath } from "./apiPath";
import { LogPageUnavailable } from "./logWindow";
import type { ApiRun, ProjectRuns } from "./api.gen";
import type { Instance, LogIdent, LogPage, Run, SessionExperiment } from "./api";
import type { WorkspaceClient } from "./client";
import type { Requests } from "./requests";
import { isFlag, isRunMonitor, toRun } from "./wire";
import type { ChartEdit, RunMonitor } from "./runMonitorTypes";

export const withRun = <T extends { run: ApiRun }>(item: T) => ({ ...item, run: toRun(item.run) });

export function createRunsApi(client: WorkspaceClient, { read, json, writeJson, request, call }: Requests) {
  const { workspaceScope, isCurrentScope, url, request: fetch } = client;

  function trackioRunUrl(trackio: ProjectRuns | undefined, runId: string, embed?: { theme: string }) {
    if (!trackio?.dashboardUrl || !trackio.runs.includes(runId)) return null;
    const query = new URLSearchParams({ project: trackio.project, runs: runId });
    if (trackio.dashboardSign) query.set("__sign", trackio.dashboardSign);
    if (embed) {
      query.set("sidebar", "hidden");
      query.set("navbar", "hidden");
      query.set("__theme", embed.theme);
    }
    return `${trackio.dashboardUrl}/?${query}`;
  }

  const runImageUrl = (runId: string, path: string, version: string) =>
    url(`${routePath("runs.media", { id: runId })}?path=${encodeURIComponent(path)}&v=${encodeURIComponent(version)}`);

  const listExperiments = (projectId: string, signal?: AbortSignal) =>
    call("experiments.list", { id: projectId }, null, signal).then((r) => r.experiments);

  const getSessionExperiments = (sessionId: string, signal?: AbortSignal) =>
    call("chats.experiments", { id: sessionId }, null, signal).then((r) => r.experiments.map((row): SessionExperiment => ({
      ...row, currentRun: row.currentRun && toRun(row.currentRun),
    })));

  const deleteExperiment = (id: string) =>
    call("experiments.delete", { id }, null);
  const setExperimentArchived = (id: string, direction: "ancestors" | "descendants" | "only", archived: boolean) =>
    call("experiments.archive", { id }, { direction, archived });

  const listRuns = (projectId: string, signal?: AbortSignal) =>
    call("runs.byProject", { id: projectId }, {}, signal).then((r): Run[] => r.runs.map(toRun));

  const listInstances = () =>
    call("instances.list", null, null).then((r): Instance[] => r.instances.map(toRun));

  const cancelRun = (runId: string) =>
    call("runs.cancel", { id: runId }, null).then(() => undefined);

  const cleanupRun = (runId: string) =>
    call("runs.cleanup", { id: runId }, null).then(() => undefined);

  const abandonRun = (runId: string) => call("runs.abandon", { id: runId }, null).then((run): Run => toRun(run));

  async function fetchLogPage(runId: string, start: number, end: number, ident: LogIdent | null, signal?: AbortSignal): Promise<LogPage> {
    const response = await request("runs.log", { id: runId }, { start, end, ident }, { signal });
    if (response.status === 503) {
      const body: unknown = await response.clone().json().catch(() => null);
      if (typeof body === "object" && body !== null && "since" in body && typeof body.since === "number" && "contact" in body && (body.contact === "unreachable" || body.contact === "needs_auth")) {
        const host = "host" in body && typeof body.host === "string" ? body.host : null;
        throw new LogPageUnavailable(host, body.since, body.contact);
      }
    }
    return json(response, "runs.log");
  }

  const getRunDiff = (runId: string, signal?: AbortSignal) => call("runs.diff", { id: runId }, null, signal);

  const getExperimentDiff = (experimentId: string, signal?: AbortSignal) =>
    call("experiments.diff", { id: experimentId }, null, signal);

  const getTrackioRuns = (projectId: string, signal?: AbortSignal) =>
    call("trackio.projectRuns", { id: projectId }, null, signal);

  const getTrackioRunMetrics = (projectId: string, runId: string, signal?: AbortSignal) =>
    call("trackio.runMetrics", { id: projectId, run: runId }, null, signal);

  const trackioPreflight = () => call("trackio.preflight", null, null);

  const listChatActiveRuns = (signal?: AbortSignal) =>
    call("chats.activeRuns", null, null, signal).then((runs) => runs.map(withRun));

  const listChatShownRuns = async (signal?: AbortSignal) => {
    const response = await request("chats.shownRuns", null, { includeFailures: true }, { signal });
    if (response.status === 404) return null;
    const data = await json(response, "chats.shownRuns");
    return Array.isArray(data) ? { runs: data.map(withRun) } : { ...data, runs: data.runs.map(withRun) };
  };

  const toRunMonitor = (monitor: unknown): RunMonitor => {
    if (!isRunMonitor(monitor)) throw new Error("OpenResearch sent a run monitor this page can't read");
    return monitor;
  };

  const getRunMonitor = async (runId: string, held?: RunMonitor, signal?: AbortSignal) => {
    const headers = held && { "if-none-match": `"${held.generation}:${held.rev}"` };
    const response = await fetch(routePath("runs.monitor", { id: runId }), { headers, signal });
    return held && response.status === 304 ? held : toRunMonitor(await json(response, "runs.monitor"));
  };

  const editRunChart = ({ runId, viewFrom }: Pick<RunMonitor, "runId" | "viewFrom">, block: number, edit: ChartEdit) => {
    const scope = workspaceScope();
    return writeJson("PATCH", routePath("runs.view.chart", { id: runId }), {
      markup: viewFrom.markup, isDefault: viewFrom.isDefault, block, edit,
    }).then(read).finally(() => {
      if (!isCurrentScope(scope)) return;
      const { queryClient } = client;
      for (const [queryKey, data] of queryClient.getQueriesData<RunMonitor>({ queryKey: [...scope, "getRunMonitor"] })) {
        if (data?.viewFrom.experimentId === viewFrom.experimentId) {
          void queryClient.invalidateQueries({ queryKey, exact: true });
        }
      }
    });
  };

  const chooseRunFlag = (runId: string, choice: { flagId: string; choice: "stop" | "keep" | "ask"; requestId: string }) =>
    call("runs.flag", { id: runId }, choice).then(({ flag, run }) => {
      if (!isFlag(flag)) throw new Error("The answered flag can't be read");
      return { flag, run: toRun(run) };
    });

  const lookNow = (runId: string) =>
    call("runs.look", { id: runId }, null);

  const dismissShownRun = (sessionId: string, runId: string) =>
    call("chats.dismissShownRun", { id: sessionId, run_id: runId }, null);

  return {
    trackioRunUrl,
    runImageUrl,
    listExperiments,
    getSessionExperiments,
    deleteExperiment,
    setExperimentArchived,
    listRuns,
    listInstances,
    cancelRun,
    cleanupRun,
    abandonRun,
    fetchLogPage,
    getRunDiff,
    getExperimentDiff,
    getTrackioRuns,
    getTrackioRunMetrics,
    trackioPreflight,
    listChatActiveRuns,
    listChatShownRuns,
    getRunMonitor,
    editRunChart,
    dismissShownRun,
    lookNow,
    chooseRunFlag,
  };
}
