use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::fs;

use crate::error::{Context, Result};

pub fn default_api_url() -> String {
    std::env::var("OPENRESEARCH_API_URL")
        .unwrap_or_else(|_| "https://api.openresearch.sh".to_string())
}

pub fn alphaxiv_api_url() -> String {
    std::env::var("ALPHAXIV_API_URL").unwrap_or_else(|_| "https://api.alphaxiv.org".to_string())
}

pub fn alphaxiv_web_url() -> String {
    std::env::var("ALPHAXIV_WEB_URL").unwrap_or_else(|_| "https://www.alphaxiv.org".to_string())
}

pub fn openalex_api_url() -> String {
    std::env::var("OPENALEX_API_URL").unwrap_or_else(|_| "https://api.openalex.org".to_string())
}

pub fn biorxiv_api_url() -> String {
    std::env::var("BIORXIV_API_URL").unwrap_or_else(|_| "https://api.biorxiv.org".to_string())
}

pub fn pubmed_api_url() -> String {
    std::env::var("PUBMED_API_URL")
        .unwrap_or_else(|_| "https://eutils.ncbi.nlm.nih.gov/entrez/eutils".to_string())
}

pub fn ncbi_email() -> String {
    std::env::var("NCBI_EMAIL").unwrap_or_else(|_| "orx@alphaxiv.org".to_string())
}

/// No default: OpenAlex has pooled keyless requests by `mailto`, so a shared
/// address would put every orx install on one daily budget.
pub fn openalex_mailto() -> Option<String> {
    std::env::var("OPENALEX_MAILTO")
        .ok()
        .filter(|v| !v.trim().is_empty())
}

pub fn openalex_api_key() -> Option<String> {
    std::env::var("OPENALEX_API_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Credentials {
    #[serde(rename = "apiUrl")]
    pub api_url: String,
    pub token: String,
}

pub(crate) fn config_dir() -> PathBuf {
    #[cfg(test)]
    let base = test_home().join(".config");
    #[cfg(not(test))]
    let base = crate::local::shell_env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        });
    base.join("openresearch")
}

pub(crate) fn linear_bug_reports_marker() -> PathBuf {
    #[cfg(not(test))]
    if let Some(dir) = std::env::var_os("ORX_SHARED_CONFIG_DIR") {
        return PathBuf::from(dir).join(LINEAR_BUG_REPORTS);
    }
    config_dir().join(LINEAR_BUG_REPORTS)
}

const LINEAR_BUG_REPORTS: &str = "report-bugs-to-linear";

pub(crate) fn linear_bug_reports() -> Result<bool> {
    let marker = linear_bug_reports_marker();
    marker
        .try_exists()
        .with_context(|| format!("could not check for {}", marker.display()))
}

pub(crate) fn set_linear_bug_reports(enabled: bool) -> Result<()> {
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

pub(crate) use user_dirs::*;

#[cfg(not(test))]
#[allow(clippy::disallowed_methods)]
mod user_dirs {
    use std::path::PathBuf;

    pub(crate) fn home_dir() -> Option<PathBuf> {
        dirs::home_dir()
    }

    pub(crate) fn cache_dir() -> Option<PathBuf> {
        dirs::cache_dir()
    }

    pub(crate) fn data_local_dir() -> Option<PathBuf> {
        dirs::data_local_dir()
    }

    #[cfg(windows)]
    pub(crate) fn roaming_config_dir() -> Option<PathBuf> {
        dirs::config_dir()
    }
}

#[cfg(test)]
mod user_dirs {
    use super::test_home;
    use std::path::PathBuf;

    pub(crate) fn home_dir() -> Option<PathBuf> {
        Some(test_home())
    }

    pub(crate) fn cache_dir() -> Option<PathBuf> {
        Some(test_home().join(".cache"))
    }

    pub(crate) fn data_local_dir() -> Option<PathBuf> {
        Some(test_home().join(".local/share"))
    }

    #[cfg(windows)]
    pub(crate) fn roaming_config_dir() -> Option<PathBuf> {
        Some(test_home().join("AppData/Roaming"))
    }
}

pub(crate) fn test_contained(path: PathBuf) -> PathBuf {
    #[cfg(test)]
    assert!(
        contained(&path),
        "a test resolved {} outside its temp root {}; give it a fake inside that root, \
         or unset the variable or PATH entry that leads there",
        path.display(),
        test_root().display()
    );
    path
}

pub(crate) fn env_path(var: &str) -> Option<PathBuf> {
    let path = crate::local::shell_env::var(var)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)?;
    #[cfg(test)]
    if !contained(&path) {
        return None;
    }
    Some(path)
}

