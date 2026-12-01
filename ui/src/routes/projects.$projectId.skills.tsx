import { createFileRoute } from "@tanstack/react-router";

export const Route = createFileRoute("/projects/$projectId/skills")({
  pendingComponent: () => null,
  loader: async ({ context: { workspace, queryClient, isInitialLoad }, preload }) => {
    if (!preload && isInitialLoad()) return;
    const { queries } = workspace;
    await Promise.all([
      queryClient.prefetchQuery(queries.getHarnessesQuery()),
      queryClient.prefetchQuery(queries.listUserSkillsQuery()),
      queryClient.prefetchQuery(queries.listLatexTemplatesQuery()),
      queryClient.prefetchQuery(queries.getInstructionsQuery()),
    ]);
  },
});
