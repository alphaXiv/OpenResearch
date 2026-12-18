use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use store::Store;
use system::error::{anyhow, Context, Result};
use system::paths::{copy_verified, sync_directory};

use projects::git::Repo;

pub async fn prepare() -> Result<()> {
    tokio::task::spawn_blocking(|| {
        let source = normalize(&system::paths::cache_root())?;
        let target = normalize(&system::paths::data_dir())?;
        if source == target {
            return Ok(());
        }
        let mappings = mappings(&source, &target);
        let mut lock = system::lock::open_lifecycle_lock()?;
        let needed = {
            let _guard = lock.read()?;
            mappings.iter().any(|(from, _)| from.exists())
                || !scan(&target, &mappings, &cloud_only)?.is_empty()
        };
        if !needed {
            return Ok(());
        }
        let _guard = lock.try_write().map_err(|_| {
            anyhow!("Repository storage needs to move. Close other OpenResearch processes and retry; no live files were moved.")
        })?;
        let _owner = store::claim_owner();
        migrate(&source, &target, false)
    })
    .await
    .map_err(|error| anyhow!("Repository migration failed: {error}"))?
}

fn mappings(source: &Path, target: &Path) -> [(PathBuf, PathBuf); 2] {
    ["repos", "worktrees"].map(|name| (source.join(name), target.join(name)))
}

fn normalize(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut ancestor = absolute.as_path();
    let mut missing = Vec::new();
    while !ancestor.exists() {
        missing.push(
            ancestor
                .file_name()
                .ok_or_else(|| anyhow!("Invalid storage path"))?,
        );
        ancestor = ancestor
            .parent()
            .ok_or_else(|| anyhow!("Invalid storage path"))?;
    }
    let mut result = system::paths::canonicalize(ancestor)?;
    for name in missing.into_iter().rev() {
        result.push(name);
    }
    Ok(result)
}

fn mapped(path: &Path, mappings: &[(PathBuf, PathBuf)]) -> PathBuf {
    if mappings.iter().any(|(_, target)| path.starts_with(target)) {
        return path.to_path_buf();
    }
    let normalized = normalize(path).unwrap_or_else(|_| path.to_path_buf());
    mappings
        .iter()
        .find_map(|(from, to)| {
            let from_normalized = normalize(from).unwrap_or_else(|_| from.clone());
            path.strip_prefix(from)
                .or_else(|_| normalized.strip_prefix(&from_normalized))
                .ok()
                .map(|suffix| to.join(suffix))
        })
        .filter(|target| target.exists())
        .unwrap_or_else(|| path.to_path_buf())
}

fn migrate(source: &Path, target: &Path, copy: bool) -> Result<()> {
    if target.is_dir() {
        for entry in std::fs::read_dir(target)? {
            let entry = entry?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".orx-copy-")
            {
                return Err(anyhow!("An interrupted repository copy exists at {}. Files have been preserved; resolve it before retrying.", entry.path().display()));
            }
        }
    }
    let mappings = mappings(source, target);
    for (from, to) in &mappings {
        if !from.exists() {
            continue;
        }
        if from.starts_with(to) || to.starts_with(from) {
            return Err(anyhow!(
                "Repository storage paths overlap: {} and {}",
                from.display(),
                to.display()
            ));
        }
        if !std::fs::symlink_metadata(from)?.is_dir() {
            return Err(anyhow!(
                "Repository storage is not a directory: {}",
                from.display()
            ));
        }
        if to.is_symlink() || to.try_exists()? {
            return Err(anyhow!("Both {} and {} exist. Both have been preserved; resolve the conflict before retrying.", from.display(), to.display()));
        }
    }
    let mut copied = Vec::new();
    for (from, to) in &mappings {
        if !from.exists() {
            continue;
        }
        std::fs::create_dir_all(target)?;
        if !copy {
            match std::fs::rename(from, to) {
                Ok(()) => {
                    sync_directory(target)?;
                    sync_directory(source)?;
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
                Err(error) => return Err(error.into()),
            }
        }
        let temporary = target.join(format!(".orx-copy-{}", uuid::Uuid::new_v4()));
        copy_verified(from, &temporary)?;
        std::fs::rename(&temporary, to)?;
        sync_directory(target)?;
        copied.push(from);
    }
    repair_paths(target, &mappings)?;
    for source in copied {
        std::fs::remove_dir_all(source)?;
    }
    Ok(())
}

#[derive(Default)]
struct References {
    projects: Vec<(String, String)>,
    worktrees: BTreeSet<(PathBuf, PathBuf, PathBuf)>,
    remotes: Vec<(PathBuf, String, String)>,
    opencode: Vec<agents::native_chats::SessionRelocation>,
}

