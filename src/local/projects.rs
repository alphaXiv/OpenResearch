//! Local project creation — clone the repo and insert the project row. Used by
//! the `orx up` HTTP API (`POST /api/projects`).
//!
//! The project starts with an empty experiment tree. The first experiment
//! created without a parent via `orx create-experiment` becomes the baseline
//! root — the control every variant is measured against.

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

/// The rest of a path written from the home folder, as `~` or `~/…`.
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
) -> Result<PathBuf> {
    let path = expand_path(path)?;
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

    // A blank or paper project owns the folder it was given — it was empty or
    // freshly created — so it gets a repository of its own even when it sits
    // inside an unrelated checkout, such as a dotfiles repository at `$HOME`.
    // Adopting an existing folder keeps looking outwards, where the enclosing
    // repository is the project the user means.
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
        // Written before initialization so the paper lands in the initial commit.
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
    Ok(root)
}

/// Register a local folder as a project. No experiments are created —
/// the tree starts empty and the baseline is created lazily (first no-parent
/// `create_experiment`).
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
    let repo_path = prepare_path(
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
    Ok(project)
}

pub fn scratch_root() -> PathBuf {
    crate::store::data_dir().join("scratch")
}

/// What a scratch project is called until the user names it; older versions show it as a project of this name.
pub const UNNAMED_SCRATCH: &str = "No project";

/// The project a new chat without a project starts in. An unnamed scratch
/// project no chat uses yet is reused, so opening the draft again leaves no new
/// folder; one whose chats moved away and left work behind is not.
pub fn scratch_project(store: &Store) -> Result<LocalProject> {
    // A scratch project a move is emptying may be deleted at any moment.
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

/// A move of a project's files, recorded before it starts so a start after a
/// crash can finish or undo it ([`recover_project_moves`]). `request` is the
/// waiting move it carries out, given back to `requester` if it is undone.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum MoveInFlight {
    /// A scratch project's repository moving from `source` to `target`;
    /// `tip` is its baseline before the chat's commits came onto it.
    #[serde(rename_all = "camelCase")]
    Promote {
        requester: String,
        request: ChatProjectMove,
        source: PathBuf,
        target: PathBuf,
        tip: String,
    },
    /// A chat's worktree moving to `moved` in a new repository at `target`,
    /// recorded under the new project's id; `old_link` is its `.git` file before.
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
    /// Chats of the project it is recorded under joining the existing project
    /// `target_project`, whose repository at `target_repo` takes each of their worktrees.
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

/// A chat's worktree carried from `worktree` to `moved` in another repository;
/// `old_link` is its `.git` file before.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CarriedWorktree {
    worktree: PathBuf,
    moved: PathBuf,
    old_link: String,
}

/// What a move that lost its request to a cancel says.
pub const MOVE_CANCELLED: &str = "The move was cancelled.";

/// Records the move and takes its request in one write, so a crash leaves one or the other.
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

/// A finished move needs no recovery; a record left behind only costs a check at the next start.
fn end_move(store: &Store, project_id: &str) {
    if let Err(error) = store.end_project_move(project_id) {
        eprintln!("orx: could not clear the record of moving project {project_id}: {error}");
    }
}

/// Where a repository waits beside `target` until it is whole: a copy across
/// volumes, or a split's new repository.
fn staged_copy(target: &Path, project_id: &str) -> PathBuf {
    target
        .parent()
        .unwrap_or(target)
        .join(format!(".orx-copy-{project_id}"))
}

/// Marks a repository as moved by `project_id`'s move, so undoing it never
/// removes a folder another move or the user put at the destination.
fn ownership_mark(repo: &Path, project_id: &str) -> PathBuf {
    repo.join(".git").join(format!("orx-move-{project_id}"))
}

fn owned(repo: &Path, project_id: &str) -> bool {
    ownership_mark(repo, project_id).exists()
}

/// A mark left behind is an empty file in `.git` that nothing reads.
fn unmark(repo: &Path, project_id: &str) {
    let _ = std::fs::remove_file(ownership_mark(repo, project_id));
}

/// Turn a scratch project into a real one as `request` asks: bring the chat's
/// commits onto the baseline, move the repository to its folder, and name it.
/// What the chat left uncommitted stays in its worktree. The caller keeps every
/// chat of the project idle meanwhile; `requester` is the chat that asked.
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
            // Still recorded, so the next start tries to put it back again.
            Err(restore) => Err(crate::error::anyhow!(
                "Could not move the project to {}: {error}. Moving it back also failed: {restore}",
                target.display()
            )),
        },
    }
}

/// Names the project and points it at `target`, created as of now. The slug,
/// and the artifacts folder named by it, stay: the chat's earlier messages link
/// to files there.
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

/// A repository copied across volumes leaves its source until the store names the copy.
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

/// Puts a scratch repository back at `source` with its baseline at `tip`,
/// whichever step the move reached: a copy is dropped while the source is
/// whole, a renamed repository goes back. Safe to repeat.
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

