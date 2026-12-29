import { useContext, useEffect, useRef, useState } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { type Workspace, useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";

import { X } from "lucide-react";

import type { createDialogs, DialogContentProps } from "@/components/ui/dialogs";
import type { SshConfigFile } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { mutSaveSshConfig } from "@/mutations/settings";
import { CodeEditor } from "@/components/files/CodeEditor";
import { Button, DialogContent, DialogTitle, IconButton, Spinner } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";

export function showSshConfigDialog(dialogs: ReturnType<typeof createDialogs>, onClose?: () => void, workspace?: Workspace) {
  const beforeCancel = { current: () => Promise.resolve() };

  dialogs.showCustomDialog({
    component: SshConfigDialog,
    props: { beforeCancel, workspace },
    onConfirm: () => {},
    onCancel: async () => {
      await beforeCancel.current();
      onClose?.();
    },
  });
}

export function SshConfigDialog({
  cancel,
  isDisabled,
  beforeCancel,
  onSaved,
  workspace: dataWorkspace,
}: DialogContentProps<void> & {
  beforeCancel: { current: () => Promise<void> };
  onSaved?: () => void;
  workspace?: Workspace;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const currentWorkspace = useWorkspace();
  const workspace = dataWorkspace ?? currentWorkspace;
  const { showConfirmDialog } = currentWorkspace.dialogs;

  const fileQuery = useQuery(workspace.queries.getSshConfigQuery(), workspace.queryClient);
  const [file, setFile] = useState<SshConfigFile | null>(() => fileQuery.data ?? null);
  const [draft, setDraft] = useState(() => fileQuery.data?.content ?? "");
  const loadError = !file && fileQuery.error ? fileQuery.error.message : null;
  const [saving, setSaving] = useState(false);
  const dialogRef = useRef<HTMLDivElement>(null);
  const dirty = file !== null && draft !== file.content;
  const dirtyRef = useRef(dirty);
  const savingRef = useRef(saving);
  dirtyRef.current = dirty;
  savingRef.current = saving;

  useEffect(() => {
    if (!fileQuery.data || dirtyRef.current || savingRef.current) return;
    setFile(fileQuery.data);
    setDraft(fileQuery.data.content);
  }, [fileQuery.data]);

  beforeCancel.current = () => {
    if (savingRef.current) return Promise.reject(new Error("The SSH config is still saving"));
    if (!dirtyRef.current) return Promise.resolve();

    return new Promise<void>((resolve, reject) => {
      showConfirmDialog({
        title: m.ssh_config_title(),
        description: m.ssh_config_discard_changes(),
        destructive: true,
        onConfirm: resolve,
        onCancel: () => { reject(new Error("Kept the unsaved SSH config")); },
      });
    });
  };

  async function save() {
    if (!file || !dirty || saving || isDisabled) return;
    setSaving(true);
    try {
      await mutSaveSshConfig.runAsHeadlessPromise(workspace, draft, file.content, {});
      setFile({ ...file, content: draft });
      onSaved?.();
      showAlert(m.ssh_config_saved(), "success");
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setSaving(false);
    }
  }

  return <DialogContent
      ref={dialogRef}
      initialFocus={() => dialogRef.current?.querySelector("textarea") ?? true}
      className="relative flex h-[min(48rem,calc(100vh-2.5rem))] w-200 max-w-full flex-col overflow-hidden p-0"
      aria-labelledby={elementId("ssh-config-dialog-title")}
    >
      <div className="shrink-0 px-6 pt-5 pb-4 pe-14">
        <DialogTitle id={elementId("ssh-config-dialog-title")}>
          {m.ssh_config_title()}
        </DialogTitle>
        <code className="mt-1 block font-mono text-sm text-subtext">~/.ssh/config</code>
      </div>
      <IconButton
        className="absolute end-3.5 top-3.5"
        aria-label={m.ssh_config_close()}
        onClick={cancel}
        disabled={saving || isDisabled}
      >
        <X size={16} />
      </IconButton>
      <div className="file-view min-h-0 flex-1 border-y border-border-variant bg-background">
        {loadError ? (
          <p className="m-5 text-sm text-accent-red">{loadError}</p>
        ) : file === null ? (
          <div className="flex items-center gap-2 p-5 text-sm text-subtext">
            <Spinner /> {m.ssh_config_loading()}
          </div>
        ) : (
          <CodeEditor
            value={draft}
            onChange={setDraft}
            onSave={() => void save()}
            readOnly={isDisabled}
            path={file.path}
          />
        )}
      </div>
      <div className="flex shrink-0 justify-end gap-2.5 p-4">
        <Button onClick={cancel} disabled={saving || isDisabled}>{m.settings_page_cancel()}</Button>
        <Button variant="primary" onClick={() => void save()} disabled={!dirty || saving || isDisabled}>
          {saving ? m.common_saving() : m.common_save()}
        </Button>
      </div>
    </DialogContent>;
}
