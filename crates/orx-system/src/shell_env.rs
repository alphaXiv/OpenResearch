use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::OnceLock;

pub const IMPORTED: [&str; 11] = [
    "PATH",
    "ORX_DATA_DIR",
    "ORX_CACHE_DIR",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
    "OPENCODE_DB",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_SECURESTORAGE_CONFIG_DIR",
    "CODEX_HOME",
    "CURSOR_CONFIG_DIR",
    "CURSOR_DATA_DIR",
];

static OVERRIDE: OnceLock<HashMap<&'static str, OsString>> = OnceLock::new();

pub fn var(key: &str) -> Option<OsString> {
    OVERRIDE
        .get()
        .and_then(|vars| vars.get(key).cloned())
        .or_else(|| std::env::var_os(key))
}

#[cfg(not(windows))]
pub fn search_path() -> Option<OsString> {
    var("PATH")
}

#[cfg(windows)]
pub fn search_path() -> Option<OsString> {
    let base = var("PATH");
    let mut path = base.clone().unwrap_or_default();
    let mut seen: Vec<String> = std::env::split_paths(&path)
        .map(|dir| path_key(&dir))
        .collect();
    let added = registry_path()
        .into_iter()
        .chain(portable_git_cmd_dir())
        .filter(|dir| dir.is_absolute());
    for dir in added {
        let key = path_key(&dir);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        if !path.is_empty() {
            path.push(PATH_LIST_SEPARATOR);
        }
        path.push(dir);
    }
    (base.is_some() || !path.is_empty()).then_some(path)
}

#[cfg(windows)]
fn path_key(dir: &std::path::Path) -> String {
    dir.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_lowercase()
}

#[cfg(windows)]
fn registry_path() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    [
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
        (HKEY_CURRENT_USER, "Environment"),
    ]
    .into_iter()
    .filter_map(|(root, key)| registry_string(root, key, "Path"))
    .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
    .collect()
}

#[cfg(windows)]
pub fn machine_registry_string(key: &str, value: &str) -> Option<OsString> {
    registry_string(
        windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE,
        key,
        value,
    )
}

#[cfg(windows)]
fn registry_string(
    root: windows_sys::Win32::System::Registry::HKEY,
    key: &str,
    value: &str,
) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};

    let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let value: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut buffer = vec![0u16; 4096];
    for _ in 0..3 {
        let mut bytes = u32::try_from(buffer.len() * 2).ok()?;
        // SAFETY: both names are NUL-terminated and `bytes` is the buffer's size.
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                // Expanding (no RRF_NOEXPAND) returns REG_EXPAND_SZ as REG_SZ;
                // naming RRF_RT_REG_EXPAND_SZ here fails with ERROR_INVALID_PARAMETER.
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        match status {
            ERROR_SUCCESS => {
                buffer.truncate(bytes as usize / 2);
                return Some(OsString::from_wide(until_nul(&buffer)));
            }
            ERROR_MORE_DATA => buffer.resize((bytes as usize).div_ceil(2) + 1, 0),
            _ => return None,
        }
    }
    None
}

/// The string before its terminator. An expanded value's reported size can run
/// past it, and a NUL left in PATH makes every spawn fail ("nul byte found").
#[cfg(windows)]
fn until_nul(wide: &[u16]) -> &[u16] {
    wide.iter()
        .position(|&unit| unit == 0)
        .map_or(wide, |end| &wide[..end])
}

#[cfg(not(windows))]
pub const PATH_LIST_SEPARATOR: &str = ":";
#[cfg(windows)]
pub const PATH_LIST_SEPARATOR: &str = ";";

pub fn find(binary: &str) -> Option<PathBuf> {
    every_install(binary, []).into_iter().next()
}

pub fn installs(binary: &str, own: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    every_install(binary, own)
}

