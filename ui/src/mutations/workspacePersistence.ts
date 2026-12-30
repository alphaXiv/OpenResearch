import type { WorkspaceQueries } from "@/hooks/useWorkspace";
import type { Api } from "@/api/api";
import type { WorkspaceClient } from "@/api/client";

import { toast } from "sonner";

import { showAlert } from "@/utils/showAlert";
import { m } from "@/paraglide/messages.js";
import { initialPanelWidth } from "@/utils/panelLayout";
import { createWorkspaceWriter, type GlobalWorkspace } from "@/utils/workspaceState";

export function createGlobalPersistence(
  client: WorkspaceClient,
  api: Api,
  queries: WorkspaceQueries,
) {
  const { queryClient, workspaceScope, isCurrentScope } = client;
  const scope = workspaceScope();
  const { saveGlobalWorkspace } = api;
  const { getUiStateQuery } = queries;

  const alertId = `workspace-save:${client.identity}`;
  client.subscribeReplacement(() => toast.dismiss(alertId));

  let rememberedGlobalWorkspace: GlobalWorkspace | null = null;
  const getRememberedGlobalWorkspace = () => rememberedGlobalWorkspace;

  const writer = createWorkspaceWriter<GlobalWorkspace>(
    client,
    async (value, unloading) => {
      if (!isCurrentScope(scope)) return;
      const saved = await saveGlobalWorkspace(value, unloading);
      if (isCurrentScope(scope))
        queryClient.setQueryData(getUiStateQuery().queryKey, (current) => current ? { ...current, workspace: saved.workspace } : saved);
    },
    (error) => {
      if (!isCurrentScope(scope)) return;
      showAlert(error instanceof Error ? error.message : String(error), "error", {
        id: alertId,
        action: { label: m.app_retry(), onClick: () => void globalWorkspaceWriter.retry() },
      });
    },
  );

  const globalWorkspaceWriter = {
    flush: (unloading = false) => writer.flush(unloading),
    resume: () => writer.resume(),
    retry: () => writer.retry(),
    save(change: Partial<GlobalWorkspace>, delay = 0) {
      const old = rememberedGlobalWorkspace ?? queryClient.getQueryData(getUiStateQuery().queryKey)?.workspace ?? null;
      const merged = { lastLocation: null, railOpen: true, panelWidth: initialPanelWidth(), experimentsView: "table" as const, ...old, ...change };
      const value: GlobalWorkspace = { ...merged, railWidth: merged.railWidth ?? undefined };
      if (old && old.lastLocation === value.lastLocation && old.railOpen === value.railOpen && old.panelWidth === value.panelWidth && old.railWidth === value.railWidth && old.experimentsView === value.experimentsView) return;
      rememberedGlobalWorkspace = value;
      writer.queue(value, delay);
    },
  };

  return { getRememberedGlobalWorkspace, globalWorkspaceWriter };
}
