use std::path::PathBuf;

use crate::error::{Context, Result};

pub fn config_dir() -> PathBuf {
    #[cfg(feature = "test-hooks")]
    let base = test_home().join(".config");
    #[cfg(not(feature = "test-hooks"))]
    let base = crate::shell_env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        });
    base.join("openresearch")
}

pub fn linear_bug_reports_marker() -> PathBuf {
    #[cfg(not(feature = "test-hooks"))]
    if let Some(dir) = std::env::var_os("ORX_SHARED_CONFIG_DIR") {
        return PathBuf::from(dir).join(LINEAR_BUG_REPORTS);
    }
    config_dir().join(LINEAR_BUG_REPORTS)
}

const LINEAR_BUG_REPORTS: &str = "report-bugs-to-linear";

pub fn linear_bug_reports() -> Result<bool> {
    let marker = linear_bug_reports_marker();
    marker
        .try_exists()
        .with_context(|| format!("could not check for {}", marker.display()))
}

pub fn set_linear_bug_reports(enabled: bool) -> Result<()> {
    let marker = linear_bug_reports_marker();
    let written = if enabled {
        marker
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&marker, ""))
    } else {
        match std::fs::remove_file(&marker) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        }
    };
    written.with_context(|| format!("could not update {}", marker.display()))
}

pub use user_dirs::*;

#[cfg(not(feature = "test-hooks"))]
#[allow(clippy::disallowed_methods)]
mod user_dirs {
    use std::path::PathBuf;

    pub fn home_dir() -> Option<PathBuf> {
        dirs::home_dir()
    }

    pub fn cache_dir() -> Option<PathBuf> {
        dirs::cache_dir()
    }

    pub fn data_local_dir() -> Option<PathBuf> {
        dirs::data_local_dir()
    }

    #[cfg(windows)]
    pub fn roaming_config_dir() -> Option<PathBuf> {
        dirs::config_dir()
    }
}

#[cfg(feature = "test-hooks")]
mod user_dirs {
    use super::test_home;
    use std::path::PathBuf;

    pub fn home_dir() -> Option<PathBuf> {
        Some(test_home())
    }

    pub fn cache_dir() -> Option<PathBuf> {
        Some(test_home().join(".cache"))
    }

    pub fn data_local_dir() -> Option<PathBuf> {
        Some(test_home().join(".local/share"))
    }

    #[cfg(windows)]
    pub fn roaming_config_dir() -> Option<PathBuf> {
        Some(test_home().join("AppData/Roaming"))
    }
}

pub fn test_contained(path: PathBuf) -> PathBuf {
    #[cfg(feature = "test-hooks")]
    assert!(
        contained(&path),
        "a test resolved {} outside its temp root {}; give it a fake inside that root, \
         or unset the variable or PATH entry that leads there",
        path.display(),
        test_root().display()
    );
    path
}

pub fn env_path(var: &str) -> Option<PathBuf> {
    let path = crate::shell_env::var(var)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)?;
    #[cfg(feature = "test-hooks")]
    if !contained(&path) {
        return None;
    }
    Some(path)
}

#[cfg(feature = "test-hooks")]
pub fn contained(path: &std::path::Path) -> bool {
    let path = resolved(&std::path::absolute(path).unwrap());
    let parent = std::env::var_os(PARENT_TEST_ROOT).map(PathBuf::from);
    std::iter::once(test_root())
        .chain(parent)
        .any(|root| path.starts_with(resolved(&root)))
}

#[cfg(feature = "test-hooks")]
pub fn test_root() -> PathBuf {
    if std::env::var_os(TEST_CHILD).is_some() {
        std::env::temp_dir()
    } else {
        test_home()
    }
}

#[cfg(feature = "test-hooks")]
pub const PARENT_TEST_ROOT: &str = "ORX_PARENT_TEST_ROOT";

#[cfg(feature = "test-hooks")]
pub const REDIRECT_VARS: [&str; 12] = [
    "ORX_DATA_DIR",
    "ORX_CACHE_DIR",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_DIR",
    "KIMI_CODE_HOME",
    "KIMI_SHARE_DIR",
    "MINIMAX_DATA_DIR",
    "MAVIS_DATA_DIR",
    "ZCODE_HOME",
    "GROK_HOME",
    "GROK_AUTH_PATH",
    "MODAL_CONFIG_PATH",
];

#[cfg(feature = "test-hooks")]
pub const PROVIDER_VARS: [&str; 42] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_MODEL",
    "CLAUDE_CODE_PROMPT_CACHE_TTL",
    "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "OPENROUTER_API_KEY",
    "CURSOR_API_KEY",
    "DEEPSEEK_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GROQ_API_KEY",
    "KIMI_API_KEY",
    "XAI_API_KEY",
    "GROK_AUTH_PROVIDER_COMMAND",
    "GROK_DISABLE_API_KEY_AUTH",
    "GROK_OAUTH2_CLIENT_ID",
    "GROK_OAUTH2_ISSUER",
    "GROK_OIDC_CLIENT_ID",
    "GROK_OIDC_ISSUER",
    "OPENCODE_CONFIG_CONTENT",
    "OPENCODE_PASSWORD",
    "HF_TOKEN",
    "HF_ENDPOINT",
    "ORX_HF_NAMESPACE",
    "MODAL_PROFILE",
    "MODAL_TOKEN_ID",
    "MODAL_TOKEN_SECRET",
    "TINKER_API_KEY",
    "VERCEL_TOKEN",
    "VERCEL_OIDC_TOKEN",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CODEX_THREAD_ID",
    "OPENCODE",
    "CURSOR_AGENT",
    "ORX_CHAT_SESSION_ID",
    "ORX_CHAT_HARNESS",
    "ORX_LOCAL_SESSION",
];

