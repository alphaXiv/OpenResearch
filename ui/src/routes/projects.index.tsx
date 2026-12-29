import { noop } from "@tanstack/react-query";
import { createFileRoute } from "@tanstack/react-router";
import { ProjectsPage } from "@/components/layout/routePages";

export const Route = createFileRoute("/projects/")({
  loader: async ({ context: { workspace, queryClient, isInitialLoad }, preload }) => {
    if (!preload && isInitialLoad()) return;
    await Promise.all([
      queryClient.query(workspace.queries.listProjectsQuery()).catch(noop),
      queryClient.query(workspace.queries.getUiStateQuery()).catch(noop),
    ]);
  },
  component: ProjectsPage,
});
