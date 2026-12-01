import { createFileRoute } from "@tanstack/react-router";

export const Route = createFileRoute("/projects/$projectId/settings/$tab")({
  pendingComponent: () => null,
  loader: async ({ context: { workspace, queryClient, isInitialLoad }, params: { projectId, tab }, preload }) => {
    if (!preload && isInitialLoad()) return;
    const { queries } = workspace;
    switch (tab) {
      case "settings":
      case "storage": {
        const remote = queryClient.getQueryData(queries.getRuntimeQuery().queryKey)?.kind === "ssh";
        await Promise.all([
          queryClient.prefetchQuery(queries.getTelemetryQuery()),
          ...(remote ? [] : [
            queryClient.prefetchQuery(queries.getDataDirQuery()),
            queryClient.prefetchQuery(queries.getUpdateStatusQuery()),
          ]),
        ]);
        return;
      }
      case "project":
        void queryClient.prefetchQuery(queries.getProjectGitStatusQuery(projectId));
        await Promise.all([
          queryClient.prefetchQuery(queries.getProjectSettingsQuery(projectId)),
          queryClient.prefetchQuery(queries.getComputeSettingsQuery(projectId)),
        ]);
        return;
      case "agents":
      case "harnesses":
        await Promise.all([
          queryClient.prefetchQuery(queries.getHarnessesQuery()),
          queryClient.prefetchQuery(queries.listUserSkillsQuery()),
          queryClient.prefetchQuery(queries.listLatexTemplatesQuery()),
          queryClient.prefetchQuery(queries.getInstructionsQuery()),
        ]);
        return;
      case "integrations":
      case "projects":
        await Promise.all([
          queryClient.prefetchQuery(queries.getProjectDefaultsQuery()),
          queryClient.prefetchQuery(queries.getOverleafSettingsQuery()),
        ]);
        return;
      case "compute":
        await Promise.all([
          queryClient.prefetchQuery(queries.getComputeSettingsQuery(projectId)),
          queryClient.prefetchQuery(queries.getOpenResearchAccountQuery()),
        ]);
        return;
      case "openresearch":
        await Promise.all([
          queryClient.prefetchQuery(queries.getOpenResearchAccountQuery()),
          queryClient.prefetchQuery(queries.getOpenResearchSettingsQuery()),
        ]);
        return;
      case "instances":
        await queryClient.prefetchQuery(queries.listRunsQuery(projectId));
        return;
      case "environment":
        await queryClient.prefetchQuery(queries.getEnvVarsQuery(projectId));
        return;
    }
  },
});
