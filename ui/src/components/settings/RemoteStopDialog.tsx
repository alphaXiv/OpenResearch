import { useContext, useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import type { createDialogs, DialogContentProps } from "@/components/ui/dialogs";
import type { RemoteStopPreview } from "@/api/api";
import type { RemoteSessionInfo } from "@/api/api.gen";
import { autoDir, fmtNumber } from "@/utils/i18n";
import { useMachines, type MachineSelection } from "@/hooks/useMachines";
import { m } from "@/paraglide/messages.js";
import { mutDisconnectRemote, mutRemoveRemoteHost, mutStopRemoteHost } from "@/mutations/settings";
import type { Workspace } from "@/hooks/useWorkspace";
import { Button, DialogContent, DialogDescription, DialogFooter, DialogTitle, Spinner } from "@/components/ui";
import { cn } from "@/components/ui/cn";

function stopImpacts(preview: RemoteStopPreview, currentClientAttached: boolean): string[] {
  const otherClients = Math.max(0, preview.attachmentCount - (currentClientAttached ? 1 : 0));
  const impacts: string[] = [];

  if (preview.activeTurnCount > 0) {
    impacts.push(preview.activeTurnCount === 1
      ? m.remote_stop_one_turn()
      : m.remote_stop_turns({ count: fmtNumber(preview.activeTurnCount) }));
  }
  if (preview.pendingPermissionCount > 0) {
    impacts.push(preview.pendingPermissionCount === 1
      ? m.remote_stop_one_approval()
      : m.remote_stop_approvals({ count: fmtNumber(preview.pendingPermissionCount) }));
  }
  if (otherClients > 0) {
    impacts.push(otherClients === 1
      ? m.remote_stop_one_other_client()
      : m.remote_stop_other_clients({ count: fmtNumber(otherClients) }));
  }
  if (preview.queuedMessageCount > 0) {
    impacts.push(preview.queuedMessageCount === 1
      ? m.remote_stop_one_queued_message()
      : m.remote_stop_queued_messages({ count: fmtNumber(preview.queuedMessageCount) }));
  }
  if (preview.activeRunCount > 0) {
    impacts.push(preview.activeRunCount === 1
      ? m.remote_stop_one_experiment()
      : m.remote_stop_experiments({ count: fmtNumber(preview.activeRunCount) }));
  }
  return impacts;
}

interface StopHost {
  workspace: Workspace;
  preview: RemoteStopPreview;
}

export function forgetMachine(
  dialogs: ReturnType<typeof createDialogs>,
  owner: Workspace,
  host: string,
  workspace: Workspace | null,
  session: RemoteSessionInfo | null,
) {
  dialogs.showCustomDialog({
    component: LeaveMachineDialog,
    props: { host, forget: true, workspace, session },
    onConfirm: async (stop: StopHost | null) => {
      if (stop) await mutStopRemoteHost.runAsHeadlessPromise(stop.workspace, stop.preview, {});
      await mutRemoveRemoteHost.runAsHeadlessPromise(owner, host, {});
    },
    onCancel: "close",
  });
}

export function disconnectMachine(
  dialogs: ReturnType<typeof createDialogs>,
  machines: MachineSelection,
  workspace: Workspace,
  session: RemoteSessionInfo,
) {
  dialogs.showCustomDialog({
    component: LeaveMachineDialog,
    props: { host: session.host, forget: false, workspace, session },
    onConfirm: async (stop: StopHost | null) => {
      if (stop) {
        await mutStopRemoteHost.runAsHeadlessPromise(stop.workspace, stop.preview, {});
      } else {
        const disconnected = await mutDisconnectRemote.runAsHeadlessPromise(workspace, {});
        const { owner } = machines;
        const runtimeKey = workspace.queries.getRuntimeQuery().queryKey;
        const sessionsKey = owner.queries.listRemoteSessionsQuery().queryKey;
        void workspace.queryClient.cancelQueries({ queryKey: runtimeKey });
        void owner.queryClient.cancelQueries({ queryKey: sessionsKey });
        workspace.setScopedQueryData(runtimeKey, (prev) =>
          prev?.kind === "ssh" ? { ...prev, session: disconnected } : prev,
        );
        owner.setScopedQueryData(sessionsKey, (sessions) =>
          sessions?.map((entry) => entry.id === disconnected.id ? disconnected : entry),
        );
      }
    },
    onCancel: "close",
  });
}

function LeaveMachineDialog({
  host,
  forget,
  workspace,
  session,
  cancel,
  confirm,
  isDisabled,
  isPending,
  errorMessage,
}: DialogContentProps<StopHost | null> & {
  host: string;
  forget: boolean;
  workspace: Workspace | null;
  session: RemoteSessionInfo | null;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const machines = useMachines();
  const cancelRef = useRef<HTMLButtonElement>(null);
  const [stop, setStop] = useState(forget);

  const name = autoDir(machines.machineName(host));
  const stopWorkspace = workspace && session && session.status !== "needsInstall" && !session.needsUser ? workspace : null;
  const previewQuery = useQuery({
    ...(stopWorkspace ?? machines.owner).queries.getRemoteStopPreviewQuery(),
    enabled: stopWorkspace !== null && stop,
  });
  const { refetch } = previewQuery;

  useEffect(() => {
    if (errorMessage !== null && stopWorkspace && stop) void refetch();
  }, [errorMessage, stopWorkspace, stop, refetch]);

  const stopError = previewQuery.error?.message ?? null;
  const stopping = stopWorkspace !== null && stop && stopError === null;
  const preview = stopping ? previewQuery.data ?? null : null;
  const attached = session?.status === "connected";
  const impacts = preview ? stopImpacts(preview, attached) : [];
  const description = forget
    ? stopping ? m.remote_forget_stop_description() : m.remote_forget_description()
    : stopping ? m.remote_disconnect_stop_description() : m.remote_persistence_explanation();

  return (
    <DialogContent
      initialFocus={cancelRef}
      aria-labelledby={elementId("leave-machine-title")}
      aria-describedby={elementId("leave-machine-description")}
    >
      <DialogTitle id={elementId("leave-machine-title")}>
        {forget ? m.remote_forget_title({ host: name }) : m.remote_disconnect_title({ host: name })}
      </DialogTitle>
      <DialogDescription id={elementId("leave-machine-description")}>{description}</DialogDescription>
      {stopWorkspace && (
        <div className="mt-4 text-sm text-text">
          <label className="flex items-start gap-2">
            <input
              type="checkbox"
              checked={stopping}
              disabled={isDisabled || stopError !== null}
              onChange={(event) => setStop(event.target.checked)}
              className="mt-0.75 size-4 shrink-0 cursor-pointer accent-primary disabled:cursor-default"
            />
            <span className={cn(stopError !== null && "text-subtext")}>{m.remote_also_stop_host()}</span>
          </label>
          <div className="ms-6 mt-1.5 text-subtext">
            {stopError !== null ? (
              <p className="m-0">{stopError}</p>
            ) : stopping && previewQuery.isPending ? (
              <p className="m-0 flex items-center gap-2"><Spinner />{m.remote_stop_checking()}</p>
            ) : impacts.length > 0 ? (
              <>
                <p className="m-0">{m.remote_stop_impact_intro()}</p>
                <ul className="mt-1 mb-0 space-y-0.5 ps-5">
                  {impacts.map((impact) => <li key={impact}>{impact}</li>)}
                </ul>
              </>
            ) : null}
          </div>
        </div>
      )}
      {errorMessage !== null && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{errorMessage}</p>}
      <DialogFooter>
        <Button ref={cancelRef} disabled={isDisabled} onClick={cancel}>{m.common_cancel()}</Button>
        <Button
          variant={forget || stopping ? "danger" : "primary"}
          disabled={isDisabled || (stopping && !preview)}
          onClick={() => confirm(stopWorkspace && preview ? { workspace: stopWorkspace, preview } : null)}
        >
          {isPending && <Spinner />}
          {forget ? m.remote_forget() : m.remote_disconnect()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}
