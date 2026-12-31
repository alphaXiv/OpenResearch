import { useWorkspace } from "@/hooks/useWorkspace";
import { useQueries } from "@tanstack/react-query";

const SSH_MASTER_POLL_MS = 5_000;

export function useSshMasterStatuses(hosts: string[]) {
  const { workspaceScope, isCurrentScope, setScopedQueryData } = useWorkspace();
  const { getSshMasterStatusQuery } = useWorkspace().queries;

  const scope = workspaceScope();
  const options = hosts.map((host) => getSshMasterStatusQuery(host));
  const queries = useQueries({ queries: options.map((query) => ({ ...query, refetchInterval: SSH_MASTER_POLL_MS })) });
  const statuses = Object.fromEntries(hosts.flatMap((host, index) => queries[index].data ? [[host, queries[index].data.running]] : []));
  const markRunning = (host: string) => {
    if (isCurrentScope(scope)) setScopedQueryData(getSshMasterStatusQuery(host).queryKey, { running: true });
  };
  return [statuses, markRunning] as const;
}
