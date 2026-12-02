//! The slice of the user's shell environment that a Finder-launched app never
//! inherits, and everything that has to agree with a terminal `orx`.
//!
//! A bundle started by launchd gets `PATH=/usr/bin:/bin:/usr/sbin:/sbin` and no
//! shell rc sourced, so without this the app finds no `codex` at all and
//! `claude`/`opencode` only at their installer drop locations, and it resolves
//! its data and config directories to the defaults while the CLI on the same
//! machine uses whatever the user exported. Two OpenResearch installs then
//! disagree about which database they are looking at.
//!
//! App mode on macOS and Linux probes the shell once at startup
//! ([`crate::commands::app`]) and installs the answer here (only PATH if it
//! arrives after startup has moved on); every other entry point falls through
//! to the process environment unchanged. The Linux AppImage also hands host
//! programs the session's GTK settings ([`host_gui_env`]).
//!
//! Scope is orx's own resolution, every child it spawns ([`crate::process`]),
//! and the dashboard's PTY terminals.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Deliberately short. These are the variables whose divergence makes the app
/// and the CLI behave like different installs; credentials reach harness
/// children through `chat::prepare_env` instead.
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

/// Like `env::var_os`, but preferring what the user's shell reported.
pub fn var(key: &str) -> Option<OsString> {
    OVERRIDE
        .get()
        .and_then(|vars| vars.get(key).cloned())
        .or_else(|| std::env::var_os(key))
}

/// The PATH to search for the binaries orx spawns, and to hand its children.
#[cfg(not(windows))]
pub fn search_path() -> Option<OsString> {
    var("PATH")
}

/// The PATH to search, extended by the registry's current PATH so a tool installed
/// while orx runs is found without a restart, then by the Git orx installs.
#[cfg(windows)]
pub fn search_path() -> Option<OsString> {
    let base = var("PATH");
    let mut path = base.clone().unwrap_or_default();
    let mut seen: Vec<String> = std::env::split_paths(&path)
        .map(|dir| path_key(&dir))
        .collect();
    let added = registry_path()
        .into_iter()
        .chain(super::portable_git::cmd_dir())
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

/// Windows paths compare case-insensitively, with or without a trailing separator.
#[cfg(windows)]
fn path_key(dir: &std::path::Path) -> String {
    dir.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_lowercase()
}

/// The machine then user `Path`, as a new process would compose them, expanded.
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

/// A string registry value, with environment variables expanded.
#[cfg(windows)]
pub(crate) fn registry_string(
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
    // Expansion can outgrow the size a first call reports, so retry on ERROR_MORE_DATA.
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

/// What separates PATH entries when composing one for a child.
#[cfg(not(windows))]
pub const PATH_LIST_SEPARATOR: &str = ":";
#[cfg(windows)]
pub const PATH_LIST_SEPARATOR: &str = ";";

/// Where `binary` lives: what detection reports and what [`crate::process`]
/// runs for a bare name.
pub fn find(binary: &str) -> Option<PathBuf> {
    every_install(binary, []).into_iter().next()
}

/// Every copy of the agent `binary` worth trying, best first: the one on PATH,
/// then the directories installers drop CLIs into without putting them on PATH,
/// then the agent's `own` install locations. Only when none has it, `npx`'s
/// cache. The path is returned as it sits in its directory; a caller that needs
/// the real binary behind a symlink composes with `resolve_symlinks`.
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
    // Last, since reading the cache costs a stat for every run it ever kept.
    npx_bins(npx_roots())
        .iter()
        .filter_map(|dir| find_in_dir(dir, binary))
        .collect()
}

/// Where npm keeps `npx` runs by default.
fn npx_roots() -> Vec<PathBuf> {
    let windows_cache = cfg!(windows).then(crate::config::cache_dir).flatten();
    crate::config::home_dir()
        .map(|home| home.join(".npm/_npx"))
        .into_iter()
        .chain(windows_cache.map(|cache| cache.join("npm-cache/_npx")))
        .collect()
}

/// Each `npx` run's `node_modules/.bin`, newest first: `npx -y <pkg>` installs
/// nothing on PATH, and the most recent run is what `npx <pkg>` would start.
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

/// The first `binary` on the search PATH alone.
pub fn find_on_path(binary: &str) -> Option<PathBuf> {
    search_in(&search_path()?, binary)
}

/// Where `binary` lives inside `dir`, trying the PATHEXT spellings a bare name lacks on Windows.
pub fn find_in_dir(dir: &std::path::Path, binary: &str) -> Option<PathBuf> {
    candidate_names(binary)
        .into_iter()
        .map(|name| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// The first `binary` on `paths`, a PATH value.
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

/// Like execvp, pass over a non-executable file so a working binary later on PATH wins.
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

/// The filenames `binary` may have inside one PATH directory, in the order to
/// try them.
#[cfg(not(windows))]
fn candidate_names(binary: &str) -> Vec<String> {
    vec![binary.to_string()]
}

/// Windows executables carry a PATHEXT extension and npm CLIs ship `.cmd` shims, so try those.
#[cfg(windows)]
fn candidate_names(binary: &str) -> Vec<String> {
    // Already extended (`bash.exe`): taken as written, the way cmd.exe does.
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

/// Hand the imported variables to a child process. Every `orx` child re-resolves
/// its directories from its own environment and only app mode ever probes, so
/// without this a supervisor spawned by the app would write to the default
/// store while the app read the user's. PATH is excluded — callers set it
/// themselves, some of them prepending this binary's own directory first.
pub fn export_to(mut set: impl FnMut(&'static str, &OsString)) {
    let Some(vars) = OVERRIDE.get() else {
        return;
    };
    // In `IMPORTED` order: the adopted set is logged at startup, and a stable
    // order keeps that line diffable across launches.
    for key in IMPORTED.iter().filter(|key| **key != "PATH") {
        if let Some(value) = vars.get(key) {
            set(key, value);
        }
    }
}

/// What the Linux AppImage's AppRun overrides for its runtime (keep in step
/// with linux/AppRun, which saves the session's values as `ORX_HOST_<name>`).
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

/// The session's own values (`None`: unset) of what AppRun set for its runtime,
/// for host programs, which fail on the image's schemas. Empty outside the AppImage.
pub fn host_gui_env() -> Vec<(&'static str, Option<OsString>)> {
    APPIMAGE_RUNTIME_VARS
        .iter()
        .filter_map(|var| {
            let saved = std::env::var_os(format!("ORX_HOST_{var}"))?;
            let saved = saved.to_str()?;
            // AppRun writes `=<value>` for a set variable and `-` for an unset one.
            Some((*var, saved.strip_prefix('=').map(OsString::from)))
        })
        .collect()
}

/// [`host_gui_env`], applied to a command about to start a host program.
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
#[cfg(all(desktop_app, unix))]
pub fn set(vars: HashMap<&'static str, OsString>) {
    let _ = OVERRIDE.set(vars);
}

/// Parse the probe's stdout: [`IMPORTED`]'s values in order, NUL-separated,
/// fenced between two `marker`s.
///
/// Requiring PATH to hold an absolute directory is what rejects a garbage or
/// empty capture — including the literal `%s` left behind if the fence ever
/// wraps the `printf` template rather than its output. Empty values mean the
/// variable was unset in the shell and are dropped, so lookups fall through to
/// the process environment.
pub fn parse_probe(stdout: &str, marker: &str) -> Option<HashMap<&'static str, OsString>> {
    let mut fences = stdout.split(marker);
    // `split` always yields a first element; the *third* is what proves the
    // closing fence arrived rather than the probe being cut short.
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
