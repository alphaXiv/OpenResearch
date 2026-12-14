export type AgentIcon = { color?: AgentIconColor; } & ({ brand: true; } | { glyph: string; } | { emoji: string; } | { image: { type: "image/webp" | "image/png"; data: string; }; });

export type AgentIconColor = "gray" | "red" | "orange" | "amber" | "green" | "teal" | "blue" | "indigo" | "purple" | "pink";

export interface CreatedProject {
  project: Project;
  githubPublicationError: string | null;
}

export interface DeletedProject {
  ok: boolean;
  artifactsError?: string | null;
}

export type ErrorBody =
  | FileChanged
  | Unlisted
  | FieldErrors
  | TooSoon
  | PageUnavailable
  | Message;

export interface FieldErrors {
  error: string;
  fields: Record<string, string[]>;
}

export interface FileChanged {
  error: string;
  code: string;
  currentVersion: string | null;
  exists: boolean;
}

export type HarnessAuthState = "ready" | "needsLogin" | "unknown" | "unsupported";

export interface Message {
  error: string;
}

export interface PageUnavailable {
  error: string;
  host: string | null;
  since: number;
  contact: string;
}

export interface Project {
  id: string;
  name: string;
  slug: string;
  githubOwner: string;
  githubRepo: string;
  githubSyncEnabled: boolean;
  baselineBranch: string;
  repoPath: string;
  runCommand: string | null;
  paperId: string | null;
  icon?: ProjectIcon;
  proposal?: string | null;
  createdAt: number;
  updatedAt: number;
  artifactsDir: string;
  filesDir: string;
  path: string;
  githubEnabled: boolean;
  scratch: boolean;
  unnamed: boolean;
  githubUrl: string | null;
}

export interface ProjectActivity {
  projectId: string;
  activeAgents: number;
  totalAgents: number;
  runningExperiments: number;
  totalExperiments: number;
  lastMessageAt: number | null;
  lastActivityAt: number;
}

export interface ProjectActivityList {
  activity: ProjectActivity[];
}

export type ProjectIcon =
  | AgentIcon
  | { color?: AgentIconColor; file: string; };

export interface ProjectList {
  projects: Project[];
}

export interface ProjectReply {
  project: Project;
}

export interface TooSoon {
  error: string;
  notBefore: number;
}

export type UiEvent =
  | { event: "chat.message"; data: unknown; }
  | { event: "chat.session"; data: { session: unknown; }; }
  | { event: "chat.session.deleted"; data: { sessionId: string; }; }
  | { event: "chat.busy"; data: { sessionId: string; busy: boolean; }; }
  | { event: "chat.background"; data: { sessionId: string; }; }
  | { event: "chat.usage"; data: { sessionId: string; usage: unknown; }; }
  | { event: "chat.branch"; data: { sessionId: string; activeLeafId: string | null; }; }
  | { event: "chat.queued"; data: unknown; }
  | { event: "chat.report"; data: { sessionId: string; report: unknown; }; }
  | { event: "chat.sidebar"; data: unknown; }
  | { event: "chat.runs"; data: Record<string, never>; }
  | { event: "swarm.updated"; data: { swarmId: string; sessionId: string; projectId: string; status: string; }; }
  | { event: "harness.auth"; data: { harness: string; authState: HarnessAuthState; }; }
  | { event: "harness.catalog"; data: Record<string, never>; }
  | { event: "usage.changed"; data: Record<string, never>; }
  | { event: "resync.required"; data: Record<string, never>; }
  | { event: "datadir.move.progress"; data: unknown; }
  | { event: "datadir.move.done"; data: unknown; }
  | { event: "datadir.move.error"; data: { error: string; }; }
  | { event: "overleaf.pulled"; data: { key: string; projectId: string; sessionId: string | null; paths: string[]; }; }
  | { event: "overleaf.live"; data: { key: string; status: unknown; }; }
  | { event: "update.status"; data: unknown; }
  | { event: "project.updated"; data: { project: unknown; }; }
  | { event: "files.updated"; data: { projectId: string; }; }
  | { event: "experiment.updated"; data: { experiment: unknown; }; }
  | { event: "run.updated"; data: { run: unknown; }; }
  | { event: "run.log"; data: { runId: string; dataBase64: string; offset: number; generation?: string | null; }; }
  | { event: "run.monitor"; data: unknown; }
  | { event: "host.updated"; data: unknown; };

export interface Unlisted {
  error: string;
  code: string;
}

export interface DeleteProjectQuery {
  deleteArtifacts?: boolean;
}

export interface NewProject {
  creationMode?: ProjectCreationMode | null;
  name: string;
  path: string;
  runCommand?: string | null;
  paperId?: string | null;
  cloneUrl?: string | null;
  createFolder?: boolean;
  requireNewFolder?: boolean;
  initializeGit?: boolean;
  githubSyncEnabled?: boolean | null;
  locale?: string | null;
  starterAgent?: StarterAgent | null;
}

export type ProjectCreationMode = "blank" | "folder" | "paper";

export interface ProjectEdit {
  name?: string | null;
  runCommand?: string | null;
  icon?: ProjectIcon | null;
}

export interface StarterAgent {
  profile?: string | null;
  harness: string;
  model?: string | null;
}

export type Method = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export type Send = <T>(method: Method, path: string, body: unknown, signal?: AbortSignal) => Promise<T>;

function query(input: object) {
  const params = new URLSearchParams();
  for (const [name, value] of Object.entries(input))
    if (value !== undefined && value !== null) params.set(name, String(value));
  const text = params.toString();
  return text ? `?${text}` : "";
}

export function commands(send: Send) {
  return {
    projects: {
      activity: (signal?: AbortSignal) => send<ProjectActivityList>("GET", `/api/projects/activity`, undefined, signal),
      create: (input: NewProject, signal?: AbortSignal) => send<CreatedProject>("POST", `/api/projects`, input, signal),
      delete: (id: string, input: DeleteProjectQuery = {}, signal?: AbortSignal) => send<DeletedProject>("DELETE", `/api/projects/${encodeURIComponent(id)}${query(input)}`, undefined, signal),
      get: (id: string, signal?: AbortSignal) => send<ProjectReply>("GET", `/api/projects/${encodeURIComponent(id)}`, undefined, signal),
      list: (signal?: AbortSignal) => send<ProjectList>("GET", `/api/projects`, undefined, signal),
      open: (id: string, signal?: AbortSignal) => send<ProjectReply>("POST", `/api/projects/${encodeURIComponent(id)}/open`, undefined, signal),
      scratch: (signal?: AbortSignal) => send<ProjectReply>("POST", `/api/projects/scratch`, undefined, signal),
      update: (id: string, input: ProjectEdit, signal?: AbortSignal) => send<ProjectReply>("PATCH", `/api/projects/${encodeURIComponent(id)}`, input, signal),
    },
  };
}
