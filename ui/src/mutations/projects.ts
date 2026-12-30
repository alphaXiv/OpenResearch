import type { Api } from "@/api/api";
import { monitorBehind } from "@/queries/runMonitorRevision";
import type { Workspace } from "@/hooks/useWorkspace";
import { markLiveUpdate } from "@/queries/live";
import { mutations } from "./client";
import { QueryObserver } from "@tanstack/react-query";
import type * as api from "@/api/api";
import type { CreateProjectReq, LocalExperiment } from "@/api/api.gen";
import type { FlagAnswer } from "@/queries/projects";

function showProject(ws: Workspace, project: api.Project) {
  const { queryKey } = ws.queries.listProjectsQuery();
  markLiveUpdate(ws.queryClient, queryKey, project.id);
  ws.setScopedQueryData(queryKey, (rows) => rows && [...rows.filter((row) => row.id !== project.id), project]);
}

export const mutCreateProject = mutations.define({
  id: "projects/create",
  mutate: (ws: Workspace, project: CreateProjectReq) => ws.api.createProject(project),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess(({ project }) => showProject(ws, project));
  },
  describe: "create the project",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutCreateScratchProject = mutations.define({
  id: "projects/scratch",
  mutate: (ws: Workspace) => ws.api.createScratchProject(),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((project) => showProject(ws, project));
  },
  describe: "start a chat without a project",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutMoveChatToProject = mutations.define({
  id: "projects/from-chat",
  mutate: (ws: Workspace, sessionId: string, body: Parameters<Api["moveChatToProject"]>[1]) => ws.api.moveChatToProject(sessionId, body),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((result) => { if (!result.pending) showProject(ws, result.project); });
  },
  key: ({ args: [ws, sessionId] }) => [ws.identity, sessionId],
  describe: "create the project",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutImportSharedProject = mutations.define({
  id: "projects/import",
  mutate: (ws: Workspace, path: string, source: api.SharedSource, onProgress: (progress: api.OperationProgress) => void) =>
    ws.api.importSharedProject(path, source, onProgress),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess(({ project }) => showProject(ws, project));
  },
  describe: "open the shared project",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutUpdateProject = mutations.define({
  id: "projects/update",
  mutate: (ws: Workspace, projectId: string, changes: Parameters<Api["updateProject"]>[1]) => ws.api.updateProject(projectId, changes),
  optimistic({ helpers, args: [ws, projectId, changes], onSuccess }) {
    const options = ws.queries.listProjectsQuery();
    helpers(ws.queryClient).arrayUpdate(options, {
      filter: (row) => row.id === projectId,
      update: (row) => ({ ...row, ...changes, icon: changes.icon === null ? undefined : changes.icon ?? row.icon }),
    });
    onSuccess((saved) => {
      markLiveUpdate(ws.queryClient, options.queryKey, saved.id);
      ws.setScopedQueryData(options.queryKey, (rows) => rows?.map((row) => row.id === saved.id ? saved : row));
    });
  },
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId],
  describe: "update the project",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutDeleteProject = mutations.define({
  id: "projects/delete",
  mutate: (ws: Workspace, projectId: string, deleteArtifacts: boolean) => 
    ws.call("projects.delete", { id: projectId }, { deleteArtifacts }).then((r) => {
      ws.invalidation.removeProject(projectId);
      return r.artifactsError ?? undefined;
    }),
  optimistic: () => {},
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId],
  describe: "delete the project",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutPublishProject = mutations.define({
  id: "projects/publish",
  mutate: (ws: Workspace, projectId: string, choice: api.ShareChoice, onProgress: (progress: api.OperationProgress) => void) =>
    ws.api.publishProject(projectId, choice, onProgress),
  optimistic({ args: [ws, projectId], onSuccess }) {
    onSuccess(({ sharedProject }) =>
      ws.setScopedQueryData(ws.queries.getProjectLinkQuery(projectId).queryKey, { signedIn: true, sharedProject }));
  },
  key: ({ args: [ws, projectId] }) => [ws.identity, projectId],
  describe: "publish the project",
  describeResult: null,
  refetchOnSuccess: false,
});

type ExperimentRef = Pick<LocalExperiment, "id" | "projectId">;

export const mutSetExperimentArchived = mutations.define({
  id: "projects/experiment-archived",
  mutate: (ws: Workspace, experiment: ExperimentRef, direction: "ancestors" | "descendants" | "only", archived: boolean) =>
    ws.call("experiments.archive", { id: experiment.id }, { direction, archived }),
  optimistic({ helpers, args: [ws, experiment, direction, archived], onSuccess }) {
    const options = ws.queries.listExperimentsQuery(experiment.projectId);
    if (direction === "only") {
      helpers(ws.queryClient).arrayUpdate(options, {
        filter: (row) => row.id === experiment.id,
        update: (row) => ({ ...row, archived }),
      });
    }
    onSuccess(({ ids }) => {
      for (const id of ids) markLiveUpdate(ws.queryClient, options.queryKey, id);
      ws.setScopedQueryData(options.queryKey, (rows) => rows?.map((row) => ids.includes(row.id) ? { ...row, archived } : row));
    });
  },
  key: ({ args: [ws, experiment] }) => [ws.identity, experiment.projectId],
  describe: "archive experiments",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutDeleteExperiment = mutations.define({
  id: "projects/experiment-delete",
  mutate: (ws: Workspace, experiment: ExperimentRef) => ws.call("experiments.delete", { id: experiment.id }, null),
  optimistic({ helpers, args: [ws, experiment] }) {
    const cache = helpers(ws.queryClient);
    cache.arrayRemove(ws.queries.listExperimentsQuery(experiment.projectId), (row) => row.id === experiment.id);
    cache.arrayRemove(ws.queries.listRunsQuery(experiment.projectId), (run) => run.experimentId === experiment.id);
  },
  key: ({ args: [ws, experiment] }) => [ws.identity, experiment.projectId],
  describe: "delete the experiment",
  describeResult: null,
  refetchOnSuccess: true,
});

export const mutCancelRun = mutations.define({
  id: "projects/run-cancel",
  mutate: (ws: Workspace, run: Pick<api.Run, "id" | "projectId">) => ws.call("runs.cancel", { id: run.id }, null),
  optimistic({ helpers, args: [ws, run] }) {
    const cache = helpers(ws.queryClient);
    cache.arrayUpdate(ws.queries.listRunsQuery(run.projectId), {
      filter: (row) => row.id === run.id,
      update: (row) => ({ ...row, cancelling: true }),
    });
    cache.updateExisting(ws.queries.listChatShownRunsQuery(), (shown) => ({
      ...shown,
      runs: shown.runs.map((item) => item.run.id === run.id ? { ...item, run: { ...item.run, cancelling: true } } : item),
    }));
  },
  key: ({ args: [ws, run] }) => [ws.identity, run.id],
  describe: "stop the run",
  describeResult: null,
  refetchOnSuccess: true,
});

export const mutDismissShownRun = mutations.define({
  id: "chat/shown-run-dismiss",
  mutate: (ws: Workspace, sessionId: string, runId: string) => ws.call("chats.dismissShownRun", { id: sessionId, run_id: runId }, null),
  optimistic({ helpers, args: [ws, sessionId, runId] }) {
    helpers(ws.queryClient).updateExisting(ws.queries.listChatShownRunsQuery(), (shown) => ({
      ...shown,
      runs: shown.runs.filter((item) => item.sessionId !== sessionId || item.run.id !== runId),
    }));
  },
  key: ({ args: [ws, , runId] }) => [ws.identity, runId],
  describe: "dismiss the run",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutLookNow = mutations.define({
  id: "runs/look-now",
  mutate: (ws: Workspace, runId: string) => ws.call("runs.look", { id: runId }, null),
  optimistic: () => {},
  key: ({ args: [ws, runId] }) => [ws.identity, runId, "look"],
  describe: "look at the run now",
  describeResult: null,
  refetchOnSuccess: false,
});

const mutFlagChoice = mutations.define({
  id: "runs/flag-choice",
  mutate: (ws: Workspace, run: Pick<api.Run, "id">, flagId: string, choice: "stop" | "keep" | "ask", requestId: string) =>
    ws.api.chooseRunFlag(run.id, { flagId, choice, requestId }),
  optimistic({ args: [ws, run], onSuccess }) {
    const monitor = ws.queries.getRunMonitorQuery(run.id);
    const shown = ws.queries.listChatShownRunsQuery();
    onSuccess(({ flag, run: saved }) => {
      const summary = saved.monitor;
      ws.setScopedQueryData(monitor.queryKey, (current) => {
        if (!current || current.flagId !== flag.id || !monitorBehind(summary, current)) return current;
        const flags = current.flags.map((record) => record.id === flag.id ? flag : record);
        return { ...current, flagId: summary?.flag?.id ?? null, flags };
      });
      ws.setScopedQueryData(shown.queryKey, (current) => current && {
        ...current,
        runs: current.runs.map((item) => {
          if (item.run.id !== saved.id || item.run.updatedAt > saved.updatedAt) return item;
          const currentSummary = item.run.monitor;
          const latestSummary = currentSummary && (!summary || monitorBehind(currentSummary, summary)) ? currentSummary : summary;
          return { ...item, run: { ...saved, monitor: latestSummary } };
        }),
      });
    });
  },
  key: ({ args: [ws, run] }) => [ws.identity, run.id, "flag"],
  describe: "answer the flag",
  describeResult: null,
  refetchOnSuccess: false,
});

export async function chooseFlag(ws: Workspace, run: Pick<api.Run, "id">, flagId: string, choice: FlagAnswer, onRefused?: () => void, handback?: number | null) {
  const options = ws.queries.flagChoiceQuery(run.id, flagId);
  const { queryKey } = options;
  const current = ws.queryClient.getQueryData(queryKey);
  if (current?.sending) return;

  const previous = current?.requests[choice];
  const after = choice === "ask" ? handback ?? undefined : undefined;
  const requestId = previous && previous.after === after ? previous.id : crypto.randomUUID();
  const requests = { ...current?.requests, [choice]: { id: requestId, after } };
  ws.setScopedQueryData(queryKey, { sending: choice, requests, error: null });
  // Observed until the server answers, so the lock is never collected while its request is out.
  const release = new QueryObserver(ws.queryClient, options).subscribe(() => {});
  try {
    await mutFlagChoice.runAsHeadlessPromise(ws, run, flagId, choice, requestId, {});
    const remaining = { ...requests };
    delete remaining[choice];
    ws.setScopedQueryData(queryKey, { sending: null, requests: remaining, error: null });
  } catch (error) {
    const detail = onRefused ? (error instanceof Error ? error.message : String(error)) : null;
    ws.setScopedQueryData(queryKey, { sending: null, requests, error: detail });
    if (!onRefused) throw error;
    onRefused();
  } finally {
    release();
  }
}

export const mutCleanupRun = mutations.define({
  id: "projects/run-cleanup",
  mutate: (ws: Workspace, runId: string) => ws.call("runs.cleanup", { id: runId }, null),
  optimistic: () => {},
  key: ({ args: [ws, runId] }) => [ws.identity, runId],
  describe: "stop the run's leftover job",
  describeResult: null,
  refetchOnSuccess: false,
});

export const mutAbandonRun = mutations.define({
  id: "projects/run-abandon",
  mutate: (ws: Workspace, runId: string) => ws.api.abandonRun(runId),
  optimistic({ args: [ws], onSuccess }) {
    onSuccess((saved) => {
      const options = ws.queries.listRunsQuery(saved.projectId);
      markLiveUpdate(ws.queryClient, options.queryKey, saved.id);
      ws.setScopedQueryData(options.queryKey, (rows) => rows?.map((row) => row.id === saved.id ? saved : row));
    });
  },
  key: ({ args: [ws, runId] }) => [ws.identity, runId],
  describe: "abandon the run",
  describeResult: null,
  refetchOnSuccess: false,
});
