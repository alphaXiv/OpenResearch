import { createFileRoute } from "@tanstack/react-router";

export const Route = createFileRoute("/projects/$projectId/tasks/$sessionId")({
  pendingComponent: () => null,
  loader: async ({ context: { workspace, queryClient, isInitialLoad }, params: { projectId, sessionId }, location, preload }) => {
    if ((!preload && isInitialLoad()) || workspace.deletedSessionIds.has(sessionId) || location.state.launching) return;
    await Promise.all([
      queryClient.prefetchQuery(workspace.queries.getProjectUiStateQuery(projectId)),
      queryClient.prefetchQuery(workspace.queries.listChatSessionsQuery(projectId)),
      queryClient.prefetchQuery(workspace.queries.getChatMessagesQuery(sessionId)),
    ]);
  },
});
