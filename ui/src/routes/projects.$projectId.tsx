import { noop } from "@tanstack/react-query";
import { createFileRoute, notFound, Outlet, useRouter, useRouterState } from "@tanstack/react-router";
import { useEffect } from "react";
import App from "@/components/layout/App";
import { useRuntime } from "@/components/layout/RemoteRuntime";
import { parseDestination, parsePane, type Pane } from "@/utils/workspaceState";

export const Route = createFileRoute("/projects/$projectId")({
  validateSearch: (search): { pane?: Pane } => ({ pane: parsePane(search.pane) }),
  beforeLoad: ({ location }) => { if (!parseDestination(location.pathname)) throw notFound(); },
  loader: ({ context: { workspace, queryClient, isInitialLoad }, params: { projectId }, preload }) => {
    if (!preload && isInitialLoad()) return;
    void queryClient.query(workspace.queries.listProjectsQuery()).catch(noop);
    void queryClient.query(workspace.queries.getUiStateQuery()).catch(noop);
    void queryClient.query(workspace.queries.getProjectUiStateQuery(projectId)).catch(noop);
    void queryClient.query(workspace.queries.listChatSessionsQuery(projectId)).catch(noop);
    void queryClient.query(workspace.queries.getProjectSettingsQuery(projectId)).catch(noop);
    void queryClient.query(workspace.queries.listExperimentsQuery(projectId)).catch(noop);
    void queryClient.query(workspace.queries.listRunsQuery(projectId)).catch(noop);
    void queryClient.query(workspace.queries.getArtifactsQuery(projectId)).catch(noop);
  },
  component: ProjectLayout,
});

function ProjectLayout() {
  const { projectId } = Route.useParams();
  const { pane } = Route.useSearch();
  const router = useRouter();
  const location = useRouterState({ select: (state) => state.location });
  useEffect(() => {
    const search = normalizedPaneSearch(location.searchStr);
    if (search === null) return;
    void router.navigate({ href: `${location.pathname}${search}${location.hash ? `#${location.hash}` : ""}`, replace: true });
  }, [location, router]);
  return <><Outlet /><App projectId={projectId} pane={pane} runtime={useRuntime()} /></>;
}

export function normalizedPaneSearch(searchStr: string): string | null {
  const search = new URLSearchParams(searchStr);
  if (!search.has("pane")) return null;
  try {
    if (search.getAll("pane").length === 1 && parsePane(JSON.parse(search.get("pane") ?? ""))) return null;
  } catch { /* Invalid JSON is the same as an invalid pane descriptor. */ }
  search.delete("pane");
  const query = search.toString();
  return query ? `?${query}` : "";
}
