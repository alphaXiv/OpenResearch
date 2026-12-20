use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::error::{Context as _, Result};
use crate::store::{now_ms, ChatProjectMove, Store};

use super::model::LocalProject;
use super::{files, git, slugify};

fn unique_project_slug(store: &Store, base: &str) -> Result<String> {
    let taken: HashSet<String> = store
        .list_local_projects()?
        .into_iter()
        .map(|p| p.slug)
        .collect();
    if base != super::demo::PROJECT_SLUG && !taken.contains(base) {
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

pub fn project_slug_preview(store: &Store, name: &str) -> Result<String> {
    unique_project_slug(store, &slugify(name))
}

pub(crate) fn expand_path(path: &str) -> Result<PathBuf> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(crate::error::anyhow!("project path is required"));
    }
    if let Some(rest) = under_home(trimmed) {
        let home = crate::config::home_dir()
            .ok_or_else(|| crate::error::anyhow!("Could not resolve the home directory"))?;
        return Ok(if rest.is_empty() {
            home
        } else {
            home.join(rest)
        });
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(relative_base()?.join(path))
    }
}

fn under_home(path: &str) -> Option<&str> {
    if path == "~" {
        return Some("");
    }
    path.strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\").filter(|_| cfg!(windows)))
}

/// Where a relative path is anchored: the working directory, except in the Linux
/// AppImage, whose working directory is its read-only mount (see linux/AppRun).
pub fn relative_base() -> Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    let in_image = crate::paths::in_appimage_mount(&cwd, std::env::var_os("APPDIR").as_deref());
    Ok(match crate::config::home_dir() {
        Some(home) if in_image => home,
        _ => cwd,
    })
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
) -> Result<(PathBuf, bool)> {
    let path = expand_path(path)?;
    let created_folder = !path.exists();
    if let Some(url) = clone_url.map(str::trim).filter(|url| !url.is_empty()) {
        if path.exists() {
            let mut entries = std::fs::read_dir(&path)?;
            if entries.next().is_some() {
                return Err(crate::error::anyhow!(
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
        return Err(crate::error::anyhow!(
            "{} already exists; choose a new folder for a blank project",
            path.display()
        ));
    } else if !path.exists() {
        if !create_folder {
            return Err(crate::error::anyhow!(
                "{} does not exist; choose an existing folder or allow OpenResearch to create it",
                path.display()
            ));
        }
        std::fs::create_dir_all(&path)?;
    } else if !path.is_dir() {
        return Err(crate::error::anyhow!("{} is not a folder", path.display()));
    }

    if paper_pdf.is_some() && std::fs::read_dir(&path)?.next().is_some() {
        return Err(crate::error::anyhow!(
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
        return Err(crate::error::anyhow!(
            "{} is not a valid Git repository",
            path.display()
        ));
    }
    if matches!(
        repository_state,
        git::RepositoryState::NotRepository | git::RepositoryState::Unborn
    ) {
        if !initialize_git {
            return Err(crate::error::anyhow!(
                "Experiments need a local Git repository. Confirm initialization for {} and try again.",
                path.display()
            ));
        }
        if let Some(pdf) = paper_pdf {
            let pdf_path = path.join(PAPER_PDF_NAME);
            std::fs::write(&pdf_path, pdf).map_err(|e| {
                crate::error::anyhow!("Could not write {}: {}", pdf_path.display(), e)
            })?;
        }
        if owns_folder {
            git::initialize_own_repository(&path)?;
        } else {
            git::initialize_repository(&path)?;
        }
    }
    let root = git::repository_root(&path)?;
    git::validate_project_repository(&root)?;
    Ok((root, created_folder))
}

pub fn create_project(
    store: &Store,
    name: &str,
    path: &str,
    options: CreateProjectOptions,
) -> Result<LocalProject> {
    let CreateProjectOptions {
        create_folder,
        require_new_folder,
        initialize_git,
        clone_url,
        shallow_clone,
        run_command,
        paper_id,
        paper_pdf,
    } = options;
    let slug = unique_project_slug(store, &slugify(name))?;
    let (repo_path, created_folder) = prepare_path(
        path,
        create_folder,
        require_new_folder,
        initialize_git,
        clone_url.as_deref(),
        shallow_clone,
        paper_pdf.as_deref(),
    )?;
    if store
        .list_local_projects()?
        .iter()
        .any(|project| Path::new(&project.repo_path) == repo_path)
    {
        return Err(crate::error::anyhow!(
            "{} is already registered as an OpenResearch project",
            repo_path.display()
        ));
    }
    let baseline_branch = git::require_current_branch(&repo_path)?;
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
    store.create_local_project(&project)?;
    if created_folder {
        store.record_created_project_folder(&project.id, &project.repo_path)?;
    }
    Ok(project)
}

pub fn scratch_root() -> PathBuf {
    crate::store::data_dir().join("scratch")
}

pub const UNNAMED_SCRATCH: &str = "No project";

pub fn scratch_project(store: &Store) -> Result<LocalProject> {
    let moving: HashSet<String> = store
        .project_moves_in_flight()?
        .into_iter()
        .map(|(project, _)| project)
        .collect();
    for project in store.list_local_projects()? {
        if !project.is_unnamed_scratch()
            || moving.contains(&project.id)
            || !store.list_chat_sessions_by_project(&project.id)?.is_empty()
        {
            continue;
        }
        let left = scratch_holds_work(store, &project, &[]).and_then(|work| {
            Ok(work
                || match std::fs::read_dir(files::files_dir(&project)) {
                    Ok(mut artifacts) => artifacts.next().is_some(),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                    Err(error) => return Err(error.into()),
                })
        });
        match left {
            Ok(false) => return Ok(project),
            Ok(true) => {}
            Err(error) => eprintln!(
                "orx: not reusing the project at {}, which could not be checked: {error}",
                project.repo_path
            ),
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let repo = scratch_root().join(&id);
    crate::paths::create_dir_all(&repo)?;
    git::initialize_own_repository(&repo)?;
    let now = now_ms();
    let project = LocalProject {
        slug: unique_project_slug(store, &format!("scratch-{}", &id[..8]))?,
        id,
        name: UNNAMED_SCRATCH.to_string(),
        github_owner: String::new(),
        github_repo: String::new(),
        github_sync_enabled: false,
        baseline_branch: git::require_current_branch(&repo)?,
        repo_path: repo.to_string_lossy().into_owned(),
        run_command: None,
        paper_id: None,
        icon: None,
        proposal: None,
        created_at: now,
        updated_at: now,
    };
    store.create_local_project(&project)?;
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
    #[serde(rename_all = "camelCase")]
    Join {
        requester: String,
        request: ChatProjectMove,
        target_project: String,
        source_repo: PathBuf,
        target_repo: PathBuf,
        worktrees: Vec<CarriedWorktree>,
    },
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CarriedWorktree {
    worktree: PathBuf,
    moved: PathBuf,
    old_link: String,
}

pub const MOVE_CANCELLED: &str = "The move was cancelled.";

fn begin_move(store: &Store, project_id: &str, state: &MoveInFlight) -> Result<()> {
    let (MoveInFlight::Promote {
        requester, request, ..
    }
    | MoveInFlight::Split {
        requester, request, ..
    }
    | MoveInFlight::Join {
        requester, request, ..
    }) = state;
    let json = serde_json::to_string(state)?;
    if !store.begin_project_move(project_id, &json, requester, request.requested_at)? {
        return Err(crate::error::anyhow!(MOVE_CANCELLED));
    }
    Ok(())
}

fn end_move(store: &Store, project_id: &str) {
    if let Err(error) = store.end_project_move(project_id) {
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

pub fn promote_scratch_project(
    store: &Store,
    project: &LocalProject,
    requester: &str,
    worktree: Option<&Path>,
    request: &ChatProjectMove,
) -> Result<LocalProject> {
    if !project.is_scratch() {
        return Err(crate::error::anyhow!(
            "{} is already a project, at {}.",
            project.name,
            project.repo_path
        ));
    }
    let (name, target) = new_project_place(&request.name, &request.path)?;
    let repo = PathBuf::from(&project.repo_path);
    let branch = git::require_current_branch(&repo)?;
    if branch != project.baseline_branch {
        return Err(crate::error::anyhow!(
            "{} is on {branch}, not {}; switch it back, then try again.",
            repo.display(),
            project.baseline_branch
        ));
    }
    let tip = git::git(Some(&repo), &["rev-parse", "HEAD"])?;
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
    )?;

    let promoted = (|| -> Result<LocalProject> {
        std::fs::write(ownership_mark(&repo, &project.id), "")?;
        if let Some(dir) = worktree.filter(|dir| dir.join(".git").exists()) {
            let head = git::git(Some(dir), &["rev-parse", "HEAD"])?;
            git::git(Some(&repo), &["merge", "--ff-only", "--quiet", &head]).map_err(|error| {
                crate::error::anyhow!(
                    "Could not bring the chat's work onto {}: {error}",
                    project.baseline_branch
                )
            })?;
        }
        move_repository(&repo, &target, &staged_copy(&target, &project.id))?;
        git::git(Some(&target), &["worktree", "repair"])?;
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
                Err(crate::error::anyhow!(
                    "Could not move the project to {}: {error}",
                    target.display()
                ))
            }
            Err(restore) => Err(crate::error::anyhow!(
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
        repo_path: crate::paths::canonicalize(target)?
            .to_string_lossy()
            .into_owned(),
        proposal: proposal.map(str::to_string),
        created_at: now,
        updated_at: now,
        ..project.clone()
    };
    store.promote_local_project(&promoted)?;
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
        return Err(crate::error::anyhow!(
            "the repository is at neither {} nor {}",
            source.display(),
            target.display()
        ));
    }
    unmark(source, project_id);
    git::git(Some(source), &["worktree", "repair"])?;
    if git::git(Some(source), &["rev-parse", "HEAD"])? != tip {
        git::git(Some(source), &["reset", "--keep", "--quiet", tip])?;
    }
    Ok(())
}

pub fn new_project_place(name: &str, path: &str) -> Result<(String, PathBuf)> {
    let name = name.trim();
    if name.is_empty() {
        return Err(crate::error::anyhow!("Give the project a name."));
    }
    if under_home(path.trim()).is_none() && !Path::new(path.trim()).is_absolute() {
        return Err(crate::error::anyhow!(
            "{} is not a full path; give the folder as one, such as ~/OpenResearch/{}.",
            path.trim(),
            slugify(name)
        ));
    }
    let target = expand_path(path)?;
    if target.starts_with(crate::store::data_dir()) {
        return Err(crate::error::anyhow!(
            "{} is inside OpenResearch's data folder; choose a folder of your own.",
            target.display()
        ));
    }
    if target.exists() && (!target.is_dir() || std::fs::read_dir(&target)?.next().is_some()) {
        return Err(crate::error::anyhow!(
            "{} already exists; choose a new folder for the project.",
            target.display()
        ));
    }
    Ok((name.to_string(), target))
}

pub fn split_chat_project(
    store: &Store,
    project: &LocalProject,
    requester: &str,
    owner: &str,
    sessions: &[String],
    request: &ChatProjectMove,
) -> Result<LocalProject> {
    let (name, target) = new_project_place(&request.name, &request.path)?;
    let worktree = git::existing_session_worktree_path(store, project, owner)?;
    let has_worktree = worktree.join(".git").exists();
    if has_worktree && !git::git(Some(&worktree), &["diff", "--cached", "--name-only"])?.is_empty()
    {
        return Err(crate::error::anyhow!(
            "This chat has staged changes that aren't committed. Commit or unstage them, then try again."
        ));
    }
    let source = if has_worktree {
        worktree.clone()
    } else {
        PathBuf::from(&project.repo_path)
    };
    let head = git::git(Some(&source), &["rev-parse", "HEAD"])?;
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
    )?;
    let created = (|| -> Result<LocalProject> {
        let staged = staged_copy(&target, &id);
        let seeded = (|| -> Result<()> {
            crate::paths::create_dir_all(staged.parent().unwrap_or(&staged))?;
            std::fs::create_dir(&staged)?;
            git::init_repository_on_branch(&staged, "main")?;
            std::fs::write(ownership_mark(&staged, &id), "")?;
            git::git(
                Some(&staged),
                &["config", "receive.denyCurrentBranch", "updateInstead"],
            )?;
            let into = staged.to_string_lossy();
            git::git(
                Some(&source),
                &["push", "--quiet", &into, &format!("{head}:refs/heads/main")],
            )?;
            git::git(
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
            return Err(crate::error::anyhow!(
                "Could not start the project at {}: {error}",
                target.display()
            ));
        }

        let now = now_ms();
        let created = LocalProject {
            id: id.clone(),
            name: name.clone(),
            slug: unique_project_slug(store, &slugify(&name))?,
            github_owner: String::new(),
            github_repo: String::new(),
            github_sync_enabled: false,
            baseline_branch: "main".into(),
            repo_path: crate::paths::canonicalize(&target)?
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
            store
                .create_local_project_for_chats(&created, sessions)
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
                return Err(crate::error::anyhow!(
                    "Could not move the chat to {}: {error}. Its files are at {}, and the next start puts them back.",
                    target.display(),
                    files.display()
                ));
            }
            if owned(&target, &id) {
                let _ = std::fs::remove_dir_all(&target);
            }
            return Err(crate::error::anyhow!(
                "Could not move the chat to {}: {error}",
                target.display()
            ));
        }

        unmark(&target, &id);
        if has_worktree {
            relocate_opencode_sessions(&worktree, &moved);
            if let Err(error) = git::git(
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

pub struct Moved {
    pub project: LocalProject,
    pub joined: bool,
    pub renamed: Vec<(PathBuf, PathBuf)>,
}

pub fn join_project(
    store: &Store,
    source: &LocalProject,
    target: &LocalProject,
    requester: &str,
    owners: &[String],
    sessions: &[String],
    request: &ChatProjectMove,
) -> Result<Moved> {
    let target_repo = PathBuf::from(&target.repo_path);
    if !git::is_repository(&target_repo) {
        return Err(crate::error::anyhow!(
            "{} is not a Git repository, so \"{}\" can't take the chat's work.",
            target_repo.display(),
            target.name
        ));
    }
    let mut worktrees = Vec::new();
    for owner in owners {
        let worktree = git::existing_session_worktree_path(store, source, owner)?;
        let link = worktree.join(".git");
        if !link.exists() {
            continue;
        }
        if !git::git(Some(&worktree), &["diff", "--cached", "--name-only"])?.is_empty() {
            return Err(crate::error::anyhow!(
                "A chat moving with this one has staged changes that aren't committed in {}. Commit or unstage them, then try again.",
                worktree.display()
            ));
        }
        let moved = git::session_worktree_path(&target.id, owner);
        if moved.exists() {
            return Err(crate::error::anyhow!(
                "{} already exists, so the chat's files can't move there. Move or remove that folder, then try again.",
                moved.display()
            ));
        }
        let old_link = std::fs::read_to_string(&link)
            .with_context(|| format!("Could not read {}", link.display()))?;
        worktrees.push(CarriedWorktree {
            worktree,
            moved,
            old_link,
        });
    }
    let source_repo = PathBuf::from(&source.repo_path);
    begin_move(
        store,
        &source.id,
        &MoveInFlight::Join {
            requester: requester.to_string(),
            request: request.clone(),
            target_project: target.id.clone(),
            source_repo: source_repo.clone(),
            target_repo,
            worktrees: worktrees.clone(),
        },
    )?;
    match carry_into(store, source, target, &worktrees, sessions) {
        Ok(moved) => {
            finish_join(store, &source.id, &source_repo, &worktrees);
            end_move(store, &source.id);
            Ok(moved)
        }
        Err(error) if worktrees.iter().all(CarriedWorktree::is_back) => {
            end_move(store, &source.id);
            Err(error)
        }
        Err(error) => Err(crate::error::anyhow!(
            "{error}. Some of the chats' files couldn't go back yet; the next start of OpenResearch puts them back."
        )),
    }
}

impl CarriedWorktree {
    fn is_back(&self) -> bool {
        !self.moved.exists()
            && std::fs::read_to_string(self.worktree.join(".git"))
                .ok()
                .as_deref()
                == Some(self.old_link.as_str())
    }
}

fn carry_into(
    store: &Store,
    source: &LocalProject,
    target: &LocalProject,
    worktrees: &[CarriedWorktree],
    sessions: &[String],
) -> Result<Moved> {
    let target_repo = Path::new(&target.repo_path);
    let (from, to) = (files::files_dir(source), files::files_dir(target));
    let mut undos = Vec::new();
    let mut created = Vec::new();
    let mut renamed = Vec::new();
    let carried = (|| -> Result<()> {
        for carried in worktrees {
            git::git(
                Some(target_repo),
                &[
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    &carried.worktree.to_string_lossy(),
                    "HEAD",
                ],
            )?;
            if let Some(undo) = relink_worktree(&carried.worktree, &carried.moved, target_repo)? {
                undos.push(undo);
            }
        }
        copy_artifacts(&from, &to, &mut created, &mut renamed).with_context(|| {
            format!(
                "Could not copy the artifacts in {} to {}",
                from.display(),
                to.display()
            )
        })?;
        store.move_chats_to_project(&target.id, sessions)
    })();
    if let Err(error) = carried {
        for path in created.iter().rev() {
            let folder = path.symlink_metadata().is_ok_and(|meta| {
                meta.is_dir() || (cfg!(windows) && meta.is_symlink() && path.is_dir())
            });
            let removed = if folder {
                std::fs::remove_dir(path)
            } else {
                std::fs::remove_file(path)
            };
            if let Err(error) = removed {
                eprintln!(
                    "orx: could not remove {}, copied by a move that failed: {error}",
                    path.display()
                );
            }
        }
        for undo in undos.into_iter().rev() {
            undo();
        }
        if let Err(prune) = git::git(Some(target_repo), &["worktree", "prune"]) {
            eprintln!(
                "orx: left a stale worktree entry in {}: {prune}",
                target.repo_path
            );
        }
        return Err(crate::error::anyhow!(
            "Could not move the chat into \"{}\": {error}",
            target.name
        ));
    }
    Ok(Moved {
        project: target.clone(),
        joined: true,
        renamed,
    })
}

fn finish_join(store: &Store, source_id: &str, source_repo: &Path, worktrees: &[CarriedWorktree]) {
    let mut heads = Vec::new();
    for carried in worktrees {
        relocate_opencode_sessions(&carried.worktree, &carried.moved);
        match git::git(Some(&carried.moved), &["rev-parse", "HEAD"]) {
            Ok(head) => heads.push(head),
            Err(error) => eprintln!(
                "orx: could not read the commit at {}: {error}",
                carried.moved.display()
            ),
        }
    }
    let dropped = store
        .get_local_project(source_id)
        .and_then(|source| match source {
            Some(source) if source.is_scratch() && heads.len() == worktrees.len() => {
                drop_unused_scratch(store, &source, &heads)
            }
            _ => Ok(()),
        });
    if let Err(error) = dropped {
        eprintln!("orx: could not remove the emptied project {source_id}: {error}");
    }
    if source_repo.join(".git").exists() {
        if let Err(error) = git::git(Some(source_repo), &["worktree", "prune"]) {
            eprintln!(
                "orx: left a stale worktree entry in {}: {error}",
                source_repo.display()
            );
        }
    }
}

fn scratch_holds_work(store: &Store, scratch: &LocalProject, heads: &[String]) -> Result<bool> {
    if !store.list_experiments_by_project(&scratch.id)?.is_empty()
        || !store.list_runs_by_project(&scratch.id)?.is_empty()
    {
        return Ok(true);
    }
    let repo = Path::new(&scratch.repo_path);
    let baseline = format!("refs/heads/{}", scratch.baseline_branch);
    let snapshot = git::git(Some(repo), &["rev-list", "--max-parents=0", &baseline])?;
    let mut unreached = vec!["rev-list", "--max-count=1", "--all", "--not"];
    unreached.extend(snapshot.lines());
    unreached.extend(heads.iter().map(String::as_str));
    Ok(!git::git(Some(repo), &unreached)?.is_empty())
}

fn drop_unused_scratch(store: &Store, scratch: &LocalProject, heads: &[String]) -> Result<()> {
    if !store.list_chat_sessions_by_project(&scratch.id)?.is_empty()
        || scratch_holds_work(store, scratch, heads)?
    {
        return Ok(());
    }
    let artifacts =
        files::plan_project_artifact_cleanup(scratch, true, &store.list_local_projects()?)?;
    store.delete_local_project_with(&scratch.id, None::<fn() -> Result<()>>)?;
    if let Err(error) = artifacts.apply() {
        eprintln!(
            "orx: removed project {} but not its artifacts: {error}",
            scratch.id
        );
    }
    for dir in [
        PathBuf::from(&scratch.repo_path),
        git::worktrees_root(&scratch.id),
    ] {
        if let Err(error) = std::fs::remove_dir_all(&dir) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("orx: could not remove {}: {error}", dir.display());
            }
        }
    }
    Ok(())
}

fn copy_artifacts(
    from: &Path,
    to: &Path,
    created: &mut Vec<PathBuf>,
    renamed: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<()> {
    let mut links = Vec::new();
    copy_artifact_files(
        from,
        to,
        Path::new(""),
        Path::new(""),
        created,
        renamed,
        &mut links,
    )?;
    for (rel, into) in links {
        let source = from.join(&rel);
        let target = std::fs::read_link(&source)?;
        let target = relinked(from, to, &rel, &into, &target, renamed).unwrap_or(target);
        let own = into.join(rel.file_name().unwrap_or_default());
        let at = put_artifact(
            &Artifact::Link(&source, &target),
            &to.join(&own),
            to,
            created,
        )?;
        if at != own {
            renamed.push((rel, at));
        }
    }
    Ok(())
}

fn copy_artifact_files(
    from: &Path,
    to: &Path,
    rel: &Path,
    into: &Path,
    created: &mut Vec<PathBuf>,
    renamed: &mut Vec<(PathBuf, PathBuf)>,
    links: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<()> {
    let entries = match std::fs::read_dir(from.join(rel)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let (rel, own) = (rel.join(entry.file_name()), into.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            links.push((rel, into.to_path_buf()));
        } else if kind.is_dir() {
            let folder = place_folder(&to.join(&own))?
                .strip_prefix(to)?
                .to_path_buf();
            copy_artifact_files(from, to, &rel, &folder, created, renamed, links)?;
            if folder != own && to.join(&folder).exists() {
                renamed.push((rel, folder));
            }
        } else {
            let at = put_artifact(
                &Artifact::File(&from.join(&rel)),
                &to.join(&own),
                to,
                created,
            )?;
            if at != own {
                renamed.push((rel, at));
            }
        }
    }
    Ok(())
}

fn place_folder(dest: &Path) -> Result<PathBuf> {
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let (mut path, mut n) = (dest.to_path_buf(), 2);
    loop {
        let meta = match path.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(path),
            meta => meta.with_context(|| format!("Could not read {}", path.display()))?,
        };
        if meta.is_dir() {
            return Ok(path);
        }
        path = dest.with_file_name(format!("{name} ({n})"));
        n += 1;
    }
}

fn relinked(
    from: &Path,
    to: &Path,
    rel: &Path,
    into: &Path,
    target: &Path,
    renamed: &[(PathBuf, PathBuf)],
) -> Option<PathBuf> {
    let parent = rel.parent().unwrap_or(Path::new(""));
    let reached = if target.is_absolute() {
        target.strip_prefix(from).ok()?.to_path_buf()
    } else {
        within(&parent.join(target))?
    };
    let landed = renamed
        .iter()
        .filter_map(|(old, new)| {
            let rest = reached.strip_prefix(old).ok()?;
            Some((
                old,
                if rest.as_os_str().is_empty() {
                    new.clone()
                } else {
                    new.join(rest)
                },
            ))
        })
        .max_by_key(|(old, _)| old.components().count())
        .map_or_else(|| reached.clone(), |(_, landed)| landed);
    if target.is_absolute() {
        return Some(to.join(landed));
    }
    if landed == reached && into == parent {
        return None;
    }
    Some(relative_path(into, &landed))
}

fn within(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => resolved.push(part),
            Component::CurDir => {}
            Component::ParentDir if resolved.pop() => {}
            _ => return None,
        }
    }
    Some(resolved)
}

fn relative_path(dir: &Path, target: &Path) -> PathBuf {
    let (dir, target): (Vec<_>, Vec<_>) =
        (dir.components().collect(), target.components().collect());
    let shared = dir.iter().zip(&target).take_while(|(a, b)| a == b).count();
    let mut path: PathBuf = std::iter::repeat_n("..", dir.len() - shared).collect();
    path.extend(&target[shared..]);
    if path.as_os_str().is_empty() {
        path.push(".");
    }
    path
}

enum Artifact<'a> {
    File(&'a Path),
    Link(&'a Path, &'a Path),
}

fn put_artifact(
    artifact: &Artifact,
    dest: &Path,
    to: &Path,
    created: &mut Vec<PathBuf>,
) -> Result<PathBuf> {
    let at = loop {
        let dest = match place_artifact(artifact, dest)? {
            Placed::Here => break dest.to_path_buf(),
            Placed::Already(path) => break path,
            Placed::At(path) => path,
        };
        let parent = dest.parent().unwrap_or(to);
        let missing = parent.ancestors().take_while(|dir| !dir.exists()).count();
        crate::paths::create_dir_all(parent)?;
        let start = created.len();
        created.extend(parent.ancestors().take(missing).map(Path::to_path_buf));
        created[start..].reverse();
        let copied = match artifact {
            Artifact::File(source) => copy_new(source, &dest),
            Artifact::Link(source, target) => super::native_store::link_like(source, target, &dest),
        };
        match copied {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            copied => copied?,
        }
        created.push(dest.clone());
        break dest;
    };
    Ok(at.strip_prefix(to)?.to_path_buf())
}

fn copy_new(source: &Path, dest: &Path) -> std::io::Result<()> {
    static COPIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let partial = dest.with_file_name(format!(
        ".{}.{}-{}.orx-partial",
        dest.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let copied = std::fs::copy(source, &partial).and_then(|_| std::fs::hard_link(&partial, dest));
    if let Err(error) = std::fs::remove_file(&partial) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("orx: could not remove {}: {error}", partial.display());
        }
    }
    copied
}

enum Placed {
    Here,
    Already(PathBuf),
    At(PathBuf),
}

fn place_artifact(artifact: &Artifact, dest: &Path) -> Result<Placed> {
    if dest.symlink_metadata().is_err() {
        return Ok(Placed::At(dest.to_path_buf()));
    }
    if same_artifact(artifact, dest)? {
        return Ok(Placed::Here);
    }
    let stem = dest.file_stem().unwrap_or_default().to_string_lossy();
    let extension = dest
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let mut n = 2;
    loop {
        let path = dest.with_file_name(format!("{stem} ({n}){extension}"));
        if path.symlink_metadata().is_err() {
            return Ok(Placed::At(path));
        }
        if same_artifact(artifact, &path)? {
            return Ok(Placed::Already(path));
        }
        n += 1;
    }
}

fn same_artifact(artifact: &Artifact, dest: &Path) -> Result<bool> {
    use std::io::Read;
    let meta_b = dest.symlink_metadata()?;
    let a = match artifact {
        Artifact::Link(_, target) => {
            return Ok(meta_b.is_symlink() && std::fs::read_link(dest)? == *target)
        }
        Artifact::File(a) => a,
    };
    if !meta_b.is_file() || a.metadata()?.len() != meta_b.len() {
        return Ok(false);
    }
    let (mut file_a, mut file_b) = (std::fs::File::open(a)?, std::fs::File::open(dest)?);
    let (mut buf_a, mut buf_b) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let read = file_a.read(&mut buf_a)?;
        if read == 0 {
            return Ok(true);
        }
        file_b.read_exact(&mut buf_b[..read])?;
        if buf_a[..read] != buf_b[..read] {
            return Ok(false);
        }
    }
}

pub fn recover_project_moves(store: &Store) {
    let moves = match store.project_moves_in_flight() {
        Ok(moves) => moves,
        Err(error) => {
            eprintln!("orx up: could not read interrupted project moves: {error}");
            return;
        }
    };
    for (project_id, state) in moves {
        let recovered = serde_json::from_str::<MoveInFlight>(&state)
            .map_err(crate::error::Error::from)
            .and_then(|state| recover_move(store, &project_id, state));
        match recovered {
            Ok(()) => end_move(store, &project_id),
            Err(error) => eprintln!(
                "orx up: could not finish or undo the interrupted move of project {project_id}: {error}"
            ),
        }
    }
}

fn recover_move(store: &Store, project_id: &str, state: MoveInFlight) -> Result<()> {
    let (requester, request) = match state {
        MoveInFlight::Promote {
            requester,
            request,
            source,
            target,
            tip,
        } => {
            let project = store
                .get_local_project(project_id)?
                .ok_or_else(|| crate::error::anyhow!("project {project_id} was not found"))?;
            if !project.is_scratch() {
                unmark(&target, project_id);
                remove_copied_source(&source);
                return Ok(());
            }
            if !source.join(".git").exists() && owned(&target, project_id) {
                git::git(Some(&target), &["worktree", "repair"])?;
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
            if store.get_local_project(project_id)?.is_some() {
                relocate_opencode_sessions(&worktree, &moved);
                git::git(Some(&source_repo), &["worktree", "prune"])?;
                unmark(&target, project_id);
                return Ok(());
            }
            put_worktree_back(&worktree, &moved, old_link.as_deref())?;
            let staged = staged_copy(&target, project_id);
            if staged.exists() {
                std::fs::remove_dir_all(&staged)?;
            }
            if owned(&target, project_id) {
                std::fs::remove_dir_all(&target)?;
            }
            (requester, request)
        }
        MoveInFlight::Join {
            requester,
            request,
            target_project,
            source_repo,
            target_repo,
            worktrees,
        } => {
            let joined = store
                .get_chat_session(&requester)?
                .is_some_and(|chat| chat.project_id == target_project);
            if joined {
                finish_join(store, project_id, &source_repo, &worktrees);
                return Ok(());
            }
            for carried in worktrees.iter().rev() {
                put_worktree_back(&carried.worktree, &carried.moved, Some(&carried.old_link))?;
            }
            if target_repo.join(".git").exists() {
                git::git(Some(&target_repo), &["worktree", "prune"])?;
            }
            (requester, request)
        }
    };
    if store.chat_project_move(&requester)?.is_some() {
        return Ok(());
    }
    store.set_chat_project_move(
        &requester,
        &request.name,
        &request.path,
        request.proposal.as_deref(),
        request.scratch,
        request.target.as_deref(),
    )?;
    Ok(())
}

fn put_worktree_back(worktree: &Path, moved: &Path, old_link: Option<&str>) -> Result<()> {
    if moved.exists() {
        if !worktree.exists() {
            std::fs::rename(moved, worktree)?;
        } else if only_git_link(moved)? {
            std::fs::remove_dir_all(moved)?;
        } else {
            return Err(crate::error::anyhow!(
                "the chat's files are in both {} and {}",
                worktree.display(),
                moved.display()
            ));
        }
    }
    if let Some(link) = old_link {
        let current = std::fs::read_to_string(worktree.join(".git")).ok();
        if current.as_deref() != Some(link) {
            std::fs::write(worktree.join(".git"), link)?;
        }
    }
    if let Some(parent) = moved.parent() {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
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
    let head = git::git(Some(worktree), &["rev-parse", "HEAD"])?;
    crate::paths::create_dir_all(moved.parent().unwrap_or(moved))?;
    git::git(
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
        .map_err(crate::error::Error::from)
        .and_then(|()| git::git(Some(moved), &["reset", "--quiet"]).map(drop));
    match linked {
        Ok(()) => Ok(Some(undo)),
        Err(error) => {
            undo();
            Err(error)
        }
    }
}

fn relocate_opencode_sessions(from: &Path, to: &Path) {
    use super::native_store::{opencode_db, opencode_relocation, NativeStore};
    for database in [
        opencode_db(NativeStore::Isolated),
        opencode_db(NativeStore::Legacy),
    ] {
        let relocated = opencode_relocation(&database, |path| {
            path.strip_prefix(from)
                .map(|rest| to.join(rest))
                .unwrap_or_else(|_| path.to_path_buf())
        })
        .and_then(|changes| changes.map_or(Ok(()), super::native_store::OpenCodeRelocation::apply));
        if let Err(error) = relocated {
            eprintln!(
                "orx: {} still names {} for this chat: {error}",
                database.display(),
                from.display()
            );
        }
    }
}

fn move_repository(from: &Path, to: &Path, staged: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        crate::paths::create_dir_all(parent)?;
    }
    // An empty folder the user picked is replaced, which `rename` refuses on Windows.
    if to.is_dir() {
        std::fs::remove_dir(to)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
        Err(error) => {
            return Err(crate::error::anyhow!(
                "Could not move {} to {}: {error}",
                from.display(),
                to.display()
            ))
        }
    }
    let copied = super::storage::copy_verified(from, staged)
        .and_then(|()| std::fs::rename(staged, to).map_err(Into::into));
    if let Err(error) = copied {
        let _ = std::fs::remove_dir_all(staged);
        return Err(crate::error::anyhow!(
            "Could not copy {} to {}: {error}",
            from.display(),
            to.display()
        ));
    }
    Ok(())
}

#[derive(Default)]
pub struct CreateProjectOptions {
    pub create_folder: bool,
    pub require_new_folder: bool,
    pub initialize_git: bool,
    pub clone_url: Option<String>,
    pub shallow_clone: bool,
    pub run_command: Option<String>,
    pub paper_id: Option<String>,
    pub paper_pdf: Option<Vec<u8>>,
}
