import { noop } from "@tanstack/react-query";
import { createFileRoute } from "@tanstack/react-router";

export const Route = createFileRoute("/projects/$projectId/skills")({
  pendingComponent: () => null,
  loader: async ({ context: { workspace, queryClient, isInitialLoad }, preload }) => {
    if (!preload && isInitialLoad()) return;
    const { queries } = workspace;
    await Promise.all([
      queryClient.query(queries.getHarnessesQuery()).catch(noop),
      queryClient.query(queries.listUserSkillsQuery()).catch(noop),
      queryClient.query(queries.listLatexTemplatesQuery()).catch(noop),
      queryClient.query(queries.getInstructionsQuery()).catch(noop),
    ]);
  },
});
