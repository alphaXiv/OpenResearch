import { useContext, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { FolderInput, FolderPlus, X } from "lucide-react";

import type { ChatSession, Project } from "../api";
import type { DialogContentProps } from "../dialog";
import { autoDir, ltr } from "../i18n";
import { getLocale } from "../paraglide/runtime.js";
import { m } from "../paraglide/messages.js";
import { mutJoinProject, mutMoveChatToProject } from "../queries/projects";
import { useWorkspace } from "../workspace";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { defaultProjectPath, useDebouncedValue } from "./NewProjectForm";
import { ProjectIconTile } from "./ProjectIcon";
import { Button, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, IconButton, Input, Spinner, Tooltip, showAlert } from "./ui";

export type ProjectProposal = { name: string; path: string };
/** An agent's `orx project move`: the project to join, and the chat to move when not its own. */
export type ProjectMoveProposal = { project: string; chat?: string };

/** What the app calls a project: one nobody has named yet is a new project. */
export const projectLabel = (project: Pick<Project, "name" | "unnamed">) => project.unnamed ? m.projects_home_new_project() : project.name;

function flagValue(argv: readonly string[], name: string) {
  const index = argv.findIndex((token) => token === name || token.startsWith(`${name}=`));
  if (index < 0) return undefined;
  return argv[index].startsWith(`${name}=`) ? argv[index].slice(name.length + 1) : argv[index + 1];
}

/** The project `orx project create --name … [--path …]` proposes, from its argv after `orx`. */
export function projectProposal(argv: readonly string[] | null): ProjectProposal | null {
  if (argv?.[0] !== "project" || argv[1] !== "create") return null;
  const name = flagValue(argv, "--name")?.trim();
  if (!name) return null;
  return { name, path: flagValue(argv, "--path")?.trim() || defaultProjectPath(name) };
}

/** The move `orx project move --project … [--chat …]` proposes, from its argv after `orx`. */
export function projectMoveProposal(argv: readonly string[] | null): ProjectMoveProposal | null {
  if (argv?.[0] !== "project" || argv[1] !== "move") return null;
  const project = flagValue(argv, "--project")?.trim();
  if (!project) return null;
  const chat = flagValue(argv, "--chat")?.trim();
  return chat ? { project, chat } : { project };
}

/** Name a chat without a project and choose the folder its code moves to. */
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

/** Opens the dialog that makes `session` a project of its own: a chat without a
 * project becomes one, and a chat in `project` moves into a new one, starting
 * from the agent's `proposal` when the user reviews one. */
export function useCreateProject() {
  const workspace = useWorkspace();
  return (project: Project, session: Pick<ChatSession, "id">, proposal?: ProjectProposal & { id: string }) =>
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

/** The move waiting for the chat's turn to end, with a way to call it off. */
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

/** An agent's `orx project create`: the project it proposes, until the user creates it or another. */
export function ProjectProposalCard({ id, proposal, proposedAt, project, session }: {
  /** The tool call that proposed it. */
  id: string;
  proposal: ProjectProposal;
  /** When the agent proposed it; a project made since then is this one or replaced it. */
  proposedAt: number;
  project: Project | undefined;
  session: ChatSession | undefined;
}) {
  const createProject = useCreateProject();
  const madeSince = project && !project.scratch && project.createdAt >= proposedAt;
  // Without a recorded proposal, as from an older orx, the project made since is taken to be this one.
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
          : project && session && <Button size="small" className="shrink-0" onClick={() => createProject(project, session, { ...proposal, id })}>{m.create_project_review()}</Button>}
    </div>
  );
}

/** The projects a chat in `current` can move into. */
export const joinTargets = (projects: readonly Project[], current: string | undefined) =>
  projects.filter((project) => !project.scratch && project.id !== current);

/** Choose the existing project a chat moves into. */
function JoinProjectDialog({ confirm, cancel, cancelable, isDisabled, isPending, errorMessage, current, initial }: DialogContentProps<string> & {
  /** The chat's project now, which isn't offered. */
  current: string | undefined;
  initial?: string;
}) {
  const { listProjectsQuery } = useWorkspace().queries;
  const projects = useQuery(listProjectsQuery());
  const targets = joinTargets(projects.data ?? [], current);
  const [chosen, setChosen] = useState(initial);
  const target = targets.find((project) => project.id === chosen)?.id;
  const list = useRef<HTMLDivElement>(null);
  return (
    <DialogContent
      className="w-lg"
      initialFocus={() => list.current?.querySelector<HTMLElement>('[aria-checked="true"]') ?? list.current?.querySelector<HTMLElement>('[role="radio"]') ?? true}
      render={<form action="#" onSubmit={(event) => {
        event.preventDefault();
        if (target) confirm(target);
      }} />}
    >
      <DialogHeader>
        <DialogTitle>{m.move_project_title()}</DialogTitle>
        <DialogDescription>{m.move_project_description()}</DialogDescription>
      </DialogHeader>
      {projects.isPending ? <div className="mt-4 flex justify-center"><Spinner /></div>
        : projects.isError ? <p role="alert" className="mt-4 mb-0 text-sm text-accent-red">{projects.error.message}</p>
          : targets.length === 0 ? <p className="mt-4 mb-0 text-sm text-subtext">{m.move_project_none()}</p>
            : (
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
              </div>
            )}
      {errorMessage != null && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{errorMessage}</p>}
      <DialogFooter>
        {cancelable && <Button type="button" onClick={cancel} disabled={isDisabled}>{m.common_cancel()}</Button>}
        <Button type="submit" variant="primary" disabled={!target || isDisabled}>
          {isPending && <Spinner />}
          {m.move_project_confirm()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

/** Opens the dialog that moves `session`, in `project` when known, into an existing project,
 * starting from the project the agent's `proposal` names when the user reviews one. */
export function useJoinProject() {
  const workspace = useWorkspace();
  return (project: Pick<Project, "id" | "scratch"> | undefined, session: Pick<ChatSession, "id">, proposal?: { id: string; target?: string }) =>
    workspace.dialogs.showCustomDialog({
      component: JoinProjectDialog,
      props: { current: project?.id, initial: proposal?.target },
      onConfirm: async (target) => {
        const result = await mutJoinProject.runAsHeadlessPromise(workspace, session.id, { target, project: project?.id, scratch: project?.scratch, proposal: proposal?.id ?? "" }, {});
        if (result.pending || !result.renamed.length) return;
        const files = new Intl.ListFormat(getLocale()).format(result.renamed.map(({ to }) => ltr(to)));
        showAlert(m.move_project_renamed_artifacts({ project: autoDir(result.project.name), files }), "info");
      },
      onCancel: "close",
    });
}

/** An agent's `orx project move`: the move it proposes, until the chat joins that project. */
export function ProjectMoveCard({ id, proposal, session }: {
  /** The tool call that proposed it. */
  id: string;
  proposal: ProjectMoveProposal;
  /** The chat the agent runs in. */
  session: ChatSession | undefined;
}) {
  const { listProjectsQuery, getChatSessionQuery } = useWorkspace().queries;
  const joinProject = useJoinProject();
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
              : <Button size="small" className="shrink-0" onClick={() => joinProject(current, moving, { id, target: target?.id })}>{m.create_project_review()}</Button>}
    </div>
  );
}
