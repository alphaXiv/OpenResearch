import type { SplitTree } from "./panelSplits";
import { ConnectionLostError, type WorkspaceClient } from "./queries/client";

export type Pane =
  | { kind: "home"; view: "experiments" | "files" | "artifacts" | "terminal" }
  | { kind: "experiment"; experimentId: string; view: "overview" | "terminal" | "trackio"; runId?: string }
  | { kind: "file"; path: string; source?: "repo" | "artifacts" | "abs"; sessionId?: string; ref?: string; line?: number; branchLabel?: string }
  | { kind: "code"; experimentId: string; branch: string; view: "files" | "changes" }
  | { kind: "plan"; sessionId: string; promptId: string }
  | { kind: "subagent"; sessionId: string; spawnPartId: string }
  | { kind: "side"; sessionId: string | null };

export interface TaskWorkspace {
  tabs: Pane[];
  active: Pane | null;
  previewKey: string | null;
  history: string[];
  expanded: Record<string, string[]>;
  scroll: Record<string, { top: number; left: number }>;
  sourceModes: Record<string, boolean>;
  filesView: "files" | "changes";
  scope: "agent" | "project";
  panelMax: boolean;
  terminalId?: string;
  splitTree?: SplitTree;
  splits?: Record<string, string>;
}

export interface ProjectWorkspace {
  version: 1;
  lastTaskId: string | null;
  lastLocation: string | null;
  tasks: Record<string, TaskWorkspace>;
}

export function getTaskWorkspace(workspace: ProjectWorkspace | null | undefined, key: string): TaskWorkspace | undefined {
  return workspace && Object.hasOwn(workspace.tasks, key) ? workspace.tasks[key] : undefined;
}

export interface GlobalWorkspace {
  lastLocation: string | null;
  railOpen: boolean;
  panelWidth: number;
  railWidth?: number;
  experimentsView: "tree" | "table";
}

export const settingsTabs = ["general", "appearance", "settings", "agents", "compute", "integrations", "openresearch", "instances", "environment", "storage", "project"] as const;
export type SettingsSection = typeof settingsTabs[number];
/** Sections earlier versions linked to and saved as the last location. */
const renamedSettingsSections: Record<string, SettingsSection | undefined> = { harnesses: "agents", projects: "integrations", settings: "general" };
export const isSettingsSection = (value: unknown): value is SettingsSection =>
  settingsTabs.some((tab) => tab === value);

export const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const nonempty = (value: unknown): value is string => typeof value === "string" && value.length > 0;
const optionalString = (value: unknown) => value == null || nonempty(value);

export function parsePane(value: unknown): Pane | undefined {
  if (!isRecord(value)) return;
  const only = (...fields: string[]) => Object.keys(value).every((field) => fields.includes(field));
  switch (value.kind) {
    case "home":
      if (only("kind", "view") && (value.view === "experiments" || value.view === "files" || value.view === "artifacts" || value.view === "terminal"))
        return { kind: "home", view: value.view };
      break;
    case "experiment":
      if (only("kind", "experimentId", "view", "runId") && nonempty(value.experimentId) && (value.view === "overview" || value.view === "terminal" || value.view === "trackio") && optionalString(value.runId))
        return { kind: "experiment", experimentId: value.experimentId, view: value.view, ...(nonempty(value.runId) ? { runId: value.runId } : {}) };
      break;
    case "file":
      if (only("kind", "path", "source", "sessionId", "ref", "line", "branchLabel") && nonempty(value.path) && optionalString(value.sessionId) && optionalString(value.ref) && optionalString(value.branchLabel)
        && (value.source == null || value.source === "repo" || value.source === "artifacts" || value.source === "abs")
        && (value.line == null || (typeof value.line === "number" && Number.isSafeInteger(value.line) && value.line > 0)))
        return { kind: "file", path: value.path, ...(value.source ? { source: value.source } : {}),
          ...(nonempty(value.sessionId) ? { sessionId: value.sessionId } : {}), ...(nonempty(value.ref) ? { ref: value.ref } : {}),
          ...(typeof value.line === "number" ? { line: value.line } : {}), ...(nonempty(value.branchLabel) ? { branchLabel: value.branchLabel } : {}) };
      break;
    case "code":
      if (only("kind", "experimentId", "branch", "view") && nonempty(value.experimentId) && nonempty(value.branch) && (value.view === "files" || value.view === "changes"))
        return { kind: "code", experimentId: value.experimentId, branch: value.branch, view: value.view };
      break;
    case "plan":
      if (only("kind", "sessionId", "promptId") && nonempty(value.sessionId) && nonempty(value.promptId)) return { kind: "plan", sessionId: value.sessionId, promptId: value.promptId };
      break;
    case "subagent":
      if (only("kind", "sessionId", "spawnPartId") && nonempty(value.sessionId) && nonempty(value.spawnPartId)) return { kind: "subagent", sessionId: value.sessionId, spawnPartId: value.spawnPartId };
      break;
    case "side":
      if (only("kind", "sessionId") && (value.sessionId === null || nonempty(value.sessionId))) return { kind: "side", sessionId: value.sessionId };
  }
}

