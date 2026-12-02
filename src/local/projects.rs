//! Local project creation — clone the repo and insert the project row. Used by
//! the `orx up` HTTP API (`POST /api/projects`).
//!
//! The project starts with an empty experiment tree. The first experiment
//! created without a parent via `orx create-experiment` becomes the baseline
//! root — the control every variant is measured against.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::store::{now_ms, ChatProjectMove, Store};

use super::model::LocalProject;
use super::{git, slugify};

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
/// project no chat uses yet is reused, so opening the draft again leaves no new folder.
pub fn scratch_project(store: &Store) -> Result<LocalProject> {
    for project in store.list_local_projects()? {
        if project.is_unnamed_scratch()
            && store.list_chat_sessions_by_project(&project.id)?.is_empty()
        {
            return Ok(project);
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
            git::init_repository_on_branch(&staged, "main")?;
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
            if moved.exists() {
                if !worktree.exists() {
                    std::fs::rename(&moved, &worktree)?;
                } else if only_git_link(&moved)? {
                    // The registration made before the chat's files moved into it.
                    std::fs::remove_dir_all(&moved)?;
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
    )?;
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