impl References {
    fn is_empty(&self) -> bool {
        self.projects.is_empty()
            && self.worktrees.is_empty()
            && self.remotes.is_empty()
            && self.opencode.is_empty()
    }
}

fn repositories(root: &Path, found: &mut BTreeSet<PathBuf>) -> Result<()> {
    if !root.exists() {
        return Ok(());
    }
    if root.join(".git").exists() {
        found.insert(root.to_path_buf());
        return Ok(());
    }
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            repositories(&entry.path(), found)?;
        }
    }
    Ok(())
}

/// Reading a dataless File Provider file (iCloud, Dropbox) blocks until it downloads.
#[cfg(target_os = "macos")]
fn cloud_only(path: &Path) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.st_flags() & SF_DATALESS != 0)
}

#[cfg(not(target_os = "macos"))]
fn cloud_only(_: &Path) -> bool {
    false
}

fn config_may_need_repair(repo: &Path, mappings: &[(PathBuf, PathBuf)]) -> std::io::Result<bool> {
    let config = match std::fs::read_to_string(repo.join(".git/config")) {
        Ok(config) => config,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => return Ok(true),
        Err(error) => return Err(error),
    };
    if config.contains('\\') || config.to_ascii_lowercase().contains("[include") {
        return Ok(true);
    }
    Ok(config
        .lines()
        .filter_map(|line| line.split_once('='))
        .any(|(_, value)| {
            let value = value.trim().trim_matches('"');
            value.contains(['#', ';', '"'])
                || mapped(Path::new(value), mappings) != Path::new(value)
        }))
}

fn references(data: &Path, mappings: &[(PathBuf, PathBuf)]) -> Result<References> {
    scan(data, mappings, &|_| false)
}