#[cfg(feature = "test-hooks")]
pub fn home_vars(home: &std::path::Path) -> [(&'static str, PathBuf); 15] {
    [
        ("HOME", home.to_owned()),
        ("USERPROFILE", home.to_owned()),
        ("APPDATA", home.join("AppData/Roaming")),
        ("LOCALAPPDATA", home.join("AppData/Local")),
        ("XDG_CONFIG_HOME", home.join(".config")),
        ("XDG_DATA_HOME", home.join(".local/share")),
        ("XDG_CACHE_HOME", home.join(".cache")),
        ("XDG_STATE_HOME", home.join(".local/state")),
        ("HF_HOME", home.join(".cache/huggingface")),
        ("CODEX_HOME", home.join(".codex")),
        ("CLAUDE_CONFIG_DIR", home.join(".claude")),
        ("CLAUDE_SECURESTORAGE_CONFIG_DIR", home.join(".claude")),
        ("CURSOR_CONFIG_DIR", home.join(".cursor")),
        ("CURSOR_DATA_DIR", home.join(".cursor")),
        (
            "OPENCODE_DB",
            home.join(".local/share/opencode/opencode.db"),
        ),
    ]
}

#[cfg(feature = "test-hooks")]
fn resolved(path: &std::path::Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(real) = ancestor.canonicalize() {
            let rest = path.strip_prefix(ancestor).unwrap();
            assert!(
                !rest
                    .components()
                    .any(|part| part == std::path::Component::ParentDir),
                "a test resolved {}, which climbs out of an unresolved path",
                path.display()
            );
            return real.join(rest);
        }
        assert!(
            ancestor.symlink_metadata().is_err(),
            "a test resolved {} through {}, which exists but cannot be resolved",
            path.display(),
            ancestor.display()
        );
    }
    unreachable!("an absolute path has an existing root")
}

pub fn paced(wait: std::time::Duration) -> std::time::Duration {
    if !cfg!(debug_assertions) {
        return wait;
    }
    static SPEEDUP: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let speedup = SPEEDUP.get_or_init(|| {
        std::env::var("ORX_TEST_SPEEDUP")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1)
    });
    wait / (*speedup).max(1)
}

