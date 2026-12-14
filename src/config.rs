use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::fs;

use system::config::{config_dir, env_path, home_dir};
use system::error::{Context, Result};
use system::settings::{SshHostSettings, SshSettings};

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

#[cfg(desktop_app)]
pub fn desktop_zoom_percent() -> i32 {
    system::settings::load_settings()
        .and_then(|settings| settings.desktop_zoom_percent)
        .filter(|percent| (50..=200).contains(percent))
        .unwrap_or(100)
}

#[cfg(desktop_app)]
pub fn set_desktop_zoom_percent(percent: i32) -> Result<()> {
    system::settings::mutate_settings(|settings| settings.desktop_zoom_percent = Some(percent))?;
    Ok(())
}

pub fn settings_cache_dir() -> Option<PathBuf> {
    system::settings::persisted_cache_dir().map(PathBuf::from)
}

pub fn set_settings_data_dir(data_dir: Option<String>) -> Result<()> {
    system::settings::set_persisted_data_dir(data_dir)?;
    Ok(())
}

pub fn compute_default() -> Option<(String, Option<String>)> {
    system::settings::compute_default()
}

pub fn set_compute_default(backend: Option<String>, flavor: Option<String>) -> Result<()> {
    system::settings::set_compute_default(backend, flavor)?;
    Ok(())
}

pub fn disabled_lit_sources() -> Vec<String> {
    system::settings::disabled_lit_sources()
}

pub fn github_for_new_projects() -> bool {
    system::settings::github_for_new_projects()
}

pub fn set_github_for_new_projects(enabled: bool) -> Result<()> {
    system::settings::set_github_for_new_projects(enabled)?;
    Ok(())
}

pub fn auto_update_enabled() -> bool {
    system::settings::auto_update_enabled()
}

pub fn set_auto_update_enabled(enabled: bool) -> Result<()> {
    system::settings::set_auto_update_enabled(enabled)?;
    Ok(())
}

pub fn github_default_prompt_seen() -> bool {
    system::settings::github_default_prompt_seen()
}

pub fn set_github_default_prompt_seen(seen: bool) -> Result<()> {
    system::settings::set_github_default_prompt_seen(seen)?;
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

pub fn ssh_settings() -> Result<SshSettings> {
    system::settings::ssh_settings()
}

pub fn set_ssh_host(host: String, options: SshHostSettings) -> Result<()> {
    system::settings::validate_host_options(&options)?;
    system::settings::set_ssh_host(host, options)?;
    Ok(())
}

pub fn set_ssh_default(host: Option<String>) -> Result<()> {
    system::settings::set_ssh_default(host)?;
    Ok(())
}
