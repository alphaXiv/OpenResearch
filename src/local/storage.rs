use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{anyhow, Result};
use crate::store::Store;

use super::git;

pub async fn prepare() -> Result<()> {
    tokio::task::spawn_blocking(|| {
        let source = normalize(&git::cache_root())?;
        let target = normalize(&crate::store::data_dir())?;
        if source == target {
            return Ok(());
        }
        let mappings = mappings(&source, &target);
        let mut lock = crate::store::open_lifecycle_lock()?;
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
        let _owner = crate::store::claim_owner();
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
    let mut result = crate::paths::canonicalize(ancestor)?;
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

pub(super) fn copy_verified(source: &Path, target: &Path) -> Result<()> {
    std::fs::create_dir(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_verified(&from, &to)?;
        } else if kind.is_symlink() {
            super::native_store::copy_symlink(&from, &to)?;
            if std::fs::read_link(&from)? != std::fs::read_link(&to)? {
                return Err(anyhow!(
                    "Symlink copy verification failed: {}",
                    from.display()
                ));
            }
        } else if kind.is_file() {
            let file = std::fs::File::create_new(&to)?;
            // Keep a writable handle for Windows after copy applies read-only source permissions.
            std::fs::copy(&from, &to)?;
            verify_file(&from, &to)?;
            file.sync_all()?;
        } else {
            return Err(anyhow!("Cannot migrate special file: {}", from.display()));
        }
    }
    std::fs::set_permissions(target, std::fs::metadata(source)?.permissions())?;
    sync_directory(target)?;
    Ok(())
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn verify_file(source: &Path, target: &Path) -> Result<()> {
    if hash(source)? != hash(target)? {
        return Err(anyhow!("Copy verification failed: {}", source.display()));
    }
    Ok(())
}

fn hash(path: &Path) -> Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(digest.finalize().to_vec());
        }
        digest.update(&buffer[..count]);
    }
}

#[derive(Default)]
struct References {
    projects: Vec<(String, String)>,
    worktrees: BTreeSet<(PathBuf, PathBuf, PathBuf)>,
    remotes: Vec<(PathBuf, String, String)>,
    opencode: Vec<super::native_store::OpenCodeRelocation>,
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
    let native = data.join("agents/opencode/opencode.db");
    let mut repos = BTreeSet::new();
    repositories(&data.join("repos"), &mut repos)?;
    repositories(&data.join("worktrees"), &mut repos)?;
    let database = [crate::store::STORE_FILE, crate::store::LEGACY_STORE_FILE]
        .map(|name| data.join(name))
        .into_iter()
        .find(|path| path.exists());
    if let Some(database) = database {
        let connection = rusqlite::Connection::open_with_flags(
            &database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|error| {
            anyhow!(
                "Could not open {} to find project folders: {error}",
                database.display()
            )
        })?;
        let unread = |what: &str, error: rusqlite::Error| {
            crate::store::not_a_database(&database, &error.to_string()).unwrap_or_else(|| {
                anyhow!("Could not read {what} from {}: {error}", database.display())
            })
        };
        let unread_projects = |error: rusqlite::Error| unread("project folders", error);
        let unread_chats = |error: rusqlite::Error| unread("OpenCode chats", error);
        let registered: bool = connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' \
                 AND name = 'local_projects')",
                [],
                |row| row.get(0),
            )
            .map_err(unread_projects)?;
        if registered {
            let mut projects = connection
                .prepare("SELECT repo_path FROM local_projects")
                .map_err(unread_projects)?;
            for path in projects
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(unread_projects)?
            {
                let path = path.map_err(unread_projects)?;
                let old = PathBuf::from(&path);
                let new = mapped(&old, mappings);
                if new != old {
                    result
                        .projects
                        .push((path, new.to_string_lossy().into_owned()));
                }
                repos.insert(new);
            }
            let legacy = super::native_store::opencode_db(super::native_store::NativeStore::Legacy);
            if legacy != native {
                let changes = super::native_store::opencode_relocation(&legacy, |path| {
                    mapped(path, mappings)
                });
                if !matches!(changes, Ok(None)) {
                    let mut sessions = connection.prepare(
                    "SELECT native_session_id FROM chat_sessions WHERE harness = 'opencode' AND native_session_id IS NOT NULL",
                ).map_err(unread_chats)?;
                    for id in sessions
                        .query_map([], |row| row.get::<_, String>(0))
                        .map_err(unread_chats)?
                    {
                        let id = id.map_err(unread_chats)?;
                        if !super::native_store::opencode_has_session(&native, &id)?
                            && super::native_store::opencode_has_session(&legacy, &id)
                                .unwrap_or(false)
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
    }
    if let Some(changes) =
        super::native_store::opencode_relocation(&native, |path| mapped(path, mappings))?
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
            for remote in git::git(Some(repo), &["remote"])
                .unwrap_or_default()
                .lines()
            {
                let Ok(url) = git::git(Some(repo), &["remote", "get-url", remote]) else {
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
        git::atomic_write(
            &worktree.join(".git"),
            format!("gitdir: {}\n", admin.display()).as_bytes(),
        )?;
        git::git(
            Some(repo),
            &["worktree", "repair", &worktree.to_string_lossy()],
        )?;
        if git::common_git_dir(worktree)? != git::common_git_dir(repo)? {
            return Err(anyhow!(
                "Worktree {} points to the wrong repository",
                worktree.display()
            ));
        }
    }
    if !refs.projects.is_empty() {
        Store::open_at(data.to_path_buf())?.relocate_project_paths(&refs.projects)?;
    }
    for changes in refs.opencode {
        changes.apply()?;
    }
    for (repo, remote, target) in refs.remotes {
        git::git(Some(&repo), &["remote", "set-url", &remote, &target])?;
    }
    if !references(data, mappings)?.is_empty() {
        return Err(anyhow!(
            "Repository paths could not be fully updated; files have been preserved."
        ));
    }
    Ok(())
}
