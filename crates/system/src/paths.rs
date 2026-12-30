//! Canonicalization minus Windows' `\\?\` prefix, which `CreateProcessW` rejects as a cwd.
//! Every canonicalization goes through here so containment checks compare one spelling.
//! Also the running binary's spawnable path, minus Linux's replaced-binary marker.

#[cfg(windows)]
use std::path::{Component, Prefix};
use std::path::{Path, PathBuf};

use crate::error::Context as _;

pub fn absolute(path: &Path) -> std::io::Result<PathBuf> {
    std::path::absolute(path).map(plain)
}

pub fn canonicalize<P: AsRef<Path>>(path: P) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(plain)
}

/// `std::fs::create_dir_all`, its error naming the directory. Windows reports a directory
/// this process may not inspect, as in an agent's sandbox, as one that already exists.
pub fn create_dir_all(dir: &Path) -> crate::error::Result<()> {
    std::fs::create_dir_all(dir).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => crate::error::anyhow!(
            "{} exists but is not a directory this process can open ({error}).",
            dir.display()
        ),
        _ => crate::error::anyhow!("Could not create {}: {error}", dir.display()),
    })
}

/// `std::env::current_exe`, as a path to spawn. Linux reports a binary replaced
/// under a live process as `<path> (deleted)`; its replacement, if any, is at `<path>`.
pub fn spawnable_exe() -> std::io::Result<PathBuf> {
    std::env::current_exe().map(undeleted)
}

fn undeleted(exe: PathBuf) -> PathBuf {
    exe.to_str()
        .and_then(|exe| exe.strip_suffix(" (deleted)"))
        .map(PathBuf::from)
        .unwrap_or(exe)
}

pub fn in_appimage_mount(path: &Path, appdir: Option<&std::ffi::OsStr>) -> bool {
    let Some(appdir) = appdir.map(Path::new) else {
        return false;
    };
    if !appdir.is_absolute() || appdir.parent().is_none() {
        return false;
    }
    let appdir = canonicalize(appdir).unwrap_or_else(|_| appdir.to_path_buf());
    path.starts_with(appdir)
}

#[cfg(not(windows))]
fn plain(path: PathBuf) -> PathBuf {
    path
}

#[cfg(windows)]
fn plain(path: PathBuf) -> PathBuf {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path;
    };
    let head = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => std::ffi::OsString::from(format!("{}:\\", drive as char)),
        Prefix::VerbatimUNC(server, share) => {
            let mut head = std::ffi::OsString::from(r"\\");
            head.push(server);
            head.push(r"\");
            head.push(share);
            head.push(r"\");
            head
        }
        _ => return path,
    };
    let mut out = PathBuf::from(head);
    out.extend(components.filter(|part| !matches!(part, Component::RootDir)));
    out
}

pub fn copy_verified(source: &Path, target: &Path) -> crate::error::Result<()> {
    std::fs::create_dir(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_verified(&from, &to)?;
        } else if kind.is_symlink() {
            copy_symlink(&from, &to)?;
            if std::fs::read_link(&from)? != std::fs::read_link(&to)? {
                return Err(crate::error::anyhow!(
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
            return Err(crate::error::anyhow!(
                "Cannot migrate special file: {}",
                from.display()
            ));
        }
    }
    std::fs::set_permissions(target, std::fs::metadata(source)?.permissions())?;
    sync_directory(target)?;
    Ok(())
}

pub fn sync_directory(path: &Path) -> crate::error::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn verify_file(source: &Path, target: &Path) -> crate::error::Result<()> {
    if hash(source)? != hash(target)? {
        return Err(crate::error::anyhow!(
            "Copy verification failed: {}",
            source.display()
        ));
    }
    Ok(())
}

fn hash(path: &Path) -> crate::error::Result<Vec<u8>> {
    use sha2::Digest as _;
    use std::io::Read as _;

    let mut file = std::fs::File::open(path)?;
    let mut digest = sha2::Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(digest.finalize().to_vec());
        }
        digest.update(&buffer[..count]);
    }
}

pub fn copy_symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    let target = std::fs::read_link(source)?;
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, destination);
    #[cfg(windows)]
    if source.metadata()?.is_dir() {
        std::os::windows::fs::symlink_dir(target, destination)
    } else {
        std::os::windows::fs::symlink_file(target, destination)
    }
}

pub struct TemporaryDirectory(PathBuf);

impl TemporaryDirectory {
    pub fn new(prefix: &str) -> crate::error::Result<Self> {
        let base = std::env::temp_dir();
        let path = base.join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(48).collect();
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "experiment".to_string()
    } else {
        out
    }
}

pub fn expand_path(path: &str) -> crate::error::Result<PathBuf> {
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

pub fn under_home(path: &str) -> Option<&str> {
    if path == "~" {
        return Some("");
    }
    path.strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\").filter(|_| cfg!(windows)))
}

/// Where a relative path is anchored: the working directory, except in the Linux
/// AppImage, whose working directory is its read-only mount (see linux/AppRun).
pub fn relative_base() -> crate::error::Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    let in_image = in_appimage_mount(&cwd, std::env::var_os("APPDIR").as_deref());
    Ok(match crate::config::home_dir() {
        Some(home) if in_image => home,
        _ => cwd,
    })
}

