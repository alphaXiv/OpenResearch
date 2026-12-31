use std::path::PathBuf;
use std::sync::OnceLock;

use schemars::JsonSchema;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionSettings>,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompactionSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_code: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antigravity: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<u64>,
    #[serde(flatten)]
    unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompactionSettingsValues {
    #[schemars(range(min = 1, max = 86400))]
    pub opencode: u64,
    #[schemars(range(min = 1, max = 86400))]
    pub codex: u64,
    #[schemars(range(min = 1, max = 86400))]
    pub claude_code: u64,
    #[schemars(range(min = 1, max = 86400))]
    pub antigravity: u64,
    #[schemars(range(min = 1, max = 86400))]
    pub fallback: u64,
}

impl Default for CompactionSettingsValues {
    fn default() -> Self {
        Self {
            opencode: 300,
            codex: 300,
            claude_code: 180,
            antigravity: 300,
            fallback: 180,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompactionSettingsView {
    pub values: CompactionSettingsValues,
    pub defaults: CompactionSettingsValues,
}

impl CompactionSettings {
    pub fn values(&self) -> CompactionSettingsValues {
        let defaults = CompactionSettingsValues::default();
        CompactionSettingsValues {
            opencode: self.opencode.unwrap_or(defaults.opencode),
            codex: self.codex.unwrap_or(defaults.codex),
            claude_code: self.claude_code.unwrap_or(defaults.claude_code),
            antigravity: self.antigravity.unwrap_or(defaults.antigravity),
            fallback: self.fallback.unwrap_or(defaults.fallback),
        }
    }

    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("opencode", self.opencode),
            ("codex", self.codex),
            ("claudeCode", self.claude_code),
            ("antigravity", self.antigravity),
            ("fallback", self.fallback),
        ] {
            if let Some(value) = value {
                if !(1..=86_400).contains(&value) {
                    return Err(Unreadable(format!(
                        "compaction.{name} must be between 1 and 86400 seconds"
                    ))
                    .into());
                }
            }
        }
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.opencode.is_none()
            && self.codex.is_none()
            && self.claude_code.is_none()
            && self.antigravity.is_none()
            && self.fallback.is_none()
            && self.unknown.is_empty()
    }
}

impl CompactionSettingsView {
    pub fn new(settings: &Settings) -> Result<Self> {
        Ok(Self {
            values: settings.compaction_timeouts()?,
            defaults: CompactionSettingsValues::default(),
        })
    }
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

impl Settings {
    pub fn data_dir(&self) -> Option<&str> {
        self.data_dir.as_deref().filter(|s| !s.is_empty())
    }

    pub fn set_data_dir(&mut self, data_dir: Option<String>) {
        self.data_dir = data_dir.filter(|v| !v.is_empty());
    }

    pub fn cache_dir(&self) -> Option<&str> {
        self.cache_dir.as_deref().filter(|s| !s.is_empty())
    }

    pub fn compute_default(&self) -> Option<(String, Option<String>)> {
        let backend = self.default_backend.clone().filter(|b| !b.is_empty())?;
        Some((
            backend,
            self.default_flavor.clone().filter(|f| !f.is_empty()),
        ))
    }

    pub fn set_compute_default(&mut self, backend: Option<String>, flavor: Option<String>) {
        self.default_backend = backend.filter(|b| !b.is_empty());
        self.default_flavor = if self.default_backend.is_some() {
            flavor.filter(|f| !f.is_empty())
        } else {
            None
        };
    }

    pub fn profile(&self) -> ResearchProfile {
        ResearchProfile {
            research_areas: self.research_areas.clone(),
            other_area: self
                .other_area
                .clone()
                .filter(|value| !value.trim().is_empty()),
            background: self
                .background
                .clone()
                .filter(|value| !value.trim().is_empty()),
            papers: self.linked_papers.clone(),
        }
    }