fn scan(
    data: &Path,
    mappings: &[(PathBuf, PathBuf)],
    skip: &dyn Fn(&Path) -> bool,
) -> Result<References> {
    let mut result = References::default();
    let native = agents::native_chats::session_database(data);
    let mut repos = BTreeSet::new();
    repositories(&data.join("repos"), &mut repos)?;
    repositories(&data.join("worktrees"), &mut repos)?;
    let database = [store::STORE_FILE, store::LEGACY_STORE_FILE]
        .map(|name| data.join(name))
        .into_iter()
        .find(|path| path.exists());
    if let Some(database) = database {
        let connection = rusqlite::Connection::open_with_flags(
            &database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .with_context(|| {
            format!(
                "Could not open {} to find project folders",
                database.display()
            )
        })?;
        let mut projects = connection
            .prepare("SELECT repo_path FROM local_projects")
            .map_err(|error| {
                crate::store_import::not_a_database(&database, &error.to_string()).unwrap_or_else(
                    || {
                        anyhow!(error).context(format!(
                            "Could not read project folders from {}",
                            database.display()
                        ))
                    },
                )
            })?;
        for path in projects.query_map([], |row| row.get::<_, String>(0))? {
            let path = path?;
            let old = PathBuf::from(&path);
            let new = mapped(&old, mappings);
            if new != old {
                result
                    .projects
                    .push((path, new.to_string_lossy().into_owned()));
            }
            repos.insert(new);
        }
        let legacy = agents::native_chats::legacy_session_database();
        if legacy != native {
            let changes =
                agents::native_chats::plan_relocation(&legacy, |path| mapped(path, mappings));
            if !matches!(changes, Ok(None)) {
                let mut sessions = connection.prepare(
                    "SELECT native_session_id FROM chat_sessions WHERE harness = ?1 AND native_session_id IS NOT NULL",
                )?;
                for id in sessions.query_map([agents::native_chats::RELOCATED_HARNESS], |row| {
                    row.get::<_, String>(0)
                })? {
                    let id = id?;
                    if !agents::native_chats::has_session(&native, &id)?
                        && agents::native_chats::has_session(&legacy, &id).unwrap_or(false)
                    {
                        if let Some(changes) = changes? {
                            result.opencode.push(changes);
                        }
                        break;
                    }
                }
            }
        }
    }
    if let Some(changes) =
        agents::native_chats::plan_relocation(&native, |path| mapped(path, mappings))?
    {
        result.opencode.push(changes);
    }
    let mut discovered = Vec::new();
    let external = |repo: &Path| {
        !mappings
            .iter()
            .any(|(from, to)| repo.starts_with(from) || repo.starts_with(to))
    };
    for repo in &repos {
        if external(repo) && skip(&repo.join(".git/config")) {
            continue;
        }
        let needs_repair = if repo.join(".git").is_dir() {
            match config_may_need_repair(repo, mappings) {
                Ok(needed) => needed,
                Err(error)
                    if error.kind() == std::io::ErrorKind::PermissionDenied && external(repo) =>
                {
                    eprintln!(
                        "Skipping inaccessible repository {}: {error}",
                        repo.display()
                    );
                    continue;
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            false
        };
        if needs_repair {
            for remote in system::git::run(Some(repo), &["remote"])
                .unwrap_or_default()
                .lines()
            {
                let Ok(url) = system::git::run(Some(repo), &["remote", "get-url", remote]) else {
                    continue;
                };
                let target = mapped(Path::new(&url), mappings);
                if target != Path::new(&url) {
                    result.remotes.push((
                        repo.clone(),
                        remote.to_string(),
                        target.to_string_lossy().into_owned(),
                    ));
                }
            }
        }
        let registrations = repo.join(".git/worktrees");
        if registrations.is_dir() {
            for entry in std::fs::read_dir(registrations)? {
                let entry = entry?;
                let backlink = entry.path().join("gitdir");
                if backlink.is_file() && !(external(repo) && skip(&backlink)) {
                    let old = std::fs::read_to_string(backlink)?;
                    let path = mapped(Path::new(old.trim()), mappings);
                    if let Some(worktree) = path.parent().filter(|_| path.is_file()) {
                        discovered.push(worktree.to_path_buf());
                    }
                }
            }
        }
    }
    repos.extend(discovered);
    for repo in repos {
        let gitfile = repo.join(".git");
        if !gitfile.is_file() || (external(&repo) && skip(&gitfile)) {
            continue;
        }
        let Ok(contents) = std::fs::read_to_string(&gitfile) else {
            continue;
        };
        let Some(old) = contents.trim().strip_prefix("gitdir: ") else {
            continue;
        };
        let old = repo.join(old);
        let admin = mapped(&old, mappings);
        let backlink = admin.join("gitdir");
        if external(&admin) && skip(&backlink) {
            continue;
        }
        let actual = match std::fs::read_to_string(&backlink) {
            Ok(actual) => admin.join(actual.trim()),
            Err(_) if admin == old => continue,
            Err(error) => {
                return Err(anyhow!(
                    "Cannot repair {}: {error}; worktree files preserved",
                    gitfile.display()
                ))
            }
        };
        if admin != old || mapped(&actual, mappings) != actual {
            let common = admin
                .parent()
                .filter(|p| p.file_name().is_some_and(|n| n == "worktrees"))
                .and_then(Path::parent)
                .filter(|p| p.file_name().is_some_and(|n| n == ".git"))
                .ok_or_else(|| {
                    anyhow!(
                        "Unsupported Git link at {}; files preserved",
                        gitfile.display()
                    )
                })?;
            let main = common
                .parent()
                .ok_or_else(|| anyhow!("Git directory has no parent"))?;
            result.worktrees.insert((main.to_path_buf(), repo, admin));
        }
    }
    Ok(result)
}

pub(crate) fn repair_paths(data: &Path, mappings: &[(PathBuf, PathBuf)]) -> Result<()> {
    let refs = references(data, mappings)?;
    for (repo, worktree, admin) in &refs.worktrees {
        system::paths::atomic_write_with_mode(
            &worktree.join(".git"),
            format!("gitdir: {}\n", admin.display()).as_bytes(),
            None,
        )?;
        system::git::run(
            Some(repo),
            &["worktree", "repair", &worktree.to_string_lossy()],
        )?;
        if Repo::open(worktree).common_git_dir()? != Repo::open(repo).common_git_dir()? {
            return Err(anyhow!(
                "Worktree {} points to the wrong repository",
                worktree.display()
            ));
        }
    }
    if !refs.projects.is_empty() {
        crate::store_import::prepare(data)?;
        projects::relocate_paths(&Store::open_at(data.to_path_buf())?, &refs.projects)?;
    }
    for changes in refs.opencode {
        changes.apply()?;
    }
    for (repo, remote, target) in refs.remotes {
        system::git::run(Some(&repo), &["remote", "set-url", &remote, &target])?;
    }
    if mappings.iter().any(|(_, target)| target.as_path() == data) {
        runs::logs::repair_kept_log_paths(data)?;
    }
    if !references(data, mappings)?.is_empty() {
        return Err(anyhow!(
            "Repository paths could not be fully updated; files have been preserved."
        ));
    }
    Ok(())
}
