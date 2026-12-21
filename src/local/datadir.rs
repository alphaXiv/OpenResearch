use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Serialize;

use store::Store;
use system::error::{anyhow, Result};
use system::output::human_bytes;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidateReport {
    pub tree_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_bytes: Option<u64>,
    pub same_filesystem: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetIntent {
    Move,
    Set,
}

pub fn validate_target(target: &Path, intent: TargetIntent) -> Result<ValidateReport> {
    if !target.is_absolute() {
        return Err(anyhow!("Path must be absolute (start with /)."));
    }

    let current = system::paths::data_dir();
    let current_norm = system::paths::canonicalize(&current).unwrap_or_else(|_| current.clone());
    if paths_equal(target, &current_norm) {
        return Err(anyhow!("That's already the current data directory."));
    }
    if target.starts_with(&current_norm) {
        return Err(anyhow!(
            "Can't put the data directory inside itself ({}).",
            current_norm.display()
        ));
    }

    let parent = target
        .parent()
        .ok_or_else(|| anyhow!("Path has no parent directory."))?;
    if !parent.exists() {
        return Err(anyhow!(
            "Parent directory doesn't exist: {}",
            parent.display()
        ));
    }

    if target.exists() {
        let md = std::fs::symlink_metadata(target)
            .map_err(|e| anyhow!("Can't stat {}: {e}", target.display()))?;
        if md.is_file() || md.file_type().is_symlink() {
            return Err(anyhow!("A file already exists at {}.", target.display()));
        }
        if intent == TargetIntent::Move
            && md.is_dir()
            && std::fs::read_dir(target)
                .map(|mut d| d.next().is_some())
                .unwrap_or(false)
        {
            return Err(anyhow!(
                "Directory {} already exists and isn't empty. Choose an empty \
                 or new folder to move into.",
                target.display()
            ));
        }
    }

    let tree_bytes = dir_size(&current);
    let free_bytes = available_bytes(parent);
    if intent == TargetIntent::Move {
        if let Some(free) = free_bytes {
            if free < tree_bytes {
                return Err(anyhow!(
                    "Not enough space: need {}, only {} free on the target volume.",
                    human_bytes(tree_bytes),
                    human_bytes(free)
                ));
            }
        }
    }

    let same_filesystem = same_device(&current, parent);

    Ok(ValidateReport {
        tree_bytes,
        free_bytes,
        same_filesystem,
    })
}

#[derive(Debug, Clone, Copy, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MovePhase {
    Preparing,
    Copying,
    Verifying,
    Finalizing,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MoveOutcome {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path_left: Option<String>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MoveProgress {
    pub phase: MovePhase,
    pub copied_bytes: u64,
    pub total_bytes: u64,
}

pub fn move_data_dir(
    target: PathBuf,
    on_progress: impl Fn(MoveProgress) + Send,
) -> Result<MoveOutcome> {
    let source = system::paths::data_dir();
    on_progress(MoveProgress {
        phase: MovePhase::Preparing,
        copied_bytes: 0,
        total_bytes: 0,
    });

    match Store::open() {
        Ok(store) => store
            .checkpoint()
            .map_err(|e| anyhow!("Could not checkpoint the database before moving: {e}"))?,
        Err(e) => return Err(anyhow!("Could not open the store to checkpoint it: {e}")),
    }

    // Size the tree AFTER the checkpoint — TRUNCATE reclaims the WAL, so a
    // pre-checkpoint total would mismatch the post-checkpoint copy and fail
    // verification (or mask a short copy).
    let sizes = measure(&source);
    let total = sizes.values().sum();
    let target_existed = target.exists();

    on_progress(MoveProgress {
        phase: MovePhase::Copying,
        copied_bytes: 0,
        total_bytes: total,
    });
    match rename_onto(&source, &target) {
        Ok(()) => {
            finalize_rename(&source, &target, total, &on_progress)?;
            return Ok(MoveOutcome {
                path: target.to_string_lossy().into_owned(),
                old_path_left: None,
            });
        }
        Err(error) => eprintln!(
            "orx up: could not rename {} to {}, copying instead: {error}",
            source.display(),
            target.display()
        ),
    }

    let mut progress = Copied {
        bytes: 0,
        total,
        keep: source.join("keep"),
        target: target.clone(),
        created: Vec::new(),
    };
    let copied = std::fs::create_dir_all(&target)
        .map_err(|e| anyhow!("Can't create {}: {e}", target.display()))
        .and_then(|()| {
            copy_tree(&source, &target, false, &mut progress, &on_progress)
                .map_err(|e| anyhow!("Copy failed: {e}"))
        })
        .and_then(|()| {
            on_progress(MoveProgress {
                phase: MovePhase::Verifying,
                copied_bytes: progress.bytes,
                total_bytes: total,
            });
            verify(&sizes, &target)
        });
    if let Err(error) = copied {
        return Err(discard_copy(&progress, target_existed, error));
    }

    if let Err(error) = finalize(&source, &target, total, &on_progress) {
        restore_references(&source, &target)
            .map_err(|restore| anyhow!("Move failed: {error}. {restore}"))?;
        return Err(discard_copy(&progress, target_existed, error));
    }
    Ok(MoveOutcome {
        path: target.to_string_lossy().into_owned(),
        old_path_left: Some(source.to_string_lossy().into_owned()),
    })
}

fn rename_onto(source: &Path, target: &Path) -> std::io::Result<()> {
    if target.exists() {
        std::fs::remove_dir(target)?;
    }
    std::fs::rename(source, target)
}

fn verify(sizes: &BTreeMap<OsString, u64>, target: &Path) -> Result<()> {
    let copied = measure(target);
    let short: Vec<String> = sizes
        .iter()
        .filter_map(|(name, &expected)| {
            let got = copied.get(name).copied().unwrap_or(0);
            (got < expected)
                .then(|| format!("{} ({got} of {expected} bytes)", Path::new(name).display()))
        })
        .collect();
    if short.is_empty() {
        return Ok(());
    }
    Err(anyhow!(
        "Verification failed: the copy in {} is missing data from {}",
        target.display(),
        short.join(", ")
    ))
}

fn discard_copy(
    copy: &Copied,
    target_existed: bool,
    error: system::error::Error,
) -> system::error::Error {
    match remove_copied(copy, target_existed) {
        Ok(()) => anyhow!("{error}. Old data left untouched."),
        Err(left) => anyhow!(
            "{error}. Old data left untouched, but the partial copy could not be removed \
             ({left}). Delete {} before moving there again.",
            copy.target.display()
        ),
    }
}

fn remove_copied(copy: &Copied, target_existed: bool) -> std::io::Result<()> {
    for path in &copy.created {
        let kind = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata.file_type(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(with_path(path, error)),
        };
        let removed = if kind.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))
        };
        removed.map_err(|error| with_path(path, error))?;
    }
    if !target_existed {
        match std::fs::remove_dir(&copy.target) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(with_path(&copy.target, error))
            }
            _ => {}
        }
    }
    Ok(())
}

