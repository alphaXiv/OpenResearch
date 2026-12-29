import { useEffect, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import type { ShownRun } from "@/api/runMonitorTypes";
import { useWorkspace } from "./useWorkspace";

const EMPTY_RUNS: ShownRun[] = [];

export function useRefreshSidebarOnRunExit() {
  const { queryClient, queries: { listChatShownRunsQuery, listSidebarChatSessionsQuery } } = useWorkspace();
  const shownRuns = useQuery(listChatShownRunsQuery()).data?.runs ?? EMPTY_RUNS;
  const shownRunIds = useRef(new Set<string>());
  useEffect(() => {
    const ids = new Set(shownRuns.map((item) => `${item.sessionId} ${item.run.id}`));
    const left = [...shownRunIds.current].some((id) => !ids.has(id));
    shownRunIds.current = ids;
    if (left) void queryClient.invalidateQueries({ queryKey: listSidebarChatSessionsQuery("active").queryKey });
  }, [shownRuns, queryClient, listSidebarChatSessionsQuery]);
}
