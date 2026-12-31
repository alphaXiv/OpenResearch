import { useContext, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { X } from "lucide-react";

import type { ChatSession, Project } from "@/api/api";
import type { DialogContentProps } from "@/components/ui/dialogs";
import { autoDir } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { mutMoveChatToProject } from "@/mutations/projects";
import { useWorkspace, type Workspace } from "@/hooks/useWorkspace";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { defaultProjectPath } from "./NewProjectForm";
import { Button, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, IconButton, Input, Spinner, Tooltip } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";

export const projectLabel = (project: Pick<Project, "name" | "unnamed">) => project.unnamed ? m.projects_home_new_project() : project.name;

function CreateProjectDialog({ confirm, cancel, cancelable, isDisabled, isPending, errorMessage, initialName, title, description }: DialogContentProps<{ name: string; path: string }> & {
  initialName?: string;
  title: string;
  description: string;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const { getProjectPathStatusQuery } = useWorkspace().queries;

  const [name, setName] = useState(initialName ?? "");
  const [typedPath, setTypedPath] = useState<string | null>(null);
  const path = typedPath ?? defaultProjectPath(name);

  const checkedPath = useDebouncedValue(path.trim(), 200);
  const status = useQuery({ ...getProjectPathStatusQuery(checkedPath), enabled: Boolean(checkedPath) && checkedPath === path.trim() });
  const current = checkedPath === path.trim() ? status.data : undefined;
  const pathError = current?.exists && current.directory === false ? m.new_project_destination_is_file()
    : current?.exists && current.empty === false ? m.create_project_folder_has_files()
      : status.error?.message ?? null;
  const canSubmit = Boolean(name.trim() && path.trim()) && !pathError;

  return (
    <DialogContent
      className="w-lg"
      render={<form action="#" onSubmit={(event) => {
        event.preventDefault();
        if (canSubmit) confirm({ name: name.trim(), path: path.trim() });
      }} />}
    >
      <DialogHeader>
        <DialogTitle>{title}</DialogTitle>
        <DialogDescription>{description}</DialogDescription>
      </DialogHeader>
      <div className="mt-4 flex flex-col gap-3">
        <label className="flex flex-col gap-1.5 text-sm font-medium">
          {m.new_project_form_project_name()}
          <Input value={name} disabled={isDisabled} placeholder={m.new_project_form_my_research()}
            onChange={(event) => setName(event.target.value)} />
        </label>
        <label className="flex flex-col gap-1.5 text-sm font-medium">
          {m.new_project_form_project_location()}
          <Input value={path} disabled={isDisabled} placeholder="~/OpenResearch/my-research" spellCheck={false} dir="ltr"
            aria-invalid={pathError ? true : undefined}
            aria-describedby={pathError ? elementId("create-project-path-error") : undefined}
            onChange={(event) => setTypedPath(event.target.value)} />
          {pathError && <span id={elementId("create-project-path-error")} role="alert" className="text-sm font-normal text-accent-red">{pathError}</span>}
        </label>
      </div>
      {errorMessage != null && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{errorMessage}</p>}
      <DialogFooter>
        {cancelable && <Button type="button" onClick={cancel} disabled={isDisabled}>{m.common_cancel()}</Button>}
        <Button type="submit" variant="primary" disabled={!canSubmit || isDisabled}>
          {isPending && <Spinner />}
          {m.create_project_confirm()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

export function showCreateProject(workspace: Workspace, project: Project, session: Pick<ChatSession, "id" | "suggestedProjectName">) {
  workspace.dialogs.showCustomDialog({
    component: CreateProjectDialog,
    props: {
      initialName: !project.scratch ? undefined : project.unnamed ? session.suggestedProjectName ?? undefined : project.name,
      title: project.scratch ? m.create_project_title() : m.create_project_move_title(),
      description: project.scratch ? m.create_project_folder_description() : m.create_project_split_description({ project: autoDir(project.name) }),
    },
    onConfirm: async ({ name, path }) => {
      await mutMoveChatToProject.runAsHeadlessPromise(workspace, session.id, { name, path, project: project.id, scratch: project.scratch }, {});
    },
    onCancel: "close",
  });
}

export function PendingProjectMove({ session }: { session: ChatSession }) {
  const { call } = useWorkspace();
  if (!session.pendingProject) return null;
  return (
    <span className="flex min-w-0 items-center gap-1 rounded-md border border-border bg-surface ps-2.5 text-sm text-subtext">
      <span className="min-w-0 truncate">{m.create_project_pending({ name: autoDir(session.pendingProject.name) })}</span>
      <Tooltip interactive content={m.create_project_pending_cancel()} className="rounded-sm">
        <IconButton size="small" aria-label={m.create_project_pending_cancel()}
          onClick={() => void call("chats.cancelProjectMove", { id: session.id }, { requestedAt: session.pendingProject?.requestedAt }).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"))}>
          <X size={14} />
        </IconButton>
      </Tooltip>
    </span>
  );
}