    pub fn set_profile(&mut self, profile: ResearchProfile) {
        self.research_areas = profile.research_areas;
        self.other_area = profile.other_area.filter(|value| !value.is_empty());
        self.background = profile.background.filter(|value| !value.is_empty());
        let mut stored = std::mem::take(&mut self.linked_papers);
        self.linked_papers = profile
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
    }

    pub fn auto_update(&self) -> bool {
        self.auto_update.unwrap_or(true)
    }

    pub fn compaction_timeouts(&self) -> Result<CompactionSettingsValues> {
        if let Some(compaction) = &self.compaction {
            compaction.validate().map_err(|error| {
                Unreadable(format!("{error} (check {})", settings_path().display()))
            })?;
        }
        Ok(self.compaction.as_ref().map_or_else(
            CompactionSettingsValues::default,
            CompactionSettings::values,
        ))
    }

    pub fn set_compaction(&mut self, compaction: CompactionSettings) {
        let unknown = self
            .compaction
            .as_ref()
            .map(|old| old.unknown.clone())
            .unwrap_or_default();
        let mut compaction = compaction;
        compaction.unknown = unknown;
        self.compaction = if compaction.is_empty() {
            None
        } else {
            Some(compaction)
        };
    }

    pub fn update_channel(&self) -> Option<ReleaseChannel> {
        self.update_channel
            .clone()
            .and_then(|channel| serde_json::from_value(channel).ok())
    }

    pub fn set_update_channel(&mut self, channel: ReleaseChannel) {
        self.update_channel = Some(serde_json::json!(channel));
    }

    pub fn ssh(&self) -> Result<SshSettings> {
        for options in self.ssh.hosts.values() {
            validate_host_options(options)?;
        }
        Ok(self.ssh.clone())
    }

    pub fn set_ssh_host(&mut self, host: String, options: SshHostSettings) {
        let stored = self.ssh.hosts.remove(&host);
        let unknown = stored.map(|old| old.unknown).unwrap_or_default();
        self.ssh
            .hosts
            .insert(host, SshHostSettings { unknown, ..options });
    }
}

fn settings_path() -> PathBuf {
    crate::config::config_dir().join("settings.json")
}

pub fn read() -> Result<Settings> {
    let path = settings_path();
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Settings::default())
        }
        Err(error) => {
            return Err(Unreadable(format!("Could not read {}: {error}", path.display())).into())
        }
    };
    serde_json::from_str(&raw)
        .map_err(|error| Unreadable(format!("Could not parse {}: {error}", path.display())).into())
}

#[derive(Debug)]
pub struct Unreadable(String);

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unreadable {}

pub(crate) fn read_for_paths() -> Option<Settings> {
    match read() {
        Ok(settings) => Some(settings),
        Err(error) => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                eprintln!("orx: {error:#}; using the default data and cache directories")
            });
            None
        }
    }
}

pub fn dashboard_locale() -> String {
    match read() {
        Ok(settings) => settings.dashboard_locale.unwrap_or_else(|| "en".into()),
        Err(error) => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| eprintln!("orx: {error:#}; using the English dashboard locale"));
            "en".into()
        }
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

pub fn update<F: FnOnce(&mut Settings)>(f: F) -> Result<()> {
    update_with(|settings| {
        f(settings);
        Ok(())
    })
}

pub fn update_with<T, F>(f: F) -> Result<T>
where
    F: FnOnce(&mut Settings) -> Result<T>,
{
    let _guard = SETTINGS_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Best-effort cross-process lock; held for the critical section below.
    // (`settings_flock` owns the file handle; `_flock` is the write guard that
    // borrows it — both must live to end of scope for the lock to hold.)
    let mut settings_flock = lock_settings_file();
    let _flock = settings_flock.as_mut().and_then(|l| l.write().ok());

    let mut settings = read()?;
    let result = f(&mut settings)?;
    write_settings(&settings)
        .map_err(|error| anyhow!("Could not save {}: {error}", settings_path().display()))?;
    Ok(result)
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