fn with_path(path: &Path, error: std::io::Error) -> std::io::Error {
    std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

fn finalize(
    source: &Path,
    target: &Path,
    total: u64,
    on_progress: &impl Fn(MoveProgress),
) -> Result<()> {
    on_progress(MoveProgress {
        phase: MovePhase::Finalizing,
        copied_bytes: total,
        total_bytes: total,
    });
    super::storage::repair_paths(target, &[(source.to_path_buf(), target.to_path_buf())])?;
    super::demo::repair_installed_origin(target)?;
    let target = target.to_string_lossy().into_owned();
    system::settings::update(|settings| settings.set_data_dir(Some(target)))
}

fn finalize_rename(
    source: &Path,
    target: &Path,
    total: u64,
    on_progress: &impl Fn(MoveProgress),
) -> Result<()> {
    if let Err(error) = finalize(source, target, total, on_progress) {
        std::fs::rename(target, source).map_err(|restore| {
            anyhow!(
                "Move failed: {error}. Could not restore {}: {restore}. Data remains at {}.",
                source.display(),
                target.display()
            )
        })?;
        restore_references(source, target)
            .map_err(|restore| anyhow!("Move failed: {error}. {restore}"))?;
        return Err(error);
    }
    Ok(())
}

fn restore_references(source: &Path, target: &Path) -> Result<()> {
    super::storage::repair_paths(source, &[(target.to_path_buf(), source.to_path_buf())]).map_err(
        |error| {
            anyhow!(
                "Data remains at {}, but its Git links could not be restored: {error}",
                source.display()
            )
        },
    )
}

struct Copied {
    bytes: u64,
    total: u64,
    keep: PathBuf,
    target: PathBuf,
    created: Vec<PathBuf>,
}

fn copy_tree(
    src: &Path,
    dst: &Path,
    keeper: bool,
    progress: &mut Copied,
    on_progress: &impl Fn(MoveProgress),
) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(src) {
        Err(error) if keeper => {
            skip_keeper_file(src, error);
            return Ok(());
        }
        entries => entries?,
    };
    for entry in entries {
        let entry = match entry {
            Err(error) if keeper => {
                skip_keeper_file(src, error);
                continue;
            }
            entry => entry?,
        };
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if dst == progress.target
            && matches!(std::fs::symlink_metadata(&to), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            progress.created.push(to.clone());
        }
        let copied = copy_entry(&entry, &from, &to, keeper, progress, on_progress);
        match copied {
            Err(error) if keeper => skip_keeper_file(&from, error),
            copied => copied?,
        }
    }
    Ok(())
}

