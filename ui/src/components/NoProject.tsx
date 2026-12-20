import { useContext, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { FolderInput, FolderPlus, X } from "lucide-react";

import type { ChatSession, Project } from "../api";
import type { DialogContentProps } from "../dialog";
import { autoDir, ltr } from "../i18n";
import { getLocale } from "../paraglide/runtime.js";
import { m } from "../paraglide/messages.js";
import { mutCreateProject, mutDeleteProject, mutJoinProject, mutMoveChatToProject } from "../queries/projects";
import { useWorkspace, type Workspace } from "../workspace";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { defaultProjectPath, useDebouncedValue } from "./NewProjectForm";
import { ProjectIconTile } from "./ProjectIcon";
import { Button, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, IconButton, Input, Spinner, Tooltip, showAlert } from "./ui";

export type ProjectProposal = { name: string; path: string };
export type ProjectMoveProposal = { project: string; chat?: string };

export const projectLabel = (project: Pick<Project, "name" | "unnamed">) => project.unnamed ? m.projects_home_new_project() : project.name;

function flagValue(argv: readonly string[], name: string) {
  const index = argv.findIndex((token) => token === name || token.startsWith(`${name}=`));
  if (index < 0) return undefined;
  return argv[index].startsWith(`${name}=`) ? argv[index].slice(name.length + 1) : argv[index + 1];
}

export function projectProposal(argv: readonly string[] | null): ProjectProposal | null {
  if (argv?.[0] !== "project" || argv[1] !== "create") return null;
  const name = flagValue(argv, "--name")?.trim();
  if (!name) return null;
  return { name, path: flagValue(argv, "--path")?.trim() || defaultProjectPath(name) };
}

export function projectMoveProposal(argv: readonly string[] | null): ProjectMoveProposal | null {
  if (argv?.[0] !== "project" || argv[1] !== "move") return null;
  const project = flagValue(argv, "--project")?.trim();
  if (!project) return null;
  const chat = flagValue(argv, "--chat")?.trim();
  return chat ? { project, chat } : { project };
}

function CreateProjectDialog({ confirm, cancel, cancelable, isDisabled, isPending, errorMessage, initial, title, description }: DialogContentProps<ProjectProposal> & {
  initial?: Partial<ProjectProposal>;
  title: string;
  description: string;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const { getProjectPathStatusQuery } = useWorkspace().queries;

  const [name, setName] = useState(initial?.name ?? "");
  const [typedPath, setTypedPath] = useState(initial?.path ?? null);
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

export function showCreateProject(workspace: Workspace, project: Project, session: Pick<ChatSession, "id">, proposal?: ProjectProposal & { id: string }) {
  workspace.dialogs.showCustomDialog({
    component: CreateProjectDialog,
    props: {
      initial: proposal ?? (project.scratch && !project.unnamed ? { name: project.name } : undefined),
      title: project.scratch ? m.create_project_title() : m.create_project_move_title(),
      description: project.scratch ? m.create_project_folder_description() : m.create_project_split_description({ project: autoDir(project.name) }),
    },
    onConfirm: async ({ name, path }) => {
      await mutMoveChatToProject.runAsHeadlessPromise(workspace, session.id, { name, path, project: project.id, scratch: project.scratch, proposal: proposal?.id ?? "" }, {});
    },
    onCancel: "close",
  });
}

export function PendingProjectMove({ session }: { session: ChatSession }) {
  const { cancelChatProjectMove } = useWorkspace().api;
  if (!session.pendingProject) return null;
  return (
    <span className="flex min-w-0 items-center gap-1 rounded-md border border-border bg-surface ps-2.5 text-sm text-subtext">
      <span className="min-w-0 truncate">{m.create_project_pending({ name: autoDir(session.pendingProject.name) })}</span>
      <Tooltip interactive content={m.create_project_pending_cancel()} className="rounded-sm">
        <IconButton size="small" aria-label={m.create_project_pending_cancel()}
          onClick={() => void cancelChatProjectMove(session.id, session.pendingProject?.requestedAt).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"))}>
          <X size={14} />
        </IconButton>
      </Tooltip>
    </span>
  );
}

export function ProjectProposalCard({ id, proposal, proposedAt, project, session }: {
  id: string;
  proposal: ProjectProposal;
  proposedAt: number;
  project: Project | undefined;
  session: ChatSession | undefined;
}) {
  const workspace = useWorkspace();
  const madeSince = project && !project.scratch && project.createdAt >= proposedAt;
  const created = madeSince && (project.proposal == null || project.proposal === id);
  const pending = session?.pendingProject;
  const waiting = pending && (pending.proposal == null || pending.proposal === id);
  return (
    <div className="flex w-full items-start gap-3 rounded-lg border border-border bg-background px-3 py-2.5">
      <span className="flex h-6 shrink-0 items-center text-subtext"><FolderPlus size={16} aria-hidden="true" /></span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="truncate text-base font-medium text-text">{autoDir(created ? project.name : proposal.name)}</span>
        <span className="truncate text-sm text-subtext" dir="ltr">{ltr(created ? project.path : proposal.path)}</span>
      </span>
      {madeSince ? <span className="flex h-6 shrink-0 items-center text-sm text-subtext">{created ? m.create_project_created() : m.create_project_not_created()}</span>
        : waiting ? <PendingProjectMove session={session} />
          : project && session && <Button size="small" className="shrink-0" onClick={() => showCreateProject(workspace, project, session, { ...proposal, id })}>{m.create_project_review()}</Button>}
    </div>
  );
}

export const joinTargets = (projects: readonly Project[], current: string | undefined) =>
  projects.filter((project) => !project.scratch && project.id !== current);

const NEW_PROJECT = "__new_project__";

type MoveProjectChoice =
  | { kind: "existing"; target: string }
  | { kind: "new"; name: string; path: string };

function JoinProjectDialog({ confirm, cancel, cancelable, isDisabled, isPending, errorMessage, current, initial }: DialogContentProps<MoveProjectChoice> & {
  current: string | undefined;
  initial?: string;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const { listProjectsQuery, getProjectPathStatusQuery } = useWorkspace().queries;
  const projects = useQuery(listProjectsQuery());
  const targets = joinTargets(projects.data ?? [], current);
  const [chosen, setChosen] = useState(initial);
  const [name, setName] = useState("");
  const [typedPath, setTypedPath] = useState<string | null>(null);
  const path = typedPath ?? defaultProjectPath(name);
  const creating = chosen === NEW_PROJECT || (chosen === undefined && projects.isSuccess && targets.length === 0);
  const target = creating ? undefined : targets.find((project) => project.id === chosen)?.id;
  const trimmedName = name.trim();
  const trimmedPath = path.trim();
  const checkedPath = useDebouncedValue(trimmedPath, 200);
  const status = useQuery({ ...getProjectPathStatusQuery(checkedPath), enabled: creating && Boolean(checkedPath) && checkedPath === trimmedPath });
  const currentStatus = checkedPath === trimmedPath ? status.data : undefined;
  const pathError = !creating ? null
    : currentStatus?.exists && currentStatus.directory === false ? m.new_project_destination_is_file()
      : currentStatus?.exists ? m.new_project_folder_exists()
        : status.error?.message ?? null;
  const canSubmit = creating ? Boolean(trimmedName && trimmedPath) && !pathError : Boolean(target);
  const list = useRef<HTMLDivElement>(null);
  return (
    <DialogContent
      className="w-lg"
      initialFocus={() => list.current?.querySelector<HTMLElement>('[aria-checked="true"]') ?? list.current?.querySelector<HTMLElement>('[role="radio"]') ?? true}
      render={<form action="#" onSubmit={(event) => {
        event.preventDefault();
        if (creating) {
          if (trimmedName && trimmedPath && !pathError) confirm({ kind: "new", name: trimmedName, path: trimmedPath });
        } else if (target) {
          confirm({ kind: "existing", target });
        }
      }} />}
    >
      <DialogHeader>
        <DialogTitle>{m.move_project_title()}</DialogTitle>
        <DialogDescription>{m.move_project_description()}</DialogDescription>
      </DialogHeader>
      {projects.isPending ? <div className="mt-4 flex justify-center"><Spinner /></div>
        : projects.isError ? <p role="alert" className="mt-4 mb-0 text-sm text-accent-red">{projects.error.message}</p>
          : (
            <>
              {targets.length === 0 && <p className="mt-4 mb-0 text-sm text-subtext">{m.move_project_none()}</p>}
              <div ref={list} role="radiogroup" aria-label={m.move_project_title()} className="mt-4 -mx-1 grid max-h-80 gap-1 overflow-y-auto px-1 py-1">
                {targets.map((project) => (
                  <button
                    key={project.id}
                    type="button"
                    role="radio"
                    aria-checked={project.id === target}
                    disabled={isDisabled}
                    onClick={() => setChosen(project.id)}
                    className="flex min-w-0 items-center gap-3 rounded-lg border border-transparent px-3 py-2 text-start text-text outline-none hover:bg-surface focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-solid focus-visible:outline-focus aria-checked:border-primary aria-checked:bg-surface disabled:opacity-50"
                  >
                    <span aria-hidden="true" className="grid size-4 shrink-0 place-items-center rounded-full border border-border">
                      {project.id === target && <span className="size-2 rounded-full bg-primary" />}
                    </span>
                    <ProjectIconTile project={project} size="sm" />
                    <span className="flex min-w-0 flex-col">
                      <span className="truncate text-base font-medium">{autoDir(project.name)}</span>
                      <span className="truncate text-sm text-subtext" dir="ltr">{ltr(project.path)}</span>
                    </span>
                  </button>
                ))}
                <button
                  type="button"
                  role="radio"
                  aria-checked={creating}
                  disabled={isDisabled}
                  onClick={() => setChosen(NEW_PROJECT)}
                  className="flex min-w-0 items-center gap-3 rounded-lg border border-transparent px-3 py-2 text-start text-text outline-none hover:bg-surface focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-solid focus-visible:outline-focus aria-checked:border-primary aria-checked:bg-surface disabled:opacity-50"
                >
                  <span aria-hidden="true" className="grid size-4 shrink-0 place-items-center rounded-full border border-border">
                    {creating && <span className="size-2 rounded-full bg-primary" />}
                  </span>
                  <span aria-hidden="true" className="grid size-8 shrink-0 place-items-center rounded-md border border-border bg-surface text-subtext"><FolderPlus size={16} /></span>
                  <span className="flex min-w-0 flex-col">
                    <span className="truncate text-base font-medium">{m.move_project_new()}</span>
                    <span className="truncate text-sm text-subtext">{m.move_project_new_description()}</span>
                  </span>
                </button>
              </div>
              {creating && (
                <div role="group" aria-label={m.move_project_new()} className="mt-3 flex flex-col gap-3 rounded-lg border border-border p-3">
                  <label className="flex flex-col gap-1.5 text-sm font-medium">
                    {m.new_project_form_project_name()}
                    <Input value={name} disabled={isDisabled} placeholder={m.new_project_form_my_research()}
                      onChange={(event) => {
                        setChosen(NEW_PROJECT);
                        setName(event.target.value);
                      }} />
                  </label>
                  <label className="flex flex-col gap-1.5 text-sm font-medium">
                    {m.new_project_form_project_location()}
                    <Input value={path} disabled={isDisabled} placeholder="~/OpenResearch/my-research" spellCheck={false} dir="ltr"
                      aria-invalid={pathError ? true : undefined}
                      aria-describedby={pathError ? elementId("move-project-path-error") : undefined}
                      onChange={(event) => {
                        setChosen(NEW_PROJECT);
                        setTypedPath(event.target.value);
                      }} />
                    {pathError && <span id={elementId("move-project-path-error")} role="alert" className="text-sm font-normal text-accent-red">{pathError}</span>}
                  </label>
                </div>
              )}
            </>
          )}
      {errorMessage != null && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{errorMessage}</p>}
      <DialogFooter>
        {cancelable && <Button type="button" onClick={cancel} disabled={isDisabled}>{m.common_cancel()}</Button>}
        <Button type="submit" variant="primary" disabled={!canSubmit || isDisabled}>
          {isPending && <Spinner />}
          {creating ? m.move_project_new_confirm() : m.move_project_confirm()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

export function showJoinProject(workspace: Workspace, project: Pick<Project, "id" | "scratch"> | undefined, session: Pick<ChatSession, "id">, proposal?: { id: string; target?: string }) {
  const join = async (target: string) => {
    const result = await mutJoinProject.runAsHeadlessPromise(workspace, session.id, { target, project: project?.id, scratch: project?.scratch, proposal: proposal?.id ?? "" }, {});
    if (result.pending || !result.renamed.length) return;
    const files = new Intl.ListFormat(getLocale()).format(result.renamed.map(({ to }) => ltr(to)));
    showAlert(m.move_project_renamed_artifacts({ project: autoDir(result.project.name), files }), "info");
  };
  workspace.dialogs.showCustomDialog({
    component: JoinProjectDialog,
    props: { current: project?.id, initial: proposal?.target },
    onConfirm: async (choice) => {
      if (choice.kind === "existing") {
        await join(choice.target);
        return;
      }
      const created = await mutCreateProject.runAsHeadlessPromise(workspace, {
        name: choice.name,
        path: choice.path,
        creationMode: "blank",
        createFolder: true,
        requireNewFolder: true,
        initializeGit: true,
        githubSyncEnabled: false,
        locale: getLocale(),
      }, {});
      try {
        await join(created.project.id);
      } catch (error) {
        try {
          const sessions = await workspace.api.listChatSessions(created.project.id);
          if (sessions.some((row) => row.id === session.id)) {
            await Promise.all([
              workspace.queryClient.invalidateQueries({ queryKey: workspace.queries.listProjectsQuery().queryKey }),
              workspace.queryClient.invalidateQueries({ queryKey: workspace.queries.listChatSessionsQuery(created.project.id).queryKey }),
              ...(project?.id
                ? [workspace.queryClient.invalidateQueries({ queryKey: workspace.queries.listChatSessionsQuery(project.id).queryKey })]
                : []),
            ]);
            return;
          }
          if (sessions.length === 0) {
            const artifactsError = await mutDeleteProject.runAsHeadlessPromise(
              workspace,
              created.project.id,
              false,
              { onlyEmpty: true, deleteFolder: true },
              {},
            );
            if (artifactsError) showAlert(artifactsError, "error");
          }
        } catch (cleanupError) {
          showAlert(cleanupError instanceof Error ? cleanupError.message : String(cleanupError), "error");
        }
        throw error;
      }
    },
    onCancel: "close",
  });
}

export function ProjectMoveCard({ id, proposal, session }: {
  id: string;
  proposal: ProjectMoveProposal;
  session: ChatSession | undefined;
}) {
  const workspace = useWorkspace();
  const { listProjectsQuery, getChatSessionQuery } = workspace.queries;
  const projects = useQuery(listProjectsQuery());
  const other = proposal.chat && proposal.chat !== session?.id ? proposal.chat : undefined;
  const otherChat = useQuery({ ...getChatSessionQuery(other ?? ""), enabled: Boolean(other) });
  const moving = other ? otherChat.data : session;
  const target = projects.data?.find((project) => project.id === proposal.project);
  const current = projects.data?.find((project) => project.id === moving?.projectId);
  const pending = moving?.pendingProject;
  const waiting = pending?.target != null && (pending.proposal === id || (pending.proposal == null && pending.target === proposal.project));
  const problem = projects.error ?? otherChat.error;
  return (
    <div className="flex w-full items-start gap-3 rounded-lg border border-border bg-background px-3 py-2.5">
      <span className="flex h-6 shrink-0 items-center text-subtext"><FolderInput size={16} aria-hidden="true" /></span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="truncate text-base font-medium text-text">{target ? autoDir(target.name) : projects.isSuccess ? m.move_project_missing() : null}</span>
        {other && moving && <span className="truncate text-sm text-subtext">{m.move_project_other_chat({ title: autoDir(moving.title?.trim() || m.chat_untitled()) })}</span>}
        {target && <span className="truncate text-sm text-subtext" dir="ltr">{ltr(target.path)}</span>}
        {problem && <span role="alert" className="text-sm text-accent-red">{problem.message}</span>}
      </span>
      {problem || (!moving && !(other && otherChat.isPending)) ? null
        : !projects.isSuccess || !moving ? <span className="flex h-6 shrink-0 items-center"><Spinner /></span>
          : moving.projectId === proposal.project ? <span className="flex h-6 shrink-0 items-center text-sm text-subtext">{m.move_project_moved()}</span>
            : waiting ? <PendingProjectMove session={moving} />
              : <Button size="small" className="shrink-0" onClick={() => showJoinProject(workspace, current, moving, { id, target: target?.id })}>{m.create_project_review()}</Button>}
    </div>
  );
}