/// The trimmed name and the folder for a project made from a chat, which must
/// be new or empty and outside the data directory.
pub fn new_project_place(name: &str, path: &str) -> Result<(String, PathBuf)> {
    let name = name.trim();
    if name.is_empty() {
        return Err(crate::error::anyhow!("Give the project a name."));
    }
    // A relative path would land wherever the dashboard happens to run, not where the agent or user meant.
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

/// Move a chat out of `project` into a new project as `request` asks, seeded
/// with the project's history up to the chat's latest commit. The chat's
/// worktree moves whole, uncommitted and ignored files included. `sessions` are
/// the chat and the side chats sharing `owner`'s worktree; the caller keeps them
/// idle meanwhile. `requester` is the chat that asked.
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
    // The new repository can't hold staged changes the chat never committed.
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
        // Seeded beside the folder and renamed onto it, which fails rather than
        // mixing with anything that arrived there since it was checked.
        let staged = staged_copy(&target, &id);
        let seeded = (|| -> Result<()> {
            crate::paths::create_dir_all(staged.parent().unwrap_or(&staged))?;
            std::fs::create_dir(&staged)?;
            git::git(Some(&staged), &["init", "--quiet", "-b", "main"])?;
            std::fs::write(ownership_mark(&staged, &id), "")?;
            // Lets the push below check out what it brings into the empty folder.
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
            // Files that couldn't go back still link to the new repository, so it
            // stays, and so does the record the next start puts them back from.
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
            // The old registration only points at a folder that has moved.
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
    // A chat whose files stayed in the new repository keeps its record for the next start.
    if created.is_ok() || !target.join(".git").exists() || !owned(&target, &id) {
        end_move(store, &id);
    }
    created
}

/// A move carried out: the project the chats are in now, whether it existed
/// before, and each artifact that arrived under a new name because the project
/// held another file at its path.
pub struct Moved {
    pub project: LocalProject,
    pub joined: bool,
    pub renamed: Vec<(PathBuf, PathBuf)>,
}

/// Move chats of `source` into the existing project `target` as `request`
/// asks. Each of `owners`' worktrees keeps every file and commit, relinked into
/// the target's repository on a history of its own, and the source's artifacts
/// are copied into the target's. A scratch project left with nothing of its own
/// is removed. `sessions` are every chat that moves; the caller keeps them idle
/// meanwhile. `requester` is the chat that asked.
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
        // The target's repository can't hold staged changes nobody committed.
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
        // Still recorded, so the next start puts them back.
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

/// Relinks each worktree into `target`'s repository, copies the artifacts and
/// moves the chats, undoing every step if a later one fails.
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
            // Brings the chat's commits into the target, where its worktree is registered.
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
            // A link to a folder is a directory to Windows.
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

/// What is left once the chats belong to the target: a scratch source nothing
/// uses any more goes, and any other forgets their worktrees.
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
    // Before the prune, so a worktree whose folder went missing still counts as work.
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

/// Whether a scratch project holds work beyond its chats: experiments, runs, or
/// commits `heads` don't reach, such as a branch, a stash or one on its baseline,
/// other than the first snapshot orx made it with.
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

/// Removes a scratch project, with its repository and artifacts, once no chat
/// is left in it and it holds no work beyond `heads`, the commits its chats took along.
fn drop_unused_scratch(store: &Store, scratch: &LocalProject, heads: &[String]) -> Result<()> {
    if !store.list_chat_sessions_by_project(&scratch.id)?.is_empty()
        || scratch_holds_work(store, scratch, heads)?
    {
        return Ok(());
    }
    let artifacts =
        files::plan_project_artifact_cleanup(scratch, true, &store.list_local_projects()?)?;
    store.delete_local_project_with(&scratch.id, None::<fn() -> Result<()>>)?;
    // The project is gone now; what follows only frees space.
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

/// Copies the artifacts under `from` into `to`. A file `to` already has is
/// skipped. A file, link or folder whose path `to` holds with something else
/// goes beside it under a free name, added to `renamed` as both paths relative
/// to `from` and `to`, and links to what was renamed follow it. Every file and
/// folder written goes into `created`, in order, so the copy can be undone.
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
    // After the files, so each link knows where its target landed.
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

/// Copies the files under `from`/`rel` into `to`/`into`, leaving the links for
/// [`copy_artifacts`] in `links`, with the folder each goes in.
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

/// Where a folder's contents go: `dest`, or `name (n)` beside a file or link of
/// its name, so nothing is written through a link out of the artifacts.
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

/// The target a link at `rel`, copied into the folder `into`, needs to reach
/// what it reached among the copied artifacts; None when its own target does.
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

/// `path` with its `.` and `..` resolved, or None when it leaves its root.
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

/// The relative path from the folder `dir` to `target`, both under one root.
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

/// An artifact to copy: a file, or a link at the first path pointing at the second.
enum Artifact<'a> {
    File(&'a Path),
    Link(&'a Path, &'a Path),
}

/// Puts `artifact` at `dest`, or beside something else there, and returns
/// where it is, relative to `to`.
fn put_artifact(
    artifact: &Artifact,
    dest: &Path,
    to: &Path,
    created: &mut Vec<PathBuf>,
) -> Result<PathBuf> {
    // Another move into the same project may take a name first; then look again.
    let at = loop {
        let dest = match place_artifact(artifact, dest)? {
            Placed::Here => break dest.to_path_buf(),
            Placed::Already(path) => break path,
            Placed::At(path) => path,
        };
        let parent = dest.parent().unwrap_or(to);
        let missing: Vec<PathBuf> = parent
            .ancestors()
            .take_while(|dir| !dir.exists())
            .map(Path::to_path_buf)
            .collect();
        crate::paths::create_dir_all(parent)?;
        created.extend(missing.into_iter().rev());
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

/// Copies a file to `dest`, failing rather than replacing one already there.
/// It is written under a hidden name first, so a crash never leaves part of it at `dest`.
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

/// Where an artifact goes in its new folder.
enum Placed {
    /// The folder already holds it at its own path.
    Here,
    /// An earlier attempt at the move already put it here, beside something else of its name.
    Already(PathBuf),
    /// Free: its own path, or `name (n).ext` beside something else of its name.
    At(PathBuf),
}

/// Where `artifact` goes when its own path in the new folder is `dest`.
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

/// Whether `dest` already holds `artifact`: a link to the same target, or a file of equal bytes.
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

/// Finishes or undoes each move a crash interrupted; run before any chat can
/// start. A move whose files all reached the new folder is recorded there; any
/// other goes back and its request waits to be carried out again.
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
            // Kept, so the next start tries again and says so again.
            Err(error) => eprintln!(
                "orx up: could not finish or undo the interrupted move of project {project_id}: {error}"
            ),
        }
    }
}

/// Each step checks what is on disk first, so a start cut short here can run it again.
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
    // A request the chat made since takes precedence over the one cut short.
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

/// Puts a chat's worktree back at `worktree` from `moved`, wherever a move
/// left it, linked to its first repository again when `old_link` is given.
fn put_worktree_back(worktree: &Path, moved: &Path, old_link: Option<&str>) -> Result<()> {
    if moved.exists() {
        if !worktree.exists() {
            std::fs::rename(moved, worktree)?;
        } else if only_git_link(moved)? {
            // The registration made before the chat's files moved into it.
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

/// Whether `dir` holds nothing but a `.git` link.
fn only_git_link(dir: &Path) -> Result<bool> {
    for entry in std::fs::read_dir(dir)? {
        if entry?.file_name() != ".git" {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Moves a chat's worktree, files untouched, to `moved` at the same commit in
/// `repo`, which registers it. Returns how to put it back.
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
    // The new registration starts with an empty index; this matches it to HEAD
    // and leaves every file as the chat had it.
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

/// OpenCode remembers each session's folder, in orx's database or, for older
/// chats, the user's own; point both at the moved worktree. A chat whose
/// session can't be found again starts a new one from orx's transcript.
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
        .and_then(|changes| changes.map_or(Ok(()), |changes| changes.apply()));
        if let Err(error) = relocated {
            eprintln!(
                "orx: {} still names {} for this chat: {error}",
                database.display(),
                from.display()
            );
        }
    }
}

/// Renames `from` to `to`, or across volumes copies it there through `staged`
/// and leaves `from` for the caller to remove once nothing can fail.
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

/// A waiting move for `session` to carry out, as a request would leave it.
#[cfg(test)]
pub(crate) fn ask(
    store: &Store,
    session: &str,
    name: &str,
    path: &str,
    proposal: Option<&str>,
) -> ChatProjectMove {
    store
        .set_chat_project_move(session, name, path, proposal, None, None)
        .unwrap();
    store.chat_project_move(session).unwrap().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    fn root() -> PathBuf {
        std::env::temp_dir().join(format!("orx-local-project-{}", uuid::Uuid::new_v4()))
    }

    fn run_git(path: &Path, args: &[&str]) {
        let status = crate::process::command("git")
            .current_dir(path)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {}", args.join(" "));
    }

    fn git_output(path: &Path, args: &[&str]) -> String {
        let output = crate::process::command("git")
            .current_dir(path)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {}", args.join(" "));
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn sparse_file(path: &Path, bytes: u64) {
        File::create(path).unwrap().set_len(bytes).unwrap();
    }

    fn initialized(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
        run_git(path, &["init", "-b", "main"]);
        std::fs::write(path.join("README.md"), "# test\n").unwrap();
        run_git(path, &["add", "-A"]);
        run_git(
            path,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "initial",
            ],
        );
    }

    #[test]
    fn reserves_the_demo_slug_for_onboarding() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        assert_eq!(
            project_slug_preview(&store, "nanochat").unwrap(),
            "nanochat-2"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn creates_local_only_project_without_a_remote() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let project_path = root.join("project");
        let project = create_project(
            &store,
            "Local project",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                create_folder: true,
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(project.github_owner.is_empty());
        assert!(project.github_repo.is_empty());
        assert_eq!(project.baseline_branch, "main");
        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(&project_path).unwrap()
        );
        assert!(git::remotes(&project_path).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_an_existing_folder_for_a_blank_project() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let project_path = root.join("project");
        std::fs::create_dir_all(&project_path).unwrap();

        let error = create_project(
            &store,
            "Blank project",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                create_folder: true,
                require_new_folder: true,
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap_err();

        assert!(error.to_string().contains("choose a new folder"));
        assert!(store.list_local_projects().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn create_folder_permission_still_accepts_an_existing_folder() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let project_path = root.join("project");
        std::fs::create_dir_all(&project_path).unwrap();

        let project = create_project(
            &store,
            "Existing project",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                create_folder: true,
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(project_path).unwrap()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn creates_a_blank_project_nested_in_an_existing_repository() {
        let root = root();
        let repository = root.join("repository");
        initialized(&repository);
        let project_path = repository.join("blank-project");
        let store = Store::open_at(root.join("data")).unwrap();

        let project = create_project(
            &store,
            "Blank project",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                create_folder: true,
                require_new_folder: true,
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        // The nested folder is its own repository, not the enclosing checkout.
        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(&project_path).unwrap()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    fn paper_project(store: &Store, path: &Path) -> Result<LocalProject> {
        create_project(
            store,
            "Paper project",
            path.to_str().unwrap(),
            CreateProjectOptions {
                create_folder: true,
                initialize_git: true,
                paper_pdf: Some(b"%PDF-1.7 test".to_vec()),
                ..Default::default()
            },
        )
    }

    #[test]
    fn commits_the_paper_pdf_into_a_blank_paper_project() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let project = paper_project(&store, &root.join("project")).unwrap();
        let repo_path = Path::new(&project.repo_path);
        assert_eq!(
            std::fs::read(repo_path.join(PAPER_PDF_NAME)).unwrap(),
            b"%PDF-1.7 test"
        );
        assert_eq!(
            git_output(repo_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            PAPER_PDF_NAME
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn seeds_a_paper_project_in_a_folder_inside_an_existing_repository() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let repository = root.join("repository");
        initialized(&repository);
        let nested = repository.join("nested");
        let project = paper_project(&store, &nested).unwrap();
        // The paper is committed to the nested folder's own repository.
        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(&nested).unwrap()
        );
        assert_eq!(
            git_output(&nested, &["ls-tree", "-r", "--name-only", "HEAD"]),
            PAPER_PDF_NAME
        );

        let error = paper_project(&store, &repository).unwrap_err().to_string();
        assert!(error.contains("must be empty"), "{error}");
        assert!(!repository.join(PAPER_PDF_NAME).exists());
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn imports_files_inside_plain_subdirectories() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(project_path.join("src/components")).unwrap();
        std::fs::write(project_path.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(
            project_path.join("src/components/mod.rs"),
            "pub struct Component;\n",
        )
        .unwrap();
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Nested source files",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            "src/components/mod.rs\nsrc/main.rs"
        );
        assert!(!project_path.join(".gitignore").exists());
        assert!(git::is_clean(&project_path).unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn imports_an_existing_repository_without_commits() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(&project_path).unwrap();
        run_git(&project_path, &["init", "-b", "trunk"]);
        std::fs::write(project_path.join("README.md"), "# zero commits\n").unwrap();
        run_git(&project_path, &["add", "README.md"]);
        std::fs::write(project_path.join("README.md"), "# working tree wins\n").unwrap();
        std::fs::write(project_path.join("notes.md"), "untracked\n").unwrap();
        let store = Store::open_at(root.join("data")).unwrap();

        let project = create_project(
            &store,
            "Zero commits",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(project.baseline_branch, "trunk");
        assert_eq!(
            git_output(&project_path, &["rev-list", "--count", "HEAD"]),
            "1"
        );
        assert_eq!(
            git_output(&project_path, &["log", "-1", "--format=%an <%ae>"]),
            "OpenResearch <local@openresearch.sh>"
        );
        assert_eq!(
            git_output(&project_path, &["show", "HEAD:README.md"]),
            "# working tree wins"
        );
        assert_eq!(
            git_output(&project_path, &["show", "HEAD:notes.md"]),
            "untracked"
        );
        assert!(git::is_clean(&project_path).unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_an_invalid_repository_without_reinitializing_it() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(project_path.join(".git")).unwrap();
        let store = Store::open_at(root.join("data")).unwrap();

        let error = create_project(
            &store,
            "Invalid",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap_err();

        assert!(error.to_string().contains("not a valid Git repository"));
        assert!(!project_path.join(".git/HEAD").exists());
        assert!(store.list_local_projects().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn excludes_files_at_the_fifty_megabyte_boundary() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(project_path.join("data set")).unwrap();
        std::fs::write(project_path.join("README.md"), "# test\n").unwrap();
        std::fs::write(project_path.join(".gitignore"), "ignored.bin\n").unwrap();
        sparse_file(&project_path.join("ignored.bin"), 2 * 1024 * 1024 * 1024);
        let large_file = project_path.join("data set/checkpoint[1].bin");
        sparse_file(&large_file, git::INITIAL_SNAPSHOT_MAX_FILE_BYTES);
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Large local data",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert!(large_file.exists());
        assert_eq!(
            git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            ".gitignore\nREADME.md"
        );
        let gitignore = std::fs::read_to_string(project_path.join(".gitignore")).unwrap();
        assert!(gitignore.starts_with("ignored.bin\n"));
        assert!(gitignore.contains("/data\\ set/checkpoint\\[1\\].bin"));
        assert_eq!(
            gitignore
                .matches("/data\\ set/checkpoint\\[1\\].bin")
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn excludes_a_staged_large_file_even_when_a_nested_ignore_negates_the_exclusion() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(project_path.join("data")).unwrap();
        run_git(&project_path, &["init", "-b", "main"]);
        std::fs::write(project_path.join("README.md"), "# test\n").unwrap();
        std::fs::write(project_path.join("data/.gitignore"), "!checkpoint.bin\n").unwrap();
        let large_file = project_path.join("data/checkpoint.bin");
        sparse_file(&large_file, git::INITIAL_SNAPSHOT_MAX_FILE_BYTES);
        run_git(&project_path, &["add", "-A"]);
        let store = Store::open_at(root.join("data-store")).unwrap();

        create_project(
            &store,
            "Staged large file",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        let committed = git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]);
        assert!(committed.contains("README.md"));
        assert!(committed.contains("data/.gitignore"));
        assert!(!committed.contains("checkpoint.bin"));
        assert!(large_file.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn does_not_commit_a_large_file_that_was_force_staged_despite_gitignore() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(&project_path).unwrap();
        run_git(&project_path, &["init", "-b", "main"]);
        std::fs::write(project_path.join(".gitignore"), "checkpoint.bin\n").unwrap();
        let large_file = project_path.join("checkpoint.bin");
        sparse_file(&large_file, git::INITIAL_SNAPSHOT_MAX_FILE_BYTES);
        run_git(&project_path, &["add", ".gitignore"]);
        run_git(&project_path, &["add", "-f", "checkpoint.bin"]);
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Ignored staged file",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            ".gitignore"
        );
        assert!(large_file.exists());
        assert!(git::is_clean(&project_path).unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn preserves_a_symlinked_gitignore_while_excluding_large_files() {
        use std::os::unix::fs::symlink;

        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(&project_path).unwrap();
        let shared_ignore = root.join("shared-ignore");
        std::fs::write(&shared_ignore, "shared rule\n").unwrap();
        symlink(&shared_ignore, project_path.join(".gitignore")).unwrap();
        std::fs::write(project_path.join("README.md"), "# test\n").unwrap();
        let large_file = project_path.join("checkpoint.bin");
        sparse_file(&large_file, git::INITIAL_SNAPSHOT_MAX_FILE_BYTES);
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Symlinked ignore",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert!(std::fs::symlink_metadata(project_path.join(".gitignore"))
            .unwrap()
            .is_symlink());
        assert_eq!(
            git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            ".gitignore\nREADME.md"
        );
        assert!(large_file.exists());
        assert!(git::is_clean(&project_path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&shared_ignore).unwrap(),
            "shared rule\n"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_gitignore_does_not_block_excluding_a_nested_unborn_repository() {
        use std::os::unix::fs::symlink;

        let root = root();
        let project_path = root.join("project");
        let nested = project_path.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        run_git(&nested, &["init", "-b", "main"]);
        sparse_file(
            &nested.join("checkpoint.bin"),
            git::INITIAL_SNAPSHOT_MAX_FILE_BYTES,
        );
        let shared_ignore = root.join("shared-ignore");
        std::fs::write(&shared_ignore, "shared rule\n").unwrap();
        symlink(&shared_ignore, project_path.join(".gitignore")).unwrap();
        std::fs::write(project_path.join("README.md"), "# parent\n").unwrap();
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Symlinked ignore and nested repo",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert!(std::fs::symlink_metadata(project_path.join(".gitignore"))
            .unwrap()
            .is_symlink());
        assert_eq!(
            git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            ".gitignore\nREADME.md"
        );
        assert!(nested.join(".git").exists());
        assert!(nested.join("checkpoint.bin").exists());
        assert!(git::is_clean(&project_path).unwrap());
        assert_eq!(
            std::fs::read_to_string(&shared_ignore).unwrap(),
            "shared rule\n"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn excludes_a_nested_unborn_repository_without_blocking_import() {
        let root = root();
        let project_path = root.join("project");
        let nested = project_path.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        run_git(&nested, &["init", "-b", "main"]);
        std::fs::write(nested.join("draft.md"), "nested work\n").unwrap();
        std::fs::write(project_path.join("README.md"), "# parent\n").unwrap();
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Nested unborn repository",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            ".gitignore\nREADME.md"
        );
        let gitignore = std::fs::read_to_string(project_path.join(".gitignore")).unwrap();
        assert!(gitignore.contains("/nested/"));
        assert!(nested.join(".git").exists());
        assert!(nested.join("draft.md").exists());
        assert!(git::is_clean(&project_path).unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn commits_a_nested_ready_repository_as_a_gitlink() {
        let root = root();
        let project_path = root.join("project");
        let nested = project_path.join("nested");
        initialized(&nested);
        std::fs::write(project_path.join("README.md"), "# parent\n").unwrap();
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Nested ready repository",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert!(
            git_output(&project_path, &["ls-tree", "HEAD", "nested"]).starts_with("160000 commit ")
        );
        assert!(nested.join("README.md").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn excludes_an_invalid_nested_repository() {
        let root = root();
        let project_path = root.join("project");
        let nested = project_path.join("nested");
        std::fs::create_dir_all(nested.join(".git")).unwrap();
        sparse_file(
            &nested.join("checkpoint.bin"),
            git::INITIAL_SNAPSHOT_MAX_FILE_BYTES,
        );
        std::fs::write(project_path.join("README.md"), "# parent\n").unwrap();
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Invalid nested repository",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            ".gitignore\nREADME.md"
        );
        assert!(nested.join(".git").exists());
        assert!(nested.join("checkpoint.bin").exists());
        assert!(git::is_clean(&project_path).unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn blocks_a_one_gigabyte_initial_snapshot_without_mutating_the_folder() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(&project_path).unwrap();
        for index in 0..20 {
            sparse_file(
                &project_path.join(format!("part-{index}.bin")),
                49 * 1024 * 1024,
            );
        }
        sparse_file(&project_path.join("remainder.bin"), 44 * 1024 * 1024);
        let store = Store::open_at(root.join("data")).unwrap();

        let error = create_project(
            &store,
            "Too large",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "This project is too large to import. After excluding files 50 MB or larger, the remaining files exceed OpenResearch's 1 GB limit."
        );
        assert!(!project_path.join(".git").exists());
        assert!(!project_path.join(".gitignore").exists());
        assert!(store.list_local_projects().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn restores_gitignore_when_the_managed_block_crosses_the_total_limit() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(&project_path).unwrap();
        let original_gitignore = b"custom\n";
        std::fs::write(project_path.join(".gitignore"), original_gitignore).unwrap();
        for index in 0..20 {
            sparse_file(
                &project_path.join(format!("part-{index}.bin")),
                49 * 1024 * 1024,
            );
        }
        let base_bytes = 20 * 49 * 1024 * 1024 + original_gitignore.len() as u64;
        sparse_file(
            &project_path.join("remainder.bin"),
            git::INITIAL_SNAPSHOT_MAX_TOTAL_BYTES - base_bytes - 1,
        );
        sparse_file(
            &project_path.join("large.bin"),
            git::INITIAL_SNAPSHOT_MAX_FILE_BYTES,
        );
        let store = Store::open_at(root.join("data")).unwrap();

        let error = create_project(
            &store,
            "Managed ignore overflow",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap_err();

        assert!(error.to_string().contains("too large to import"));
        assert_eq!(
            std::fs::read(project_path.join(".gitignore")).unwrap(),
            original_gitignore
        );
        assert!(!project_path.join(".git").exists());
        assert!(store.list_local_projects().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn leaves_existing_repositories_with_commits_untouched() {
        let root = root();
        let project_path = root.join("project");
        initialized(&project_path);
        let original_head = git_output(&project_path, &["rev-parse", "HEAD"]);
        sparse_file(
            &project_path.join("local-checkpoint.bin"),
            git::INITIAL_SNAPSHOT_MAX_FILE_BYTES,
        );
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Existing",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            git_output(&project_path, &["rev-parse", "HEAD"]),
            original_head
        );
        assert!(!project_path.join(".gitignore").exists());
        assert!(project_path.join("local-checkpoint.bin").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn managed_initial_commit_bypasses_signing_and_hooks() {
        let root = root();
        let project_path = root.join("project");
        std::fs::create_dir_all(&project_path).unwrap();
        run_git(&project_path, &["init", "-b", "main"]);
        run_git(&project_path, &["config", "commit.gpgsign", "true"]);
        run_git(&project_path, &["config", "gpg.program", "false"]);
        std::fs::write(project_path.join("README.md"), "# test\n").unwrap();
        let hook = project_path.join(".git/hooks/post-commit");
        orx_test_support::write_executable(&hook, "#!/bin/sh\nexit 1\n", 0o755).unwrap();
        let store = Store::open_at(root.join("data")).unwrap();

        create_project(
            &store,
            "Managed commit",
            project_path.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            git_output(&project_path, &["rev-list", "--count", "HEAD"]),
            "1"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn accepts_dirty_but_rejects_detached_repositories() {
        let root = root();
        let dirty = root.join("dirty");
        initialized(&dirty);
        std::fs::write(dirty.join("README.md"), "changed\n").unwrap();
        let store = Store::open_at(root.join("data")).unwrap();
        let project = create_project(
            &store,
            "Dirty",
            dirty.to_str().unwrap(),
            CreateProjectOptions::default(),
        )
        .unwrap();
        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(&dirty).unwrap()
        );
        assert!(!git::is_clean(&dirty).unwrap());

        let detached = root.join("detached");
        initialized(&detached);
        run_git(&detached, &["checkout", "--detach"]);
        let error = create_project(
            &store,
            "Detached",
            detached.to_str().unwrap(),
            CreateProjectOptions::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("detached HEAD"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn paper_clone_keeps_source_as_upstream() {
        let root = root();
        let source = root.join("source");
        initialized(&source);
        let store = Store::open_at(root.join("data")).unwrap();
        let destination = root.join("paper");
        let project = create_project(
            &store,
            "Paper",
            destination.to_str().unwrap(),
            CreateProjectOptions {
                create_folder: true,
                clone_url: Some(source.to_string_lossy().into_owned()),
                paper_id: Some("2401.12345".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let remotes = git::remotes(Path::new(&project.repo_path)).unwrap();
        assert_eq!(remotes[0].0, "upstream");
        assert!(!remotes.iter().any(|(name, _)| name == "origin"));
        assert!(project.github_owner.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ordinary_github_origin_remains_opt_in() {
        let root = root();
        let project_path = root.join("project");
        initialized(&project_path);
        run_git(
            &project_path,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:example/research.git",
            ],
        );
        let store = Store::open_at(root.join("data")).unwrap();
        let project = create_project(
            &store,
            "Existing",
            project_path.to_str().unwrap(),
            CreateProjectOptions::default(),
        )
        .unwrap();
        assert!(!project.github_enabled());
        assert_eq!(project.github_owner, "example");
        assert_eq!(project.github_repo, "research");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dedicated_github_remote_is_recognized_but_remains_opt_in() {
        let root = root();
        let project_path = root.join("project");
        initialized(&project_path);
        run_git(
            &project_path,
            &[
                "remote",
                "add",
                "github",
                "git@github.com:example/research.git",
            ],
        );
        let store = Store::open_at(root.join("data")).unwrap();
        let project = create_project(
            &store,
            "Existing",
            project_path.to_str().unwrap(),
            CreateProjectOptions::default(),
        )
        .unwrap();
        assert!(!project.github_enabled());
        assert_eq!(project.github_owner, "example");
        assert_eq!(project.github_repo, "research");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn nested_folder_resolves_to_repository_root() {
        let root = root();
        let project_path = root.join("project");
        initialized(&project_path);
        let nested = project_path.join("src/nested");
        std::fs::create_dir_all(&nested).unwrap();
        let store = Store::open_at(root.join("data")).unwrap();
        let project = create_project(
            &store,
            "Nested",
            nested.to_str().unwrap(),
            CreateProjectOptions::default(),
        )
        .unwrap();
        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(project_path).unwrap()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn nested_folder_in_an_unborn_repository_initializes_the_repository_root() {
        let root = root();
        let project_path = root.join("project");
        let nested = project_path.join("src/nested");
        std::fs::create_dir_all(&nested).unwrap();
        run_git(&project_path, &["init", "-b", "main"]);
        std::fs::write(project_path.join("README.md"), "# test\n").unwrap();
        sparse_file(
            &project_path.join("checkpoint.bin"),
            git::INITIAL_SNAPSHOT_MAX_FILE_BYTES,
        );
        let store = Store::open_at(root.join("data")).unwrap();

        let project = create_project(
            &store,
            "Nested unborn",
            nested.to_str().unwrap(),
            CreateProjectOptions {
                initialize_git: true,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(&project_path).unwrap()
        );
        assert!(project_path.join(".gitignore").exists());
        assert_eq!(
            git_output(&project_path, &["ls-tree", "-r", "--name-only", "HEAD"]),
            ".gitignore\nREADME.md"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_new_chat_without_a_project_reuses_an_unused_scratch_project() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();

        let first = scratch_project(&store).unwrap();
        assert!(first.is_scratch());
        assert_eq!(scratch_project(&store).unwrap().id, first.id);

        let _ = std::fs::remove_dir_all(&first.repo_path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn naming_a_scratch_project_keeps_it_from_the_next_new_chat() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();

        let named = scratch_project(&store).unwrap();
        assert!(named.is_unnamed_scratch());
        store
            .edit_local_project(&named.id, Some("Tokenizer probes"), None, None)
            .unwrap();

        let next = scratch_project(&store).unwrap();
        assert_ne!(next.id, named.id);
        assert!(next.is_unnamed_scratch());
        let kept = store.get_local_project(&named.id).unwrap().unwrap();
        assert!(kept.is_scratch() && !kept.is_unnamed_scratch());

        let _ = std::fs::remove_dir_all(&named.repo_path);
        let _ = std::fs::remove_dir_all(&next.repo_path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn creating_a_project_moves_the_repository_and_leaves_unsaved_work_in_the_chat() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let scratch = scratch_project(&store).unwrap();
        let worktree = root.join("worktree");
        run_git(
            Path::new(&scratch.repo_path),
            &[
                "worktree",
                "add",
                "--detach",
                worktree.to_str().unwrap(),
                "main",
            ],
        );
        std::fs::write(worktree.join("fib.py"), "print(1)\n").unwrap();
        run_git(&worktree, &["add", "fib.py"]);
        run_git(
            &worktree,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@e",
                "commit",
                "-qm",
                "fib",
            ],
        );
        std::fs::write(worktree.join("draft.md"), "unsaved\n").unwrap();
        let artifacts = crate::local::files::files_dir(&scratch);
        std::fs::create_dir_all(&artifacts).unwrap();
        std::fs::write(artifacts.join("report.md"), "# report\n").unwrap();

        let target = root.join("projects").join("fib");
        let project = promote_scratch_project(
            &store,
            &scratch,
            "owner",
            Some(&worktree),
            &ask(
                &store,
                "owner",
                "Fibonacci sandbox",
                target.to_str().unwrap(),
                Some("toolu_create"),
            ),
        )
        .unwrap();

        assert!(!project.is_scratch());
        assert_eq!(project.id, scratch.id);
        assert_eq!(project.name, "Fibonacci sandbox");
        assert_eq!(
            store
                .get_local_project(&project.id)
                .unwrap()
                .unwrap()
                .proposal,
            Some("toolu_create".into())
        );
        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(&target).unwrap()
        );
        assert!(!Path::new(&scratch.repo_path).exists());
        // The folder holds what the chat committed, and nothing orx committed for it.
        assert_eq!(git_output(&target, &["show", "HEAD:fib.py"]), "print(1)");
        assert!(target.join("fib.py").exists());
        assert_eq!(git_output(&target, &["log", "-1", "--format=%s"]), "fib");
        // The chat keeps working in its worktree, its unsaved work intact.
        assert_eq!(
            std::fs::read_to_string(worktree.join("draft.md")).unwrap(),
            "unsaved\n"
        );
        assert_eq!(
            git_output(&worktree, &["rev-parse", "HEAD"]),
            git_output(&target, &["rev-parse", "HEAD"])
        );
        // Artifacts stay where the chat's messages link to them.
        assert_eq!(project.slug, scratch.slug);
        assert!(crate::local::files::files_dir(&project)
            .join("report.md")
            .exists());

        let again = promote_scratch_project(
            &store,
            &project,
            "owner",
            None,
            &ask(&store, "owner", "Other", "/nowhere", None),
        );
        assert!(again
            .err()
            .unwrap()
            .to_string()
            .contains("already a project"));
        let _ = std::fs::remove_dir_all(crate::local::files::files_dir(&project));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn creating_a_project_refuses_a_folder_with_files() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let scratch = scratch_project(&store).unwrap();
        let occupied = root.join("occupied");
        std::fs::create_dir_all(&occupied).unwrap();
        std::fs::write(occupied.join("notes.txt"), "mine").unwrap();

        let error = promote_scratch_project(
            &store,
            &scratch,
            "owner",
            None,
            &ask(&store, "owner", "Mine", occupied.to_str().unwrap(), None),
        )
        .err()
        .unwrap()
        .to_string();

        assert!(error.contains("choose a new folder"), "{error}");
        assert!(Path::new(&scratch.repo_path).exists());
        assert!(store
            .get_local_project(&scratch.id)
            .unwrap()
            .unwrap()
            .is_scratch());
        let _ = std::fs::remove_dir_all(&scratch.repo_path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn creating_a_project_needs_a_full_path() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let scratch = scratch_project(&store).unwrap();

        for path in ["probes", "$HOME/probes", "~probes"] {
            let error = promote_scratch_project(
                &store,
                &scratch,
                "owner",
                None,
                &ask(&store, "owner", "Probes", path, None),
            )
            .err()
            .unwrap()
            .to_string();
            assert!(error.contains("not a full path"), "{path}: {error}");
        }
        assert!(Path::new(&scratch.repo_path).join(".git").is_dir());
        let _ = std::fs::remove_dir_all(&scratch.repo_path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn creating_a_project_that_cannot_be_saved_leaves_the_chat_where_it_was() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let scratch = scratch_project(&store).unwrap();
        let worktree = root.join("worktree");
        run_git(
            Path::new(&scratch.repo_path),
            &[
                "worktree",
                "add",
                "--detach",
                worktree.to_str().unwrap(),
                "main",
            ],
        );
        store.conn_execute_for_tests(
            "CREATE TRIGGER fail_promotion BEFORE UPDATE OF created_at ON local_projects
             BEGIN SELECT RAISE(FAIL, 'disk I/O error'); END",
        );
        let target = root.join("projects").join("fib");

        let error = promote_scratch_project(
            &store,
            &scratch,
            "owner",
            Some(&worktree),
            &ask(
                &store,
                "owner",
                "Fibonacci sandbox",
                target.to_str().unwrap(),
                Some("toolu_create"),
            ),
        )
        .err()
        .unwrap()
        .to_string();

        assert!(error.contains("disk I/O error"), "{error}");
        assert!(Path::new(&scratch.repo_path).join(".git").is_dir());
        assert!(!target.exists());
        let kept = store.get_local_project(&scratch.id).unwrap().unwrap();
        assert_eq!(kept.repo_path, scratch.repo_path);
        assert_eq!(kept.name, scratch.name);
        assert_eq!(kept.created_at, scratch.created_at);
        assert_eq!(kept.proposal, None);
        assert_eq!(
            git_output(&worktree, &["rev-parse", "HEAD"]),
            git_output(Path::new(&scratch.repo_path), &["rev-parse", "HEAD"])
        );
        let _ = std::fs::remove_dir_all(&scratch.repo_path);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A scratch project with a chat worktree, as a crash would find it.
    fn scratch_with_worktree(root: &Path, store: &Store) -> (LocalProject, PathBuf) {
        let scratch = scratch_project(store).unwrap();
        let worktree = root.join("worktree");
        run_git(
            Path::new(&scratch.repo_path),
            &[
                "worktree",
                "add",
                "--detach",
                worktree.to_str().unwrap(),
                "main",
            ],
        );
        (scratch, worktree)
    }

    fn promotion(store: &Store, scratch: &LocalProject, target: &Path) -> MoveInFlight {
        let path = target.to_string_lossy();
        MoveInFlight::Promote {
            requester: "owner".into(),
            request: ask(store, "owner", "Probes", &path, Some("toolu_create")),
            source: PathBuf::from(&scratch.repo_path),
            target: target.to_path_buf(),
            tip: git_output(Path::new(&scratch.repo_path), &["rev-parse", "HEAD"]),
        }
    }

    #[test]
    fn a_start_after_a_crash_finishes_a_promotion_whose_repository_moved() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let (scratch, worktree) = scratch_with_worktree(&root, &store);
        let target = root.join("projects").join("probes");
        begin_move(&store, &scratch.id, &promotion(&store, &scratch, &target)).unwrap();
        // Another try before the start that recovers it would lose what it needs.
        let again = begin_move(&store, &scratch.id, &promotion(&store, &scratch, &target));
        assert!(again.unwrap_err().to_string().contains("didn't finish"));
        store.take_chat_project_move("owner", None).unwrap();
        let source = PathBuf::from(&scratch.repo_path);
        std::fs::write(ownership_mark(&source, &scratch.id), "").unwrap();
        move_repository(&source, &target, &staged_copy(&target, &scratch.id)).unwrap();

        recover_project_moves(&store);

        let project = store.get_local_project(&scratch.id).unwrap().unwrap();
        assert_eq!(project.name, "Probes");
        assert_eq!(project.proposal.as_deref(), Some("toolu_create"));
        assert_eq!(
            Path::new(&project.repo_path),
            crate::paths::canonicalize(&target).unwrap()
        );
        assert_eq!(
            git_output(&worktree, &["rev-parse", "HEAD"]),
            git_output(&target, &["rev-parse", "HEAD"])
        );
        assert!(store.project_moves_in_flight().unwrap().is_empty());
        assert_eq!(store.chat_project_move("owner").unwrap(), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_start_after_a_crash_undoes_a_copy_and_asks_for_the_move_again() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let (scratch, worktree) = scratch_with_worktree(&root, &store);
        let target = root.join("projects").join("probes");
        begin_move(&store, &scratch.id, &promotion(&store, &scratch, &target)).unwrap();
        let source = PathBuf::from(&scratch.repo_path);
        std::fs::write(ownership_mark(&source, &scratch.id), "").unwrap();
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        // Copied across volumes and repaired there, cut short before the store named it.
        crate::local::storage::copy_verified(&source, &target).unwrap();
        run_git(&target, &["worktree", "repair"]);
        crate::local::storage::copy_verified(&source, &staged_copy(&target, &scratch.id)).unwrap();

        recover_project_moves(&store);

        assert!(!target.exists());
        assert!(!staged_copy(&target, &scratch.id).exists());
        assert!(store
            .get_local_project(&scratch.id)
            .unwrap()
            .unwrap()
            .is_scratch());
        assert_eq!(
            git_output(&worktree, &["rev-parse", "HEAD"]),
            git_output(&source, &["rev-parse", "HEAD"])
        );
        let waiting = store.chat_project_move("owner").unwrap().unwrap();
        assert_eq!(
            (waiting.name.as_str(), Path::new(&waiting.path)),
            ("Probes", target.as_path())
        );
        assert_eq!(waiting.proposal.as_deref(), Some("toolu_create"));
        assert!(store.project_moves_in_flight().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&scratch.repo_path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_start_after_a_crash_puts_back_a_chat_moved_into_an_unrecorded_project() {
        // Cut short with the chat's files moved, after they went back but before their
        // link did (a recovery itself cut short), and with only Git's registration made.
        for cut in ["relinked", "put back", "registered"] {
            split_cut_short(cut);
        }
    }

    fn split_cut_short(cut: &str) {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let source = root.join("source");
        initialized(&source);
        let project = create_project(
            &store,
            "Source",
            source.to_str().unwrap(),
            Default::default(),
        )
        .unwrap();
        let session = format!("chat_{}", uuid::Uuid::new_v4());
        let worktree = git::session_worktree_path(&project.id, &session);
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        run_git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                worktree.to_str().unwrap(),
                "main",
            ],
        );
        std::fs::write(worktree.join("draft.md"), "unsaved\n").unwrap();
        let target = root.join("split");
        let id = uuid::Uuid::new_v4().to_string();
        let moved = git::session_worktree_path(&id, &session);
        begin_move(
            &store,
            &id,
            &MoveInFlight::Split {
                requester: session.clone(),
                request: ask(
                    &store,
                    &session,
                    "Probe",
                    &target.to_string_lossy(),
                    Some("toolu_split"),
                ),
                source_repo: source.clone(),
                target: target.clone(),
                worktree: worktree.clone(),
                moved: moved.clone(),
                old_link: Some(std::fs::read_to_string(worktree.join(".git")).unwrap()),
            },
        )
        .unwrap();
        // Seeded and relinked, cut short before the store recorded the project.
        std::fs::create_dir_all(&target).unwrap();
        run_git(&target, &["init", "--quiet", "-b", "main"]);
        std::fs::write(ownership_mark(&target, &id), "").unwrap();
        run_git(
            &source,
            &[
                "push",
                "--quiet",
                target.to_str().unwrap(),
                "main:refs/heads/side",
            ],
        );
        run_git(&target, &["branch", "-m", "side", "main"]);
        let head = git_output(&worktree, &["rev-parse", "HEAD"]);
        if cut == "registered" {
            run_git(
                &target,
                &[
                    "worktree",
                    "add",
                    "--no-checkout",
                    "--detach",
                    moved.to_str().unwrap(),
                    &head,
                ],
            );
        } else {
            std::mem::forget(relink_worktree(&worktree, &moved, &target).unwrap());
        }
        if cut == "put back" {
            std::fs::rename(&moved, &worktree).unwrap();
        }

        recover_project_moves(&store);

        assert!(!moved.exists(), "{cut}");
        assert!(!target.exists(), "{cut}");
        assert_eq!(
            std::fs::read_to_string(worktree.join("draft.md")).unwrap(),
            "unsaved\n"
        );
        assert_eq!(
            git_output(&worktree, &["rev-parse", "HEAD"]),
            git_output(&source, &["rev-parse", "HEAD"])
        );
        assert!(store.get_local_project(&id).unwrap().is_none());
        assert!(store.project_moves_in_flight().unwrap().is_empty(), "{cut}");
        let waiting = store.chat_project_move(&session).unwrap().unwrap();
        assert_eq!(waiting.name, "Probe");
        assert_eq!(waiting.proposal.as_deref(), Some("toolu_split"));
        let _ = std::fs::remove_dir_all(worktree.parent().unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn undoing_a_promotion_leaves_a_folder_another_move_filled() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let first = scratch_project(&store).unwrap();
        store
            .edit_local_project(&first.id, Some("First"), None, None)
            .unwrap();
        let second = scratch_project(&store).unwrap();
        assert_ne!(first.id, second.id);
        // Both checked the same empty folder; the first got there first.
        let target = root.join("projects").join("shared");
        let path = target.to_string_lossy();
        let kept = promote_scratch_project(
            &store,
            &first,
            "first",
            None,
            &ask(&store, "first", "First", &path, None),
        )
        .unwrap();
        let tip = git_output(Path::new(&second.repo_path), &["rev-parse", "HEAD"]);

        undo_promotion(Path::new(&second.repo_path), &target, &second.id, &tip).unwrap();

        assert!(target.join(".git").is_dir());
        assert_eq!(
            Path::new(&kept.repo_path),
            crate::paths::canonicalize(&target).unwrap()
        );
        assert!(Path::new(&second.repo_path).join(".git").is_dir());
        let _ = std::fs::remove_dir_all(&second.repo_path);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn moving_a_chat_to_a_new_project_keeps_its_history_and_its_worktree() {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let source = root.join("source");
        initialized(&source);
        std::fs::write(source.join(".gitignore"), "data/\n").unwrap();
        run_git(&source, &["add", "-A"]);
        run_git(
            &source,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@e",
                "commit",
                "-qm",
                "ignore data",
            ],
        );
        let project = create_project(
            &store,
            "Source",
            source.to_str().unwrap(),
            Default::default(),
        )
        .unwrap();
        let session = format!("chat_{}", uuid::Uuid::new_v4());
        let worktree = git::session_worktree_path(&project.id, &session);
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        run_git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                worktree.to_str().unwrap(),
                "main",
            ],
        );
        std::fs::write(worktree.join("probe.py"), "print(2)\n").unwrap();
        std::fs::create_dir_all(worktree.join("data")).unwrap();
        std::fs::write(worktree.join("data").join("shard.bin"), "bytes").unwrap();

        run_git(&worktree, &["add", "probe.py"]);
        run_git(
            &worktree,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@e",
                "commit",
                "-qm",
                "probe",
            ],
        );
        std::fs::write(worktree.join("README.md"), "# edited\n").unwrap();

        // Staged changes would be lost to the new repository, so they block the move.
        run_git(&worktree, &["add", "README.md"]);
        let staged = split_chat_project(
            &store,
            &project,
            &session,
            &session,
            std::slice::from_ref(&session),
            &ask(
                &store,
                &session,
                "Probe",
                root.join("staged").to_str().unwrap(),
                None,
            ),
        );
        assert!(staged.err().unwrap().to_string().contains("staged changes"));
        assert!(!root.join("staged").exists());
        run_git(&worktree, &["reset", "--quiet"]);

        // A store that can't record the project puts the chat's files back as they were.
        store.conn_execute_for_tests(
            "CREATE TRIGGER fail_split BEFORE INSERT ON local_projects
             BEGIN SELECT RAISE(FAIL, 'disk I/O error'); END",
        );
        let unsaved = split_chat_project(
            &store,
            &project,
            &session,
            &session,
            std::slice::from_ref(&session),
            &ask(
                &store,
                &session,
                "Probe",
                root.join("unsaved").to_str().unwrap(),
                None,
            ),
        );
        assert!(unsaved
            .err()
            .unwrap()
            .to_string()
            .contains("disk I/O error"));
        assert!(!root.join("unsaved").exists());
        assert_eq!(
            std::fs::read_to_string(worktree.join("README.md")).unwrap(),
            "# edited\n"
        );
        assert_eq!(
            git_output(&worktree, &["status", "--porcelain"]),
            "M README.md"
        );
        store.conn_execute_for_tests("DROP TRIGGER fail_split");

        let target = root.join("split");
        let created = split_chat_project(
            &store,
            &project,
            &session,
            &session,
            std::slice::from_ref(&session),
            &ask(
                &store,
                &session,
                "Probe",
                target.to_str().unwrap(),
                Some(""),
            ),
        )
        .unwrap();

        assert_ne!(created.id, project.id);
        assert!(!created.is_scratch());
        assert_eq!(
            store
                .get_local_project(&created.id)
                .unwrap()
                .unwrap()
                .proposal,
            Some(String::new())
        );
        // Git's own copy: a Windows checkout ends lines with CRLF.
        assert_eq!(git_output(&target, &["show", "HEAD:probe.py"]), "print(2)");
        assert_eq!(
            git_output(&target, &["log", "--format=%s"]),
            "probe\nignore data\ninitial"
        );
        // The chat's worktree moves whole: ignored files and unsaved edits stay as they were.
        let moved = git::session_worktree_path(&created.id, &session);
        assert_eq!(
            std::fs::read_to_string(moved.join("data").join("shard.bin")).unwrap(),
            "bytes"
        );
        assert_eq!(
            std::fs::read_to_string(moved.join("README.md")).unwrap(),
            "# edited\n"
        );
        assert_eq!(
            git_output(&moved, &["status", "--porcelain"]),
            "M README.md"
        );
        assert_eq!(
            git_output(&moved, &["rev-parse", "HEAD"]),
            git_output(&target, &["rev-parse", "HEAD"])
        );
        assert!(!worktree.exists());
        // The source project keeps its own history.
        assert_eq!(
            git_output(&source, &["log", "-1", "--format=%s"]),
            "ignore data"
        );
        let _ = std::fs::remove_dir_all(git::worktrees_root(&created.id));
        let _ = std::fs::remove_dir_all(git::worktrees_root(&project.id));
        let _ = std::fs::remove_dir_all(root);
    }

    fn commit(path: &Path, message: &str) {
        run_git(path, &["add", "-A"]);
        run_git(
            path,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@e",
                "commit",
                "-qm",
                message,
            ],
        );
    }

    /// A chat in `project` with a worktree of its own off its baseline.
    fn chat_with_worktree(store: &Store, project: &LocalProject) -> (String, PathBuf) {
        let session = format!("chat_{}", uuid::Uuid::new_v4());
        crate::local::chat::steering_tests::add_chat_session(store, &session);
        store.conn_execute_for_tests(&format!(
            "UPDATE chat_sessions SET project_id = '{}' WHERE id = '{session}'",
            project.id
        ));
        let worktree = git::session_worktree_path(&project.id, &session);
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        run_git(
            Path::new(&project.repo_path),
            &[
                "worktree",
                "add",
                "--detach",
                worktree.to_str().unwrap(),
                &project.baseline_branch,
            ],
        );
        (session, worktree)
    }

    fn ask_to_join(store: &Store, session: &str, target: &LocalProject) -> ChatProjectMove {
        store
            .set_chat_project_move(
                session,
                &target.name,
                &target.repo_path,
                Some("toolu_move"),
                Some(true),
                Some(&target.id),
            )
            .unwrap();
        store.chat_project_move(session).unwrap().unwrap()
    }

    /// A scratch project whose chat `owner` delegated to `delegate`, each with
    /// work of its own, and an existing project beside it.
    struct JoinFixture {
        root: PathBuf,
        store: Store,
        scratch: LocalProject,
        target: LocalProject,
        owner: String,
        delegate: String,
        worktrees: [PathBuf; 2],
    }

    fn join_fixture() -> JoinFixture {
        let root = root();
        let store = Store::open_at(root.join("data")).unwrap();
        let scratch = scratch_project(&store).unwrap();
        let (owner, owner_tree) = chat_with_worktree(&store, &scratch);
        let (delegate, delegate_tree) = chat_with_worktree(&store, &scratch);
        std::fs::write(owner_tree.join("probe.py"), "print(1)\n").unwrap();
        commit(&owner_tree, "probe");
        std::fs::write(owner_tree.join("draft.md"), "unsaved\n").unwrap();
        std::fs::write(delegate_tree.join("sweep.py"), "print(2)\n").unwrap();
        commit(&delegate_tree, "sweep");
        let target_path = root.join("target");
        initialized(&target_path);
        // Artifacts live under the process's data folder, named by slug, so each test names its own.
        let target = create_project(
            &store,
            &format!("Target {}", uuid::Uuid::new_v4()),
            target_path.to_str().unwrap(),
            Default::default(),
        )
        .unwrap();
        let artifacts = files::files_dir(&scratch);
        std::fs::create_dir_all(artifacts.join("figures")).unwrap();
        std::fs::write(artifacts.join("figures").join("loss.svg"), "<svg/>").unwrap();
        std::fs::write(artifacts.join("report.md"), "# chat's report\n").unwrap();
        std::fs::write(artifacts.join("notes.md"), "same\n").unwrap();
        let theirs = files::files_dir(&target);
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("report.md"), "# project's report\n").unwrap();
        std::fs::write(theirs.join("notes.md"), "same\n").unwrap();
        JoinFixture {
            root,
            store,
            scratch,
            target,
            owner,
            delegate,
            worktrees: [owner_tree, delegate_tree],
        }
    }

    impl JoinFixture {
        fn chats(&self) -> Vec<String> {
            vec![self.owner.clone(), self.delegate.clone()]
        }

        fn join(&self) -> Result<Moved> {
            join_project(
                &self.store,
                &self.scratch,
                &self.target,
                &self.owner,
                &self.chats(),
                &self.chats(),
                &ask_to_join(&self.store, &self.owner, &self.target),
            )
        }

        fn moved(&self, session: &str) -> PathBuf {
            git::session_worktree_path(&self.target.id, session)
        }

        fn project_of(&self, session: &str) -> String {
            self.store
                .get_chat_session(session)
                .unwrap()
                .unwrap()
                .project_id
        }

        fn cleanup(self) {
            let _ = std::fs::remove_dir_all(git::worktrees_root(&self.target.id));
            let _ = std::fs::remove_dir_all(git::worktrees_root(&self.scratch.id));
            let _ = std::fs::remove_dir_all(&self.scratch.repo_path);
            let _ = std::fs::remove_dir_all(files::files_dir(&self.scratch));
            let _ = std::fs::remove_dir_all(files::files_dir(&self.target));
            let _ = std::fs::remove_dir_all(self.root);
        }
    }

    #[test]
    fn joining_a_project_carries_each_worktree_and_the_artifacts() {
        let fixture = join_fixture();
        let heads = fixture
            .worktrees
            .clone()
            .map(|tree| git_output(&tree, &["rev-parse", "HEAD"]));

        let joined = fixture.join().unwrap();

        assert_eq!(joined.project.id, fixture.target.id);
        for (session, head) in [&fixture.owner, &fixture.delegate].into_iter().zip(&heads) {
            let moved = fixture.moved(session);
            assert_eq!(fixture.project_of(session), fixture.target.id);
            assert_eq!(&git_output(&moved, &["rev-parse", "HEAD"]), head);
            assert_eq!(
                git_output(&moved, &["rev-parse", "--git-common-dir"]),
                git_output(
                    Path::new(&fixture.target.repo_path),
                    &["rev-parse", "--path-format=absolute", "--git-common-dir"]
                )
            );
        }
        let owner = fixture.moved(&fixture.owner);
        assert_eq!(
            std::fs::read_to_string(owner.join("probe.py")).unwrap(),
            "print(1)\n"
        );
        assert_eq!(
            git_output(&owner, &["status", "--porcelain"]),
            "?? draft.md"
        );
        assert!(fixture.moved(&fixture.delegate).join("sweep.py").is_file());
        assert!(fixture.worktrees.iter().all(|tree| !tree.exists()));

        let artifacts = files::files_dir(&fixture.target);
        assert_eq!(
            std::fs::read_to_string(artifacts.join("report.md")).unwrap(),
            "# project's report\n"
        );
        assert_eq!(
            std::fs::read_to_string(artifacts.join("report (2).md")).unwrap(),
            "# chat's report\n"
        );
        assert!(artifacts.join("figures").join("loss.svg").is_file());
        assert!(!artifacts.join("notes (2).md").exists());
        assert_eq!(
            joined.renamed,
            vec![(PathBuf::from("report.md"), PathBuf::from("report (2).md"))]
        );

        // Nothing is left in the chats' old place, so it goes.
        assert!(fixture
            .store
            .get_local_project(&fixture.scratch.id)
            .unwrap()
            .is_none());
        assert!(!Path::new(&fixture.scratch.repo_path).exists());
        assert!(!files::files_dir(&fixture.scratch).exists());
        assert!(fixture.store.project_moves_in_flight().unwrap().is_empty());
        assert!(fixture
            .store
            .chat_project_move(&fixture.owner)
            .unwrap()
            .is_none());
        fixture.cleanup();
    }

    #[test]
    fn a_join_that_cannot_finish_leaves_every_chat_where_it_was() {
        let fixture = join_fixture();
        let owner = &fixture.worktrees[0];

        // The target can't hold staged changes nobody committed, so they block the move.
        run_git(owner, &["add", "draft.md"]);
        let staged = fixture.join().err().unwrap().to_string();
        assert!(staged.contains("staged changes"), "{staged}");
        assert!(staged.contains(&owner.display().to_string()), "{staged}");
        run_git(owner, &["reset", "--quiet"]);

        fixture.store.conn_execute_for_tests(
            "CREATE TRIGGER fail_join BEFORE UPDATE ON chat_sessions
             BEGIN SELECT RAISE(FAIL, 'disk I/O error'); END",
        );
        let failed = fixture.join().err().unwrap().to_string();
        assert!(failed.contains("disk I/O error"), "{failed}");

        for (session, tree) in [&fixture.owner, &fixture.delegate]
            .into_iter()
            .zip(&fixture.worktrees)
        {
            assert_eq!(fixture.project_of(session), fixture.scratch.id);
            assert!(!fixture.moved(session).exists());
            assert_eq!(
                git_output(
                    tree,
                    &["rev-parse", "--path-format=absolute", "--git-common-dir"]
                ),
                git_output(
                    Path::new(&fixture.scratch.repo_path),
                    &["rev-parse", "--path-format=absolute", "--git-common-dir"]
                )
            );
        }
        assert_eq!(
            std::fs::read_to_string(owner.join("draft.md")).unwrap(),
            "unsaved\n"
        );
        assert_eq!(
            git_output(
                Path::new(&fixture.target.repo_path),
                &["worktree", "list", "--porcelain"]
            )
            .matches("worktree ")
            .count(),
            1
        );
        let artifacts = files::files_dir(&fixture.target);
        assert!(!artifacts.join("report (2).md").exists());
        assert!(!artifacts.join("figures").exists());
        assert!(fixture
            .store
            .get_local_project(&fixture.scratch.id)
            .unwrap()
            .is_some());
        assert!(fixture.store.project_moves_in_flight().unwrap().is_empty());
        fixture.cleanup();
    }

    #[test]
    fn a_start_after_a_crash_puts_back_a_join_the_store_never_recorded() {
        let fixture = join_fixture();
        let worktrees = fixture
            .chats()
            .iter()
            .zip(&fixture.worktrees)
            .map(|(session, tree)| CarriedWorktree {
                worktree: tree.clone(),
                moved: fixture.moved(session),
                old_link: std::fs::read_to_string(tree.join(".git")).unwrap(),
            })
            .collect::<Vec<_>>();
        begin_move(
            &fixture.store,
            &fixture.scratch.id,
            &MoveInFlight::Join {
                requester: fixture.owner.clone(),
                request: ask_to_join(&fixture.store, &fixture.owner, &fixture.target),
                target_project: fixture.target.id.clone(),
                source_repo: PathBuf::from(&fixture.scratch.repo_path),
                target_repo: PathBuf::from(&fixture.target.repo_path),
                worktrees: worktrees.clone(),
            },
        )
        .unwrap();
        // The first worktree relinked, cut short before the second.
        let carried = &worktrees[0];
        run_git(
            Path::new(&fixture.target.repo_path),
            &[
                "fetch",
                "--quiet",
                carried.worktree.to_str().unwrap(),
                "HEAD",
            ],
        );
        std::mem::forget(
            relink_worktree(
                &carried.worktree,
                &carried.moved,
                Path::new(&fixture.target.repo_path),
            )
            .unwrap(),
        );

        recover_project_moves(&fixture.store);

        assert!(fixture.worktrees[0].join("probe.py").is_file());
        assert!(fixture.worktrees[1].join("sweep.py").is_file());
        assert!(!carried.moved.exists());
        assert_eq!(
            std::fs::read_to_string(fixture.worktrees[0].join("draft.md")).unwrap(),
            "unsaved\n"
        );
        assert_eq!(
            git_output(&fixture.worktrees[0], &["status", "--porcelain"]),
            "?? draft.md"
        );
        assert_eq!(fixture.project_of(&fixture.owner), fixture.scratch.id);
        assert!(fixture.store.project_moves_in_flight().unwrap().is_empty());
        let waiting = fixture
            .store
            .chat_project_move(&fixture.owner)
            .unwrap()
            .unwrap();
        assert_eq!(waiting.target.as_deref(), Some(fixture.target.id.as_str()));
        assert_eq!(waiting.proposal.as_deref(), Some("toolu_move"));
        fixture.cleanup();
    }

    #[test]
    fn a_start_after_a_crash_finishes_a_join_the_store_recorded() {
        let fixture = join_fixture();
        let worktrees = fixture
            .chats()
            .iter()
            .zip(&fixture.worktrees)
            .map(|(session, tree)| CarriedWorktree {
                worktree: tree.clone(),
                moved: fixture.moved(session),
                old_link: std::fs::read_to_string(tree.join(".git")).unwrap(),
            })
            .collect::<Vec<_>>();
        begin_move(
            &fixture.store,
            &fixture.scratch.id,
            &MoveInFlight::Join {
                requester: fixture.owner.clone(),
                request: ask_to_join(&fixture.store, &fixture.owner, &fixture.target),
                target_project: fixture.target.id.clone(),
                source_repo: PathBuf::from(&fixture.scratch.repo_path),
                target_repo: PathBuf::from(&fixture.target.repo_path),
                worktrees: worktrees.clone(),
            },
        )
        .unwrap();
        // Everything carried and recorded, cut short before the old project was cleared.
        carry_into(
            &fixture.store,
            &fixture.scratch,
            &fixture.target,
            &worktrees,
            &fixture.chats(),
        )
        .unwrap();

        recover_project_moves(&fixture.store);

        assert_eq!(fixture.project_of(&fixture.owner), fixture.target.id);
        assert!(fixture.moved(&fixture.owner).join("draft.md").is_file());
        assert!(fixture
            .store
            .get_local_project(&fixture.scratch.id)
            .unwrap()
            .is_none());
        assert!(fixture.store.project_moves_in_flight().unwrap().is_empty());
        assert!(fixture
            .store
            .chat_project_move(&fixture.owner)
            .unwrap()
            .is_none());
        fixture.cleanup();
    }

    #[test]
    fn a_scratch_project_keeps_its_experiments_after_its_chats_join_another() {
        let fixture = join_fixture();
        fixture.store.conn_execute_for_tests(&format!(
            "INSERT INTO local_experiments (id, project_id, slug, branch_name, run_command, created_at, updated_at)
             VALUES ('exp', '{}', 'exp', 'exp', 'python train.py', 1, 1)",
            fixture.scratch.id
        ));

        fixture.join().unwrap();

        assert!(fixture
            .store
            .get_local_project(&fixture.scratch.id)
            .unwrap()
            .is_some());
        assert!(Path::new(&fixture.scratch.repo_path).join(".git").exists());
        // Its experiments are no fresh start for the next chat without a project.
        let next = scratch_project(&fixture.store).unwrap();
        assert_ne!(next.id, fixture.scratch.id);
        let _ = std::fs::remove_dir_all(&next.repo_path);
        fixture.cleanup();
    }

    #[test]
    fn a_scratch_project_keeps_a_branch_no_moved_chat_took_along() {
        let fixture = join_fixture();
        // An agent branched off and moved on; the branch's commit is on no carried worktree.
        let owner = &fixture.worktrees[0];
        run_git(owner, &["checkout", "--quiet", "-b", "idea"]);
        std::fs::write(owner.join("idea.py"), "print(3)\n").unwrap();
        commit(owner, "idea");
        run_git(owner, &["checkout", "--quiet", "--detach", "HEAD~1"]);

        fixture.join().unwrap();

        assert_eq!(fixture.project_of(&fixture.owner), fixture.target.id);
        assert!(fixture
            .store
            .get_local_project(&fixture.scratch.id)
            .unwrap()
            .is_some());
        assert_eq!(
            git_output(
                Path::new(&fixture.scratch.repo_path),
                &["log", "-1", "--format=%s", "idea"]
            ),
            "idea"
        );
        // What it kept is no fresh start for the next chat without a project.
        let next = scratch_project(&fixture.store).unwrap();
        assert_ne!(next.id, fixture.scratch.id);
        let _ = std::fs::remove_dir_all(&next.repo_path);
        fixture.cleanup();
    }

    #[test]
    fn copying_artifacts_again_adds_nothing_a_first_attempt_left() {
        let root = root();
        let (from, to) = (root.join("from"), root.join("to"));
        std::fs::create_dir_all(from.join("figures")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("report.md"), "ours\n").unwrap();
        std::fs::write(from.join("figures").join("loss.svg"), "<svg/>").unwrap();
        std::fs::write(to.join("report.md"), "theirs\n").unwrap();
        let copy = || {
            let (mut created, mut renamed) = (Vec::new(), Vec::new());
            copy_artifacts(&from, &to, &mut created, &mut renamed).unwrap();
            (created.len(), renamed)
        };

        let (created, renamed) = copy();
        let (again, renamed_again) = copy();

        assert!(created > 0);
        assert!(to.join("figures").join("loss.svg").is_file());
        assert_eq!(
            std::fs::read_to_string(to.join("report (2).md")).unwrap(),
            "ours\n"
        );
        assert_eq!(again, 0);
        assert_eq!(renamed, renamed_again);
        assert_eq!(
            renamed,
            vec![(PathBuf::from("report.md"), PathBuf::from("report (2).md"))]
        );
        assert!(!to.join("report (3).md").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_scratch_project_keeps_a_commit_on_its_baseline_no_moved_chat_took_along() {
        let fixture = join_fixture();
        let repo = Path::new(&fixture.scratch.repo_path);
        std::fs::write(repo.join("setup.py"), "print(4)\n").unwrap();
        commit(repo, "setup");

        fixture.join().unwrap();

        assert_eq!(fixture.project_of(&fixture.owner), fixture.target.id);
        assert!(fixture
            .store
            .get_local_project(&fixture.scratch.id)
            .unwrap()
            .is_some());
        assert_eq!(git_output(repo, &["log", "-1", "--format=%s"]), "setup");
        let next = scratch_project(&fixture.store).unwrap();
        assert_ne!(next.id, fixture.scratch.id);
        let _ = std::fs::remove_dir_all(&next.repo_path);
        fixture.cleanup();
    }

    /// Copies `from` into `to`, returning how many paths it wrote and what it renamed.
    fn copy_into(from: &Path, to: &Path) -> (usize, Vec<(PathBuf, PathBuf)>) {
        let (mut created, mut renamed) = (Vec::new(), Vec::new());
        copy_artifacts(from, to, &mut created, &mut renamed).unwrap();
        (created.len(), renamed)
    }

    #[test]
    fn a_file_named_like_a_copied_folder_sends_the_folder_beside_it() {
        let root = root();
        let (from, to) = (root.join("from"), root.join("to"));
        std::fs::create_dir_all(from.join("reports")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("reports").join("result.md"), "ours\n").unwrap();
        std::fs::write(to.join("reports"), "theirs\n").unwrap();

        let (_, renamed) = copy_into(&from, &to);
        let (again, renamed_again) = copy_into(&from, &to);

        assert_eq!(
            std::fs::read_to_string(to.join("reports")).unwrap(),
            "theirs\n"
        );
        assert_eq!(
            std::fs::read_to_string(to.join("reports (2)").join("result.md")).unwrap(),
            "ours\n"
        );
        assert_eq!(
            renamed,
            vec![(PathBuf::from("reports"), PathBuf::from("reports (2)"))]
        );
        assert_eq!((again, renamed_again), (0, renamed));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn copied_links_follow_renamed_artifacts_and_no_copy_leaves_through_one() {
        use std::os::unix::fs::symlink;
        let root = root();
        let (from, to, outside) = (root.join("from"), root.join("to"), root.join("outside"));
        for dir in [from.join("plots"), to.clone(), outside.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(from.join("loss.svg"), "ours").unwrap();
        std::fs::write(to.join("loss.svg"), "theirs").unwrap();
        symlink("loss.svg", from.join("latest.svg")).unwrap();
        symlink("../loss.svg", from.join("plots").join("best.svg")).unwrap();
        symlink(from.join("loss.svg"), from.join("pinned.svg")).unwrap();
        std::fs::write(from.join("plots").join("new.txt"), "ours").unwrap();
        // The project's own `plots` leads out of its artifacts.
        symlink(&outside, to.join("plots")).unwrap();

        let (_, renamed) = copy_into(&from, &to);
        let (again, _) = copy_into(&from, &to);

        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert!(renamed.contains(&(PathBuf::from("plots"), PathBuf::from("plots (2)"))));
        assert_eq!(
            std::fs::read_link(to.join("latest.svg")).unwrap(),
            PathBuf::from("loss (2).svg")
        );
        for link in [
            to.join("latest.svg"),
            to.join("plots (2)").join("best.svg"),
            to.join("pinned.svg"),
        ] {
            assert_eq!(
                std::fs::read_to_string(&link).unwrap(),
                "ours",
                "{}",
                link.display()
            );
        }
        assert_eq!(
            std::fs::read_to_string(to.join("loss.svg")).unwrap(),
            "theirs"
        );
        assert_eq!(again, 0);
        // Hidden partial copies never outlive the copy.
        assert!(std::fs::read_dir(&to).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with('.')));
        let _ = std::fs::remove_dir_all(root);
    }
}
