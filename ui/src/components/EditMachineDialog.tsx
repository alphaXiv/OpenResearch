import { useContext, useId, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Server, X } from "lucide-react";
import type { SshHost } from "../api";
import type { SshKeyStopped } from "../api.gen";
import type { createDialogs, DialogContentProps } from "../dialog";
import { autoDir } from "../i18n";
import { defaultLocalName } from "../localMachine";
import { useMachines } from "../machineSelection";
import { useWorkspace } from "../workspace";
import { m } from "../paraglide/messages.js";
import { mutUpdateRemoteHost, mutUpdateUiState } from "../queries/settings";
import { usable } from "../RemoteRuntime";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { AgentIconTile, BRAND_ICON } from "./AgentIcon";
import { MachineIconButton } from "./RemoteIcon";
import { KeyRemovalNote } from "./KeyOffer";
import { machineStatus } from "./MachineStatus";
import { showRemoteHostDialog, sshAddress } from "./RemoteHostDialog";
import { Button, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, IconButton, Input, Spinner, showAlert } from "./ui";

export function showEditMachineDialog(
  dialogs: ReturnType<typeof createDialogs>,
  host: SshHost | null,
) {
  dialogs.showCustomDialog({
    component: EditMachineDialog,
    props: { host },
    onConfirm: (save: () => Promise<void>) => save(),
    onCancel: "close",
  });
}

