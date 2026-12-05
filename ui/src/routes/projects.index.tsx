import { createFileRoute } from "@tanstack/react-router";
import { ProjectsPage } from "../routePages";

export const Route = createFileRoute("/projects/")({
  loader: async ({ context: { workspace, queryClient, isInitialLoad }, preload }) => {
    if (!preload && isInitialLoad()) return;
    await Promise.all([
      queryClient.prefetchQuery(workspace.queries.listProjectsQuery()),
      queryClient.prefetchQuery(workspace.queries.getUiStateQuery()),
    ]);
  },
  component: ProjectsPage,
});
