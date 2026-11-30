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

#![cfg_attr(
    any(all(target_os = "linux", feature = "desktop"), target_os = "macos"),
    expect(
        clippy::let_underscore_must_use,
        reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
    )
)]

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
    let value = OVERRIDE
        .get()
        .and_then(|vars| vars.get(key).cloned())
        .or_else(|| std::env::var_os(key));
    #[cfg(test)]
    if value
        .as_deref()
        .is_some_and(|value| crate::config::developers_home(key, value))
    {
        return None;
    }
    value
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
#[cfg(any(windows, test))]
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
/// the real binary behind a symlink composes with `resolve_symlinks`. Under test
/// a copy outside the test's temp root is the developer's own and stays unseen.
pub fn installs(binary: &str, own: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let found = every_install(binary, own);
    #[cfg(test)]
    let found = found
        .into_iter()
        .filter(|path| crate::config::contained(path))
        .collect();
    found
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
#[cfg_attr(
    windows,
    expect(
        clippy::disallowed_methods,
        reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
    )
)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_programs_receive_the_sessions_library_path() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        std::env::set_var("LD_LIBRARY_PATH", "/appimage/lib");
        for saved in ["-", "=", "=/host/lib:/drivers"] {
            std::env::set_var("ORX_HOST_LD_LIBRARY_PATH", saved);
            let command = crate::process::command("host-program");
            let setting = command
                .get_envs()
                .find(|(key, _)| *key == "LD_LIBRARY_PATH")
                .expect("library path is restored");
            assert_eq!(setting.1, saved.strip_prefix('=').map(std::ffi::OsStr::new));
        }
    }

    #[test]
    fn an_agent_on_path_outside_the_test_root_is_never_resolved() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        let root = std::env::temp_dir();
        let outside = root
            .parent()
            .unwrap()
            .join(format!("orx-agent-outside-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&outside).unwrap();
        let agent = outside.join(if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        });
        std::fs::write(&agent, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::env::set_var("PATH", &outside);

        let found = installs("claude", []);
        std::fs::remove_dir_all(&outside).unwrap();

        assert!(!found.contains(&agent), "{found:?}");
    }

    #[test]
    fn a_tool_off_path_is_found_in_its_own_install_dir() {
        let dir = crate::local::git::TemporaryDirectory::new("orx-installs").unwrap();
        let own = || [dir.path().to_path_buf()];
        assert!(installs("orx-install-probe", own()).is_empty());
        std::fs::write(dir.path().join(PROBE), "").unwrap();
        assert_eq!(
            installs("orx-install-probe", own()),
            vec![dir.path().join(PROBE)]
        );
    }

    #[test]
    fn npx_runs_are_tried_newest_first_and_empty_ones_skipped() {
        let root = crate::local::git::TemporaryDirectory::new("orx-npx").unwrap();
        let older = root.path().join("older/node_modules/.bin");
        std::fs::create_dir_all(&older).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let newer = root.path().join("newer/node_modules/.bin");
        std::fs::create_dir_all(&newer).unwrap();
        std::fs::create_dir_all(root.path().join("unpacking")).unwrap();

        assert_eq!(
            npx_bins(vec![root.path().to_path_buf()]),
            vec![newer, older]
        );
    }

    #[test]
    fn a_registry_value_ends_at_its_first_nul() {
        let wide: Vec<u16> = "C:\\bin\0stale\0\0".encode_utf16().collect();
        assert_eq!(
            until_nul(&wide),
            "C:\\bin".encode_utf16().collect::<Vec<_>>()
        );
        let bare: Vec<u16> = "C:\\bin".encode_utf16().collect();
        assert_eq!(until_nul(&bare), bare.as_slice());
    }

    const M: &str = "__ORX_ENV_abc123__";

    /// `parse_probe` insists on one absolute PATH entry, and what counts as
    /// absolute differs by platform.
    #[cfg(windows)]
    const PATH_VALUE: &str = r"C:\tools\bin;C:\Windows";
    #[cfg(not(windows))]
    const PATH_VALUE: &str = "/opt/homebrew/bin:/usr/bin";

    fn fenced(payload: &str) -> String {
        format!("nvm loaded\n{M}{payload}{M}")
    }

    /// What a bare `tool` is actually called on disk on each platform.
    #[cfg(windows)]
    const TOOL: &str = "tool.exe";
    #[cfg(not(windows))]
    const TOOL: &str = "tool";

    #[cfg(windows)]
    const PROBE: &str = "orx-install-probe.exe";
    #[cfg(not(windows))]
    const PROBE: &str = "orx-install-probe";

    #[test]
    fn the_search_skips_relative_entries_and_takes_the_first_absolute_hit() {
        let root = std::env::temp_dir().join(format!("orx-path-search-{}", std::process::id()));
        let (early, late) = (root.join("early"), root.join("late"));
        std::fs::create_dir_all(&early).expect("early");
        std::fs::create_dir_all(&late).expect("late");
        std::fs::write(early.join(TOOL), "").expect("early tool");
        std::fs::write(late.join(TOOL), "").expect("late tool");
        #[cfg(unix)]
        for dir in [&early, &late] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.join(TOOL), std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }

        let paths = std::env::join_paths([
            PathBuf::new(),
            PathBuf::from("bin"),
            early.clone(),
            late.clone(),
        ])
        .expect("join");
        assert_eq!(search_in(&paths, "tool"), Some(early.join(TOOL)));
        assert_eq!(search_in(&paths, "absent"), None);

        // A relative entry is rejected even when it does resolve: cargo runs
        // tests from the package root, so `src/main.rs` is a real hit here.
        let relative = std::env::join_paths([PathBuf::from("src")]).expect("join");
        assert_eq!(search_in(&relative, "main.rs"), None);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(early.join(TOOL), std::fs::Permissions::from_mode(0o644))
                .expect("chmod");
            assert_eq!(search_in(&paths, "tool"), Some(late.join(TOOL)));
        }

        std::fs::remove_dir_all(&root).ok();
    }

    /// The harnesses are all looked up by bare name, so an extensionless search
    /// on Windows reports every one of them missing.
    #[cfg(windows)]
    #[test]
    fn the_search_extends_a_bare_name_and_prefers_the_earlier_path_entry() {
        let root = std::env::temp_dir().join(format!("orx-path-ext-{}", std::process::id()));
        let (early, late) = (root.join("early"), root.join("late"));
        std::fs::create_dir_all(&early).expect("early");
        std::fs::create_dir_all(&late).expect("late");
        // Only the later directory holds the `.exe`; the earlier one holds a
        // `.cmd` shim, which PATHEXT orders after it.
        std::fs::write(early.join("claude.cmd"), "").expect("shim");
        std::fs::write(late.join("claude.exe"), "").expect("exe");

        let paths = std::env::join_paths([early.clone(), late.clone()]).expect("join");
        assert_eq!(search_in(&paths, "claude"), Some(early.join("claude.cmd")));
        // An extension already on the name is taken as written, so the `.cmd`
        // sitting earlier on PATH is not a candidate at all.
        assert_eq!(
            search_in(&paths, "claude.exe"),
            Some(late.join("claude.exe"))
        );

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn reads_every_imported_variable() {
        let vars = parse_probe(
            &fenced(&format!(
                "{PATH_VALUE}\0/data\0/cache\0/share\0/config\0/open.db\0/claude\0/secure\0/codex\0"
            )),
            M,
        )
        .unwrap();
        assert_eq!(vars["PATH"], OsString::from(PATH_VALUE));
        assert_eq!(vars["ORX_DATA_DIR"], OsString::from("/data"));
        assert_eq!(vars["ORX_CACHE_DIR"], OsString::from("/cache"));
        assert_eq!(vars["XDG_DATA_HOME"], OsString::from("/share"));
        assert_eq!(vars["XDG_CONFIG_HOME"], OsString::from("/config"));
        assert_eq!(vars["OPENCODE_DB"], OsString::from("/open.db"));
        assert_eq!(vars["CLAUDE_CONFIG_DIR"], OsString::from("/claude"));
        assert_eq!(
            vars["CLAUDE_SECURESTORAGE_CONFIG_DIR"],
            OsString::from("/secure")
        );
        assert_eq!(vars["CODEX_HOME"], OsString::from("/codex"));
    }

    #[test]
    fn unset_variables_are_dropped_so_lookups_fall_through() {
        let vars = parse_probe(&fenced(&format!("{PATH_VALUE}\0\0\0\0\0\0\0\0\0")), M).unwrap();
        assert_eq!(vars["PATH"], OsString::from(PATH_VALUE));
        assert!(!vars.contains_key("ORX_DATA_DIR"));
        assert!(!vars.contains_key("OPENCODE_DB"));
        assert!(!vars.contains_key("CLAUDE_CONFIG_DIR"));
        assert!(!vars.contains_key("CODEX_HOME"));
        assert_eq!(vars.len(), 1);
    }

    #[test]
    fn rejects_truncated_empty_or_pathless_output() {
        assert!(parse_probe("", M).is_none());
        assert!(parse_probe(&format!("{M}/usr/bin\0"), M).is_none());
        assert!(parse_probe(&fenced("\0/data\0\0\0"), M).is_none());
    }

    #[test]
    fn rejects_a_fence_wrapping_the_template_instead_of_its_output() {
        let stdout = format!(r#"+ /bin/sh -c printf "{M}%s\0{M}" "$PATH""#);
        assert!(parse_probe(&stdout, M).is_none());
    }
}
