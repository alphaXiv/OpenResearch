import type { Workspace } from "@/hooks/useWorkspace";

import { DEMO_PROJECT_ID, isDemoProjectId, type Project, type RuntimeInfo, type UiState } from "@/api/api";
import { defaultTaskWorkspace } from "./workspaceTabs";
import { getTaskWorkspace, parseDestination, safeLocation, taskLocation } from "./workspaceState";

async function validSessionLocation(workspace: Workspace, projectId: string, sessionId?: string | null) {
  if (!sessionId) return true;
  if (workspace.deletedSessionIds.has(sessionId)) return false;
  const session = await workspace.queryClient.query(workspace.queries.getChatSessionQuery(projectId, sessionId));
  return session?.projectId === projectId;
}

export function needsOnboarding(state: UiState, projects: Project[]): boolean {
  const demoOnly = projects.length === 1 && projects[0].id === DEMO_PROJECT_ID;
  return !state.onboardingCompleted && (projects.length === 0 || demoOnly);
}

export async function globalResumeLocation(workspace: Workspace, kind: RuntimeInfo["kind"] = "local"): Promise<string> {
  const { queryClient: client } = workspace;
  const { getUiStateQuery, listProjectsQuery } = workspace.queries;
  const { getRememberedGlobalWorkspace } = workspace.persistence;
  const [state, projects] = await Promise.all([client.query(getUiStateQuery()), client.query(listProjectsQuery())]);
  if (kind === "local" && needsOnboarding(state, projects)) return "/projects";
  const location = safeLocation((getRememberedGlobalWorkspace() ?? state.workspace)?.lastLocation);
  const fallback = () => projects[0] ? projectResumeLocation(projects[0].id, workspace) : Promise.resolve("/projects");
  if (!location) return fallback();
  const destination = parseDestination(location.split("?")[0]);
  if (!destination?.projectId) return fallback();
  if (!projects.some((project) => project.id === destination.projectId)) return fallback();
  if (!await validSessionLocation(workspace, destination.projectId, destination.sessionId))
    return fallback();
  return location;
}

export async function projectResumeLocation(projectId: string, workspace: Workspace): Promise<string> {
  const { queryClient: client } = workspace;
  const { getProjectUiStateQuery, listChatSessionsQuery, getUiStateQuery } = workspace.queries;
  const state = await client.query(getProjectUiStateQuery(projectId));
  const location = safeLocation(state.lastLocation);
  const destination = location ? parseDestination(location.split("?")[0]) : null;
  if (location && destination?.projectId === projectId
    && await validSessionLocation(workspace, projectId, destination.sessionId)) return location;
  const sessions = await client.query(listChatSessionsQuery(projectId));
  const newest = sessions.find((session) => !session.archived && !session.sideParentSessionId && !session.delegate && !session.swarmId);
  const defaults = isDemoProjectId(projectId) ? defaultTaskWorkspace(newest?.id, !(await client.query(getUiStateQuery())).tourCompleted) : undefined;
  const task = getTaskWorkspace(state, newest?.id ?? "new");
  const rememberedPane = task ? task.active : defaults?.active;
  return taskLocation(projectId, newest?.id ?? null, rememberedPane);
}
