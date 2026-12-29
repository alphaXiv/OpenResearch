import { createRootRouteWithContext } from "@tanstack/react-router";
import type { QueryClient } from "@tanstack/react-query";
import { RuntimeRoot } from "@/components/layout/RemoteRuntime";
import type { Workspace } from "@/hooks/useWorkspace";

export const Route = createRootRouteWithContext<{
  workspace: Workspace;
  queryClient: QueryClient;
  isInitialLoad: () => boolean;
}>()({ component: RuntimeRoot });
