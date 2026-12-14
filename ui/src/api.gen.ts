export type ApiError = { error: string };

export type ErrorDetail = ({ error: string; code: FileChangedCode; currentVersion?: string | null; exists: boolean }) | { error: string; code: UnlistedCode } | ({ error: string; host?: string | null; since: number; contact: string }) | { error: string; fields: Record<string, string[]> } | { error: string; notBefore: number } | { error: string };

export type FileChangedCode = "fileChanged";

export type HealthOutput = { ok: boolean; version: string; dashboardProtocol: number; instanceId?: string | null };

export type ProjectList = { projects: ProjectView[] };

export type ProjectView = { id: string; name: string; slug: string; githubOwner: string; githubRepo: string; githubSyncEnabled: boolean; baselineBranch: string; repoPath: string; runCommand?: string | null; paperId?: string | null; icon?: unknown; proposal?: string | null; createdAt: number; updatedAt: number; artifactsDir: string; filesDir: string; path: string; githubEnabled: boolean; scratch: boolean; unnamed: boolean; githubUrl?: string | null };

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