pub(crate) fn ssh_config() -> PathBuf {
    if let Some(config) = env_path("ORX_SSH_CONFIG") {
        return config;
    }
    static GENERATED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    GENERATED
        .get_or_init(|| {
            crate::jobs::ssh::hosts::config_file(!cfg!(test)).unwrap_or_else(|error| {
                eprintln!("orx: {error:#}");
                config_dir().join("ssh").join("config")
            })
        })
        .clone()
}

#[cfg(test)]
pub(crate) fn contained(path: &std::path::Path) -> bool {
    let path = resolved(&std::path::absolute(path).unwrap());
    let parent = std::env::var_os(PARENT_TEST_ROOT).map(PathBuf::from);
    std::iter::once(test_root())
        .chain(parent)
        .any(|root| path.starts_with(resolved(&root)))
}

#[cfg(test)]
pub(crate) fn test_root() -> PathBuf {
    if std::env::var_os(TEST_CHILD).is_some() {
        std::env::temp_dir()
    } else {
        test_home()
    }
}

#[cfg(test)]
pub(crate) const PARENT_TEST_ROOT: &str = "ORX_PARENT_TEST_ROOT";

#[cfg(test)]
pub(crate) const REDIRECT_VARS: [&str; 12] = [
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

#[cfg(test)]
pub(crate) const PROVIDER_VARS: [&str; 42] = [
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

#[cfg(test)]
pub(crate) fn home_vars(home: &std::path::Path) -> [(&'static str, PathBuf); 15] {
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

#[cfg(test)]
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

pub(crate) fn paced(wait: std::time::Duration) -> std::time::Duration {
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
#[cfg(test)]
static TEST_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn test_home() -> PathBuf {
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

#[cfg(test)]
pub(crate) const TEST_CHILD: &str = "ORX_TEST_CHILD";

#[cfg(test)]
pub(crate) fn in_test_child(cleared: &[&str]) -> bool {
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

fn credentials_path() -> PathBuf {
    config_dir().join("credentials.json")
}

pub fn credentials_present() -> std::io::Result<bool> {
    credentials_path().try_exists()
}

pub async fn load_credentials() -> Result<Option<Credentials>> {
    let path = credentials_path();
    let raw = match fs::read_to_string(&path).await {
        Ok(raw) => raw,
        Err(_) => return Ok(None),
    };
    match serde_json::from_str::<Credentials>(&raw) {
        Ok(creds) if !creds.api_url.is_empty() && !creds.token.is_empty() => Ok(Some(creds)),
        _ => Ok(None),
    }
}

pub async fn openresearch_api_url() -> String {
    match load_credentials().await {
        Ok(Some(creds)) => creds.api_url,
        _ => default_api_url(),
    }
}

pub async fn save_credentials(creds: &Credentials) -> Result<()> {
    let path = credentials_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).await?;
    }
    let body = format!("{}\n", serde_json::to_string_pretty(creds)?);
    fs::write(&path, body).await?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        fs::set_permissions(&path, perms).await?;
    }

    Ok(())
}

pub async fn clear_credentials() -> Result<()> {
    match fs::remove_file(credentials_path()).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Where the Overleaf Git authentication token and session cookie live. Deliberately *not*
/// `~/.openresearch/env`: `list_synced_env` fans that file out to every compute
/// backend and into the agent's environment, and nothing off this machine
/// pushes to Overleaf.
fn overleaf_credentials_path() -> PathBuf {
    config_dir().join("overleaf.json")
}

#[derive(Default, Serialize, Deserialize)]
struct OverleafCredentials {
    #[serde(default)]
    token: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    session_host: String,
}

fn overleaf_credentials() -> OverleafCredentials {
    std::fs::read_to_string(overleaf_credentials_path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_overleaf_credentials(credentials: &OverleafCredentials) -> Result<()> {
    let path = overleaf_credentials_path();
    if credentials.token.is_empty() && credentials.session.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        };
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(credentials)?;
    std::fs::write(&path, format!("{body}\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn non_empty(value: String) -> Option<String> {
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

pub fn overleaf_token() -> Option<String> {
    non_empty(overleaf_credentials().token)
}

pub fn set_overleaf_token(token: &str) -> Result<()> {
    let mut credentials = overleaf_credentials();
    credentials.token = token.to_string();
    save_overleaf_credentials(&credentials)
}

pub fn clear_overleaf_token() -> Result<()> {
    let mut credentials = overleaf_credentials();
    credentials.token.clear();
    save_overleaf_credentials(&credentials)
}

pub fn overleaf_session() -> Option<(String, String)> {
    let credentials = overleaf_credentials();
    let session = non_empty(credentials.session)?;
    let host = non_empty(credentials.session_host)?;
    Some((host, session))
}

pub fn set_overleaf_session(host: &str, session: &str) -> Result<()> {
    let mut credentials = overleaf_credentials();
    credentials.session = session.to_string();
    credentials.session_host = host.to_string();
    save_overleaf_credentials(&credentials)
}

pub fn clear_overleaf_session() -> Result<()> {
    let mut credentials = overleaf_credentials();
    credentials.session.clear();
    credentials.session_host.clear();
    save_overleaf_credentials(&credentials)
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
    crate::telemetry::persisted_data_dir().map(PathBuf::from)
}

#[cfg(desktop_app)]
pub fn desktop_zoom_percent() -> i32 {
    crate::telemetry::load_settings()
        .and_then(|settings| settings.desktop_zoom_percent)
        .filter(|percent| (50..=200).contains(percent))
        .unwrap_or(100)
}

#[cfg(desktop_app)]
pub fn set_desktop_zoom_percent(percent: i32) -> Result<()> {
    crate::telemetry::mutate_settings(|settings| settings.desktop_zoom_percent = Some(percent))?;
    Ok(())
}

pub fn settings_cache_dir() -> Option<PathBuf> {
    crate::telemetry::persisted_cache_dir().map(PathBuf::from)
}

pub fn set_settings_data_dir(data_dir: Option<String>) -> Result<()> {
    crate::telemetry::set_persisted_data_dir(data_dir)?;
    Ok(())
}

pub fn compute_default() -> Option<(String, Option<String>)> {
    crate::telemetry::compute_default()
}

pub fn set_compute_default(backend: Option<String>, flavor: Option<String>) -> Result<()> {
    crate::telemetry::set_compute_default(backend, flavor)?;
    Ok(())
}

pub fn disabled_lit_sources() -> Vec<String> {
    crate::telemetry::disabled_lit_sources()
}

pub fn github_for_new_projects() -> bool {
    crate::telemetry::github_for_new_projects()
}

pub fn set_github_for_new_projects(enabled: bool) -> Result<()> {
    crate::telemetry::set_github_for_new_projects(enabled)?;
    Ok(())
}

pub fn auto_update_enabled() -> bool {
    crate::telemetry::auto_update_enabled()
}

pub fn set_auto_update_enabled(enabled: bool) -> Result<()> {
    crate::telemetry::set_auto_update_enabled(enabled)?;
    Ok(())
}

pub fn github_default_prompt_seen() -> bool {
    crate::telemetry::github_default_prompt_seen()
}

pub fn set_github_default_prompt_seen(seen: bool) -> Result<()> {
    crate::telemetry::set_github_default_prompt_seen(seen)?;
    Ok(())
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

pub const RUN_ID_ENV: &str = "ORX_RUN_ID";

pub fn saved_project_env(
    store: &crate::store::Store,
    project_id: &str,
) -> Result<std::collections::HashMap<String, String>> {
    Ok(merge_saved_env(store.project_env(project_id)?))
}

pub fn merge_saved_env(
    project_vars: Vec<crate::store::ProjectEnvVar>,
) -> std::collections::HashMap<String, String> {
    let mut env: std::collections::HashMap<_, _> = list_synced_env().into_iter().collect();
    env.extend(project_vars.into_iter().map(|var| (var.key, var.value)));
    env
}

pub fn saved_run_env(
    run: &crate::store::StoredRun,
) -> Result<std::collections::HashMap<String, String>> {
    crate::store::Store::open()
        .and_then(|store| saved_project_env(&store, &run.project_id))
        .with_context(|| {
            format!(
                "Couldn't read project {}'s environment for run {}.",
                run.project_id, run.id
            )
        })
}

pub fn launch_env(
    run: &crate::store::StoredRun,
) -> Result<std::collections::HashMap<String, String>> {
    let mut env = saved_run_env(run)?;
    let context = run_context_env(run, &env);
    env.extend(context);
    if let Ok(token) = crate::jobs::huggingface::resolve_token() {
        env.entry("HF_TOKEN".to_string()).or_insert(token);
    }
    Ok(env)
}

const EXPERIMENT_ENV: &str = "ORX_EXPERIMENT";
const EXPERIMENT_TITLE_ENV: &str = "ORX_EXPERIMENT_TITLE";
const PARENT_EXPERIMENT_ENV: &str = "ORX_PARENT_EXPERIMENT";
const COMMIT_ENV: &str = "ORX_COMMIT";

pub fn run_context_env(
    run: &crate::store::StoredRun,
    saved: &std::collections::HashMap<String, String>,
) -> Vec<(String, String)> {
    use crate::local::trackio::PROJECT;

    let mut env = vec![(RUN_ID_ENV.to_string(), run.id.clone())];
    let trackio_project = saved.get(PROJECT);
    env.extend(trackio_project.map(|project| (PROJECT.to_string(), project.clone())));
    match stored_run_context(run, trackio_project.is_none()) {
        Ok(context) => env.extend(context),
        Err(error) => {
            eprintln!(
                "warning: could not read run {}'s experiment for its environment: {error}",
                run.id
            )
        }
    }
    env
}

fn stored_run_context(
    run: &crate::store::StoredRun,
    needs_trackio_project: bool,
) -> Result<Vec<(String, String)>> {
    let store = crate::store::Store::open()?;
    let mut env = Vec::new();
    if let Some(experiment) = store.get_local_experiment(&run.experiment_id)? {
        let parent = match &experiment.parent_experiment_id {
            Some(id) => store.get_local_experiment(id)?,
            None => None,
        };
        if let Some(parent) = parent {
            env.push((PARENT_EXPERIMENT_ENV.to_string(), parent.slug));
        }
        if let Some(title) = experiment.title.filter(|title| !title.trim().is_empty()) {
            env.push((EXPERIMENT_TITLE_ENV.to_string(), title));
        }
        env.push((EXPERIMENT_ENV.to_string(), experiment.slug));
    }
    if let Some(commit) = run.commit_sha.as_ref().filter(|sha| !sha.is_empty()) {
        env.push((COMMIT_ENV.to_string(), commit.clone()));
    }
    if needs_trackio_project {
        if let Some(project) = store.get_local_project(&run.project_id)? {
            env.push((crate::local::trackio::PROJECT.to_string(), project.slug));
        }
    }
    Ok(env)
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshHostSettings {
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_root: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_remote_runs: bool,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshSettings {
    pub default_host: Option<String>,
    #[serde(default)]
    pub hosts: std::collections::BTreeMap<String, SshHostSettings>,
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

pub fn ssh_settings() -> Result<SshSettings> {
    crate::telemetry::ssh_settings()
}

pub fn set_ssh_host(host: String, options: SshHostSettings) -> Result<()> {
    crate::jobs::ssh::validate_host_options(&options)?;
    crate::telemetry::set_ssh_host(host, options)?;
    Ok(())
}

pub fn set_ssh_default(host: Option<String>) -> Result<()> {
    crate::telemetry::set_ssh_default(host)?;
    Ok(())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
