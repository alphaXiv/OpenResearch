import { noop } from "@tanstack/react-query";
import { createFileRoute } from "@tanstack/react-router";

export const Route = createFileRoute("/projects/$projectId/tasks/$sessionId")({
  pendingComponent: () => null,
  loader: async ({ context: { workspace, queryClient, isInitialLoad }, params: { projectId, sessionId }, location, preload }) => {
    if ((!preload && isInitialLoad()) || workspace.deletedSessionIds.has(sessionId) || location.state.launching) return;
    await Promise.all([
      queryClient.query(workspace.queries.getProjectUiStateQuery(projectId)).catch(noop),
      queryClient.query(workspace.queries.getChatSessionQuery(projectId, sessionId)).catch(noop),
      queryClient.query(workspace.queries.getChatMessagesQuery(sessionId)).catch(noop),
    ]);
  },
});