function EditMachineDialog({
  host,
  confirm,
  cancel,
  isDisabled,
  isPending,
  errorMessage,
}: DialogContentProps<() => Promise<void>> & { host: SshHost | null }) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const nameFieldId = useId();
  const sshFieldId = useId();
  const machines = useMachines();
  const { dialogs } = useWorkspace();
  const { owner } = machines;
  const names = useQuery(owner.queries.getUiStateQuery()).data?.machineNames ?? {};
  const session = host ? machines.sessions.find((entry) => entry.host === host.host) ?? null : null;
  const machine = host
    ? machines.machines.find((entry) => entry.id === session?.id) ?? null
    : machines.machines.find((entry) => entry.id === "local") ?? null;
  const connected = host ? Boolean(session && machine && usable(session.status)) : true;

  const key = host ? host.host : "local";
  const localHardware = useQuery({ ...owner.queries.getLocalMachineQuery(), enabled: !host }).data;
  const defaultName = host ? host.host : defaultLocalName(localHardware);
  const initialName = machines.machineName(key);
  const [name, setName] = useState(initialName);
  const initialCommand = host ? (host.command ?? sshAddress(host) ?? host.host) : "";
  const [command, setCommand] = useState(initialCommand);
  const [connecting, setConnecting] = useState(false);
  const [stoppingKey, setStoppingKey] = useState(false);
  const [stoppedKey, setStoppedKey] = useState<SshKeyStopped | null>(null);
  const trimmedName = name.trim();
  const trimmed = command.trim();
  const nameChanged = trimmedName !== initialName;
  const sshChanged = host !== null && trimmed !== initialCommand.trim();
  const changed = nameChanged || sshChanged;
  const sshKey = changed ? null : session?.sshKey;

  const tile = (
    <AgentIconTile
      icon={BRAND_ICON}
      brand={(size) => host ? <Server size={size} aria-hidden="true" /> : <machines.LocalIcon size={size} aria-hidden="true" />}
      size="lg"
    />
  );

  const handleSave = () => {
    if (!changed) {
      cancel();
      return;
    }
    const wasConnected = connected;
    confirm(async () => {
      let savedKey = key;
      if (host && sshChanged) {
        const result = await mutUpdateRemoteHost.runAsHeadlessPromise(owner, host.host, trimmed, {});
        savedKey = result.host;
        if (result.changed && wasConnected) {
          await machines.connectBackground(result.host).catch((error: unknown) => {
            showAlert(error instanceof Error ? error.message : String(error), "error");
          });
        }
      }
      if (!nameChanged && savedKey === key) return;
      const next = Object.fromEntries(Object.entries(names).filter(([entry]) => entry !== key));
      const chosen = nameChanged ? trimmedName : names[key];
      if (chosen && chosen !== (host ? savedKey : defaultName)) next[savedKey] = chosen;
      await mutUpdateUiState.runAsHeadlessPromise(owner, { machineNames: next }, {});
    });
  };

  const handleConnect = async () => {
    if (!host || connecting) return;
    setConnecting(true);
    try {
      const shown = await machines.connectBackground(host.host);
      if (machineStatus(shown).action) {
        cancel();
        showRemoteHostDialog(dialogs, { shown });
      }
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setConnecting(false);
    }
  };

  const handleStopKey = async (id: string, account: string) => {
    setStoppingKey(true);
    try {
      setStoppedKey(await owner.api.stopSshKey(id, account, false));
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setStoppingKey(false);
    }
  };

  return (
    <DialogContent
      className="relative flex max-h-[calc(100vh-2.5rem)] w-120 max-w-full flex-col overflow-y-auto p-6"
      aria-labelledby={elementId("edit-machine-dialog-title")}
    >
      <IconButton className="absolute end-3.5 top-3.5" aria-label={m.remote_dialog_close()} onClick={cancel} disabled={isDisabled}>
        <X size={16} />
      </IconButton>
      <DialogHeader className="pe-8">
        <DialogTitle id={elementId("edit-machine-dialog-title")}>{m.machine_edit_title()}</DialogTitle>
        <DialogDescription>
          {host
            ? m.machine_rename_remote_description({ host: autoDir(initialName) })
            : m.machine_edit_local_description()}
        </DialogDescription>
      </DialogHeader>

      <form
        id={elementId("edit-machine-form")}
        className="mt-5 flex flex-col gap-5"
        onSubmit={(event) => {
          event.preventDefault();
          handleSave();
        }}
      >
        <div className="flex flex-col gap-2">
          <div className="flex items-end gap-3">
            {connected && machine ? (
              <MachineIconButton
                key={session ? `${session.version} ${session.buildId}` : "local"}
                workspace={machine.workspace}
                host={trimmedName || defaultName}
                size="lg"
                fallback={tile}
              />
            ) : tile}
            <div className="flex min-w-0 flex-1 flex-col gap-1.5">
              <label htmlFor={nameFieldId} className="text-sm font-medium text-text">
                {m.machine_name_label()}
              </label>
              <Input
                id={nameFieldId}
                value={name}
                disabled={isDisabled}
                maxLength={80}
                dir="auto"
                onChange={(event) => setName(event.target.value)}
                placeholder={defaultName}
                autoComplete="off"
                spellCheck={false}
              />
            </div>
          </div>
          {!connected && (
            <div className="flex items-center gap-2">
              <p className="m-0 min-w-0 flex-1 text-xs text-subtext">{m.remote_icon_connect_first()}</p>
              <Button type="button" size="small" disabled={isDisabled || connecting} onClick={() => void handleConnect()}>
                {connecting && <Spinner />}
                {m.settings_connect()}
              </Button>
            </div>
          )}
        </div>

        {host && (
          <div className="flex flex-col gap-1.5">
            <label htmlFor={sshFieldId} className="text-sm font-medium text-text">
              {m.machine_edit_ssh_label()}
            </label>
            <Input
              id={sshFieldId}
              value={command}
              disabled={isDisabled}
              onChange={(event) => setCommand(event.target.value)}
              placeholder={m.remote_add_placeholder()}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
            />
            <p className="m-0 text-xs text-subtext">{m.machine_edit_ssh_hint()}</p>
          </div>
        )}
        {session && sshKey && (connected || sshKey.inUse || stoppedKey) && (
          <div className="flex items-center gap-3">
            <div className="min-w-0 flex-1">
              <span className="block text-sm font-medium text-text">{m.machine_key_label()}</span>
              <span className="mt-0.5 block text-xs text-subtext">{sshKey.inUse ? m.machine_key_used() : m.machine_key_unused()}</span>
            </div>
            {sshKey.inUse ? (
              <Button type="button" size="small" disabled={isDisabled || stoppingKey} onClick={() => void handleStopKey(session.id, sshKey.account)}>
                {stoppingKey && <Spinner />}
                {m.machine_key_stop()}
              </Button>
            ) : connected && (
              <Button type="button" size="small" disabled={isDisabled} onClick={() => {
                cancel();
                showRemoteHostDialog(dialogs, { shown: session, offerKey: true });
              }}>
                {m.remote_setup_action()}
              </Button>
            )}
          </div>
        )}
        {stoppedKey && sshKey && !sshKey.inUse && (
          <p role="status" className="-mt-3 mb-0 text-xs text-subtext">
            <KeyRemovalNote host={autoDir(initialName)} publicKey={stoppedKey.publicKey} />
          </p>
        )}
        {errorMessage && <p role="alert" className="m-0 text-sm text-accent-red">{errorMessage}</p>}
      </form>

      <DialogFooter className="mt-5">
        {changed ? (
          <>
            <Button type="button" onClick={cancel} disabled={isDisabled}>{m.common_cancel()}</Button>
            <Button type="submit" form={elementId("edit-machine-form")} variant="primary" disabled={isDisabled || (host !== null && !trimmed)}>
              {isPending && <Spinner />}
              {m.common_save()}
            </Button>
          </>
        ) : (
          <Button type="button" variant="primary" onClick={cancel} disabled={isDisabled}>
            {m.status_done()}
          </Button>
        )}
      </DialogFooter>
    </DialogContent>
  );
}
