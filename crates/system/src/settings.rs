use std::path::PathBuf;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::error::{anyhow, bail, Result};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_zoom_percent: Option<i32>,
    #[serde(default)]
    pub acp_harnesses: Vec<AcpDefinition>,
    #[serde(default)]
    pub ssh: SshSettings,
    #[serde(default)]
    pub install_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_click_id: Option<String>,
    #[serde(default)]
    pub telemetry_disabled: Option<bool>,
    #[serde(default)]
    pub data_dir: Option<String>,
    #[serde(default)]
    pub cache_dir: Option<String>,
    #[serde(default)]
    pub orx_binary_path: Option<String>,
    #[serde(default)]
    pub default_backend: Option<String>,
    #[serde(default)]
    pub default_flavor: Option<String>,
    #[serde(default)]
    pub research_areas: Vec<String>,
    #[serde(default)]
    pub other_area: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub linked_papers: Vec<ProfilePaper>,
    #[serde(default)]
    pub github_for_new_projects: Option<bool>,
    #[serde(default)]
    pub github_default_prompt_seen: Option<bool>,
    #[serde(default)]
    pub claude_root_full_access: Option<bool>,
    #[serde(default)]
    pub disabled_lit_sources: Vec<String>,
    #[serde(default)]
    pub auto_update: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_remotes: Vec<String>,
    /// Raw, so a channel added by a newer orx reads as this build's channel
    /// instead of making the whole file unreadable.
    #[serde(default)]
    update_channel: Option<serde_json::Value>,
    #[serde(default)]
    pub first_action_reported: Vec<String>,
    #[serde(default)]
    pub dashboard_locale: Option<String>,
    #[serde(default)]
    pub harness_snapshot: Option<InitialSnapshot>,
    #[serde(default)]
    pub acp_harness_snapshot: Option<InitialSnapshot>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePaper {
    pub paper_id: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResearchProfile {
    #[serde(default)]
    pub research_areas: Vec<String>,
    #[serde(default)]
    pub other_area: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub papers: Vec<ProfilePaper>,
}

pub fn persisted_data_dir() -> Option<String> {
    load_settings()
        .and_then(|s| s.data_dir)
        .filter(|s| !s.is_empty())
}

pub fn persisted_cache_dir() -> Option<String> {
    load_settings()
        .and_then(|s| s.cache_dir)
        .filter(|s| !s.is_empty())
}

pub fn set_persisted_data_dir(data_dir: Option<String>) -> std::io::Result<()> {
    mutate_settings(|s| s.data_dir = data_dir.filter(|v| !v.is_empty()))
}

pub fn compute_default() -> Option<(String, Option<String>)> {
    let s = load_settings()?;
    let backend = s.default_backend.filter(|b| !b.is_empty())?;
    Some((backend, s.default_flavor.filter(|f| !f.is_empty())))
}

pub fn set_compute_default(backend: Option<String>, flavor: Option<String>) -> std::io::Result<()> {
    mutate_settings(|s| {
        s.default_backend = backend.filter(|b| !b.is_empty());
        s.default_flavor = if s.default_backend.is_some() {
            flavor.filter(|f| !f.is_empty())
        } else {
            None
        };
    })
}

pub fn load_profile() -> ResearchProfile {
    let s = load_settings().unwrap_or_default();
    ResearchProfile {
        research_areas: s.research_areas,
        other_area: s.other_area.filter(|value| !value.trim().is_empty()),
        background: s.background.filter(|value| !value.trim().is_empty()),
        papers: s.linked_papers,
    }
}

pub fn set_profile(profile: ResearchProfile) -> std::io::Result<()> {
    mutate_settings(|s| {
        s.research_areas = profile.research_areas;
        s.other_area = profile.other_area.filter(|value| !value.is_empty());
        s.background = profile.background.filter(|value| !value.is_empty());
        let mut stored = std::mem::take(&mut s.linked_papers);
        s.linked_papers = profile
            .papers
            .into_iter()
            .map(|mut paper| {
                paper.unknown = stored
                    .iter_mut()
                    .find(|old| old.paper_id == paper.paper_id)
                    .map(|old| std::mem::take(&mut old.unknown))
                    .unwrap_or_default();
                paper
            })
            .collect();
    })
}

pub fn disabled_lit_sources() -> Vec<String> {
    load_settings()
        .map(|s| s.disabled_lit_sources)
        .unwrap_or_default()
}

pub fn set_disabled_lit_sources(disabled: Vec<String>) -> std::io::Result<()> {
    mutate_settings(|s| s.disabled_lit_sources = disabled)
}

pub fn github_for_new_projects() -> bool {
    load_settings()
        .and_then(|settings| settings.github_for_new_projects)
        .unwrap_or(false)
}

pub fn set_github_for_new_projects(enabled: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.github_for_new_projects = Some(enabled))
}

