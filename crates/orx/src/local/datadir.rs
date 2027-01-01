use std::path::{Path, PathBuf};

use serde::Serialize;

use store::Store;
use system::error::{anyhow, Result};
use system::output::human_bytes;
use system::settings::DataDirMove;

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

    let tree_bytes = dir_size(&current, &current.join("keep"));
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
    let total = dir_size(&source, &source.join("keep"));

    let target_parent = target.parent().unwrap_or(&target);
    let emptied = |target: &Path| match std::fs::remove_dir(target) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    };
    if same_device(&source, target_parent) && emptied(&target) {
        on_progress(MoveProgress {
            phase: MovePhase::Copying,
            copied_bytes: 0,
            total_bytes: total,
        });
        record_move(&source, &target, true)?;
        match std::fs::rename(&source, &target) {
            Ok(()) => {
                finalize_rename(&source, &target, total, &on_progress)?;
                return Ok(MoveOutcome {
                    path: target.to_string_lossy().into_owned(),
                    old_path_left: None,
                });
            }
            // EXDEV: the ancestor-walk mis-judged the device (e.g. the volume
            // mounts *at* the target). Fall through to the copy path.
            #[cfg(unix)]
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                record_move(&source, &target, false)?;
            }
            Err(e) => return Err(anyhow!("Rename to {} failed: {e}", target.display())),
        }
    }

    std::fs::create_dir_all(&target)
        .map_err(|e| anyhow!("Can't create {}: {e}", target.display()))?;
    let mut copied = 0u64;
    copy_tree(
        &source,
        &target,
        &source.join("keep"),
        &mut copied,
        total,
        &on_progress,
    )
    .map_err(|e| anyhow!("Copy failed: {e}"))?;

    on_progress(MoveProgress {
        phase: MovePhase::Verifying,
        copied_bytes: copied,
        total_bytes: total,
    });
    let copied_size = dir_size(&target, &target.join("keep"));
    if copied_size < total {
        return Err(anyhow!(
            "Verification failed: copied {} ({copied_size} bytes) but expected {} ({total} bytes). Old data left untouched.",
            human_bytes(copied_size),
            human_bytes(total)
        ));
    }

    let old_path_left = Some(source.to_string_lossy().into_owned());
    if let Err(error) = finalize(&source, &target, total, old_path_left.clone(), &on_progress) {
        restore_references(&source, &target)
            .map_err(|restore| anyhow!("Move failed: {error}. {restore}"))?;
        return Err(error);
    }
    Ok(MoveOutcome {
        path: target.to_string_lossy().into_owned(),
        old_path_left,
    })
}

pub fn record_move(source: &Path, target: &Path, renaming: bool) -> Result<()> {
    let (from, to) = (source.to_string_lossy(), target.to_string_lossy());
    let moving = DataDirMove::Moving {
        from: from.into_owned(),
        to: to.into_owned(),
        renaming,
    };
    system::settings::update(|settings| settings.set_last_move(Some(moving)))
}

pub fn settle_interrupted_move(data_dir: &Path) -> Result<()> {
    let settings = system::settings::read()?;
    let Some(DataDirMove::Moving { from, to, .. }) = settings.last_move() else {
        return Ok(());
    };
    let (source, target) = (Path::new(&from), Path::new(&to));
    if settings.renamed_data_dir().is_some() {
        if !paths_equal(target, data_dir) {
            return Ok(());
        }
        return match repair_moved(source, target) {
            Ok(()) => system::settings::update(|settings| {
                let done = DataDirMove::Done {
                    old_path_left: None,
                };
                settings.finish_data_dir_move(to.clone(), done);
            }),
            Err(error) => {
                let error =
                    format!("Your data is in {to}, but its links could not be updated: {error}");
                system::settings::update(|settings| settings.fail_data_dir_move(error))
            }
        };
    }
    if !paths_equal(source, data_dir) {
        return Ok(());
    }
    let mut error =
        format!("OpenResearch closed before the move finished. Your data is still in {from}.");
    if std::fs::read_dir(target).is_ok_and(|mut entries| entries.next().is_some()) {
        error.push_str(&format!(
            " Delete the partial copy in {to} before you move to that folder again."
        ));
    }
    if let Err(restore) = restore_references(source, target) {
        error.push_str(&format!(" {restore}"));
    }
    system::settings::update(|settings| settings.fail_data_dir_move(error))
}

fn repair_moved(source: &Path, target: &Path) -> Result<()> {
    super::storage::repair_paths(target, &[(source.to_path_buf(), target.to_path_buf())])?;
    super::demo::repair_installed_origin(target)
}

fn finalize(
    source: &Path,
    target: &Path,
    total: u64,
    old_path_left: Option<String>,
    on_progress: &impl Fn(MoveProgress),
) -> Result<()> {
    on_progress(MoveProgress {
        phase: MovePhase::Finalizing,
        copied_bytes: total,
        total_bytes: total,
    });
    repair_moved(source, target)?;
    let target = target.to_string_lossy().into_owned();
    system::settings::update(|settings| {
        settings.finish_data_dir_move(target, DataDirMove::Done { old_path_left });
    })
}

fn finalize_rename(
    source: &Path,
    target: &Path,
    total: u64,
    on_progress: &impl Fn(MoveProgress),
) -> Result<()> {
    if let Err(error) = finalize(source, target, total, None, on_progress) {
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

fn copy_tree(
    src: &Path,
    dst: &Path,
    keep: &Path,
    copied: &mut u64,
    total: u64,
    on_progress: &impl Fn(MoveProgress),
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            std::fs::create_dir_all(&to)?;
            match copy_tree(&from, &to, keep, copied, total, on_progress) {
                Err(e) if src == keep && e.kind() == std::io::ErrorKind::NotFound => {}
                result => result?,
            }
        } else if ft.is_file() {
            let n = std::fs::copy(&from, &to)?;
            if src == keep || !src.starts_with(keep) {
                *copied += n;
            }
            on_progress(MoveProgress {
                phase: MovePhase::Copying,
                copied_bytes: *copied,
                total_bytes: total,
            });
        } else if ft.is_symlink() {
            system::paths::copy_symlink(&from, &to)?;
        }
    }
    Ok(())
}

fn dir_size(dir: &Path, keep: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() && dir != keep {
            total += dir_size(&entry.path(), keep);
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

const RESERVE: u64 = 500_000_000;

pub(crate) fn missing_bytes(path: &Path, size: u64) -> Option<u64> {
    let needed = size.saturating_add(RESERVE);
    let missing = needed.saturating_sub(available_bytes(path)?);
    (missing > 0).then_some(missing)
}

#[cfg(unix)]
fn available_bytes(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let existing = path.ancestors().find(|path| path.exists())?;
    let c = CString::new(existing.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs is plain C data, for which all-zero bytes are a valid value.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a NUL-terminated path and `stat` a writable statvfs, both outliving the call.
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(windows)]
fn available_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let existing = path.ancestors().find(|path| path.is_dir())?;
    let wide: Vec<u16> = existing.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    let unused = std::ptr::null_mut();
    // SAFETY: `wide` is a NUL-terminated path and `free` a writable u64, both outliving the call.
    let found = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, unused, unused) };
    (found != 0).then_some(free)
}