export interface Destination {
  kind: "home" | "resume" | "task" | "skills" | "settings";
  projectId?: string;
  sessionId?: string;
  section?: SettingsSection;
}

export function parseDestination(pathname: string): Destination | null {
  if (pathname === "/projects") return { kind: "home" };
  const parts = pathname.split("/");
  if (parts[0] !== "" || parts[1] !== "projects" || !parts[2]) return null;
  let projectId: string;
  let leaf: string;
  try { projectId = decodeURIComponent(parts[2]); leaf = decodeURIComponent(parts[4] ?? ""); } catch { return null; }
  const validId = (id: string) => id.length > 0 && id !== "." && id !== ".." && !/[\\/?#\p{Cc}]/u.test(id);
  if (!validId(projectId)) return null;
  if (parts.length === 3 || (parts.length === 4 && parts[3] === "")) return { kind: "resume", projectId };
  if (parts.length === 4 && parts[3] === "skills") return { kind: "skills", projectId };
  if (parts.length === 5 && parts[3] === "tasks" && validId(leaf)) return { kind: "task", projectId, ...(leaf === "new" ? {} : { sessionId: leaf }) };
  if (parts.length === 5 && parts[3] === "settings") {
    const section = renamedSettingsSections[leaf] ?? leaf;
    if (isSettingsSection(section)) return { kind: "settings", projectId, section };
  }
  return null;
}

export function safeLocation(value: unknown): string | null {
  if (typeof value !== "string" || !value.startsWith("/") || value.startsWith("//") || /[\\#\p{Cc}]/u.test(value)) return null;
  const delimiter = value.indexOf("?");
  const pathname = delimiter === -1 ? value : value.slice(0, delimiter);
  const query = delimiter === -1 ? "" : value.slice(delimiter + 1);
  const destination = parseDestination(pathname);
  if (!destination || destination.kind === "resume") return null;
  const search = new URLSearchParams(query);
  if ([...search.keys()].some((key) => key !== "pane") || search.getAll("pane").length > 1) return null;
  if (search.has("pane")) {
    try { if (!parsePane(JSON.parse(search.get("pane") ?? ""))) return null; } catch { return null; }
  }
  return value;
}

export const withPane = (path: string, pane?: Pane | null): string =>
  pane ? `${path}?${new URLSearchParams({ pane: JSON.stringify(pane) })}` : path;

export function taskLocation(projectId: string, sessionId: string | null, pane?: Pane | null): string {
  return withPane(`/projects/${encodeURIComponent(projectId)}/tasks/${sessionId ? encodeURIComponent(sessionId) : "new"}`, pane);
}

export const emptyProjectWorkspace = (): ProjectWorkspace => ({ version: 1, lastTaskId: null, lastLocation: null, tasks: {} });

export function createWorkspaceWriter<T>(client: WorkspaceClient, save: (value: T, unloading: boolean) => Promise<unknown>, onError: (error: unknown) => void) {
  let pending: T | undefined;
  let failed: T | undefined;
  let running = false;
  let unloadPending = false;
  let connections = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  async function flush(unloading = false): Promise<void> {
    clearTimeout(timer);
    unloadPending ||= unloading;
    if (running || pending === undefined) return;
    running = true;
    const connection = connections;
    const value = pending;
    pending = undefined as T | undefined;
    const keepalive = unloadPending;
    unloadPending = false;
    try { await save(value, keepalive); failed = undefined; }
    catch (error) {
      if (client.basePath && error instanceof ConnectionLostError) {
        pending ??= value;
        if (connection === connections) return;
      } else {
        failed = value;
        onError(error);
      }
    }
    finally { running = false; }
    if (pending !== undefined) void flush();
  }
  return {
    queue(value: T, delay = 0) { pending = value; clearTimeout(timer); timer = setTimeout(() => void flush(), delay); },
    flush,
    resume() { connections++; return flush(); },
    retry() { if (!running && pending === undefined) pending = failed; return flush(); },
  };
}
