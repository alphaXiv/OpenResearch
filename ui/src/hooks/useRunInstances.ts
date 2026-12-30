import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";

export function useRunInstances(projectId?: string) {
  const { listRunsQuery } = useWorkspace().queries;
  const query = useQuery({ ...listRunsQuery(projectId ?? ""), enabled: Boolean(projectId), subscribed: Boolean(projectId) });

  const [, setTick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => setTick((tick) => tick + 1), 30_000);
    return () => clearInterval(timer);
  }, []);

  return {
    instances: projectId ? query.data ?? (query.error ? [] : null) : [],
    error: query.error?.message,
    refreshing: query.isFetching,
    load: () => { if (projectId) void query.refetch(); },
  };
}