pub fn remote_sessions_dir() -> PathBuf {
    data_dir().join("remote-sessions")
}

/// Keep sockets out of config paths, which can exceed macOS's 104-byte limit.
#[cfg(unix)]
pub fn ssh_control_dir() -> PathBuf {
    ssh_control_dir_for(&crate::config::config_dir())
}

#[cfg(unix)]
pub fn ssh_control_dir_for(config_dir: &std::path::Path) -> PathBuf {
    use std::hash::{Hash as _, Hasher as _};

    // SAFETY: geteuid takes no arguments, cannot fail and touches no memory.
    let uid = unsafe { libc::geteuid() };
    let mut namespace = std::collections::hash_map::DefaultHasher::new();
    config_dir.hash(&mut namespace);
    PathBuf::from("/tmp").join(format!("orx-ssh-{uid}-{:08x}", namespace.finish() as u32))
}

#[cfg(windows)]
pub use crate::config::roaming_config_dir;
pub use crate::config::{
    cache_dir, cache_root, config_dir, data_local_dir, env_path, home_dir, test_contained,
};
#[cfg(feature = "test-hooks")]
pub use crate::config::{
    contained, home_vars, in_test_child, test_home, test_root, PARENT_TEST_ROOT, PROVIDER_VARS,
    REDIRECT_VARS, TEST_CHILD,
};
pub use crate::data_dir::{
    canonical_data_dir, data_dir, data_dir_source, default_data_dir, DataDirSource,
};

const UNFINISHED_WRITE_PREFIX: &str = ".openresearch-";
const UNFINISHED_WRITE_SUFFIX: &str = ".tmp";

pub fn atomic_write_with_mode(
    path: &Path,
    contents: &[u8],
    mode: Option<u32>,
) -> crate::error::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| crate::error::anyhow!("{} has no parent directory", path.display()))?;
    let temporary = parent.join(format!(
        "{UNFINISHED_WRITE_PREFIX}{}{UNFINISHED_WRITE_SUFFIX}",
        uuid::Uuid::new_v4()
    ));
    let result = (|| -> crate::error::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(mode);
        }
        #[cfg(not(unix))]
        let _ = mode;
        let mut file = options.open(&temporary)?;
        std::io::Write::write_all(&mut file, contents)?;
        file.sync_all()?;
        if mode.is_none() {
            if let Ok(metadata) = std::fs::metadata(path) {
                std::fs::set_permissions(&temporary, metadata.permissions())?;
            }
        }
        if std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink()) {
            return Err(crate::error::anyhow!(
                "Refusing to replace the symlink at {}.",
                path.display()
            ));
        }
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

pub fn make_folder_contain_only(
    folder: &Path,
    files: &[(&str, &[u8])],
    mode: Option<u32>,
) -> crate::error::Result<()> {
    std::fs::create_dir_all(folder)
        .with_context(|| format!("could not create {}", folder.display()))?;

    for (name, contents) in files {
        let path = folder.join(name);
        let unchanged = std::fs::read(&path).is_ok_and(|current| current == *contents);
        if !unchanged {
            atomic_write_with_mode(&path, contents, mode)
                .with_context(|| format!("could not write {}", path.display()))?;
        }
    }

    let entries = std::fs::read_dir(folder)
        .with_context(|| format!("could not list {}", folder.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("could not list {}", folder.display()))?;
        let name = entry.file_name();
        let wanted = files.iter().any(|(file, _)| name == *file);
        if wanted || is_unfinished_write(&name) {
            continue;
        }

        let path = entry.path();
        let deleted = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(error) = deleted {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(crate::error::anyhow!(
                    "could not delete {}, which this version of OpenResearch no longer uses: {error}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn is_unfinished_write(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with(UNFINISHED_WRITE_PREFIX) && name.ends_with(UNFINISHED_WRITE_SUFFIX)
}

pub fn digest_file(path: &Path) -> std::io::Result<(String, u64)> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0u8; 128 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        size += read as u64;
    }
    Ok((format!("{:x}", hasher.finalize()), size))
}

pub enum AppInstall {
    Bundle(PathBuf),
    Portable(PathBuf),
}

pub fn app_install(exe: &Path) -> Option<AppInstall> {
    let macos = exe.parent().filter(|dir| dir.ends_with("Contents/MacOS"));
    if let Some(root) = macos.and_then(Path::parent).and_then(Path::parent) {
        return Some(AppInstall::Bundle(root.to_path_buf()));
    }
    #[cfg(windows)]
    if let Some(dir) = portable_dir(exe).filter(|dir| dir.join("OpenResearch.exe").is_file()) {
        return Some(AppInstall::Portable(dir));
    }
    None
}

pub fn portable_dir(exe: &Path) -> Option<PathBuf> {
    if exe.file_name().is_none_or(|name| name != "orx.exe") {
        return None;
    }
    let dir = exe.parent()?;
    (!package_manager_owns(dir)).then(|| dir.to_path_buf())
}

fn package_manager_owns(dir: &Path) -> bool {
    let lower = dir.to_string_lossy().to_ascii_lowercase();
    [
        "\\scoop\\",
        "\\chocolatey\\",
        "\\winget\\",
        "\\program files",
        "\\target\\",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}
