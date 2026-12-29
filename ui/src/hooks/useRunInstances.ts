import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";

export function useRunInstances(projectId: string | undefined) {
  const { listRunsQuery } = useWorkspace().queries;

  const query = useQuery({ ...listRunsQuery(projectId ?? ""), enabled: Boolean(projectId), subscribed: Boolean(projectId) });
  const instances = projectId ? query.data ?? (query.error ? [] : null) : [];
  const [, setTick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => setTick((n) => n + 1), 30_000);
    return () => clearInterval(t);
  }, []);

  const load = () => { if (projectId) void query.refetch(); };

  return { instances, error: query.error?.message, refreshing: query.isFetching, load };
}
