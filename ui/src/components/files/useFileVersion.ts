import { useQuery, queryOptions } from "@tanstack/react-query";
import type { WorkspaceClient } from "@/api/client";
import { useWorkspace } from "@/hooks/useWorkspace";

export const fileVersionQuery = (client: WorkspaceClient, projectId: string | null, url: string) => queryOptions({
  queryKey: client.workspaceKey("fileVersion", projectId, url),
  staleTime: 2_000,
  refetchOnMount: "always",
  refetchOnWindowFocus: "always",
  refetchInterval: 2_000,
  queryFn: async ({ signal }) => {
    const response = await client.request(url, { method: "HEAD", cache: "no-store", signal });
    if (response.status === 404) return "missing";
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return response.headers.get("etag") ?? response.headers.get("content-length");
  },
});

export function useFileVersion(projectId: string | null, url: string, enabled = true) {
  const client = useWorkspace();
  const query = useQuery({ ...fileVersionQuery(client, projectId, url), enabled, subscribed: enabled });
  return { version: query.data ?? null, known: query.isFetchedAfterMount };
}