fn every_install(binary: &str, own: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = crate::config::home_dir()
        .map(|home| vec![home.join(".local/bin"), home.join(".npm-global/bin")])
        .unwrap_or_default();
    #[cfg(windows)]
    dirs.extend(crate::config::roaming_config_dir().map(|roaming| roaming.join("npm")));
    dirs.extend(own);
    let found: Vec<PathBuf> = find_on_path(binary)
        .into_iter()
        .chain(dirs.iter().filter_map(|dir| find_in_dir(dir, binary)))
        .collect();
    if !found.is_empty() {
        return found;
    }
    npx_bins(npx_roots())
        .iter()
        .filter_map(|dir| find_in_dir(dir, binary))
        .collect()
}

fn npx_roots() -> Vec<PathBuf> {
    let windows_cache = cfg!(windows).then(crate::config::cache_dir).flatten();
    crate::config::home_dir()
        .map(|home| home.join(".npm/_npx"))
        .into_iter()
        .chain(windows_cache.map(|cache| cache.join("npm-cache/_npx")))
        .collect()
}

fn npx_bins(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut bins: Vec<(std::time::SystemTime, PathBuf)> = roots
        .into_iter()
        .filter_map(|root| std::fs::read_dir(root).ok())
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let bin = entry.path().join("node_modules/.bin");
            let modified = entry.metadata().and_then(|meta| meta.modified()).ok()?;
            bin.is_dir().then_some((modified, bin))
        })
        .collect();
    bins.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    bins.into_iter().map(|(_, bin)| bin).collect()
}

pub fn find_on_path(binary: &str) -> Option<PathBuf> {
    search_in(&search_path()?, binary)
}

pub fn find_in_dir(dir: &std::path::Path, binary: &str) -> Option<PathBuf> {
    candidate_names(binary)
        .into_iter()
        .map(|name| dir.join(name))
        .find(|candidate| candidate.is_file())
}

pub fn search_in(paths: &OsStr, binary: &str) -> Option<PathBuf> {
    // A relative entry (`""`, meaning cwd, or `bin`) names no fixed directory —
    // it resolves against whichever cwd is current, so it is never a place to
    // pick up a binary.
    std::env::split_paths(paths)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            candidate_names(binary)
                .into_iter()
                .map(move |name| dir.join(name))
        })
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &std::path::Path) -> bool {
    path.is_file()
}

#[cfg(not(windows))]
fn candidate_names(binary: &str) -> Vec<String> {
    vec![binary.to_string()]
}

#[cfg(windows)]
fn candidate_names(binary: &str) -> Vec<String> {
    if std::path::Path::new(binary).extension().is_some() {
        return vec![binary.to_string()];
    }
    let pathext = std::env::var("PATHEXT").unwrap_or_default();
    let names: Vec<String> = pathext
        .split(';')
        .map(str::trim)
        .filter(|ext| ext.starts_with('.'))
        .map(|ext| format!("{binary}{}", ext.to_ascii_lowercase()))
        .collect();
    if names.is_empty() {
        return [".com", ".exe", ".bat", ".cmd"]
            .iter()
            .map(|ext| format!("{binary}{ext}"))
            .collect();
    }
    names
}

