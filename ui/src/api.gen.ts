export type ApiError = { error: string };

export type ErrorDetail = { error: string; code: FileChangedCode; currentVersion?: string | null; exists: boolean } | { error: string; code: UnlistedCode } | { error: string; host?: string | null; since: number; contact: string } | { error: string; fields: Record<string, string[]> } | { error: string; notBefore: number } | { error: string };

export type FileChangedCode = "fileChanged";

export type HarnessAuthState = "ready" | "needsLogin" | "unknown" | "unsupported";

export type HealthOutput = { ok: boolean; version: string; dashboardProtocol: number; instanceId?: string | null };

export type MoveOutcome = { path: string; oldPathLeft?: string | null };

export type MovePhase = "preparing" | "copying" | "verifying" | "finalizing";

export type MoveProgress = { phase: MovePhase; copiedBytes: number; totalBytes: number };

export type ProjectList = { projects: ProjectView[] };

export type ProjectView = { id: string; name: string; slug: string; githubOwner: string; githubRepo: string; githubSyncEnabled: boolean; baselineBranch: string; repoPath: string; runCommand?: string | null; paperId?: string | null; icon?: unknown; proposal?: string | null; createdAt: number; updatedAt: number; artifactsDir: string; filesDir: string; path: string; githubEnabled: boolean; scratch: boolean; unnamed: boolean; githubUrl?: string | null };

export type UiEvent = { event: "resync.required"; data: Record<string, unknown> } | { event: "run.updated"; data: { run: unknown } } | { event: "run.monitor"; data: unknown } | { event: "run.log"; data: { runId: string; dataBase64: string; offset: number; generation?: string | null } } | { event: "experiment.updated"; data: { experiment: unknown } } | { event: "project.updated"; data: { project: unknown } } | { event: "files.updated"; data: { projectId: string } } | { event: "host.updated"; data: unknown } | { event: "chat.runs"; data: Record<string, unknown> } | { event: "chat.session"; data: { session: unknown } } | { event: "chat.session.deleted"; data: { sessionId: string } } | { event: "chat.message"; data: { sessionId: string; message: unknown } } | { event: "chat.busy"; data: { sessionId: string; busy: boolean } } | { event: "chat.background"; data: { sessionId: string } } | { event: "chat.usage"; data: { sessionId: string; usage: unknown } } | { event: "chat.queued"; data: { sessionId: string; items: unknown } } | { event: "chat.branch"; data: { sessionId: string; activeLeafId?: string | null } } | { event: "chat.report"; data: { sessionId: string; report: unknown } } | { event: "chat.sidebar"; data: { cards: unknown[]; totals: unknown } } | { event: "swarm.updated"; data: { swarmId: string; sessionId: string; projectId: string; status: string } } | { event: "harness.auth"; data: { harness: string; authState: HarnessAuthState } } | { event: "harness.catalog"; data: Record<string, unknown> } | { event: "usage.changed"; data: Record<string, unknown> } | { event: "datadir.move.progress"; data: MoveProgress } | { event: "datadir.move.done"; data: MoveOutcome } | { event: "datadir.move.error"; data: { error: string } } | { event: "update.status"; data: unknown } | { event: "overleaf.live"; data: { key: string; status: unknown } } | { event: "overleaf.pulled"; data: { key: string; projectId: string; sessionId?: string | null; paths: string[] } };

export type UnlistedCode = "unreachable" | "needsKey" | "noModels";

export interface Commands {
  "health": {
    params: null;
    input: null;
    output: HealthOutput;
    error: ApiError;
  };
  "projects.list": {
    params: null;
    input: null;
    output: ProjectList;
    error: ApiError;
  };
}

export const commands = {
  "health": { method: "GET", path: "/api/health" },
  "projects.list": { method: "GET", path: "/api/projects" },
} as const;

export interface UiEventMap {
  "resync.required": Record<string, unknown>;
  "run.updated": { run: unknown };
  "run.monitor": unknown;
  "run.log": { runId: string; dataBase64: string; offset: number; generation?: string | null };
  "experiment.updated": { experiment: unknown };
  "project.updated": { project: unknown };
  "files.updated": { projectId: string };
  "host.updated": unknown;
  "chat.runs": Record<string, unknown>;
  "chat.session": { session: unknown };
  "chat.session.deleted": { sessionId: string };
  "chat.message": { sessionId: string; message: unknown };
  "chat.busy": { sessionId: string; busy: boolean };
  "chat.background": { sessionId: string };
  "chat.usage": { sessionId: string; usage: unknown };
  "chat.queued": { sessionId: string; items: unknown };
  "chat.branch": { sessionId: string; activeLeafId?: string | null };
  "chat.report": { sessionId: string; report: unknown };
  "chat.sidebar": { cards: unknown[]; totals: unknown };
  "swarm.updated": { swarmId: string; sessionId: string; projectId: string; status: string };
  "harness.auth": { harness: string; authState: HarnessAuthState };
  "harness.catalog": Record<string, unknown>;
  "usage.changed": Record<string, unknown>;
  "datadir.move.progress": MoveProgress;
  "datadir.move.done": MoveOutcome;
  "datadir.move.error": { error: string };
  "update.status": unknown;
  "overleaf.live": { key: string; status: unknown };
  "overleaf.pulled": { key: string; projectId: string; sessionId?: string | null; paths: string[] };
}
