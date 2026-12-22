use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use system::error::{anyhow, Context, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeStore {
    Isolated,
    Legacy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSessionLocation {
    pub store: NativeStore,
    pub path: PathBuf,
}

static LINK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn user_env(key: &str) -> Option<OsString> {
    system::shell_env::var(key)
        .or_else(|| system::shell_env::synced_env_var(key).map(|value| value.trim().into()))
}

pub fn user_env_path(key: &str) -> Option<PathBuf> {
    user_env(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub fn home_dir() -> PathBuf {
    system::paths::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn newest_modified(path: &Path) -> Option<std::time::SystemTime> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    let mut newest = metadata.modified().ok()?;
    if metadata.is_dir() {
        for child in child_paths(path).ok()? {
            newest = newest.max(newest_modified(&child)?);
        }
    }
    Some(newest)
}

pub fn same_home(isolated: &Path, legacy: &Path) -> bool {
    isolated == legacy
        || matches!(
            (system::paths::canonicalize(isolated), system::paths::canonicalize(legacy)),
            (Ok(isolated), Ok(legacy)) if isolated == legacy
        )
}

pub type SessionFiles = std::collections::BTreeMap<String, Vec<PathBuf>>;

pub fn add_session_file(sessions: &mut SessionFiles, id: Option<&str>, path: PathBuf) {
    if let Some(id) = id.filter(|id| id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()) {
        sessions.entry(id.to_string()).or_default().push(path);
    }
}

pub fn file_name(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
}

pub fn child_paths(root: &Path) -> Result<Vec<PathBuf>> {
    match std::fs::read_dir(root) {
        Ok(entries) => Ok(entries.flatten().map(|entry| entry.path()).collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

pub fn child_dirs(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(child_paths(root)?
        .into_iter()
        .filter(|path| std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()))
        .collect())
}

pub fn tree_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in child_paths(root)? {
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            files.extend(tree_files(&path)?);
        } else if metadata.is_file() {
            files.push(path);
        }
    }
    Ok(files)
}

pub fn remove_session_path(path: &Path) -> Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(anyhow!(
            "Could not remove native chat history {}: {error}",
            path.display()
        )),
        _ => Ok(()),
    }
}

pub fn session_location(
    home: impl Fn(NativeStore) -> PathBuf,
    trees: &[&str],
    native_id: &str,
) -> Result<Option<NativeSessionLocation>> {
    let isolated = home(NativeStore::Isolated);
    for (store, root) in [
        (NativeStore::Isolated, isolated.clone()),
        (NativeStore::Legacy, home(NativeStore::Legacy)),
    ] {
        if store == NativeStore::Legacy && root == isolated {
            continue;
        }
        for tree in trees {
            let path = tree_session_path(&root.join(tree), native_id).with_context(|| {
                format!(
                    "Could not read native sessions in {}",
                    root.join(tree).display()
                )
            })?;
            if let Some(path) = path {
                return Ok(Some(NativeSessionLocation { store, path }));
            }
        }
    }
    Ok(None)
}

pub fn tree_session_path(root: &Path, native_id: &str) -> Result<Option<PathBuf>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if let Some(path) = tree_session_path(&path, native_id)? {
                return Ok(Some(path));
            }
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".jsonl"))
            .is_some_and(|name| {
                name == native_id
                    || name
                        .strip_suffix(native_id)
                        .is_some_and(|prefix| prefix.ends_with('-'))
            })
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub fn prepare_links(root: &Path, lock_root: &Path, sources: &[PathBuf]) -> Result<()> {
    let _guard = LINK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(root)?;
    let mut process_lock = sources
        .iter()
        .any(|source| source.exists())
        .then(|| {
            std::fs::create_dir_all(lock_root)?;
            Ok::<_, std::io::Error>(fd_lock::RwLock::new(
                std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(lock_root.join(".openresearch-native-links.lock"))?,
            ))
        })
        .transpose()?;
    let _process_guard = process_lock
        .as_mut()
        .map(fd_lock::RwLock::write)
        .transpose()?;
    for source in sources {
        let Some(name) = source.file_name() else {
            continue;
        };
        reconcile_link(source, &root.join(name))?;
    }
    Ok(())
}

