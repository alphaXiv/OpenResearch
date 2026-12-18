use std::path::PathBuf;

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

pub use user_dirs::*;

#[allow(clippy::disallowed_methods)]
mod user_dirs {
    use std::path::PathBuf;

    #[cfg(feature = "test-hooks")]
    fn test_home() -> Option<PathBuf> {
        Some(super::test_home())
    }

    #[cfg(not(feature = "test-hooks"))]
    fn test_home() -> Option<PathBuf> {
        None
    }

    pub fn home_dir() -> Option<PathBuf> {
        test_home().or_else(dirs::home_dir)
    }

    pub fn cache_dir() -> Option<PathBuf> {
        test_home()
            .map(|home| home.join(".cache"))
            .or_else(dirs::cache_dir)
    }

    pub fn data_local_dir() -> Option<PathBuf> {
        test_home()
            .map(|home| home.join(".local/share"))
            .or_else(dirs::data_local_dir)
    }

    #[cfg(windows)]
    pub fn roaming_config_dir() -> Option<PathBuf> {
        test_home()
            .map(|home| home.join("AppData/Roaming"))
            .or_else(dirs::config_dir)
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

pub fn cache_root() -> PathBuf {
    crate::shell_env::var("ORX_CACHE_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            crate::settings::read_for_paths()?
                .cache_dir()
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| {
            crate::config::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".cache")
                .join("openresearch")
        })
}
