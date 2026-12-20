#![forbid(clippy::disallowed_methods, clippy::disallowed_macros)]

pub mod artifacts;
mod db;
pub mod demo;
pub mod env;
pub mod git;
pub mod github;
pub mod paper;
pub mod routes;
pub mod skills;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use store::{scratch_root, ChatProjectMove, LocalProject, Store, UNNAMED_SCRATCH};
use system::error::Result;
use system::now_ms;

use crate::db::ProjectsDb;
pub use crate::db::{get_local_project, project_env, project_name, ProjectEnvVar, ProjectSettings};
use git::Repo;

pub fn create_if_absent(store: &Store, project: &LocalProject) -> Result<bool> {
    ProjectsDb(store).create_local_project_if_absent(project)
}

pub fn delete_row(store: &Store, project_id: &str) -> Result<()> {
    ProjectsDb(store).delete_local_project(project_id)
}

pub fn list(store: &Store) -> Result<Vec<LocalProject>> {
    ProjectsDb(store).list_local_projects()
}

pub fn by_slug(store: &Store, slug: &str) -> Result<Option<LocalProject>> {
    ProjectsDb(store).get_local_project_by_slug(slug)
}

pub fn settings(store: &Store, project_id: &str) -> Result<ProjectSettings> {
    ProjectsDb(store).project_settings(project_id)
}

pub fn update_settings(
    store: &Store,
    project_id: &str,
    edit: impl FnOnce(&mut ProjectSettings),
) -> Result<ProjectSettings> {
    ProjectsDb(store).update_project_settings(project_id, edit)
}

pub fn disabled_lit_sources(store: &Store, project_id: Option<&str>) -> Result<Vec<String>> {
    let project = match project_id {
        Some(id) => ProjectsDb(store).project_settings(id)?.disabled_lit_sources,
        None => None,
    };
    match project {
        Some(project) => Ok(project),
        None => Ok(system::settings::read()?.disabled_lit_sources),
    }
}

pub fn workspace(store: &Store, project_id: &str) -> Result<Option<serde_json::Value>> {
    ProjectsDb(store).project_workspace_json(project_id)
}

pub fn set_workspace<T: serde::Serialize>(
    store: &Store,
    project_id: &str,
    workspace: &T,
) -> Result<bool> {
    ProjectsDb(store).set_project_workspace_json(project_id, workspace)
}

pub fn relocate_paths(store: &Store, paths: &[(String, String)]) -> Result<()> {
    ProjectsDb(store).relocate_project_paths(paths)
}

#[derive(Debug, Clone)]
pub struct ComputeTarget {
    pub value: (String, Option<String>),
    pub project: bool,
}

pub fn get(store: &Store, project_id: &str) -> Result<LocalProject> {
    crate::get_local_project(store, project_id)?.ok_or_else(|| {
        api::NotFound(format!(
            "Project {project_id} was not found. `orx projects` lists their ids."
        ))
        .into()
    })
}

pub fn compute_default(store: &Store, project_id: &str) -> Result<Option<ComputeTarget>> {
    Ok(
        match ProjectsDb(store).project_settings(project_id)?.compute {
            Some(own) => Some(ComputeTarget {
                value: (own.backend, own.flavor),
                project: true,
            }),
            None => system::settings::read()?
                .compute_default()
                .map(|value| ComputeTarget {
                    value,
                    project: false,
                }),
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckoutKind {
    Worktree,
    Clone,
}

impl CheckoutKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worktree => "worktree",
            Self::Clone => "clone",
        }
    }
}