pub fn auto_update_enabled() -> bool {
    load_settings()
        .and_then(|settings| settings.auto_update)
        .unwrap_or(true)
}

pub fn set_auto_update_enabled(enabled: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.auto_update = Some(enabled))
}

pub fn stored_update_channel() -> Option<ReleaseChannel> {
    load_settings()
        .and_then(|settings| settings.update_channel)
        .and_then(|channel| serde_json::from_value(channel).ok())
}

pub fn set_update_channel(channel: ReleaseChannel) -> std::io::Result<()> {
    mutate_settings(|settings| settings.update_channel = Some(serde_json::json!(channel)))
}

pub fn github_default_prompt_seen() -> bool {
    load_settings()
        .and_then(|settings| settings.github_default_prompt_seen)
        .unwrap_or(false)
}

pub fn set_github_default_prompt_seen(seen: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.github_default_prompt_seen = Some(seen))
}

pub fn claude_root_full_access() -> bool {
    load_settings()
        .and_then(|settings| settings.claude_root_full_access)
        .unwrap_or(false)
}

pub fn set_claude_root_full_access(allowed: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.claude_root_full_access = Some(allowed))
}

pub fn dashboard_locale() -> Option<String> {
    load_settings().and_then(|settings| settings.dashboard_locale)
}

pub fn set_dashboard_locale(locale: &str) -> std::io::Result<()> {
    if dashboard_locale().as_deref() == Some(locale) {
        return Ok(());
    }
    mutate_settings(|settings| settings.dashboard_locale = Some(locale.to_string()))
}

fn settings_path() -> PathBuf {
    crate::config::config_dir().join("settings.json")
}

pub fn ssh_settings() -> Result<SshSettings> {
    let raw = match std::fs::read_to_string(settings_path()) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.into()),
    };
    let settings: Settings =
        serde_json::from_str(&raw).map_err(|error| anyhow!("Cannot read SSH settings: {error}"))?;
    for options in settings.ssh.hosts.values() {
        validate_host_options(options)?;
    }
    Ok(settings.ssh)
}

pub fn set_ssh_host(host: String, options: SshHostSettings) -> std::io::Result<()> {
    mutate_settings(|settings| {
        let stored = settings.ssh.hosts.remove(&host);
        let unknown = stored.map(|old| old.unknown).unwrap_or_default();
        settings
            .ssh
            .hosts
            .insert(host, SshHostSettings { unknown, ..options });
    })
}

pub fn set_ssh_default(host: Option<String>) -> std::io::Result<()> {
    mutate_settings(|settings| settings.ssh.default_host = host)
}

/// How reading `settings.json` turned out. The corrupt case is kept distinct
/// from absent so a mutation refuses to clobber a file that might still hold a
/// persisted opt-out we just failed to parse (a torn write, a hand-edit) —
/// otherwise `orx telemetry off` could be silently undone by the next write.
pub enum SettingsState {
    Absent,
    Loaded(Box<Settings>),
    Corrupt,
}

pub fn read_settings_state() -> SettingsState {
    match std::fs::read_to_string(settings_path()) {
        Err(_) => SettingsState::Absent,
        Ok(raw) => match serde_json::from_str::<Settings>(&raw) {
            Ok(s) => SettingsState::Loaded(Box::new(s)),
            Err(_) => SettingsState::Corrupt,
        },
    }
}

pub fn load_settings() -> Option<Settings> {
    match read_settings_state() {
        SettingsState::Loaded(s) => Some(*s),
        _ => None,
    }
}