pub fn drop_shared_file(source: &Path, destination: &Path) -> Result<()> {
    let marker = destination.with_added_extension("orx-managed-link");
    if !marker.is_file()
        && std::fs::read_link(destination).is_err()
        && !same_file::is_same_file(destination, source).unwrap_or(false)
    {
        return Ok(());
    }
    for path in [destination, &marker] {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(anyhow!("Could not remove {}: {error}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

fn reconcile_link(source: &Path, destination: &Path) -> Result<()> {
    let mut marker_name = destination.file_name().unwrap_or_default().to_os_string();
    marker_name.push(".orx-managed-link");
    let marker = destination.with_file_name(marker_name);
    let source_metadata = match std::fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Ok(metadata) = std::fs::symlink_metadata(destination) {
                if metadata.file_type().is_symlink()
                    && (marker.is_file()
                        || std::fs::read_link(destination).is_ok_and(|target| target == source))
                {
                    remove_link(destination)?;
                } else if metadata.is_file() && marker.is_file() {
                    if std::fs::read_to_string(&marker).ok().as_deref()
                        == file_hash(destination)?.as_deref()
                    {
                        std::fs::remove_file(destination)?;
                    } else {
                        preserve_conflict(destination)?;
                    }
                }
            }
            if marker.is_file() {
                std::fs::remove_file(marker)?;
            }
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    match std::fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            if !untrusted_link(destination)
                && std::fs::read_link(destination).is_ok_and(|target| target == source)
            {
                write_marker(&marker, source)?;
                return Ok(());
            }
            remove_link(destination)?;
        }
        Ok(metadata) if metadata.is_file() && source_metadata.is_file() && marker.is_file() => {
            if same_file::is_same_file(destination, source).unwrap_or(false)
                || cfg!(windows) && file_hash(destination)? == file_hash(source)?
            {
                write_marker(&marker, source)?;
                return Ok(());
            }
            let previous = std::fs::read_to_string(&marker).ok();
            if previous.as_deref() == file_hash(destination)?.as_deref() {
                std::fs::remove_file(destination)?;
            } else if previous.as_deref() == file_hash(source)?.as_deref() {
                adopt_managed_file(destination, source)?;
            } else {
                preserve_conflict(destination)?;
            }
        }
        Ok(metadata)
            if cfg!(windows) && metadata.is_dir() && source.is_dir() && marker.is_file() =>
        {
            return Ok(copy_tree(source, destination)?);
        }
        Ok(_) => {
            preserve_conflict(destination)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    create_symlink(source, destination)
        .or_else(|error| match error.kind() {
            std::io::ErrorKind::CrossesDevices => std::fs::copy(source, destination).map(drop),
            _ => Err(error),
        })
        .and_then(|()| {
            if !untrusted_link(destination) {
                return Ok(());
            }
            remove_link(destination)?;
            if source.is_dir() {
                copy_tree(source, destination)
            } else {
                std::fs::hard_link(source, destination)
                    .or_else(|_| std::fs::copy(source, destination).map(drop))
            }
        })
        .map_err(|error| {
            anyhow!(
                "could not link {} to {}: {error}",
                destination.display(),
                source.display()
            )
        })?;
    write_marker(&marker, source)?;
    Ok(())
}

fn adopt_managed_file(from: &Path, to: &Path) -> Result<()> {
    let name = to
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config");
    let id = uuid::Uuid::new_v4();
    let backup = to.with_file_name(format!(".{name}.orx-backup"));
    let staged = to.with_file_name(format!(".{name}.orx-staged-{id}"));
    std::fs::copy(from, &staged)?;
    if backup.exists() {
        std::fs::remove_file(&backup)?;
    }
    std::fs::rename(to, &backup)?;
    if let Err(error) = std::fs::rename(&staged, to) {
        std::fs::rename(&backup, to)?;
        return Err(error.into());
    }
    std::fs::remove_file(from)?;
    Ok(())
}

fn preserve_conflict(path: &Path) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config");
    std::fs::rename(
        path,
        path.with_file_name(format!("{name}.orx-conflict-{}", uuid::Uuid::new_v4())),
    )?;
    Ok(())
}

fn file_hash(path: &Path) -> Result<Option<String>> {
    if path.is_file() {
        Ok(Some(format!("{:x}", Sha256::digest(std::fs::read(path)?))))
    } else {
        Ok(None)
    }
}

fn write_marker(marker: &Path, source: &Path) -> Result<()> {
    std::fs::write(marker, file_hash(source)?.unwrap_or_default())?;
    Ok(())
}

/// Windows' Redirection Guard refuses to traverse reparse points a non-admin created (error 448);
/// hard links and plain copies are not reparse points.
#[cfg(windows)]
fn untrusted_link(path: &Path) -> bool {
    std::fs::metadata(path)
        .err()
        .and_then(|error| error.raw_os_error())
        == Some(windows_sys::Win32::Foundation::ERROR_UNTRUSTED_MOUNT_POINT as i32)
}

#[cfg(not(windows))]
fn untrusted_link(_path: &Path) -> bool {
    false
}

fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let from = entry?.path();
        let to = destination.join(from.file_name().unwrap_or_default());
        let Ok(new) = std::fs::metadata(&from) else {
            continue;
        };
        if new.is_dir() {
            copy_tree(&from, &to)?;
            continue;
        }
        let Ok(old) = std::fs::metadata(&to) else {
            std::fs::copy(&from, &to)?;
            continue;
        };
        if old.len() != new.len() || old.modified()? != new.modified()? {
            clear_read_only_attribute(&to)?;
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn clear_read_only_attribute(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = std::fs::metadata(path)?.permissions();
    if permissions.readonly() {
        permissions.set_mode(permissions.mode() | 0o200);
        std::fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

#[cfg(windows)]
fn clear_read_only_attribute(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_READONLY, INVALID_FILE_ATTRIBUTES,
    };

    let verbatim = std::fs::canonicalize(path)?;
    let wide: Vec<u16> = verbatim.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is a NUL-terminated buffer that outlives both calls.
    let attributes = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        return Err(std::io::Error::last_os_error());
    }
    let cleared = attributes & !FILE_ATTRIBUTE_READONLY;
    // SAFETY: `wide` is a NUL-terminated buffer that outlives the call.
    if cleared != attributes && unsafe { SetFileAttributesW(wide.as_ptr(), cleared) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn remove_link(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

#[cfg(windows)]
fn remove_link(path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::FileTypeExt;

    if std::fs::symlink_metadata(path)?
        .file_type()
        .is_symlink_dir()
    {
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(unix)]
pub fn create_symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, destination)
}

/// Without Developer Mode, Windows refuses symlinks; a junction reads back like one,
/// a hard link does not (see `reconcile_link`).
#[cfg(windows)]
pub fn create_symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    let directory = source.is_dir();
    let attempt = if directory {
        std::os::windows::fs::symlink_dir(source, destination)
    } else {
        std::os::windows::fs::symlink_file(source, destination)
    };
    match attempt {
        Err(error)
            if error.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD as i32) => {}
        result => return result,
    }
    if directory {
        create_junction(source, destination)
    } else {
        std::fs::hard_link(source, destination)
    }
}

#[cfg(windows)]
fn create_junction(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;

    let output = system::process::command("cmd")
        .arg("/d")
        .arg("/c")
        .raw_arg(format!(
            "mklink /J \"{}\" \"{}\"",
            destination.display(),
            source.display()
        ))
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let detail = if output.stderr.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    Err(std::io::Error::other(format!(
        "mklink /J: {}",
        String::from_utf8_lossy(detail).trim()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_tree_refreshes_a_newer_read_only_file_under_a_long_path() {
        let root = std::env::temp_dir().join(format!("orx-copy-tree-{}", uuid::Uuid::new_v4()));
        let mut source = root.join("source");
        let mut destination = root.join("destination");
        for _ in 0..8 {
            let segment = "a".repeat(40);
            source.push(&segment);
            destination.push(&segment);
        }
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&destination).unwrap();
        let source_file = source.join("pack.idx");
        let destination_file = destination.join("pack.idx");
        std::fs::write(&source_file, b"new bytes").unwrap();
        std::fs::write(&destination_file, b"old bytes").unwrap();
        let newer = std::fs::metadata(&destination_file)
            .unwrap()
            .modified()
            .unwrap()
            + std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&source_file)
            .unwrap()
            .set_modified(newer)
            .unwrap();
        let mut permissions = std::fs::metadata(&destination_file).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&destination_file, permissions).unwrap();

        copy_tree(&source, &destination).unwrap();

        assert_eq!(std::fs::read(&destination_file).unwrap(), b"new bytes");
        assert!(!std::fs::metadata(&destination_file)
            .unwrap()
            .permissions()
            .readonly());
        std::fs::remove_dir_all(&root).ok();
    }
}
