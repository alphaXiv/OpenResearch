import { createRootRouteWithContext } from "@tanstack/react-router";
import type { QueryClient } from "@tanstack/react-query";
import { RuntimeRoot } from "../RemoteRuntime";
import type { Workspace } from "../workspace";

export const Route = createRootRouteWithContext<{
  workspace: Workspace;
  queryClient: QueryClient;
  isInitialLoad: () => boolean;
}>()({ component: RuntimeRoot });
