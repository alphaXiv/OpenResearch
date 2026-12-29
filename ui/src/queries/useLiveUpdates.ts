import { useEffect, useMemo } from "react";
import type { Workspace } from "../workspace";
import { chatLiveUpdates, markFinishedChatsUnread } from "./chat";
import { fileLiveUpdates } from "./files";
import type { LiveEvents } from "./live";
import { projectLiveUpdates } from "./projects";
import { settingsLiveUpdates } from "./settings";

function createLiveUpdates(workspace: Workspace) {
  const { isCurrentScope, workspaceScope } = workspace;
  const updates = [projectLiveUpdates, fileLiveUpdates, settingsLiveUpdates, chatLiveUpdates].map((create) => create(workspace));
  return <K extends keyof LiveEvents>(kind: K) => (event: LiveEvents[K]) => {
    if (isCurrentScope(workspaceScope())) for (const update of updates) update[kind]?.(event);
  };
}

export function useLiveUpdates(workspace: Workspace, enabled: boolean) {
  const { events, invalidation, persistence, projects, isCurrentScope, workspaceScope } = workspace;
  const apply = useMemo(() => createLiveUpdates(workspace), [workspace]);

  events.useOrxEventStream({
    onRun(run) {
      apply("run")(run);
      if (isCurrentScope(workspaceScope())) events.emitEntity.onRun(run);
    },
    onRunMonitor: apply("runMonitor"),
    onExperiment: apply("experiment"),
    onProject: apply("project"),
    onArtifacts: apply("artifacts"),
    onUsageChanged: () => apply("usageChanged")(undefined),
    onReconnect() {
      if (!isCurrentScope(workspaceScope())) return;
      void invalidation.repairLiveQueries();
      void persistence.globalWorkspaceWriter.resume();
      projects.resumeSaves();
      events.emitEntity.onReconnect();
    },
  }, enabled);

  useEffect(() => {
    if (!enabled) return undefined;
    const stops = [
      markFinishedChatsUnread(workspace),
      events.onProjectActivityEvent(() => apply("projectActivity")(undefined)),
      events.onChatEvent(apply("chat")),
      events.onDataDirMove(apply("dataDirMove")),
      events.onHarnessAuth(apply("harnessAuth")),
      events.onHarnessCatalog(() => apply("harnessCatalog")(undefined)),
      events.onUpdateStatus(apply("updateStatus")),
    ];
    return () => stops.forEach((stop) => stop());
  }, [workspace, events, apply, enabled]);
}