pub struct Checkout {
    pub root: PathBuf,
    pub kind: CheckoutKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Create {
    No,
    Yes,
}

pub fn checkout(
    store: &Store,
    owners: store::Owners,
    project: &LocalProject,
    chat: Option<&str>,
    create: Create,
) -> Result<Checkout> {
    let Some(chat) = chat.map(str::trim).filter(|s| !s.is_empty()) else {
        return clone_checkout(project);
    };
    if create == Create::Yes {
        return Ok(Checkout {
            root: git::ensure_session_worktree(store, owners, project, chat)?,
            kind: CheckoutKind::Worktree,
        });
    }
    let session = owners
        .chats
        .get_chat_session(store, chat)?
        .filter(|session| session.project_id == project.id)
        .ok_or_else(|| api::not_found("chat session"))?;
    let dir = git::existing_session_worktree_path(store, owners, project, &session.id)?;
    match system::paths::canonicalize(&dir) {
        Ok(root) => Ok(Checkout {
            root,
            kind: CheckoutKind::Worktree,
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => clone_checkout(project),
        Err(e) => Err(system::error::anyhow!("session worktree unavailable: {e}")),
    }
}

fn clone_checkout(project: &LocalProject) -> Result<Checkout> {
    Ok(Checkout {
        root: system::paths::canonicalize(&project.repo_path)
            .map_err(|e| system::error::anyhow!("repo clone unavailable: {e}"))?,
        kind: CheckoutKind::Clone,
    })
}

pub fn remove_checkout(project: &LocalProject, chat: &str) {
    git::remove_session_worktree(project, chat);
}

fn unique_project_slug_except(
    store: &Store,
    base: &str,
    exclude_id: Option<&str>,
) -> Result<String> {
    let taken: HashSet<String> = ProjectsDb(store)
        .list_local_projects()?
        .into_iter()
        .filter(|project| Some(project.id.as_str()) != exclude_id)
        .map(|p| p.slug)
        .collect();
    if base != demo::PROJECT_SLUG && !taken.contains(base) {
        return Ok(base.to_string());
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}-{n}");
        if !taken.contains(&candidate) {
            return Ok(candidate);
        }
        n += 1;
    }
}

fn unique_project_slug(store: &Store, base: &str) -> Result<String> {
    unique_project_slug_except(store, base, None)
}

pub(crate) fn project_slug_preview(store: &Store, name: &str) -> Result<String> {
    unique_project_slug(store, &system::paths::slugify(name))
}

const PAPER_PDF_NAME: &str = "paper.pdf";

fn prepare_path(
    path: &str,
    create_folder: bool,
    require_new_folder: bool,
    initialize_git: bool,
    clone_url: Option<&str>,
    shallow_clone: bool,
    paper_pdf: Option<&[u8]>,
) -> Result<PathBuf> {
    let path = system::paths::expand_path(path)?;
    if let Some(url) = clone_url.map(str::trim).filter(|url| !url.is_empty()) {
        if path.exists() {
            let mut entries = std::fs::read_dir(&path)?;
            if entries.next().is_some() {
                return Err(system::error::anyhow!(
                    "{} must be empty before cloning the paper repository",
                    path.display()
                ));
            }
        } else if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        git::clone_public(url, &path, shallow_clone)?;
        git::rename_origin_to_upstream(&path)?;
    } else if require_new_folder && path.exists() {
        return Err(system::error::anyhow!(
            "{} already exists; choose a new folder for a blank project",
            path.display()
        ));
    } else if !path.exists() {
        if !create_folder {
            return Err(system::error::anyhow!(
                "{} does not exist; choose an existing folder or allow OpenResearch to create it",
                path.display()
            ));
        }
        std::fs::create_dir_all(&path)?;
    } else if !path.is_dir() {
        return Err(system::error::anyhow!("{} is not a folder", path.display()));
    }

    if paper_pdf.is_some() && std::fs::read_dir(&path)?.next().is_some() {
        return Err(system::error::anyhow!(
            "{} must be empty to start a paper project",
            path.display()
        ));
    }

    let owns_folder = require_new_folder || paper_pdf.is_some();
    let repository_state = if owns_folder {
        git::own_repository_state(&path)
    } else {
        git::repository_state(&path)
    };
    if repository_state == git::RepositoryState::Invalid {
        return Err(system::error::anyhow!(
            "{} is not a valid Git repository",
            path.display()
        ));
    }
    if matches!(
        repository_state,
        git::RepositoryState::NotRepository | git::RepositoryState::Unborn
    ) {
        if !initialize_git {
            return Err(system::error::anyhow!(
                "Experiments need a local Git repository. Confirm initialization for {} and try again.",
                path.display()
            ));
        }
        if let Some(pdf) = paper_pdf {
            let pdf_path = path.join(PAPER_PDF_NAME);
            std::fs::write(&pdf_path, pdf).map_err(|e| {
                system::error::anyhow!("Could not write {}: {}", pdf_path.display(), e)
            })?;
        }
        if owns_folder {
            git::initialize_own_repository(&path)?;
        } else {
            git::initialize_repository(&path)?;
        }
    }
    let root = Repo::open(&path).root()?;
    git::validate_project_repository(&root)?;
    Ok(root)
}

pub fn create(
    store: &Store,
    name: &str,
    path: &str,
    options: CreateOptions,
) -> Result<LocalProject> {
    let CreateOptions {
        create_folder,
        require_new_folder,
        initialize_git,
        clone_url,
        shallow_clone,
        run_command,
        paper_id,
        paper_pdf,
    } = options;
    let slug = unique_project_slug(store, &system::paths::slugify(name))?;
    let repo_path = prepare_path(
        path,
        create_folder,
        require_new_folder,
        initialize_git,
        clone_url.as_deref(),
        shallow_clone,
        paper_pdf.as_deref(),
    )?;
    if ProjectsDb(store)
        .list_local_projects()?
        .iter()
        .any(|project| Path::new(&project.repo_path) == repo_path)
    {
        return Err(system::error::anyhow!(
            "{} is already registered as an OpenResearch project",
            repo_path.display()
        ));
    }
    let baseline_branch = Repo::open(&repo_path).require_current_branch()?;
    let publication = git::github_publication(&repo_path);
    let (github_owner, github_repo) = publication.unwrap_or_default();

    let now = now_ms();
    let project = LocalProject {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.to_string(),
        slug,
        github_owner,
        github_repo,
        github_sync_enabled: false,
        baseline_branch,
        repo_path: repo_path.to_string_lossy().to_string(),
        run_command: run_command.filter(|c| !c.trim().is_empty()),
        paper_id: paper_id.filter(|p| !p.trim().is_empty()),
        icon: None,
        proposal: None,
        created_at: now,
        updated_at: now,
    };
    ProjectsDb(store).create_local_project(&project)?;
    Ok(project)
}

pub fn scratch(store: &Store, owners: store::Owners) -> Result<LocalProject> {
    for project in ProjectsDb(store).list_local_projects()? {
        if project.is_unnamed_scratch()
            && owners
                .chats
                .list_chat_sessions_by_project(store, &project.id)?
                .is_empty()
        {
            return Ok(project);
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let repo = scratch_root().join(&id);
    system::paths::create_dir_all(&repo)?;
    git::initialize_own_repository(&repo)?;
    let now = now_ms();
    let project = LocalProject {
        slug: unique_project_slug(store, &format!("scratch-{}", &id[..8]))?,
        id,
        name: UNNAMED_SCRATCH.to_string(),
        github_owner: String::new(),
        github_repo: String::new(),
        github_sync_enabled: false,
        baseline_branch: Repo::open(&repo).require_current_branch()?,
        repo_path: repo.to_string_lossy().into_owned(),
        run_command: None,
        paper_id: None,
        icon: None,
        proposal: None,
        created_at: now,
        updated_at: now,
    };
    ProjectsDb(store).create_local_project(&project)?;
    Ok(project)
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum MoveInFlight {
    #[serde(rename_all = "camelCase")]
    Promote {
        requester: String,
        request: ChatProjectMove,
        source: PathBuf,
        target: PathBuf,
        tip: String,
    },
    #[serde(rename_all = "camelCase")]
    Split {
        requester: String,
        request: ChatProjectMove,
        source_repo: PathBuf,
        target: PathBuf,
        worktree: PathBuf,
        moved: PathBuf,
        old_link: Option<String>,
    },
}

pub const MOVE_CANCELLED: &str = "The move was cancelled.";

fn begin_move(
    store: &Store,
    project_id: &str,
    state: &MoveInFlight,
    claim: &dyn Fn() -> Result<bool>,
) -> Result<()> {
    let json = serde_json::to_value(state)?;
    if !ProjectsDb(store).begin_project_move(project_id, &json, claim)? {
        return Err(system::error::anyhow!(MOVE_CANCELLED));
    }
    Ok(())
}

fn end_move(store: &Store, project_id: &str) {
    if let Err(error) = ProjectsDb(store).end_project_move(project_id) {
        eprintln!("orx: could not clear the record of moving project {project_id}: {error}");
    }
}

fn staged_copy(target: &Path, project_id: &str) -> PathBuf {
    target
        .parent()
        .unwrap_or(target)
        .join(format!(".orx-copy-{project_id}"))
}

fn ownership_mark(repo: &Path, project_id: &str) -> PathBuf {
    repo.join(".git").join(format!("orx-move-{project_id}"))
}

fn owned(repo: &Path, project_id: &str) -> bool {
    ownership_mark(repo, project_id).exists()
}

fn unmark(repo: &Path, project_id: &str) {
    let _ = std::fs::remove_file(ownership_mark(repo, project_id));
}

pub struct Move<'a> {
    pub requester: &'a str,
    pub owner: &'a str,
    pub request: &'a ChatProjectMove,
    pub claim: &'a dyn Fn() -> Result<bool>,
    pub adopt: &'a dyn Fn(&str) -> Result<()>,
}

pub fn relocate(
    store: &Store,
    owners: store::Owners,
    project: &LocalProject,
    change: Move,
) -> Result<LocalProject> {
    if project.is_scratch() {
        let worktree = git::existing_session_worktree_path(store, owners, project, change.owner)?;
        promote(store, project, &worktree, change)
    } else {
        split(store, owners, project, change)
    }
}

fn promote(
    store: &Store,
    project: &LocalProject,
    worktree: &Path,
    change: Move,
) -> Result<LocalProject> {
    let Move {
        requester,
        request,
        claim,
        ..
    } = change;
    let (name, target) = new_project_place(&request.name, &request.path)?;
    let repo = PathBuf::from(&project.repo_path);
    let branch = Repo::open(&repo).require_current_branch()?;
    if branch != project.baseline_branch {
        return Err(system::error::anyhow!(
            "{} is on {branch}, not {}; switch it back, then try again.",
            repo.display(),
            project.baseline_branch
        ));
    }
    let tip = system::git::run(Some(&repo), &["rev-parse", "HEAD"])?;
    begin_move(
        store,
        &project.id,
        &MoveInFlight::Promote {
            requester: requester.to_string(),
            request: request.clone(),
            source: repo.clone(),
            target: target.clone(),
            tip: tip.clone(),
        },
        claim,
    )?;

    let promoted = (|| -> Result<LocalProject> {
        std::fs::write(ownership_mark(&repo, &project.id), "")?;
        if worktree.join(".git").exists() {
            let head = system::git::run(Some(worktree), &["rev-parse", "HEAD"])?;
            system::git::run(Some(&repo), &["merge", "--ff-only", "--quiet", &head]).map_err(
                |error| {
                    system::error::anyhow!(
                        "Could not bring the chat's work onto {}: {error}",
                        project.baseline_branch
                    )
                },
            )?;
        }
        move_repository(&repo, &target, &staged_copy(&target, &project.id))?;
        system::git::run(Some(&target), &["worktree", "repair"])?;
        record_promotion(store, project, &name, &target, request.proposal.as_deref())
    })();
    match promoted {
        Ok(promoted) => {
            unmark(&target, &project.id);
            remove_copied_source(&repo);
            end_move(store, &project.id);
            Ok(promoted)
        }
        Err(error) => match undo_promotion(&repo, &target, &project.id, &tip) {
            Ok(()) => {
                end_move(store, &project.id);
                Err(system::error::anyhow!(
                    "Could not move the project to {}: {error}",
                    target.display()
                ))
            }
            Err(restore) => Err(system::error::anyhow!(
                "Could not move the project to {}: {error}. Moving it back also failed: {restore}",
                target.display()
            )),
        },
    }
}

fn record_promotion(
    store: &Store,
    project: &LocalProject,
    name: &str,
    target: &Path,
    proposal: Option<&str>,
) -> Result<LocalProject> {
    let now = now_ms();
    let promoted = LocalProject {
        name: name.to_string(),
        slug: unique_project_slug_except(store, &system::paths::slugify(name), Some(&project.id))?,
        repo_path: system::paths::canonicalize(target)?
            .to_string_lossy()
            .into_owned(),
        proposal: proposal.map(str::to_string),
        created_at: project.created_at,
        updated_at: now,
        ..project.clone()
    };
    ProjectsDb(store).promote_local_project(&promoted)?;
    Ok(promoted)
}

fn remove_copied_source(source: &Path) {
    if source.exists() {
        if let Err(error) = std::fs::remove_dir_all(source) {
            eprintln!(
                "orx: could not remove {} after copying it: {error}",
                source.display()
            );
        }
    }
}

fn undo_promotion(source: &Path, target: &Path, project_id: &str, tip: &str) -> Result<()> {
    let staged = staged_copy(target, project_id);
    if staged.exists() {
        std::fs::remove_dir_all(&staged)?;
    }
    let ours = owned(target, project_id);
    if source.join(".git").exists() {
        if ours {
            std::fs::remove_dir_all(target)?;
        }
    } else if ours {
        move_repository(target, source, &staged)?;
        remove_copied_source(target);
    } else {
        return Err(system::error::anyhow!(
            "the repository is at neither {} nor {}",
            source.display(),
            target.display()
        ));
    }
    unmark(source, project_id);
    system::git::run(Some(source), &["worktree", "repair"])?;
    if system::git::run(Some(source), &["rev-parse", "HEAD"])? != tip {
        system::git::run(Some(source), &["reset", "--keep", "--quiet", tip])?;
    }
    Ok(())
}

pub fn new_project_place(name: &str, path: &str) -> Result<(String, PathBuf)> {
    let name = name.trim();
    if name.is_empty() {
        return Err(system::error::anyhow!("Give the project a name."));
    }
    if system::paths::under_home(path.trim()).is_none() && !Path::new(path.trim()).is_absolute() {
        return Err(system::error::anyhow!(
            "{} is not a full path; give the folder as one, such as ~/OpenResearch/{}.",
            path.trim(),
            system::paths::slugify(name)
        ));
    }
    let target = system::paths::expand_path(path)?;
    if target.starts_with(system::paths::data_dir()) {
        return Err(system::error::anyhow!(
            "{} is inside OpenResearch's data folder; choose a folder of your own.",
            target.display()
        ));
    }
    if target.exists() && (!target.is_dir() || std::fs::read_dir(&target)?.next().is_some()) {
        return Err(system::error::anyhow!(
            "{} already exists; choose a new folder for the project.",
            target.display()
        ));
    }
    Ok((name.to_string(), target))
}

fn split(
    store: &Store,
    owners: store::Owners,
    project: &LocalProject,
    change: Move,
) -> Result<LocalProject> {
    let Move {
        requester,
        owner,
        request,
        claim,
        adopt,
    } = change;
    let (name, target) = new_project_place(&request.name, &request.path)?;
    let worktree = git::existing_session_worktree_path(store, owners, project, owner)?;
    let has_worktree = worktree.join(".git").exists();
    if has_worktree
        && !system::git::run(Some(&worktree), &["diff", "--cached", "--name-only"])?.is_empty()
    {
        return Err(system::error::anyhow!(
            "This chat has staged changes that aren't committed. Commit or unstage them, then try again."
        ));
    }
    let source = if has_worktree {
        worktree.clone()
    } else {
        PathBuf::from(&project.repo_path)
    };
    let head = system::git::run(Some(&source), &["rev-parse", "HEAD"])?;
    let id = uuid::Uuid::new_v4().to_string();
    let moved = git::session_worktree_path(&id, owner);
    let old_link = if has_worktree {
        Some(std::fs::read_to_string(worktree.join(".git"))?)
    } else {
        None
    };
    begin_move(
        store,
        &id,
        &MoveInFlight::Split {
            requester: requester.to_string(),
            request: request.clone(),
            source_repo: PathBuf::from(&project.repo_path),
            target: target.clone(),
            worktree: worktree.clone(),
            moved: moved.clone(),
            old_link: old_link.clone(),
        },
        claim,
    )?;
    let created = (|| -> Result<LocalProject> {
        let staged = staged_copy(&target, &id);
        let seeded = (|| -> Result<()> {
            system::paths::create_dir_all(staged.parent().unwrap_or(&staged))?;
            std::fs::create_dir(&staged)?;
            git::init_repository_on_branch(&staged, "main")?;
            std::fs::write(ownership_mark(&staged, &id), "")?;
            // Lowercase: git folds this value with the user's locale, and `updateInstead` fails in Turkish.
            system::git::run(
                Some(&staged),
                &["config", "receive.denyCurrentBranch", "updateinstead"],
            )?;
            let into = staged.to_string_lossy();
            system::git::run(
                Some(&source),
                &["push", "--quiet", &into, &format!("{head}:refs/heads/main")],
            )?;
            system::git::run(
                Some(&staged),
                &["config", "--unset", "receive.denyCurrentBranch"],
            )?;
            // An empty folder the user picked is replaced, which `rename` refuses on Windows.
            if target.is_dir() {
                std::fs::remove_dir(&target)?;
            }
            std::fs::rename(&staged, &target)?;
            Ok(())
        })();
        if let Err(error) = seeded {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(system::error::anyhow!(
                "Could not start the project at {}: {error}",
                target.display()
            ));
        }

        let now = now_ms();
        let created = LocalProject {
            id: id.clone(),
            name: name.clone(),
            slug: unique_project_slug(store, &system::paths::slugify(&name))?,
            github_owner: String::new(),
            github_repo: String::new(),
            github_sync_enabled: false,
            baseline_branch: "main".into(),
            repo_path: system::paths::canonicalize(&target)?
                .to_string_lossy()
                .into_owned(),
            run_command: project.run_command.clone(),
            paper_id: project.paper_id.clone(),
            icon: None,
            proposal: request.proposal.clone(),
            created_at: now,
            updated_at: now,
        };
        let relinked = if has_worktree {
            relink_worktree(&worktree, &moved, Path::new(&created.repo_path))
        } else {
            Ok(None)
        };
        let done = relinked.and_then(|undo| {
            ProjectsDb(store)
                .create_local_project_for_chats(&created, adopt)
                .inspect_err(|_| {
                    if let Some(undo) = undo {
                        undo();
                    }
                })
        });
        if let Err(error) = done {
            let linked_back = old_link.as_ref().is_none_or(|link| {
                std::fs::read_to_string(worktree.join(".git")).ok().as_ref() == Some(link)
            });
            if moved.exists() || !linked_back {
                let files = if moved.exists() { &moved } else { &worktree };
                return Err(system::error::anyhow!(
                    "Could not move the chat to {}: {error}. Its files are at {}, and the next start puts them back.",
                    target.display(),
                    files.display()
                ));
            }
            if owned(&target, &id) {
                let _ = std::fs::remove_dir_all(&target);
            }
            return Err(system::error::anyhow!(
                "Could not move the chat to {}: {error}",
                target.display()
            ));
        }

        unmark(&target, &id);
        if has_worktree {
            agents::native_chats::relocate_sessions(&worktree, &moved);
            if let Err(error) = system::git::run(
                Some(Path::new(&project.repo_path)),
                &["worktree", "remove", "--force", &worktree.to_string_lossy()],
            ) {
                eprintln!(
                    "orx: left a stale worktree entry in {}: {error}",
                    project.repo_path
                );
            }
        }
        Ok(created)
    })();
    if created.is_ok() || !target.join(".git").exists() || !owned(&target, &id) {
        end_move(store, &id);
    }
    created
}

pub fn recover_moves(
    store: &Store,
    owners: store::Owners,
    restore: &dyn Fn(&str, &ChatProjectMove) -> Result<()>,
) {
    let moves = match ProjectsDb(store).project_moves_in_flight() {
        Ok(moves) => moves,
        Err(error) => {
            eprintln!("orx up: could not read interrupted project moves: {error}");
            return;
        }
    };
    for (project_id, state) in moves {
        let recovered = serde_json::from_value::<MoveInFlight>(state)
            .map_err(system::error::Error::from)
            .and_then(|state| recover_move(store, owners, &project_id, state, restore));
        match recovered {
            Ok(()) => end_move(store, &project_id),
            Err(error) => eprintln!(
                "orx up: could not finish or undo the interrupted move of project {project_id}: {error}"
            ),
        }
    }
}

fn recover_move(
    store: &Store,
    owners: store::Owners,
    project_id: &str,
    state: MoveInFlight,
    restore: &dyn Fn(&str, &ChatProjectMove) -> Result<()>,
) -> Result<()> {
    let (requester, request) = match state {
        MoveInFlight::Promote {
            requester,
            request,
            source,
            target,
            tip,
        } => {
            let project = crate::get_local_project(store, project_id)?
                .ok_or_else(|| system::error::anyhow!("project {project_id} was not found"))?;
            if !project.is_scratch() {
                unmark(&target, project_id);
                remove_copied_source(&source);
                return Ok(());
            }
            if !source.join(".git").exists() && owned(&target, project_id) {
                system::git::run(Some(&target), &["worktree", "repair"])?;
                record_promotion(
                    store,
                    &project,
                    request.name.trim(),
                    &target,
                    request.proposal.as_deref(),
                )?;
                unmark(&target, project_id);
                return Ok(());
            }
            undo_promotion(&source, &target, project_id, &tip)?;
            (requester, request)
        }
        MoveInFlight::Split {
            requester,
            request,
            source_repo,
            target,
            worktree,
            moved,
            old_link,
        } => {
            if crate::get_local_project(store, project_id)?.is_some() {
                agents::native_chats::relocate_sessions(&worktree, &moved);
                system::git::run(Some(&source_repo), &["worktree", "prune"])?;
                unmark(&target, project_id);
                return Ok(());
            }
            if moved.exists() {
                if !worktree.exists() {
                    std::fs::rename(&moved, &worktree)?;
                } else if only_git_link(&moved)? {
                    std::fs::remove_dir_all(&moved)?;
                } else {
                    return Err(system::error::anyhow!(
                        "the chat's files are in both {} and {}",
                        worktree.display(),
                        moved.display()
                    ));
                }
            }
            if let Some(link) = old_link {
                let current = std::fs::read_to_string(worktree.join(".git")).ok();
                if current.as_deref() != Some(link.as_str()) {
                    std::fs::write(worktree.join(".git"), link)?;
                }
            }
            if let Some(parent) = moved.parent() {
                let _ = std::fs::remove_dir(parent);
            }
            let staged = staged_copy(&target, project_id);
            if staged.exists() {
                std::fs::remove_dir_all(&staged)?;
            }
            if owned(&target, project_id) {
                std::fs::remove_dir_all(&target)?;
            }
            (requester, request)
        }
    };
    if owners.chats.chat_project_move(store, &requester)?.is_some() {
        return Ok(());
    }
    restore(&requester, &request)
}

fn only_git_link(dir: &Path) -> Result<bool> {
    for entry in std::fs::read_dir(dir)? {
        if entry?.file_name() != ".git" {
            return Ok(false);
        }
    }
    Ok(true)
}

fn relink_worktree(worktree: &Path, moved: &Path, repo: &Path) -> Result<Option<impl FnOnce()>> {
    let head = system::git::run(Some(worktree), &["rev-parse", "HEAD"])?;
    system::paths::create_dir_all(moved.parent().unwrap_or(moved))?;
    system::git::run(
        Some(repo),
        &[
            "worktree",
            "add",
            "--no-checkout",
            "--detach",
            &moved.to_string_lossy(),
            &head,
        ],
    )?;
    let new_link = std::fs::read(moved.join(".git"))?;
    let old_link = std::fs::read(worktree.join(".git"))?;
    std::fs::remove_file(moved.join(".git"))?;
    std::fs::remove_dir(moved)?;
    std::fs::rename(worktree, moved)?;
    let undo = {
        let (worktree, moved) = (worktree.to_path_buf(), moved.to_path_buf());
        move || {
            let restored = std::fs::rename(&moved, &worktree)
                .and_then(|()| std::fs::write(worktree.join(".git"), &old_link));
            if let Err(error) = restored {
                eprintln!(
                    "orx: could not put the chat's files back at {}; they are at {}: {error}",
                    worktree.display(),
                    moved.display()
                );
            }
        }
    };
    let linked = std::fs::write(moved.join(".git"), new_link)
        .map_err(system::error::Error::from)
        .and_then(|()| system::git::run(Some(moved), &["reset", "--quiet"]).map(drop));
    match linked {
        Ok(()) => Ok(Some(undo)),
        Err(error) => {
            undo();
            Err(error)
        }
    }
}

fn move_repository(from: &Path, to: &Path, staged: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        system::paths::create_dir_all(parent)?;
    }
    // An empty folder the user picked is replaced, which `rename` refuses on Windows.
    if to.is_dir() {
        std::fs::remove_dir(to)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
        Err(error) => {
            return Err(system::error::anyhow!(
                "Could not move {} to {}: {error}",
                from.display(),
                to.display()
            ))
        }
    }
    let copied = system::paths::copy_verified(from, staged)
        .and_then(|()| std::fs::rename(staged, to).map_err(Into::into));
    if let Err(error) = copied {
        let _ = std::fs::remove_dir_all(staged);
        return Err(system::error::anyhow!(
            "Could not copy {} to {}: {error}",
            from.display(),
            to.display()
        ));
    }
    Ok(())
}

#[derive(Default)]
pub struct CreateOptions {
    pub create_folder: bool,
    pub require_new_folder: bool,
    pub initialize_git: bool,
    pub clone_url: Option<String>,
    pub shallow_clone: bool,
    pub run_command: Option<String>,
    pub paper_id: Option<String>,
    pub paper_pdf: Option<Vec<u8>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::get_local_project;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "orx-projects-{tag}-{}-{}",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_store(root: &Path) -> Store {
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let db = data.join("store.db");
        let mut conn = store::connect(&db).unwrap();
        store::migrate(&mut conn, &db).unwrap();
        Store::wrap(conn, data)
    }

    fn scratch_project(root: &Path, id: &str) -> LocalProject {
        let repo_path = root.join("data").join("scratch").join(id);
        std::fs::create_dir_all(&repo_path).unwrap();
        LocalProject {
            id: id.to_string(),
            name: UNNAMED_SCRATCH.to_string(),
            slug: format!("scratch-{}", &id[..8]),
            github_owner: String::new(),
            github_repo: String::new(),
            github_sync_enabled: false,
            baseline_branch: "main".into(),
            repo_path: repo_path.to_string_lossy().into_owned(),
            run_command: None,
            paper_id: None,
            icon: None,
            proposal: None,
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_000_000,
        }
    }

    fn existing_project(root: &Path, id: &str, name: &str, slug: &str) -> LocalProject {
        let repo_path = root.join("existing").join(id);
        std::fs::create_dir_all(&repo_path).unwrap();
        LocalProject {
            id: id.to_string(),
            name: name.to_string(),
            slug: slug.to_string(),
            github_owner: String::new(),
            github_repo: String::new(),
            github_sync_enabled: false,
            baseline_branch: "main".into(),
            repo_path: repo_path.to_string_lossy().into_owned(),
            run_command: None,
            paper_id: None,
            icon: None,
            proposal: None,
            created_at: 1_600_000_000_000,
            updated_at: 1_600_000_000_000,
        }
    }

    #[test]
    fn record_promotion_preserves_created_at_and_replaces_scratch_slug() {
        let temp = TempDir::new("promotion");
        let store = test_store(&temp.0);
        let scratch = scratch_project(&temp.0, "11111111-aaaa-4bbb-8ccc-000000000001");
        ProjectsDb(&store).create_local_project(&scratch).unwrap();
        let target = temp.0.join("projects").join("Kopya Makale");
        std::fs::create_dir_all(&target).unwrap();

        let promoted = record_promotion(
            &store,
            &scratch,
            "Kopya Makale",
            &target,
            Some("proposal-1"),
        )
        .unwrap();
        let stored = get_local_project(&store, &scratch.id).unwrap().unwrap();
        let expected_path = system::paths::canonicalize(&target).unwrap();

        assert_eq!(stored.created_at, scratch.created_at);
        assert_eq!(stored.updated_at, promoted.updated_at);
        assert!(stored.updated_at > scratch.updated_at);
        assert_eq!(stored.name, "Kopya Makale");
        assert_eq!(stored.slug, "kopya-makale");
        assert_eq!(stored.repo_path, expected_path.to_string_lossy());
        assert_ne!(stored.repo_path, scratch.repo_path);
        assert_eq!(stored.proposal.as_deref(), Some("proposal-1"));
    }

    #[test]
    fn record_promotion_avoids_an_existing_slug() {
        let temp = TempDir::new("promotion-collision");
        let store = test_store(&temp.0);
        let existing = existing_project(
            &temp.0,
            "aaaaaaaa-aaaa-4bbb-8ccc-000000000001",
            "OpenResearch",
            "openresearch",
        );
        ProjectsDb(&store).create_local_project(&existing).unwrap();
        let scratch = scratch_project(&temp.0, "22222222-bbbb-4ccc-8ddd-000000000002");
        ProjectsDb(&store).create_local_project(&scratch).unwrap();
        let target = temp.0.join("projects").join("OpenResearch");
        std::fs::create_dir_all(&target).unwrap();

        let promoted = record_promotion(&store, &scratch, "OpenResearch", &target, None).unwrap();
        let stored = get_local_project(&store, &scratch.id).unwrap().unwrap();

        assert_eq!(stored.created_at, scratch.created_at);
        assert_eq!(stored.slug, "openresearch-2");
        assert_ne!(stored.slug, scratch.slug);
        assert_eq!(stored.repo_path, promoted.repo_path);
        assert_eq!(
            stored.repo_path,
            system::paths::canonicalize(&target)
                .unwrap()
                .to_string_lossy()
        );
    }
}