pub fn export_to(mut set: impl FnMut(&'static str, &OsString)) {
    let Some(vars) = OVERRIDE.get() else {
        return;
    };
    for key in IMPORTED.iter().filter(|key| **key != "PATH") {
        if let Some(value) = vars.get(key) {
            set(key, value);
        }
    }
}

const APPIMAGE_RUNTIME_VARS: [&str; 13] = [
    "LD_LIBRARY_PATH",
    "GDK_BACKEND",
    "GDK_PIXBUF_MODULE_FILE",
    "GI_TYPELIB_PATH",
    "GIO_EXTRA_MODULES",
    "GIO_MODULE_DIR",
    "GSETTINGS_SCHEMA_DIR",
    "GTK_DATA_PREFIX",
    "GTK_EXE_PREFIX",
    "GTK_IM_MODULE_FILE",
    "GTK_PATH",
    "GTK_THEME",
    "XDG_DATA_DIRS",
];

pub fn host_gui_env() -> Vec<(&'static str, Option<OsString>)> {
    APPIMAGE_RUNTIME_VARS
        .iter()
        .filter_map(|var| {
            let saved = std::env::var_os(format!("ORX_HOST_{var}"))?;
            let saved = saved.to_str()?;
            Some((*var, saved.strip_prefix('=').map(OsString::from)))
        })
        .collect()
}

pub fn restore_host_gui_env(command: &mut std::process::Command) {
    for (var, value) in host_gui_env() {
        match value {
            Some(value) => command.env(var, value),
            None => command.env_remove(var),
        };
    }
}

/// Install the probe's answer; the first call wins. Deliberately not
/// `env::set_var` — app mode enters inside an already-running tokio runtime,
/// where mutating the process environment races every live thread.
#[cfg(unix)]
pub fn set(vars: HashMap<&'static str, OsString>) {
    let _ = OVERRIDE.set(vars);
}

pub fn parse_probe(stdout: &str, marker: &str) -> Option<HashMap<&'static str, OsString>> {
    let mut fences = stdout.split(marker);
    let payload = fences.nth(1)?;
    fences.next()?;

    let vars: HashMap<&'static str, OsString> = IMPORTED
        .iter()
        .zip(payload.split('\0'))
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| (*key, OsString::from(value)))
        .collect();
    let path = vars.get("PATH")?;
    std::env::split_paths(path)
        .any(|dir| dir.is_absolute())
        .then_some(vars)
}

pub fn child_path() -> Option<std::ffi::OsString> {
    let mut path = orx_bin_dir()?.into_os_string();
    if let Some(existing) = search_path().filter(|p| !p.is_empty()) {
        path.push(PATH_LIST_SEPARATOR);
        path.push(existing);
    }
    Some(path)
}

pub fn prepare_env(cmd: &mut tokio::process::Command) {
    if let Some(path) = child_path() {
        cmd.env("PATH", path);
    }
    restore_host_gui_env(cmd.as_std_mut());
    for (key, value) in crate::config::list_synced_env() {
        if var(&key).is_none() {
            cmd.env(key, value);
        }
    }
    prepare_sharing_env(cmd);
    cmd.env("DISABLE_AUTOUPDATER", "1");
    cmd.env_remove("ORX_INVOCATION_CONTEXT");
}

pub fn orx_bin_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // A rebuild under a live `orx up` leaves current_exe unresolvable on Linux;
    // the un-canonicalized path still names the right directory.
    let exe = crate::paths::canonicalize(&exe).unwrap_or(exe);
    exe.parent()
        .filter(|dir| dir.is_absolute() && !dir.to_string_lossy().contains(PATH_LIST_SEPARATOR))
        .map(std::path::Path::to_path_buf)
}

pub fn prepare_sharing_env(cmd: &mut tokio::process::Command) {
    cmd.env_remove("ORX_SSH_PROBE");
    #[cfg(unix)]
    cmd.env("ORX_SSH_CONTROL_DIR", control_dir());
    #[cfg(not(unix))]
    cmd.env_remove("ORX_SSH_CONTROL_DIR");
}

/// Keep sockets out of config paths, which can exceed macOS's 104-byte limit.
#[cfg(unix)]
pub fn control_dir() -> PathBuf {
    control_dir_for(&crate::config::config_dir())
}

#[cfg(unix)]
pub fn control_dir_for(config_dir: &std::path::Path) -> PathBuf {
    use std::hash::{Hash as _, Hasher as _};

    // SAFETY: geteuid takes no arguments, cannot fail and touches no memory.
    let uid = unsafe { libc::geteuid() };
    let mut namespace = std::collections::hash_map::DefaultHasher::new();
    config_dir.hash(&mut namespace);
    PathBuf::from("/tmp").join(format!("orx-ssh-{uid}-{:08x}", namespace.finish() as u32))
}

#[cfg(windows)]
pub fn portable_git_base() -> Option<PathBuf> {
    crate::config::data_local_dir().map(|dir| dir.join("OpenResearch"))
}

#[cfg(windows)]
pub fn portable_git_cmd_dir() -> Option<PathBuf> {
    let dir = portable_git_base()?.join("PortableGit").join("cmd");
    dir.join("git.exe").is_file().then_some(dir)
}

pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
