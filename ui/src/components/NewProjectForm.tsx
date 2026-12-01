import { Fragment, useContext, useEffect, useMemo, useRef, useState } from "react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useWorkspace } from "../workspace";
import { useQuery } from "@tanstack/react-query";
import { mutCreateProject } from "../queries/projects";

import { m } from "../paraglide/messages.js";
import { getLocale } from "../paraglide/runtime.js";
import { ltr } from "../i18n";

import { ChevronDown, ChevronRight, CircleAlert, FolderOpen } from "lucide-react";
import type { PaperHit, Project, ResolvedPaper, AgentSelection } from "../api";
import { Button, SEGMENTED_CLASS_NAME } from "./ui";
import { PaperTitle } from "./PaperTitle";
import { defaultSelection } from "./ModelPicker";

export function useDebouncedValue(value: string, delay: number) {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), delay);
    return () => clearTimeout(timer);
  }, [value, delay]);
  return debounced;
}

/** Where a new project's folder goes unless the user picks one. */
export const defaultProjectPath = (name: string) => name.trim() ? `~/OpenResearch/${slugify(name, 48)}` : "";

export function slugify(text: string, maxLength?: number): string {
  const slug = text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return (maxLength ? slug.slice(0, maxLength) : slug) || "research-project";
}

function parsePaperId(input: string): string | null {
  const last = input.trim().split(/[?#]/)[0].split("/").filter(Boolean).pop() ?? "";
  const id = last.replace(/\.(pdf|md)$/i, "");
  return /^\d{4}\.\d{4,5}(v\d+)?$/.test(id) ? id : null;
}

function parseGithubRepository(url?: string | null): { owner: string; repo: string } | null {
  const match = url?.trim().match(/github\.com[/:]([^/]+)\/([^/?#]+)/i);
  if (!match) return null;
  return { owner: match[1], repo: match[2].replace(/\.git$/, "") };
}

function displayRepository(url: string): string {
  return url
    .trim()
    .replace(/^https?:\/\//i, "")
    .replace(/^git@([^:]+):/i, "$1/")
    .replace(/\.git$/i, "")
    .replace(/\/$/, "");
}

type Mode = "blank" | "folder" | "paper";
type ProjectDraft = {
  name: string;
  nameTouched: boolean;
  path: string;
  pathTouched: boolean;
};

const MODE_LABELS: Record<Mode, () => string> = {
  blank: m.new_project_form_blank_project,
  folder: m.new_project_form_existing_folder,
  paper: m.new_project_form_from_a_paper,
};

export function NewProjectForm({
  onCreated,
  onCancel,
  remote = false,
  preferredAgent,
  initialPaperId,
  modes = ["blank", "folder", "paper"],
}: {
  onCreated: (project: Project, githubPublicationError: string | null) => void;
  onCancel?: () => void;
  remote?: boolean;
  preferredAgent: AgentSelection | null;
  initialPaperId?: string;
  /** The ways to start, first one chosen; a single way shows no switcher. */
  modes?: Mode[];
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const {
    getHarnessesQuery,
    getProjectPathStatusQuery,
    githubAccountQuery,
    getProjectDefaultsQuery,
    githubProjectRepoPreviewQuery,
    repoAccessQuery,
    searchPapersQuery,
    resolvePaperQuery,
  } = useWorkspace().queries;
  const workspace = useWorkspace();
  const { pickProjectFolder, prewarmStarterPrompts } = workspace.api;
  const { queryClient } = workspace;

  const { data: harnesses = [] } = useQuery(getHarnessesQuery());
  const starterSelection = preferredAgent ?? defaultSelection(harnesses);
  const starterHarness = starterSelection?.harness;
  const starterModel = starterSelection?.model ?? null;
  const starterProfile = starterSelection?.profile ?? null;
  const starterAgent = useMemo(() => starterHarness ? { harness: starterHarness, model: starterModel, profile: starterProfile } : undefined, [starterHarness, starterModel, starterProfile]);
  const [mode, setMode] = useState<Mode>(initialPaperId ? "paper" : modes[0]);
  const [name, setName] = useState("");
  const [nameTouched, setNameTouched] = useState(false);
  const [path, setPath] = useState("");
  const [pathTouched, setPathTouched] = useState(false);
  const [pickingFolder, setPickingFolder] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [githubSyncEnabled, setGithubSyncEnabled] = useState(false);
  const [paperQuery, setPaperQuery] = useState("");
  // A paper an openresearch:// link filled in isn't the user's pick until they create it.
  const [paperFromLink, setPaperFromLink] = useState(Boolean(initialPaperId));
  const [paper, setPaper] = useState<ResolvedPaper | null>(null);
  const [choosingPaper, setChoosingPaper] = useState(false);
  const seq = useRef(0);
  const folderPickSeq = useRef(0);
  const drafts = useRef<Record<Mode, ProjectDraft>>({
    blank: { name: "", nameTouched: false, path: "", pathTouched: false },
    folder: { name: "", nameTouched: false, path: "", pathTouched: false },
    paper: { name: "", nameTouched: false, path: "", pathTouched: false },
  });
  const paperGithubRepo = mode === "paper" ? parseGithubRepository(paper?.repoUrl) : null;
  const automaticBlankProjectPath = defaultProjectPath(name);
  const automaticPaperProjectPath = `~/OpenResearch/${slugify(name || paper?.title || paper?.paperId || "")}`;
  const projectPath = mode === "blank" && !pathTouched
    ? automaticBlankProjectPath
    : mode === "paper" && paper && !pathTouched
      ? automaticPaperProjectPath
      : path;
  const checkedPath = useDebouncedValue(projectPath.trim(), 200);
  const pathQuery = useQuery({ ...getProjectPathStatusQuery(checkedPath), enabled: Boolean(checkedPath) && checkedPath === projectPath.trim() });
  const pathStatus = checkedPath === projectPath.trim() ? pathQuery.data ?? null : null;
  const pathError = checkedPath === projectPath.trim() ? pathQuery.error?.message ?? null : null;
  const checkingPath = Boolean(projectPath.trim()) && (checkedPath !== projectPath.trim() || pathQuery.isFetching);
  const existingGithubRepo = paperGithubRepo ?? (
    mode === "folder" && pathStatus?.githubOwner && pathStatus.githubRepo
      ? { owner: pathStatus.githubOwner, repo: pathStatus.githubRepo }
      : null
  );

  const accountQuery = useQuery(githubAccountQuery());
  const githubLogin = accountQuery.data?.login ?? (accountQuery.isPending ? undefined : null);
  const defaultsQuery = useQuery(getProjectDefaultsQuery());
  const appliedDefaults = useRef(false);
  useEffect(() => {
    if (appliedDefaults.current || !defaultsQuery.data) return;
    appliedDefaults.current = true;
    setGithubSyncEnabled(defaultsQuery.data.githubForNewProjects);
  }, [defaultsQuery.data]);
  const previewName = useDebouncedValue(name.trim(), 150);
  const previewQuery = useQuery({ ...githubProjectRepoPreviewQuery(previewName), enabled: previewName === name.trim() });
  const githubRepoName = previewName === name.trim() ? previewQuery.data?.repo ?? slugify(name, 48) : slugify(name, 48);
  const githubRepoPreviewPending = previewName !== name.trim() || previewQuery.isFetching;
  const accessQuery = useQuery({ ...repoAccessQuery(existingGithubRepo?.owner ?? "", existingGithubRepo?.repo ?? ""), enabled: Boolean(existingGithubRepo), subscribed: Boolean(existingGithubRepo) });
  const githubAccessPending = Boolean(existingGithubRepo) && accessQuery.isFetching;
  const writableGithubRepo = existingGithubRepo && accessQuery.data?.canPush ? `github.com/${existingGithubRepo.owner}/${existingGithubRepo.repo}` : null;
  const searchInput = useDebouncedValue(paperQuery.trim(), 350);
  const paperId = parsePaperId(searchInput);
  const canSearch = mode === "paper" && !paper && searchInput === paperQuery.trim();
  const searchQuery = useQuery({ ...searchPapersQuery(searchInput), enabled: canSearch && !paperId && searchInput.length >= 3, subscribed: canSearch && !paperId && searchInput.length >= 3 });
  const resolveQuery = useQuery({ ...resolvePaperQuery(paperId ?? ""), enabled: canSearch && Boolean(paperId), subscribed: canSearch && Boolean(paperId) });
  const hits: PaperHit[] = canSearch && !paperId ? searchQuery.data ?? [] : [];
  const searchedPaperQuery = canSearch && searchQuery.isSuccess ? searchInput : "";
  const searching = choosingPaper || (mode === "paper" && !paper && (searchInput !== paperQuery.trim() || (paperId ? resolveQuery.isFetching : searchQuery.isFetching)));
  useEffect(() => {
    if (!canSearch || !paperId || !resolveQuery.data) return;
    setPaper(resolveQuery.data);
    if (!nameTouched) setName(resolveQuery.data.title?.trim() || resolveQuery.data.paperId);
  }, [canSearch, paperId, resolveQuery.data, nameTouched]);
  useEffect(() => {
    const error = paperId ? resolveQuery.error : searchQuery.error;
    if (canSearch && error) setError(error.message);
  }, [canSearch, paperId, resolveQuery.error, searchQuery.error]);

  async function choosePaper(paperId: string) {
    const request = ++seq.current;
    setChoosingPaper(true);
    setError(null);
    try {
      const resolved = await queryClient.fetchQuery(resolvePaperQuery(paperId));
      if (request !== seq.current) return;
      setPaper(resolved);
      if (!nameTouched) setName(resolved.title?.trim() || resolved.paperId);
    } catch (err) {
      if (request === seq.current) setError(err instanceof Error ? err.message : String(err));
    } finally {
      if (request === seq.current) setChoosingPaper(false);
    }
  }

  // Resolve a linked id directly: the search box only recognizes arXiv ids, not alphaXiv-exclusive ones.
  // Mount only; the dialog is keyed by the linked id.
  const choosePaperRef = useRef(choosePaper);
  choosePaperRef.current = choosePaper;
  const initialPaperIdRef = useRef(initialPaperId);
  useEffect(() => {
    if (initialPaperIdRef.current) void choosePaperRef.current(initialPaperIdRef.current);
  }, []);

  function changePaper() {
    setPaperFromLink(false);
    seq.current += 1;
    folderPickSeq.current += 1;
    setPaper(null);
    setPaperQuery("");
    setChoosingPaper(false);
    setPickingFolder(false);
    setPath("");
    setPathTouched(false);
    drafts.current.paper = {
      name: nameTouched ? name : "",
      nameTouched,
      path: "",
      pathTouched: false,
    };
    if (!nameTouched) setName("");
  }

  function chooseMode(next: Mode) {
    if (next === mode) return;
    seq.current += 1;
    folderPickSeq.current += 1;
    drafts.current[mode] = { name, nameTouched, path, pathTouched };
    const nextDraft = drafts.current[next];
    setMode(next);
    setError(null);
    setChoosingPaper(false);
    setPickingFolder(false);
    setName(nextDraft.name);
    setNameTouched(nextDraft.nameTouched);
    setPath(nextDraft.path);
    setPathTouched(nextDraft.pathTouched);
  }

  async function chooseLocalFolder() {
    if (pickingFolder) return;
    const request = ++folderPickSeq.current;
    setPickingFolder(true);
    setError(null);
    try {
      const selected = await pickProjectFolder();
      if (request !== folderPickSeq.current || !selected) return;
      setPathTouched(true);
      setPath(selected);
      void queryClient.invalidateQueries(getProjectPathStatusQuery(selected));
      if (mode === "folder" && !nameTouched) {
        const folderName = selected.replace(/[\\/]+$/, "").split(/[\\/]/).pop();
        if (folderName) setName(folderName);
      }
    } catch (err) {
      if (request === folderPickSeq.current) {
        setError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (request === folderPickSeq.current) setPickingFolder(false);
    }
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canCreate) return;
    setPending(true);
    setError(null);
    try {
      const status = await queryClient.fetchQuery({ ...getProjectPathStatusQuery(projectPath.trim()), staleTime: 0 });
      if (status.exists && status.directory === false) throw new Error(m.new_project_destination_is_file());
      if (mode === "blank" && status.exists) throw new Error(m.new_project_folder_exists());
      if (mode === "paper" && status.empty === false) throw new Error(m.new_project_paper_needs_empty_folder());
      if (githubSyncEnabled && existingGithubRepo) {
        await queryClient.fetchQuery({ ...repoAccessQuery(existingGithubRepo.owner, existingGithubRepo.repo), staleTime: 0 }).catch(() => null);
      }
      const result = await mutCreateProject.runAsHeadlessPromise(workspace, {
        name: name.trim(),
        path: projectPath.trim(),
        creationMode: mode,
        createFolder: mode !== "folder",
        requireNewFolder: mode === "blank",
        initializeGit: true,
        githubSyncEnabled,
        locale: getLocale(),
        starterAgent,
        ...(mode === "paper" && paper
          ? { paperId: paper.paperId, cloneUrl: paper.repoUrl ?? undefined }
          : {}),
      }, {});
      onCreated(result.project, result.githubPublicationError);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setPending(false);
    }
  }

  // Debounced pre-warm; only cases whose brief will match the created project.
  // A blank project gets pre-written prompts, so there is nothing to warm.
  const prewarmName = name.trim();
  const prewarmPaperId = mode === "paper" && paper && !paper.repoUrl && !paperFromLink ? paper.paperId : null;
  const prewarmPath =
    mode === "folder" && pathStatus?.gitState === "ready" ? (pathStatus.resolvedPath ?? null) : null;
  const prewarmReady = prewarmName !== "" && (prewarmPaperId !== null || prewarmPath !== null);
  useEffect(() => {
    if (!prewarmReady) return;
    const timer = window.setTimeout(() => {
      prewarmStarterPrompts({
        name: prewarmName,
        paperId: prewarmPaperId ?? undefined,
        path: prewarmPath ?? undefined,
        locale: getLocale(),
        starterAgent,
      }).catch(() => {});
    }, 1200);
    return () => window.clearTimeout(timer);
  }, [prewarmReady, prewarmName, prewarmPaperId, prewarmPath, starterAgent, prewarmStarterPrompts]);

  const gitMissing = pathStatus?.gitVersion === null;
  const missingLocalFolder =
    mode === "folder" &&
    Boolean(projectPath.trim()) &&
    pathStatus !== null &&
    pathStatus.exists === false;
  const existingBlankFolder = mode === "blank" && pathStatus?.exists === true;
  const invalidProjectDestination =
    Boolean(projectPath.trim()) && pathStatus?.exists === true && pathStatus.directory === false;
  const nonemptyPaperCloneFolder =
    mode === "paper" && Boolean(paper?.repoUrl) && pathStatus?.empty === false;
  // A blank paper project is seeded and committed at the folder it initializes,
  // so it needs an empty folder of its own — a folder inside another repository
  // is fine, since it gets a repository of its own.
  const unusableBlankPaperFolder =
    mode === "paper" && Boolean(paper) && !paper?.repoUrl && pathStatus?.empty === false;
  const unusableRepository =
    mode === "folder" &&
    (pathStatus?.gitState === "detached" || pathStatus?.gitState === "invalid");
  const paperDestinationHasError =
    (pathTouched && !projectPath.trim()) ||
    invalidProjectDestination ||
    nonemptyPaperCloneFolder ||
    unusableBlankPaperFolder;
  const blankDestinationHasError =
    (pathTouched && !projectPath.trim()) || invalidProjectDestination || existingBlankFolder;
  const blankDestinationError = pathTouched && !projectPath.trim()
    ? m.new_project_location_required()
    : invalidProjectDestination
      ? m.new_project_destination_is_file()
      : existingBlankFolder
        ? m.new_project_folder_exists()
        : null;
  const paperDestinationError = pathTouched && !projectPath.trim()
    ? m.new_project_location_required()
    : invalidProjectDestination
      ? m.new_project_destination_is_file()
      : nonemptyPaperCloneFolder
        ? m.new_project_paper_needs_empty_folder()
        : unusableBlankPaperFolder
          ? m.new_project_blank_paper_needs_folder()
          : null;
  const canCreate =
    Boolean(name.trim() && projectPath.trim()) &&
    !pending &&
    !pickingFolder &&
    !checkingPath &&
    pathStatus !== null &&
    !pathError &&
    !gitMissing &&
    !missingLocalFolder &&
    !existingBlankFolder &&
    !invalidProjectDestination &&
    !nonemptyPaperCloneFolder &&
    !unusableBlankPaperFolder &&
    !unusableRepository &&
    (mode !== "paper" || Boolean(paper)) &&
    (!githubSyncEnabled ||
      (typeof githubLogin === "string" &&
        !githubRepoPreviewPending &&
        !githubAccessPending));
  const githubRepository =
    writableGithubRepo ?? `github.com/${githubLogin ?? "you"}/${githubRepoName}`;
  const githubDecisionPending =
    githubLogin === undefined || githubRepoPreviewPending || githubAccessPending;
  const hasNoPaperResults =
    mode === "paper" &&
    !paper &&
    paperQuery.trim().length >= 3 &&
    searchedPaperQuery === paperQuery.trim() &&
    !searching &&
    hits.length === 0 &&
    !error;

  return (
    <form className="form [&_.form-seg]:self-start [&_.form-seg]:mb-0.5 [&_.repo-hint]:font-normal [&_.repo-hint]:text-sm [&_.repo-hint]:text-muted [&_.repo-hint.ok]:text-accent-teal [&_.folder-picker-control]:flex [&_.folder-picker-control]:items-center [&_.folder-picker-control]:gap-2 [&_.folder-picker-control]:w-full [&_.folder-picker-control]:min-w-0 [&_.folder-picker-control]:py-2 [&_.folder-picker-control]:px-2.5 [&_.folder-picker-control]:overflow-hidden [&_.folder-picker-control]:bg-background [&_.folder-picker-control]:border [&_.folder-picker-control]:border-border [&_.folder-picker-control]:rounded-md [&_.folder-picker-control]:cursor-pointer [&_.folder-picker-control]:text-start [&_.folder-picker-control]:transition-[border-color,box-shadow] [&_.folder-picker-control]:duration-120 [&_.folder-picker-control]:ease-standard [&_.folder-picker-control:hover:not(:disabled)]:border-muted [&_.folder-picker-control:hover:not(:disabled)]:shadow-control-subtle [&_.folder-picker-control:focus-visible]:outline-2 [&_.folder-picker-control:focus-visible]:outline-solid [&_.folder-picker-control:focus-visible]:outline-focus [&_.folder-picker-control:focus-visible]:outline-offset-2 [&_.folder-picker-control_span]:flex-1 [&_.folder-picker-control_span]:min-w-0 [&_.folder-picker-control_span]:overflow-hidden [&_.folder-picker-control_span]:text-ellipsis [&_.folder-picker-control_span]:whitespace-nowrap [&_.folder-picker-control_.placeholder]:text-muted [&_.folder-picker-icon]:flex-none [&_.folder-picker-icon]:text-current [&_.folder-picker-chevron]:flex-none [&_.folder-picker-chevron]:text-muted [&_.folder-picker-control:hover:not(:disabled)_.folder-picker-chevron]:text-subtext [&_.folder-picker-hint]:text-subtext [&_.folder-picker-hint]:text-sm [&_.folder-picker-hint]:font-normal [&_.folder-picker-hint]:leading-snug [&_.project-location-field]:flex [&_.project-location-field]:flex-col [&_.project-location-field]:gap-2 [&_.project-location-label]:text-text [&_.project-location-label]:text-base [&_.project-location-label]:font-medium [&_.project-field-label]:text-text [&_.project-field-label]:text-base [&_.project-field-label]:font-medium [&_.folder-picker-control:disabled]:cursor-default [&_.folder-picker-control:disabled]:opacity-65 [&_.paper-destination]:flex [&_.paper-destination]:items-center [&_.paper-destination]:gap-2.5 [&_.paper-destination]:pt-2 [&_.paper-destination]:pe-2 [&_.paper-destination]:pb-2 [&_.paper-destination]:ps-3 [&_.paper-destination]:border [&_.paper-destination]:border-border [&_.paper-destination]:rounded-md [&_.paper-destination]:bg-background [&_.paper-destination_code]:flex-1 [&_.paper-destination_code]:min-w-0 [&_.paper-destination_code]:overflow-hidden [&_.paper-destination_code]:text-text [&_.paper-destination_code]:text-sm [&_.paper-destination_code]:font-normal [&_.paper-destination_code]:text-ellipsis [&_.paper-destination_code]:whitespace-nowrap [&_.paper-destination_.btn]:flex-none [&_.project-path-notice]:py-2 [&_.project-path-notice]:px-3 [&_.project-path-notice]:border [&_.project-path-notice]:border-border-variant [&_.project-path-notice]:rounded-sm [&_.project-path-notice]:bg-surface [&_.project-path-notice]:text-subtext [&_.project-path-notice]:text-sm [&_.project-path-notice]:leading-snug [&_.project-path-notice.error]:border-danger-notice-border [&_.paper-results]:flex [&_.paper-results]:flex-col [&_.paper-results]:border [&_.paper-results]:border-border [&_.paper-results]:rounded-md [&_.paper-results]:max-h-60 [&_.paper-results]:overflow-y-auto [&_.paper-results_button]:flex [&_.paper-results_button]:flex-col [&_.paper-results_button]:items-start [&_.paper-results_button]:gap-0.5 [&_.paper-results_button]:py-2 [&_.paper-results_button]:px-2.5 [&_.paper-results_button]:bg-none [&_.paper-results_button]:bg-transparent [&_.paper-results_button]:border-0 [&_.paper-results_button]:border-b [&_.paper-results_button]:border-b-border-variant [&_.paper-results_button]:text-start [&_.paper-results_button]:[font:inherit] [&_.paper-results_button]:text-text [&_.paper-results_button]:cursor-pointer [&_.paper-results_button:last-child]:border-b-0 [&_.paper-results_button:hover]:bg-surface [&_.paper-results_.title]:text-sm [&_.paper-results_.title]:font-medium [&_.paper-results_.id]:text-xs [&_.paper-results_.id]:text-muted [&_.paper-pick_.id]:text-xs [&_.paper-pick_.id]:text-muted [&_.paper-pick]:flex [&_.paper-pick]:items-center [&_.paper-pick]:justify-between [&_.paper-pick]:gap-2.5 [&_.paper-pick]:py-2.5 [&_.paper-pick]:px-3 [&_.paper-pick]:border [&_.paper-pick]:border-border [&_.paper-pick]:rounded-md [&_.paper-pick]:bg-surface [&_.paper-pick_.meta]:min-w-0 [&_.paper-pick_.title]:text-sm [&_.paper-pick_.title]:font-medium flex flex-col [&_label]:flex [&_label]:flex-col [&_label]:gap-1 [&_label]:text-sm [&_label]:text-text [&_label]:font-medium [&_.row2]:grid [&_.row2]:grid-cols-2 [&_.row2]:gap-2.5 [&_.actions]:flex [&_.actions]:justify-end [&_.actions]:gap-2.5 [&_.actions]:mt-1.5 [&_.new-project-actions]:justify-start [&_.new-project-actions]:mt-2.5 [&_.error]:text-accent-red [&_.error]:text-sm [&_.error]:whitespace-pre-wrap new-project-form gap-4.5 [&_>_label]:gap-2" onSubmit={(event) => { void submit(event); }}>
      {modes.length > 1 && <div className={`${SEGMENTED_CLASS_NAME} form-seg`}>
        {modes.map((option, index) => <Fragment key={option}>
          {index > 0 && <span aria-hidden className={`h-6 w-px bg-border${mode === option || mode === modes[index - 1] ? " invisible" : ""}`} />}
          <button
            type="button"
            className={mode === option ? "active" : ""}
            aria-pressed={mode === option}
            onClick={() => chooseMode(option)}
          >
            {MODE_LABELS[option]()}
          </button>
        </Fragment>)}
      </div>}

      {mode === "paper" && !paper && (
        <label className="!font-normal">
          {m.new_project_form_paper()}
          <input
            className="text-sm font-normal"
            data-initial-focus
            value={paperQuery}
            onChange={(event) => {
              setError(null);
              setPaperQuery(event.target.value);
            }}
            placeholder={m.new_project_form_search_for_a_paper_by_ar_xiv_id()}
          />
          {!hasNoPaperResults && (
            <span className="repo-hint">{searching ? m.new_project_searching_alphaxiv() : m.new_project_public_repo_cloned()}</span>
          )}
          {hasNoPaperResults && (
            <span className="project-path-notice block">{m.new_project_form_no_papers_found_try_an_ar_xiv_id()}</span>
          )}
          {hits.length > 0 && (
            <div className="paper-results">
              {hits.map((hit) => (
                <button key={hit.paperId} type="button" onClick={() => void choosePaper(hit.paperId)}>
                  <PaperTitle>{hit.title}</PaperTitle>
                  <span className="id">{hit.paperId}</span>
                </button>
              ))}
            </div>
          )}
        </label>
      )}

      {paper && mode === "paper" && (
        <div className="paper-pick !flex-col !items-stretch">
          <div className="flex items-start justify-between gap-2.5">
            <div className="meta">
              <PaperTitle className="block">{paper.title || paper.paperId}</PaperTitle>
              {paper.repoUrl && <div className="id">{displayRepository(paper.repoUrl)}</div>}
            </div>
            <Button size="small" type="button" aria-label={m.new_project_form_change_selected_paper()} onClick={changePaper}>
              {m.new_project_form_change()}
            </Button>
          </div>
          {!paper.repoUrl && (
            <div className="flex w-full flex-col items-start gap-1 rounded-md border border-border-variant bg-background px-2 py-1 text-sm font-normal text-subtext">
              <span className="flex items-center gap-1 text-sm">
                <CircleAlert size={16} /> {m.new_project_form_no_public_repository_found_on_alpha_xiv()}
              </span>
              <span className="text-sm font-normal text-accent-amber">{m.new_project_form_open_research_will_start_a_blank_project_with()}</span>
            </div>
          )}
        </div>
      )}

      {(mode !== "paper" || paper) && (
        <>
          {mode === "blank" && (
            <label className="!font-normal">
              <span className="project-field-label !font-medium">{m.new_project_form_project_name()}</span>
              <input
                className="text-sm font-normal"
                data-initial-focus
                value={name}
                onChange={(event) => {
                  setNameTouched(true);
                  setName(event.target.value);
                }}
                placeholder={m.new_project_form_my_research()}
              />
            </label>
          )}
          {mode === "paper" ? (
            <label className="project-location-field">
              <span className="project-location-label !font-medium">
                {paper?.repoUrl ? m.new_project_clone_destination() : m.new_project_form_project_location()}
              </span>
              <input
                className="text-sm font-normal"
                value={projectPath}
                onChange={(event) => {
                  setPathTouched(true);
                  setPath(event.target.value);
                }}
                aria-describedby={paperDestinationHasError ? elementId("paper-destination-description") : undefined}
                placeholder="~/OpenResearch/paper-title"
                spellCheck={false}
              />
              {checkingPath && (
                <span className="sr-only" role="status" aria-live="polite">{m.new_project_form_checking_project_location()}</span>
              )}
              {paperDestinationHasError && (
                <span id={elementId("paper-destination-description")} className="folder-picker-hint error !text-accent-red" role="alert">
                  {paperDestinationError}
                </span>
              )}
            </label>
          ) : mode === "folder" && !remote ? (
            <button
              data-initial-focus
              type="button"
              className="folder-picker-control"
              aria-label={path ? m.new_project_change_folder({ path: ltr(path) }) : m.new_project_choose_existing_folder()}
              disabled={pickingFolder}
              title={path || undefined}
              onClick={() => void chooseLocalFolder()}
            >
              <FolderOpen className={path ? "folder-picker-icon" : "folder-picker-icon placeholder"} size={16} />
              <span className={path ? "text-sm" : "placeholder"}>
                {pickingFolder ? m.new_project_choosing() : path || m.new_project_choose_existing_folder()}
              </span>
              <ChevronRight className="folder-picker-chevron" size={16} />
            </button>
          ) : mode === "folder" ? (
            <label className="project-location-field">
              <span className="project-location-label !font-medium">{m.new_project_form_project_location()}</span>
              <input
                data-initial-focus
                className="text-sm font-normal"
                value={path}
                onChange={(event) => {
                  setPathTouched(true);
                  setPath(event.target.value);
                }}
                placeholder="/home/user/project"
                spellCheck={false}
                dir="ltr"
              />
            </label>
          ) : name.trim() ? (
            <label className="project-location-field">
              <span className="project-location-label !font-medium">{m.new_project_form_project_location()}</span>
              <input
                className="text-sm font-normal"
                value={projectPath}
                onChange={(event) => {
                  setPathTouched(true);
                  setPath(event.target.value);
                }}
                placeholder="~/OpenResearch/my-research"
                aria-describedby={blankDestinationHasError ? elementId("blank-destination-description") : undefined}
                spellCheck={false}
              />
              {checkingPath && (
                <span className="sr-only" role="status" aria-live="polite">{m.new_project_form_checking_project_location()}</span>
              )}
              {blankDestinationHasError && (
                <span id={elementId("blank-destination-description")} className="folder-picker-hint error !text-accent-red" role="alert">
                  {blankDestinationError}
                </span>
              )}
            </label>
          ) : null}
          {mode !== "blank" && projectPath && (
            <label className="!font-normal">
              <span className="project-field-label !font-medium">{m.new_project_form_project_name()}</span>
              <input
                className="text-sm font-normal"
                value={name}
                onChange={(event) => {
                  setNameTouched(true);
                  setName(event.target.value);
                }}
                placeholder={m.new_project_form_my_research()}
              />
            </label>
          )}
          {gitMissing && (
            <div className="project-path-notice error">
              {m.new_project_form_git_is_required_for_experiments_but_is_not()}
            </div>
          )}
          {!gitMissing && mode === "folder" && path.trim() && !checkingPath && pathStatus?.exists === false && (
            <div className="project-path-notice error">{m.new_project_form_that_folder_no_longer_exists_choose_it_again()}</div>
          )}
          {!gitMissing && mode === "folder" && path.trim() && !checkingPath && invalidProjectDestination && (
            <div className="project-path-notice error">{m.new_project_form_the_selected_path_is_not_a_folder()}</div>
          )}
          {!gitMissing && mode === "folder" && !checkingPath && pathStatus?.gitState === "detached" && (
            <div className="project-path-notice error">{m.new_project_form_check_out_a_git_branch_before_using_this()}</div>
          )}
          {!gitMissing && mode === "folder" && !checkingPath && pathStatus?.gitState === "invalid" && (
            <div className="project-path-notice error">{m.new_project_form_the_selected_folder_contains_an_invalid_git_repository()}</div>
          )}
          {pathError && <div className="project-path-notice error" role="alert">{pathError}</div>}
        </>
      )}

      {error && <div className="error" role="alert">{error}</div>}
      {(mode !== "paper" || paper) && projectPath && (mode !== "blank" || name.trim()) && (
        <div className="flex w-full flex-col items-start gap-2">
          <button
            type="button"
            className={`inline-flex items-center gap-1 text-sm font-medium${githubSyncEnabled && githubLogin === null ? " text-accent-red" : " text-text"}`}
            aria-expanded={advancedOpen}
            aria-controls={elementId("new-project-advanced-settings")}
            onClick={() => setAdvancedOpen((open) => !open)}
          >
            {githubSyncEnabled
              ? githubLogin === null
                ? m.new_project_advanced_connect_github()
                : m.new_project_advanced_sync_on()
              : m.new_project_advanced()}
            <ChevronDown className={advancedOpen ? "rotate-180" : ""} size={16} />
          </button>
          {advancedOpen && (
            <label id={elementId("new-project-advanced-settings")} className="flex w-full flex-col items-stretch gap-2 font-normal">
              <span className="flex flex-row items-center gap-2">
                <input
                  className="m-0"
                  type="checkbox"
                  checked={githubSyncEnabled}
                  onChange={(event) => setGithubSyncEnabled(event.target.checked)}
                  disabled={pending}
                />
                <strong className="text-base font-medium leading-snug text-text">
                  {m.new_project_form_sync_experiments_to_git_hub()}
                </strong>
              </span>
              <span className="flex flex-col gap-1 font-sans text-sm font-normal leading-snug text-subtext">
                <span>
                  {githubDecisionPending
                    ? m.new_project_github_checking({ repository: ltr(githubRepository) })
                    : writableGithubRepo
                      ? m.new_project_github_pushes({ repository: ltr(githubRepository) })
                      : m.new_project_github_creates({ repository: ltr(githubRepository) })}
                </span>
                <span>{m.new_project_form_experiment_branches_will_be_pushed_to_the_remote()}</span>
                {githubLogin === null && <span>{m.new_project_run_before_create({ command: ltr("gh auth login") })}</span>}
              </span>
            </label>
          )}
        </div>
      )}
      <div className="actions new-project-actions">
        {onCancel && <Button type="button" onClick={onCancel}>{m.new_project_form_cancel()}</Button>}
        <Button variant="primary" className="ms-auto" disabled={!canCreate}>
          {pending
            ? m.new_project_creating()
            : mode === "paper"
              ? paper?.repoUrl
                ? m.new_project_clone_paper()
                : m.new_project_create()
              : mode === "folder"
                ? m.new_project_use_folder()
                : m.new_project_create()}
        </Button>
      </div>
    </form>
  );
}