fn copy_entry(
    entry: &std::fs::DirEntry,
    from: &Path,
    to: &Path,
    keeper: bool,
    progress: &mut Copied,
    on_progress: &impl Fn(MoveProgress),
) -> std::io::Result<()> {
    let ft = entry.file_type()?;
    if ft.is_dir() {
        std::fs::create_dir_all(to)?;
        let keeper = keeper || from.parent() == Some(progress.keep.as_path());
        copy_tree(from, to, keeper, progress, on_progress)?;
    } else if ft.is_file() {
        let n = std::fs::copy(from, to)?;
        if !keeper {
            progress.bytes += n;
            on_progress(MoveProgress {
                phase: MovePhase::Copying,
                copied_bytes: progress.bytes,
                total_bytes: progress.total,
            });
        }
    } else if ft.is_symlink() {
        system::paths::copy_symlink(from, to)?;
    }
    Ok(())
}

fn skip_keeper_file(path: &Path, error: std::io::Error) {
    if error.kind() != std::io::ErrorKind::NotFound {
        eprintln!(
            "orx up: left {} out of the data directory move: {error}",
            path.display()
        );
    }
}

fn measure(root: &Path) -> BTreeMap<OsString, u64> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return BTreeMap::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let ft = entry.file_type().ok()?;
            let name = entry.file_name();
            let size = if ft.is_dir() {
                tree_size(&entry.path(), name != "keep")
            } else if ft.is_file() {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            } else {
                0
            };
            Some((name, size))
        })
        .collect()
}

fn dir_size(dir: &Path) -> u64 {
    measure(dir).values().sum()
}

fn tree_size(dir: &Path, subdirectories: bool) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if subdirectories {
                total += tree_size(&entry.path(), true);
            }
        } else if ft.is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    total
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    let ca = system::paths::canonicalize(a);
    match ca {
        Ok(ca) => {
            ca == *b || ca == system::paths::canonicalize(b).unwrap_or_else(|_| b.to_path_buf())
        }
        Err(_) => a == b,
    }
}

fn same_device(a: &Path, b: &Path) -> bool {
    match (device_of(a), device_of(b)) {
        (Some(da), Some(db)) => da == db,
        _ => false,
    }
}

#[cfg(unix)]
fn device_of(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let mut p = path;
    loop {
        if let Ok(md) = std::fs::metadata(p) {
            return Some(md.dev());
        }
        p = p.parent()?;
    }
}

#[cfg(not(unix))]
fn device_of(_path: &Path) -> Option<u64> {
    None
}

#[cfg(unix)]
fn available_bytes(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let mut p = path;
    while !p.exists() {
        p = p.parent()?;
    }
    let c = CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs is plain C data, for which all-zero bytes are a valid value.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a NUL-terminated path and `stat` a writable statvfs, both outliving the call.
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(not(unix))]
fn available_bytes(_path: &Path) -> Option<u64> {
    None
}
