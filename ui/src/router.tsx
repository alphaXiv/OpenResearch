import { createRouter, createMemoryHistory } from "@tanstack/react-router";
import { routeTree } from "./routeTree.gen";
import { RouteFailure, RouteNotFound, RoutePending } from "@/components/layout/routePages";
import type { Workspace } from "@/hooks/useWorkspace";

export function createWorkspaceRouter(workspace: Workspace, initialLocation = "/") {
  let resolved = false;
  const router = createRouter({
    routeTree,
    history: createMemoryHistory({ initialEntries: [initialLocation] }),
    context: {
      workspace,
      queryClient: workspace.queryClient,
      isInitialLoad: () => !resolved,
    },
    defaultPreload: "intent",
    defaultPreloadStaleTime: 0,
    defaultPendingMs: 500,
    defaultPendingMinMs: 250,
    defaultStructuralSharing: true,
    trailingSlash: "never",
    defaultPendingComponent: RoutePending,
    defaultErrorComponent: RouteFailure,
    defaultNotFoundComponent: RouteNotFound,
  });
  router.subscribe("onResolved", () => { resolved = true; });
  return router;
}

declare module "@tanstack/react-router" {
  interface Register {
    router: ReturnType<typeof createWorkspaceRouter>;
  }
  interface HistoryState {
    launching?: boolean;
  }
}