/// Stands in for `$HOME` and the XDG dirs under test: one fresh, existing
/// directory per process, so no test reads or writes the user's config or data.
/// Its name stays short: fixtures nest git objects under it, within Windows' 260-character paths.
#[cfg(feature = "test-hooks")]
static TEST_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(feature = "test-hooks")]
pub fn test_home() -> PathBuf {
    TEST_HOME
        .get_or_init(|| {
            let home = std::env::temp_dir().join(format!(
                "orx-test-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            ));
            std::fs::create_dir_all(&home).unwrap();
            home
        })
        .clone()
}

#[cfg(feature = "test-hooks")]
pub const TEST_CHILD: &str = "ORX_TEST_CHILD";

#[cfg(feature = "test-hooks")]
pub fn in_test_child(cleared: &[&str]) -> bool {
    let thread = std::thread::current();
    let test = thread.name().expect("libtest names each test's thread");
    if std::env::var_os(TEST_CHILD).is_some_and(|child| child == test) {
        return true;
    }
    static IN_PROCESS_ISOLATED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    let multi_thread_runtime = tokio::runtime::Handle::try_current().is_ok_and(|handle| {
        matches!(
            handle.runtime_flavor(),
            tokio::runtime::RuntimeFlavor::MultiThread
        )
    });
    if std::env::var_os("NEXTEST_RUN_ID").is_some()
        && TEST_HOME.get().is_none()
        && !multi_thread_runtime
        && IN_PROCESS_ISOLATED
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .is_ok()
    {
        struct TempDirGuard(PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        thread_local! {
            static IN_PROCESS_TEMP: std::cell::RefCell<Option<TempDirGuard>> =
                const { std::cell::RefCell::new(None) };
        }
        let temp = std::env::temp_dir().join(format!("orx-test-child-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&temp).unwrap();
        IN_PROCESS_TEMP.with(|slot| *slot.borrow_mut() = Some(TempDirGuard(temp.clone())));
        std::env::set_var(TEST_CHILD, test);
        for var in ["TMPDIR", "TMP", "TEMP"] {
            std::env::set_var(var, &temp);
        }
        for (var, path) in home_vars(&temp.join("home")) {
            std::env::set_var(var, path);
        }
        for var in REDIRECT_VARS.iter().chain(&PROVIDER_VARS).chain(cleared) {
            std::env::remove_var(var);
        }
        return true;
    }
    let temp = std::env::temp_dir().join(format!("orx-test-child-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&temp).unwrap();
    let mut command = crate::process::command(std::env::current_exe().unwrap());
    command
        .args(["--include-ignored", "--exact", test])
        .env(TEST_CHILD, test);
    for var in ["TMPDIR", "TMP", "TEMP"] {
        command.env(var, &temp);
    }
    for (var, path) in home_vars(&temp.join("home")) {
        command.env(var, path);
    }
    for var in REDIRECT_VARS.iter().chain(&PROVIDER_VARS).chain(cleared) {
        command.env_remove(var);
    }
    let output = command.output().unwrap();
    let _ = std::fs::remove_dir_all(&temp);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(" 1 passed"),
        "{test} in its child process:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

/// The user-chosen data dir, if one is persisted and non-empty. Consumed by
/// `store::data_dir()` between the `$ORX_DATA_DIR` override and the XDG default.
///
/// `settings.json` (in `config_dir()`, deliberately *outside* the data dir so it
/// can point *at* it without a chicken-and-egg) is owned by `crate::telemetry`,
/// which already guards it with an in-process mutex + cross-process flock +
/// atomic temp-and-rename RMW. We delegate rather than add a second writer — a
/// naive whole-object write here would clobber `installId`/`telemetryDisabled`
/// (and vice-versa). Sync because `store::data_dir()` calls it on every open.
pub fn settings_data_dir() -> Option<PathBuf> {
    crate::settings::persisted_data_dir().map(PathBuf::from)
}

pub fn settings_cache_dir() -> Option<PathBuf> {
    crate::settings::persisted_cache_dir().map(PathBuf::from)
}

/// Look up a var from the box's synced env file (`~/.openresearch/env`, written
/// by the api's env sync). Needed because non-interactive shells never source
/// it via .bashrc (Ubuntu's interactive guard returns first), so an agent's
/// `orx` can't rely on the process environment alone. Parses only the exact
/// format the api writes: `export KEY='value'` with `\` doubled and `'`
/// written as `'\''`.
pub fn synced_env_var(key: &str) -> Option<String> {
    let path = home_dir()?.join(".openresearch").join("env");
    let content = std::fs::read_to_string(path).ok()?;
    let prefix = format!("export {key}='");
    for line in content.lines() {
        let Some(rest) = line.strip_prefix(&prefix) else {
            continue;
        };
        let Some(escaped) = rest.strip_suffix('\'') else {
            continue;
        };
        let value = escaped.replace(r"'\''", "'").replace(r"\\", r"\");
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

pub fn list_synced_env() -> Vec<(String, String)> {
    let Some(path) = home_dir().map(|h| h.join(".openresearch").join("env")) else {
        return Vec::new();
    };
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in content.lines() {
        let Some(rest) = line.strip_prefix("export ") else {
            continue;
        };
        let Some((key, quoted)) = rest.split_once('=') else {
            continue;
        };
        let Some(escaped) = quoted.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) else {
            continue;
        };
        let value = escaped.replace(r"'\''", "'").replace(r"\\", r"\");
        if !key.is_empty() && !value.is_empty() {
            out.push((key.to_string(), value));
        }
    }
    out
}

pub fn remove_synced_env_var(key: &str) -> Result<()> {
    let Some(path) = home_dir().map(|h| h.join(".openresearch").join("env")) else {
        return Ok(());
    };
    let Ok(existing) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let prefix = format!("export {key}=");
    let lines: Vec<&str> = existing
        .lines()
        .filter(|l| !l.starts_with(&prefix))
        .collect();
    let body = if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    };
    std::fs::write(&path, body)?;
    Ok(())
}

pub fn write_synced_env_var(key: &str, value: &str) -> Result<()> {
    write_synced_env_vars(&[(key, value)])
}

pub fn write_synced_env_vars(values: &[(&str, &str)]) -> Result<()> {
    use anyhow::anyhow;
    let dir = home_dir()
        .ok_or_else(|| anyhow!("no home directory"))?
        .join(".openresearch");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("env");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    for (key, value) in values {
        let escaped = value.replace('\\', r"\\").replace('\'', r"'\''");
        let new_line = format!("export {key}='{escaped}'");
        let prefix = format!("export {key}=");
        let mut replaced = false;
        lines.retain_mut(|line| {
            if !line.starts_with(&prefix) {
                return true;
            }
            if replaced {
                return false;
            }
            *line = new_line.clone();
            replaced = true;
            true
        });
        if !replaced {
            lines.push(new_line);
        }
    }
    let body = format!("{}\n", lines.join("\n"));
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&path)?.write_all(body.as_bytes())?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn cache_root() -> PathBuf {
    crate::shell_env::var("ORX_CACHE_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(settings_cache_dir)
        .unwrap_or_else(|| {
            home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".cache")
                .join("openresearch")
        })
}