fn write_settings(settings: &Settings) -> std::io::Result<()> {
    let path = settings_path();
    let Some(parent) = path.parent() else {
        return Err(std::io::Error::other("settings path has no parent"));
    };
    std::fs::create_dir_all(parent)?;
    let body = match serde_json::to_string_pretty(settings) {
        Ok(s) => format!("{s}\n"),
        Err(e) => return Err(std::io::Error::other(e)),
    };
    let tmp = parent.join(format!(".settings.json.{}.tmp", uuid::Uuid::new_v4()));
    if let Err(e) = std::fs::write(&tmp, body) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

static SETTINGS_LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();

fn settings_lock_path() -> PathBuf {
    crate::config::config_dir().join("settings.lock")
}

fn lock_settings_file() -> Option<fd_lock::RwLock<std::fs::File>> {
    let path = settings_lock_path();
    std::fs::create_dir_all(path.parent()?).ok()?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .ok()?;
    Some(fd_lock::RwLock::new(file))
}

pub fn mutate_settings<F: FnOnce(&mut Settings)>(f: F) -> std::io::Result<()> {
    let _guard = SETTINGS_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Best-effort cross-process lock; held for the critical section below.
    // (`settings_flock` owns the file handle; `_flock` is the write guard that
    // borrows it — both must live to end of scope for the lock to hold.)
    let mut settings_flock = lock_settings_file();
    let _flock = settings_flock.as_mut().and_then(|l| l.write().ok());

    let mut settings = match read_settings_state() {
        SettingsState::Absent => Settings::default(),
        SettingsState::Loaded(s) => *s,
        SettingsState::Corrupt => {
            return Err(std::io::Error::other(
                "settings.json is unreadable; refusing to overwrite",
            ));
        }
    };
    f(&mut settings);
    write_settings(&settings)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum BuiltinHarness {
    #[serde(rename = "claude-code")]
    ClaudeCode,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(rename = "cursor")]
    Cursor,
    #[serde(rename = "antigravity")]
    Antigravity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum HarnessId {
    Builtin(BuiltinHarness),
    Other(#[schemars(regex(pattern = "^acp:"))] String),
}

impl From<&str> for HarnessId {
    fn from(id: &str) -> Self {
        serde_json::from_value(serde_json::Value::from(id))
            .unwrap_or_else(|_| Self::Other(id.into()))
    }
}

impl From<String> for HarnessId {
    fn from(id: String) -> Self {
        Self::from(id.as_str())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpDefinition {
    #[schemars(regex(pattern = "^acp:"))]
    pub id: String,
    pub name: String,
    pub executable: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

impl AcpDefinition {
    pub fn validate(&self) -> Result<()> {
        let Some(id) = self.id.strip_prefix("acp:") else {
            bail!("ACP agent IDs must start with acp:");
        };
        uuid::Uuid::parse_str(id)?;
        self.validate_launch()
    }

    pub fn validate_launch(&self) -> Result<()> {
        if self.name.trim().is_empty() || self.name.contains('\0') {
            bail!("Enter a name for the ACP agent");
        }
        if self.executable.trim().is_empty() || self.executable.contains('\0') {
            bail!("Enter an executable command or absolute path");
        }
        let path = std::path::Path::new(&self.executable);
        if !path.is_absolute() && path.components().count() != 1 {
            bail!("Use an executable on PATH or an absolute path");
        }
        if self
            .arguments
            .iter()
            .any(|argument| argument.contains('\0'))
        {
            bail!("Arguments cannot contain null characters");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitialSnapshot {
    pub event_id: String,
    pub payload: serde_json::Value,
    pub queued: bool,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    Stable,
    Canary,
}

pub fn validate_host_options(options: &SshHostSettings) -> Result<()> {
    if let Some(reference) = &options.container {
        validate_container_reference(reference)?;
    }
    if let Some(root) = &options.remote_root {
        validate_remote_root(root)?;
    }
    Ok(())
}

pub fn validate_remote_root(root: &str) -> Result<()> {
    let components = root.strip_prefix('/').map(|rest| rest.split('/'));
    let valid = components.is_some_and(|mut components| {
        components.all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-+@".contains(c))
        })
    });
    if !valid {
        return Err(anyhow!(
            "Remote storage root must be an absolute path like /scratch/<user>/orx (letters, digits, . _ - + @; no trailing slash)."
        ));
    }
    Ok(())
}

pub fn validate_container_reference(reference: &str) -> Result<()> {
    if reference.is_empty()
        || !reference.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !reference
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
    {
        return Err(anyhow!(
            "Container must be a Docker name or ID (letters, numbers, '.', '_' or '-')."
        ));
    }
    Ok(())
}
