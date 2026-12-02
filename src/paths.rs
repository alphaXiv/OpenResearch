//! Canonicalization minus Windows' `\\?\` prefix, which `CreateProcessW` rejects as a cwd.
//! Every canonicalization goes through here so containment checks compare one spelling.
//! Also the running binary's spawnable path, minus Linux's replaced-binary marker.

#[cfg(windows)]
use std::path::{Component, Prefix};
use std::path::{Path, PathBuf};

/// `std::fs::canonicalize`, minus the Windows verbatim prefix.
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

/// Whether the canonical `path` is inside the Linux AppImage mounted at `appdir`
/// (its runtime's `APPDIR`, which every program the app starts inherits).
pub fn in_appimage_mount(path: &Path, appdir: Option<&std::ffi::OsStr>) -> bool {
    let Some(appdir) = appdir.map(Path::new) else {
        return false;
    };
    // An empty or root APPDIR would claim every path on the machine.
    if !appdir.is_absolute() || appdir.parent().is_none() {
        return false;
    }
    // The runtime mounts under a temp dir that may be a symlink.
    let appdir = canonicalize(appdir).unwrap_or_else(|_| appdir.to_path_buf());
    path.starts_with(appdir)
}

#[cfg(not(windows))]
fn plain(path: PathBuf) -> PathBuf {
    path
}

/// Matched on the parsed prefix: a non-UTF-8 path has no `to_str` and would stay verbatim.
#[cfg(windows)]
fn plain(path: PathBuf) -> PathBuf {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path;
    };
    let head = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => std::ffi::OsString::from(format!("{}:\\", drive as char)),
        // `\\?\UNC\server\share` is an encoding of `\\server\share`.
        Prefix::VerbatimUNC(server, share) => {
            let mut head = std::ffi::OsString::from(r"\\");
            head.push(server);
            head.push(r"\");
            head.push(share);
            head.push(r"\");
            head
        }
        // A device path is itself, not an encoding of anything shorter.
        _ => return path,
    };
    let mut out = PathBuf::from(head);
    out.extend(components.filter(|part| !matches!(part, Component::RootDir)));
    out
}
