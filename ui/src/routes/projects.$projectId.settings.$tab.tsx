import { noop } from "@tanstack/react-query";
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
        await Promise.allSettled([
          queryClient.query(queries.getTelemetryQuery()),
          ...(remote ? [] : [
            queryClient.query(queries.getDataDirQuery()),
            queryClient.query(queries.getUpdateStatusQuery()),
          ]),
        ]);
        return;
      }
      case "project":
        void queryClient.query(queries.getProjectGitStatusQuery(projectId)).catch(noop);
        await Promise.allSettled([
          queryClient.query(queries.getProjectSettingsQuery(projectId)),
          queryClient.query(queries.getComputeSettingsQuery(projectId)),
        ]);
        return;
      case "agents":
      case "harnesses":
        await Promise.allSettled([
          queryClient.query(queries.getHarnessesQuery()),
          queryClient.query(queries.listUserSkillsQuery()),
          queryClient.query(queries.listLatexTemplatesQuery()),
          queryClient.query(queries.getInstructionsQuery()),
        ]);
        return;
      case "integrations":
      case "projects":
        await Promise.allSettled([
          queryClient.query(queries.getProjectDefaultsQuery()),
          queryClient.query(queries.getOverleafSettingsQuery()),
        ]);
        return;
      case "compute":
        await Promise.allSettled([
          queryClient.query(queries.getComputeSettingsQuery(projectId)),
          queryClient.query(queries.getOpenResearchAccountQuery()),
        ]);
        return;
      case "openresearch":
        await Promise.allSettled([
          queryClient.query(queries.getOpenResearchAccountQuery()),
          queryClient.query(queries.getOpenResearchSettingsQuery()),
        ]);
        return;
      case "instances":
        await queryClient.query(queries.listRunsQuery(projectId)).catch(noop);
        return;
      case "environment":
        await queryClient.query(queries.getEnvVarsQuery(projectId)).catch(noop);
        return;
    }
  },
});
