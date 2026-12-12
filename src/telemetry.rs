pub(crate) mod harness;

use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

const EVENT_PREFIX: &str = "cli_";
const ANALYTICS_PATH: &str = "/analytics/v1/cli-events";

const BUILD_CHANNEL: &str = env!("ORX_BUILD_CHANNEL");

pub(crate) fn build_channel() -> &'static str {
    BUILD_CHANNEL
}

fn telemetry_host() -> String {
    const DEFAULT: &str = "https://api.openresearch.sh";
    let Ok(candidate) = std::env::var("ORX_TELEMETRY_HOST") else {
        return DEFAULT.to_string();
    };
    let candidate = candidate.trim_end_matches('/');
    let Ok(url) = reqwest::Url::parse(candidate) else {
        return DEFAULT.to_string();
    };
    let loopback = url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if loopback
        && matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path() == "/"
    {
        candidate.to_string()
    } else {
        DEFAULT.to_string()
    }
}

const FLUSH_GRACE_TTY: Duration = Duration::from_millis(250);
const FLUSH_GRACE_PIPE: Duration = Duration::from_millis(120);

fn flush_window() -> Duration {
    if std::io::stderr().is_terminal() {
        FLUSH_GRACE_TTY
    } else {
        FLUSH_GRACE_PIPE
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_zoom_percent: Option<i32>,
    #[serde(default)]
    pub acp_harnesses: Vec<crate::local::acp::Definition>,
    #[serde(default)]
    pub ssh: crate::config::SshSettings,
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
    harness_snapshot: Option<harness::InitialSnapshot>,
    #[serde(default)]
    acp_harness_snapshot: Option<harness::InitialSnapshot>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProfilePaper {
    pub paper_id: String,
    #[serde(default)]
    pub title: Option<String>,
    /// Fields from a newer orx, kept across this version's saves.
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResearchProfile {
    #[serde(default)]
    pub research_areas: Vec<String>,
    #[serde(default)]
    pub other_area: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub papers: Vec<ProfilePaper>,
}

pub(crate) fn persisted_data_dir() -> Option<String> {
    load_settings()
        .and_then(|s| s.data_dir)
        .filter(|s| !s.is_empty())
}

pub(crate) fn persisted_cache_dir() -> Option<String> {
    load_settings()
        .and_then(|s| s.cache_dir)
        .filter(|s| !s.is_empty())
}

pub(crate) fn set_persisted_data_dir(data_dir: Option<String>) -> std::io::Result<()> {
    mutate_settings(|s| s.data_dir = data_dir.filter(|v| !v.is_empty()))
}

pub(crate) fn compute_default() -> Option<(String, Option<String>)> {
    let s = load_settings()?;
    let backend = s.default_backend.filter(|b| !b.is_empty())?;
    Some((backend, s.default_flavor.filter(|f| !f.is_empty())))
}

pub(crate) fn set_compute_default(
    backend: Option<String>,
    flavor: Option<String>,
) -> std::io::Result<()> {
    mutate_settings(|s| {
        s.default_backend = backend.filter(|b| !b.is_empty());
        s.default_flavor = if s.default_backend.is_some() {
            flavor.filter(|f| !f.is_empty())
        } else {
            None
        };
    })
}

pub(crate) fn load_profile() -> ResearchProfile {
    let s = load_settings().unwrap_or_default();
    ResearchProfile {
        research_areas: s.research_areas,
        other_area: s.other_area.filter(|value| !value.trim().is_empty()),
        background: s.background.filter(|value| !value.trim().is_empty()),
        papers: s.linked_papers,
    }
}

pub(crate) fn set_profile(profile: ResearchProfile) -> std::io::Result<()> {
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

pub(crate) fn disabled_lit_sources() -> Vec<String> {
    load_settings()
        .map(|s| s.disabled_lit_sources)
        .unwrap_or_default()
}

pub(crate) fn set_lit_sources(
    updates: impl IntoIterator<Item = (crate::LitSource, Option<bool>)>,
) -> std::io::Result<()> {
    mutate_settings(|s| {
        for (source, enabled) in updates {
            let Some(enabled) = enabled else { continue };
            s.disabled_lit_sources
                .retain(|name| name != source.as_str());
            if !enabled {
                s.disabled_lit_sources.push(source.as_str().to_owned());
            }
        }
    })
}

pub(crate) fn github_for_new_projects() -> bool {
    load_settings()
        .and_then(|settings| settings.github_for_new_projects)
        .unwrap_or(false)
}

pub(crate) fn set_github_for_new_projects(enabled: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.github_for_new_projects = Some(enabled))
}

pub(crate) fn auto_update_enabled() -> bool {
    load_settings()
        .and_then(|settings| settings.auto_update)
        .unwrap_or(true)
}

pub(crate) fn set_auto_update_enabled(enabled: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.auto_update = Some(enabled))
}

pub(crate) fn update_channel() -> crate::updates::ReleaseChannel {
    load_settings()
        .and_then(|settings| settings.update_channel)
        .and_then(|channel| serde_json::from_value(channel).ok())
        .unwrap_or_else(crate::updates::current_release_channel)
}

pub(crate) fn set_update_channel(channel: crate::updates::ReleaseChannel) -> std::io::Result<()> {
    mutate_settings(|settings| settings.update_channel = Some(serde_json::json!(channel)))
}

pub(crate) fn github_default_prompt_seen() -> bool {
    load_settings()
        .and_then(|settings| settings.github_default_prompt_seen)
        .unwrap_or(false)
}

pub(crate) fn set_github_default_prompt_seen(seen: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.github_default_prompt_seen = Some(seen))
}

pub(crate) fn claude_root_full_access() -> bool {
    load_settings()
        .and_then(|settings| settings.claude_root_full_access)
        .unwrap_or(false)
}

pub(crate) fn set_claude_root_full_access(allowed: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.claude_root_full_access = Some(allowed))
}

fn sign_in() -> Option<&'static str> {
    if crate::alphaxiv::signed_in_checked().ok()? {
        Some("alphaxiv")
    } else if crate::config::credentials_present().ok()? {
        Some("openresearch")
    } else {
        Some("none")
    }
}

pub(crate) fn dashboard_locale() -> Option<String> {
    load_settings().and_then(|settings| settings.dashboard_locale)
}

pub(crate) fn set_dashboard_locale(locale: &str) -> std::io::Result<()> {
    if dashboard_locale().as_deref() == Some(locale) {
        return Ok(());
    }
    mutate_settings(|settings| settings.dashboard_locale = Some(locale.to_string()))
}

fn settings_path() -> PathBuf {
    crate::config::config_dir().join("settings.json")
}

pub(crate) fn ssh_settings() -> crate::error::Result<crate::config::SshSettings> {
    let raw = match std::fs::read_to_string(settings_path()) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.into()),
    };
    let settings: Settings = serde_json::from_str(&raw)
        .map_err(|error| crate::error::anyhow!("Cannot read SSH settings: {error}"))?;
    for options in settings.ssh.hosts.values() {
        crate::jobs::ssh::validate_host_options(options)?;
    }
    Ok(settings.ssh)
}

pub(crate) fn set_ssh_host(
    host: String,
    options: crate::config::SshHostSettings,
) -> std::io::Result<()> {
    mutate_settings(|settings| {
        let stored = settings.ssh.hosts.remove(&host);
        let unknown = stored.map(|old| old.unknown).unwrap_or_default();
        settings
            .ssh
            .hosts
            .insert(host, crate::config::SshHostSettings { unknown, ..options });
    })
}

pub(crate) fn set_ssh_default(host: Option<String>) -> std::io::Result<()> {
    mutate_settings(|settings| settings.ssh.default_host = host)
}

fn outbox_dir() -> PathBuf {
    crate::config::config_dir().join("telemetry-outbox")
}

fn chat_outbox_dir() -> PathBuf {
    crate::store::data_dir().join("telemetry-outbox")
}

fn queued_payload_paths() -> Vec<PathBuf> {
    [outbox_dir(), chat_outbox_dir()]
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|extension| extension.to_str()) == Some("json"))
        .collect()
}

const CHAT_OUTBOX_MAX_BYTES: u64 = 1 << 20;

fn read_queued_payload(path: &std::path::Path) -> std::io::Result<Option<serde_json::Value>> {
    if path.parent() != Some(chat_outbox_dir().as_path()) {
        return Ok(serde_json::from_slice(&std::fs::read(path)?).ok());
    }
    read_chat_queued_payload(path)
}

/// An agent can write the chat outbox and whatever is read is posted as is, so a link is
/// never followed, a pipe never waited on, and only the one event `send_or_stage` names
/// the file for is accepted.
fn read_chat_queued_payload(path: &std::path::Path) -> std::io::Result<Option<serde_json::Value>> {
    use std::io::Read as _;

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, not its target.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(CHAT_OUTBOX_MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > CHAT_OUTBOX_MAX_BYTES {
        return Ok(None);
    }

    let payload = serde_json::from_slice::<serde_json::Value>(&bytes).ok();
    let named = path.file_stem().and_then(|stem| stem.to_str());
    Ok(payload.filter(|payload| {
        payload["events"]
            .as_array()
            .is_some_and(|events| events.len() == 1)
            && payload["events"][0]["eventId"].as_str() == named
    }))
}

/// How reading `settings.json` turned out. The corrupt case is kept distinct
/// from absent so a mutation refuses to clobber a file that might still hold a
/// persisted opt-out we just failed to parse (a torn write, a hand-edit) —
/// otherwise `orx telemetry off` could be silently undone by the next write.
enum SettingsState {
    Absent,
    Loaded(Box<Settings>),
    Corrupt,
}

fn read_settings_state() -> SettingsState {
    match std::fs::read_to_string(settings_path()) {
        Err(_) => SettingsState::Absent,
        Ok(raw) => match serde_json::from_str::<Settings>(&raw) {
            Ok(s) => SettingsState::Loaded(Box::new(s)),
            Err(_) => SettingsState::Corrupt,
        },
    }
}

pub(crate) fn load_settings() -> Option<Settings> {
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

pub(crate) fn mutate_settings<F: FnOnce(&mut Settings)>(f: F) -> std::io::Result<()> {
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

pub(crate) fn install_id() -> Option<String> {
    install_id_or_create(installer_click_id)
}

fn install_id_or_create(click_id: impl FnOnce() -> Option<String>) -> Option<String> {
    if let Some(id) = load_settings().and_then(|s| s.install_id) {
        return Some(id);
    }
    let click_id = click_id();
    let mut result = None;
    mutate_settings(|s| {
        if s.install_id.is_none() {
            s.install_id = Some(uuid::Uuid::new_v4().to_string());
            s.download_click_id = click_id;
        }
        result = s.install_id.clone();
    })
    .ok()?;
    result
}

fn valid_click_id(text: &str) -> Option<uuid::Uuid> {
    uuid::Uuid::try_parse(text.trim())
        .ok()
        .filter(|id| id.get_version_num() == 7 && id.get_variant() == uuid::Variant::RFC4122)
}

#[cfg(target_os = "macos")]
fn latest_click_id(text: &str) -> Option<uuid::Uuid> {
    text.split('"')
        .filter_map(|quoted| url::Url::parse(quoted).ok())
        .filter(|url| {
            url.scheme() == "https"
                && matches!(
                    url.host_str(),
                    Some("openresearch.sh" | "www.openresearch.sh")
                )
                && url.path() == "/download"
        })
        .filter_map(|url| {
            url.query_pairs()
                .filter(|(key, _)| key == "c")
                .find_map(|(_, value)| valid_click_id(&value))
        })
        .max()
}

#[cfg(target_os = "macos")]
fn spotlight_download_pages() -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;

    let mut child = crate::process::command("/usr/bin/mdfind")
        .args([
            "-attr",
            "kMDItemWhereFroms",
            r#"kMDItemWhereFroms == "*openresearch.sh/download?*"c"#,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    let bytes = receiver.recv_timeout(Duration::from_secs(2)).ok();
    let _ = child.kill();
    let _ = child.wait();
    Some(String::from_utf8_lossy(&bytes?).into_owned())
}

#[cfg(target_os = "macos")]
fn installer_click_id() -> Option<String> {
    let crate::updates::InstallChannel::AppBundle(_) = crate::updates::current_channel().ok()?
    else {
        return None;
    };
    latest_click_id(&spotlight_download_pages()?).map(|id| id.to_string())
}

#[cfg(windows)]
fn installer_click_id() -> Option<String> {
    let crate::updates::InstallChannel::Portable(dir) = crate::updates::current_channel().ok()?
    else {
        return None;
    };
    if !dir.join("OpenResearch.exe").is_file() {
        return None;
    }
    let saved = std::fs::read_to_string(dir.join("download-click")).ok()?;
    valid_click_id(&saved).map(|id| id.to_string())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn installer_click_id() -> Option<String> {
    None
}

pub(crate) enum DisabledReason {
    DevelopmentBuild,
    RuntimeEnvironment,
    Flag,
    Persisted,
    CorruptSettings,
}

impl DisabledReason {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            DisabledReason::DevelopmentBuild => "development build",
            DisabledReason::RuntimeEnvironment => "disabled by ORX_TELEMETRY_ENV",
            DisabledReason::Flag => "--no-telemetry flag",
            DisabledReason::Persisted => "disabled via `orx telemetry off`",
            DisabledReason::CorruptSettings => "settings file unreadable (failing safe)",
        }
    }
}

fn environment_disabled_reason_for(
    build_channel: &str,
    runtime_environment: Option<&str>,
) -> Option<DisabledReason> {
    if build_channel != "production" {
        return Some(DisabledReason::DevelopmentBuild);
    }
    match runtime_environment.map(str::trim) {
        None | Some("production") => None,
        Some(_) => Some(DisabledReason::RuntimeEnvironment),
    }
}

fn environment_disabled_reason() -> Option<DisabledReason> {
    let runtime_environment = std::env::var("ORX_TELEMETRY_ENV").ok();
    environment_disabled_reason_for(build_channel(), runtime_environment.as_deref())
}

fn preference_disabled_reason(cli_flag: bool) -> Option<DisabledReason> {
    if cli_flag {
        return Some(DisabledReason::Flag);
    }
    match read_settings_state() {
        SettingsState::Loaded(s) if s.telemetry_disabled == Some(true) => {
            Some(DisabledReason::Persisted)
        }
        SettingsState::Corrupt => Some(DisabledReason::CorruptSettings),
        _ => None,
    }
}

pub(crate) fn disabled_reason(cli_flag: bool) -> Option<DisabledReason> {
    environment_disabled_reason().or_else(|| preference_disabled_reason(cli_flag))
}

pub(crate) fn effective_disabled_reason() -> Option<DisabledReason> {
    disabled_reason(flag())
}

pub(crate) fn preference_enabled() -> bool {
    preference_disabled_reason(false).is_none()
}

fn is_enabled(cli_flag: bool) -> bool {
    disabled_reason(cli_flag).is_none()
}

pub(crate) fn set_persisted_disabled(disabled: bool) -> std::io::Result<()> {
    if disabled {
        let dir = outbox_dir();
        std::fs::create_dir_all(&dir)?;
        std::fs::write(purge_marker(&dir), [])?;
    }
    let result = mutate_settings(|s| {
        s.telemetry_disabled = if disabled { Some(true) } else { None };
    });
    if result.is_ok() && disabled {
        cancel_pending();
        remove_queued_product_events();
        transfer_pending_events();
    }
    result
}

fn purge_marker(outbox: &std::path::Path) -> PathBuf {
    outbox.join("purge-requested")
}

static NO_TELEMETRY_FLAG: OnceLock<bool> = OnceLock::new();

pub(crate) fn set_flag(no_telemetry: bool) {
    let _ = NO_TELEMETRY_FLAG.set(no_telemetry);
}

fn flag() -> bool {
    *NO_TELEMETRY_FLAG.get().unwrap_or(&false)
}

fn http() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| crate::net::remote_client().build().expect("http client"))
}

fn is_ci() -> bool {
    std::env::var_os("CI").is_some()
}

fn build_payload_with_id(
    event: &str,
    install_id: &str,
    event_id: uuid::Uuid,
    mut properties: serde_json::Value,
) -> serde_json::Value {
    if let Some(id) = properties["harness"].as_str().and_then(harness::wire_id) {
        properties["harness"] = json!(id);
    }
    let mut payload = json!({
        "schemaVersion": 1,
        "installId": install_id,
        "context": {
            "cliVersion": crate::updates::current_version().to_string(),
            "buildChannel": build_channel(),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "ci": is_ci(),
            "installKind": "human",
        },
        "events": [{
            "eventId": event_id.to_string(),
            "name": format!("{EVENT_PREFIX}{event}"),
            "occurredAt": iso8601_utc(crate::store::now_ms()),
            "properties": properties,
        }],
    });
    if let Some(sign_in) = sign_in() {
        payload["context"]["signIn"] = json!(sign_in);
    }
    let settings = load_settings();
    let settings = settings.as_ref();
    if let Some(locale) = settings.and_then(|s| s.dashboard_locale.as_deref()) {
        payload["context"]["locale"] = json!(locale);
    }
    // The API rejects the whole batch for a malformed id.
    if let Some(id) = settings
        .and_then(|s| s.download_click_id.as_deref())
        .and_then(valid_click_id)
    {
        payload["context"]["downloadClickId"] = json!(id.to_string());
    }
    payload
}

#[cfg(test)]
fn build_payload(
    event: &str,
    install_id: &str,
    properties: serde_json::Value,
) -> serde_json::Value {
    build_payload_with_id(event, install_id, uuid::Uuid::new_v4(), properties)
}

pub(crate) fn iso8601_utc(ms: i64) -> String {
    let ms = ms.max(0);
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (hh, mm, ss) = (tod / 3600, (tod % 3600) / 60, tod % 60);

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{millis:03}Z")
}

#[derive(Debug, PartialEq, Eq)]
enum DeliveryOutcome {
    Acknowledged,
    Rejected,
    Retryable,
}

async fn post_payload(payload: &serde_json::Value) -> DeliveryOutcome {
    let url = format!("{}{ANALYTICS_PATH}", telemetry_host());
    let Ok(response) = http()
        .post(&url)
        .timeout(Duration::from_secs(3))
        .json(payload)
        .send()
        .await
    else {
        return DeliveryOutcome::Retryable;
    };
    if response.status().is_success() {
        DeliveryOutcome::Acknowledged
    } else if matches!(response.status().as_u16(), 400 | 413) {
        DeliveryOutcome::Rejected
    } else {
        DeliveryOutcome::Retryable
    }
}

fn persist_payload(
    dir: PathBuf,
    event_id: uuid::Uuid,
    payload: &serde_json::Value,
) -> Option<PathBuf> {
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{event_id}.json"));
    crate::local::git::atomic_write_with_mode(
        &path,
        &serde_json::to_vec(payload).ok()?,
        Some(0o600),
    )
    .ok()?;
    #[cfg(unix)]
    std::fs::File::open(&dir).ok()?.sync_all().ok()?;
    Some(path)
}

async fn deliver_payload(path: Option<PathBuf>, payload: serde_json::Value) {
    if !is_enabled(flag()) {
        return;
    }
    deliver_queued_payload(path, payload).await;
}

async fn deliver_queued_payload(path: Option<PathBuf>, payload: serde_json::Value) {
    if post_payload(&payload).await != DeliveryOutcome::Retryable {
        if let Some(path) = path {
            let _ = std::fs::remove_file(path);
        }
    }
}

async fn deliver_retry_payload(path: PathBuf, payload: serde_json::Value) {
    if is_consent_payload(&payload) {
        deliver_queued_payload(Some(path), payload).await;
    } else {
        deliver_payload(Some(path), payload).await;
    }
}

fn register_pending(handle: tokio::task::JoinHandle<()>) {
    if let Ok(mut handles) = pending().lock() {
        handles.retain(|pending| !pending.is_finished());
        handles.push(handle);
    }
}

fn is_consent_payload(payload: &serde_json::Value) -> bool {
    payload["events"][0]["name"] == "cli_telemetry_consent"
}

fn remove_queued_product_events() {
    for path in queued_payload_paths() {
        let Ok(payload) = read_queued_payload(&path) else {
            continue;
        };
        let keep = payload.is_some_and(|payload| is_consent_payload(&payload));
        if !keep {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(crate) fn accounting_reports_enabled() -> bool {
    is_enabled(flag())
}

pub(crate) fn chat_ref(chat_id: &str) -> Option<String> {
    if !is_enabled(flag()) {
        return None;
    }
    Some(hashed_chat_ref(&install_id()?, chat_id))
}

fn hashed_chat_ref(install_id: &str, chat_id: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(format!("{install_id}:{chat_id}"));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string()
}

pub(crate) fn pending_event_payload(
    event: &str,
    properties: serde_json::Value,
) -> Option<(String, serde_json::Value)> {
    if !is_enabled(flag()) {
        return None;
    }
    let event_id = uuid::Uuid::new_v4();
    let payload = build_payload_with_id(event, &install_id()?, event_id, properties);
    Some((event_id.to_string(), payload))
}

fn transfer_pending_events() {
    if !crate::store::is_owner() {
        return;
    }
    let marker = purge_marker(&outbox_dir());
    let requested = marker.try_exists().unwrap_or(true);
    if requested || !preference_enabled() {
        let purged = crate::store::Store::open()
            .and_then(|store| store.purge_pending_telemetry())
            .map_err(|error| format!("could not drop queued analytics events after analytics were turned off: {error:#}"))
            .and_then(|()| {
                if !requested {
                    return Ok(());
                }
                remove_queued_product_events();
                match std::fs::remove_file(&marker) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!(
                        "could not remove {} after dropping queued analytics events: {error}",
                        marker.display()
                    )),
                    _ => Ok(()),
                }
            });
        let failed = purged.is_err();
        note_purge_failure(purged.err());
        if failed {
            return;
        }
    }
    if !is_enabled(flag()) {
        return;
    }
    let Ok(store) = crate::store::Store::open() else {
        return;
    };
    let Ok(events) = store.pending_telemetry() else {
        return;
    };
    for (id, payload) in events {
        let Ok(event_id) = uuid::Uuid::parse_str(&id) else {
            continue;
        };
        if persist_payload(outbox_dir(), event_id, &payload).is_some() {
            let _ = store.acknowledge_pending_telemetry(&id);
        }
    }
}

fn note_purge_failure(failure: Option<String>) {
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(failure) = failure
        .as_ref()
        .filter(|failure| last.as_ref() != Some(*failure))
    {
        eprintln!("orx up: {failure}");
    }
    *last = failure;
}

// Stat each path once: concurrent orx processes delete outbox files mid-sort, and a key
// that changes between comparisons breaks total order, which makes `sort` panic.
fn sort_oldest_first(
    paths: &mut [PathBuf],
    mtime: impl FnMut(&PathBuf) -> Option<std::time::SystemTime>,
) {
    paths.sort_by_cached_key(mtime);
}

pub(crate) fn retry_outbox() {
    if environment_disabled_reason().is_some() || crate::local::chat::in_local_session() {
        return;
    }
    transfer_pending_events();
    let mut paths = queued_payload_paths();
    sort_oldest_first(&mut paths, |path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    });
    for path in paths.into_iter().take(20) {
        let Ok(payload) = read_queued_payload(&path) else {
            continue;
        };
        let Some(payload) = payload else {
            let _ = std::fs::remove_file(path);
            continue;
        };
        if !is_consent_payload(&payload) && !is_enabled(flag()) {
            continue;
        }
        register_pending(tokio::spawn(deliver_retry_payload(path, payload)));
    }
}

fn spawn_event(
    event: impl Into<String>,
    properties: serde_json::Value,
) -> Option<tokio::task::JoinHandle<()>> {
    if !is_enabled(flag()) {
        return None;
    }
    let event_id = uuid::Uuid::new_v4();
    let install_id = install_id()?;
    let payload = build_payload_with_id(&event.into(), &install_id, event_id, properties);
    send_or_stage(event_id, payload)
}

/// An agent's sandbox may proxy a send and report the agent's command as failed
/// when exit cuts the send off, so a command run in an `orx up` chat leaves its
/// events for `orx up` to deliver. A file, not the store: a second connection
/// would wait out the busy timeout whenever a chat holds the write lock.
fn send_or_stage(
    event_id: uuid::Uuid,
    payload: serde_json::Value,
) -> Option<tokio::task::JoinHandle<()>> {
    if crate::local::chat::in_local_session() {
        persist_payload(chat_outbox_dir(), event_id, &payload);
        return None;
    }
    let path = persist_payload(outbox_dir(), event_id, &payload);
    Some(tokio::spawn(deliver_payload(path, payload)))
}

static PENDING: OnceLock<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>> = OnceLock::new();

fn pending() -> &'static std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>> {
    PENDING.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn cancel_pending() {
    if let Ok(mut handles) = pending().lock() {
        for handle in handles.drain(..) {
            handle.abort();
        }
    }
}

pub(crate) fn capture(event: impl Into<String>, extra: serde_json::Value) {
    if let Some(handle) = spawn_event(event, extra) {
        register_pending(handle);
    }
}

const CONSENT_SENTINEL_ID: &str = "cli-consent-anonymous";

fn consent_distinct_id(agreed: bool) -> String {
    if agreed {
        if let Some(id) = install_id() {
            return id;
        }
    }
    CONSENT_SENTINEL_ID.to_string()
}

fn consent_payload(agreed: bool, distinct_id: &str, event_id: uuid::Uuid) -> serde_json::Value {
    let mut payload = build_payload_with_id(
        "telemetry_consent",
        distinct_id,
        event_id,
        json!({ "agreed": agreed }),
    );
    if !agreed {
        if let Some(context) = payload["context"].as_object_mut() {
            context.remove("locale");
            context.remove("downloadClickId");
            context.remove("signIn");
        }
    }
    payload
}

pub(crate) async fn record_consent(agreed: bool) {
    if environment_disabled_reason().is_some() {
        return;
    }
    let event_id = uuid::Uuid::new_v4();
    let payload = consent_payload(agreed, &consent_distinct_id(agreed), event_id);
    let path = persist_payload(outbox_dir(), event_id, &payload);
    let send = deliver_queued_payload(path, payload);
    let _ = tokio::time::timeout(Duration::from_secs(3), send).await;
}

pub(crate) fn capture_onboarding_completed() {
    capture("onboarding_completed", json!({}));
}

pub(crate) fn capture_onboarding_research_profile(profile: &ResearchProfile) {
    capture(
        "onboarding_research_profile_submitted",
        json!({
            "researchAreas": profile.research_areas,
            "otherArea": profile.other_area,
            "background": profile.background,
            "paperCount": profile.papers.len(),
        }),
    );
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectCreationMode {
    Blank,
    Folder,
    Paper,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UpLaunchMode {
    Browser,
    NoBrowser,
    Ssh,
    Remote,
    RemoteHost,
}

impl UpLaunchMode {
    pub(crate) fn of(args: &crate::UpArgs) -> Self {
        if args.remote_host {
            Self::RemoteHost
        } else if args.remote.is_some() {
            Self::Remote
        } else if args.no_browser {
            Self::NoBrowser
        } else if crate::remote::detect_ssh_session().is_some() {
            Self::Ssh
        } else {
            Self::Browser
        }
    }
}

pub(crate) fn capture_browser_open_failed(mode: UpLaunchMode) {
    capture("browser_open_failed", json!({ "mode": mode }));
}

pub(crate) fn capture_project_created(local: bool, mode: Option<ProjectCreationMode>) {
    let mut properties = json!({ "local": local });
    if let Some(mode) = mode {
        properties["creationMode"] = json!(mode);
    }
    capture("project_created", properties);
}

pub(crate) fn capture_demo_welcome_choice(choice: &str) {
    if !WELCOME_CHOICES.contains(&choice) {
        return;
    }
    capture("demo_welcome_choice", json!({ "choice": choice }));
}

pub(crate) fn capture_chat_session_started(harness: &str) {
    capture("chat_session_started", json!({ "harness": harness }));
}

pub(crate) fn capture_chat_message_sent(harness: &str) {
    capture("chat_message_sent", json!({ "harness": harness }));
}

pub(crate) fn capture_skill_invoked(skill: &str, source: &str, harness: Option<&str>) {
    let mut properties = json!({ "skill": skill, "source": source });
    if let Some(harness) = harness {
        properties["harness"] = json!(harness);
    }
    capture("skill_invoked", properties);
}

async fn flush_pending() {
    let handles: Vec<_> = match pending().lock() {
        Ok(mut v) => std::mem::take(&mut *v),
        Err(_) => return,
    };
    if handles.is_empty() {
        return;
    }
    let _ = tokio::time::timeout(flush_window(), futures::future::join_all(handles)).await;
}

pub(crate) struct TelemetrySession;

impl TelemetrySession {
    pub(crate) fn start(command: Option<&str>, mode: Option<UpLaunchMode>) -> TelemetrySession {
        retry_outbox();
        if let Some(command) = command {
            let mut properties = json!({ "command": command });
            if let Some(mode) = mode {
                properties["mode"] = json!(mode);
            }
            capture("command", properties);
        }
        TelemetrySession
    }

    #[cfg(desktop_app)]
    pub(crate) fn start_app() -> TelemetrySession {
        retry_outbox();
        capture("app_started", json!({}));
        TelemetrySession
    }

    pub(crate) async fn finish(self, _success: bool) {
        retry_outbox();
        flush_pending().await;
    }
}

pub(crate) const ONBOARDING_STEPS: [&str; 3] = ["welcome", "environment", "profile"];
pub(crate) const WELCOME_CHOICES: [&str; 3] = ["explore_demo", "create_project", "dismiss"];
pub(crate) const DEMO_EXPERIMENT_KINDS: [&str; 2] = ["curated", "run"];
pub(crate) const STARTER_SLOTS: std::ops::RangeInclusive<u8> = 1..=8;
pub(crate) const FIRST_ACTION_SURFACES: [&str; 2] = ["demo", "project"];
pub(crate) const FIRST_ACTIONS: [&str; 7] = [
    "starter_click",
    "typed_prompt",
    "open_experiment",
    "open_file",
    "run_experiment",
    "create_experiment",
    "open_settings",
];

pub(crate) const MODEL_CALLOUT_KINDS: [&str; 2] = ["release", "free"];
pub(crate) const MODEL_CALLOUT_ACTIONS: [&str; 3] = ["shown", "opened", "dismissed"];
pub(crate) const ANNOUNCEMENT_ACTIONS: [&str; 3] = ["shown", "clicked", "dismissed"];
pub(crate) const MODEL_PICKER_SECTIONS: [&str; 5] = ["free", "favorites", "lab", "older", "search"];
pub(crate) const WORKSPACE_PANES: [&str; 10] = [
    "search",
    "files",
    "artifacts",
    "experiments",
    "terminal",
    "compute",
    "side_chat",
    "changes",
    "subagent",
    "active_experiment",
];

pub(crate) const LABEL_CHARS: usize = 64;

pub(crate) fn bounded_label(text: &str) -> Option<&str> {
    let text = text.trim();
    (1..=LABEL_CHARS)
        .contains(&text.chars().count())
        .then_some(text)
}

fn model_label(model: &str) -> Option<&str> {
    let model = model.trim();
    let identifier = (1..=256).contains(&model.len())
        && model
            .bytes()
            .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        && !model.contains('\\');
    if !identifier {
        return None;
    }
    let path = (0..model.len())
        .filter(|&index| index == 0 || b" (:=@/".contains(&model.as_bytes()[index - 1]))
        .any(|index| {
            let rest = model[index..].to_ascii_lowercase();
            ["arn:", "file:", "/", "~", "./", "../"]
                .iter()
                .any(|prefix| rest.starts_with(prefix))
        });
    (!path).then_some(model)
}

pub(crate) fn capture_model_callout(kind: &str, action: &str, model: &str, harness: &str) {
    let (Some(model), Some(harness)) = (model_label(model), bounded_label(harness)) else {
        return;
    };
    if !MODEL_CALLOUT_KINDS.contains(&kind) || !MODEL_CALLOUT_ACTIONS.contains(&action) {
        return;
    }
    capture(
        "model_callout",
        json!({ "kind": kind, "action": action, "model": model, "harness": harness }),
    );
}

pub(crate) fn capture_announcement(id: &str, action: &str) {
    let Some(id) = bounded_label(id) else {
        return;
    };
    if !ANNOUNCEMENT_ACTIONS.contains(&action) {
        return;
    }
    capture(
        "announcement",
        json!({ "announcement": id, "action": action }),
    );
}

pub(crate) fn capture_model_picked(
    section: &str,
    model: &str,
    harness: &str,
    new: bool,
    free: bool,
) {
    let (Some(model), Some(harness)) = (model_label(model), bounded_label(harness)) else {
        return;
    };
    if !MODEL_PICKER_SECTIONS.contains(&section) {
        return;
    }
    capture(
        "model_picked",
        json!({ "section": section, "model": model, "harness": harness, "new": new, "free": free }),
    );
}

pub(crate) fn capture_pane_opened(pane: &str) {
    if !WORKSPACE_PANES.contains(&pane) {
        return;
    }
    capture("pane_opened", json!({ "pane": pane }));
}

pub(crate) const SWARM_CONTROL_ACTIONS: [&str; 8] = [
    "pause",
    "resume",
    "limits",
    "stop",
    "checkin_now",
    "checkin_pause",
    "checkin_resume",
    "checkin_interval",
];
const SWARM_COMPUTE_TARGETS: [&str; 7] = [
    "local",
    "k8s",
    "ssh",
    "modal",
    "slurm",
    "hf",
    "openresearch",
];
pub(crate) const SWARM_END_REASONS: [&str; 5] = [
    "stopped",
    "archived",
    "deleted",
    "time_limit",
    "spend_limit",
];

fn swarm_roster<'a>(
    members: u64,
    harnesses: impl IntoIterator<Item = &'a str>,
    compute_backend: Option<&str>,
) -> serde_json::Value {
    let harnesses: std::collections::BTreeSet<&str> =
        harnesses.into_iter().filter_map(harness::wire_id).collect();
    let mut properties = json!({ "members": members, "harnesses": harnesses });
    if let Some(backend) = compute_backend {
        let kind = backend.strip_suffix("_job").unwrap_or(backend);
        properties["computeTarget"] = json!(SWARM_COMPUTE_TARGETS
            .into_iter()
            .find(|known| *known == kind)
            .unwrap_or("other"));
    }
    properties
}

pub(crate) fn capture_swarm_proposed<'a>(
    members: u64,
    harnesses: impl IntoIterator<Item = &'a str>,
    compute_backend: Option<&str>,
) {
    capture(
        "swarm_proposed",
        swarm_roster(members, harnesses, compute_backend),
    );
}

pub(crate) fn capture_swarm_started<'a>(
    members: u64,
    harnesses: impl IntoIterator<Item = &'a str>,
    compute_backend: Option<&str>,
) {
    capture(
        "swarm_started",
        swarm_roster(members, harnesses, compute_backend),
    );
}

pub(crate) fn capture_swarm_control(action: &str) {
    if !SWARM_CONTROL_ACTIONS.contains(&action) {
        return;
    }
    capture("swarm_control", json!({ "action": action }));
}

pub(crate) fn capture_swarm_ended(reason: &str, duration_ms: i64, members: usize) {
    if !SWARM_END_REASONS.contains(&reason) {
        return;
    }
    capture(
        "swarm_ended",
        json!({
            "reason": reason,
            "durationMinutes": duration_ms.max(0) / 60_000,
            "members": members,
        }),
    );
}

pub(crate) fn capture_onboarding_step_viewed(step: &str) {
    if !ONBOARDING_STEPS.contains(&step) {
        return;
    }
    capture("onboarding_step_viewed", json!({ "step": step }));
}

pub(crate) fn capture_demo_experiment_started(kind: &str, experiment: &str) {
    if !DEMO_EXPERIMENT_KINDS.contains(&kind) || experiment.is_empty() {
        return;
    }
    capture(
        "demo_experiment_started",
        json!({ "kind": kind, "experiment": experiment }),
    );
}

pub(crate) fn capture_project_starter_clicked(slot: u8) {
    if !STARTER_SLOTS.contains(&slot) {
        return;
    }
    capture("project_starter_clicked", json!({ "slot": slot }));
}

pub(crate) fn capture_first_action(surface: &str, action: &str) {
    if !FIRST_ACTION_SURFACES.contains(&surface) || !FIRST_ACTIONS.contains(&action) {
        return;
    }
    // Check enablement before claiming: `capture` drops the event when telemetry
    // is off, and claiming first would burn the slot for a later opt-in.
    if !is_enabled(flag()) {
        return;
    }
    if !claim_first_action_surface(surface) {
        return;
    }
    capture(
        "first_action",
        json!({ "surface": surface, "action": action }),
    );
}

fn claim_first_action_surface(surface: &str) -> bool {
    let mut claimed = false;
    let _ = mutate_settings(|settings| {
        if settings
            .first_action_reported
            .iter()
            .any(|seen| seen == surface)
        {
            return;
        }
        settings.first_action_reported.push(surface.to_string());
        claimed = true;
    });
    claimed
}

pub(crate) fn capture_experiment_started(kind: &str, local: bool, target: Option<&str>) {
    let mut extra = json!({ "kind": kind, "local": local });
    if let (Some(obj), Some(t)) = (extra.as_object_mut(), target) {
        obj.insert("computeTarget".to_string(), json!(t));
    }
    capture("experiment_started", extra);
}

#[cfg(test)]
mod tests {
    use super::*;

    const TELEMETRY_ENV: &[&str] = &["ORX_TELEMETRY_ENV", "ORX_TELEMETRY_HOST"];

    #[tokio::test]
    #[ignore = "run by the official-build telemetry gate; destination is loopback"]
    async fn install_failure_steps_reach_the_collector() {
        use axum::{http::StatusCode, routing::post, Json, Router};
        use harness::{InstallStep, SetupAttempt};

        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        assert_eq!(build_channel(), "production");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        std::env::set_var("ORX_TELEMETRY_HOST", &host);
        assert_eq!(telemetry_host(), host);
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        let app = Router::new().route(
            ANALYTICS_PATH,
            post(move |Json(payload): Json<serde_json::Value>| {
                let sent = sent.clone();
                async move {
                    for event in payload["events"].as_array().unwrap() {
                        assert_eq!(event["name"], "cli_harness_setup");
                        let p = &event["properties"];
                        if p["outcome"] == "failed" {
                            sent.send(p["errorExcerpt"].clone()).unwrap();
                        }
                    }
                    StatusCode::ACCEPTED
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for (step, expected) in [
            (None, serde_json::Value::Null),
            (
                Some(InstallStep::ReleaseLookup),
                json!("managed release lookup"),
            ),
            (
                Some(InstallStep::NativeUpdater),
                json!("native agent updater"),
            ),
            (Some(InstallStep::ManagedCopy), json!("managed agent copy")),
        ] {
            let attempt = SetupAttempt::new("opencode", "update", "manual");
            if let Some(step) = step {
                attempt.set_install_step(step);
            }
            attempt.record(
                "failed",
                "command",
                Some("exit_nonzero"),
                Some(1),
                Some("private.test/?token=secret"),
            );
            let observed = tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
                .await
                .unwrap();
            assert_eq!(observed, Some(expected));
        }
        flush_pending().await;
        server.abort();
    }

    #[tokio::test]
    #[ignore = "release workflow production contract gate"]
    async fn production_contract_is_accepted() {
        assert_eq!(build_channel(), "production");
        harness::assert_production_contract().await;
        let payloads = [
            build_payload(
                "chat_model_usage",
                "cli-release-contract-test",
                json!({
                    "reportId": uuid::Uuid::new_v4().to_string(), "harness": "acp:custom",
                    "chatRef": uuid::Uuid::new_v4().to_string(),
                    "model": null, "provider": null, "inputTokens": 10, "outputTokens": 5,
                    "cacheReadTokens": null, "cacheWriteTokens": null, "reasoningTokens": null,
                    "totalTokens": 15, "outcome": "done", "coverage": "complete",
                    "attribution": "unresolved", "attributionReason": "identity_not_reported",
                }),
            ),
            build_payload(
                "experiment_finished",
                "cli-release-contract-test",
                json!({
                    "harness": "acp:deepseek-harness", "model": null, "provider": null,
                    "status": "done", "attribution": "unresolved", "attributionReason": "invoker_not_linked",
                }),
            ),
            build_payload(
                "harness_setup",
                "cli-release-contract-test",
                json!({"attemptId":uuid::Uuid::new_v4().to_string(),"harness":"opencode","action":"install","trigger":"automatic","outcome":"failed","stage":"verify","reason":"not_ready","exitCode":null,"durationMs":100,"errorExcerpt":null}),
            ),
            build_payload(
                "command",
                "cli-release-contract-test",
                json!({ "command": "up" }),
            ),
            build_payload("app_started", "cli-release-contract-test", json!({})),
            build_payload(
                "telemetry_consent",
                "cli-release-contract-test",
                json!({ "agreed": true }),
            ),
            build_payload(
                "onboarding_completed",
                "cli-release-contract-test",
                json!({}),
            ),
            build_payload(
                "onboarding_research_profile_submitted",
                "cli-release-contract-test",
                json!({ "researchAreas": ["AI/ML"], "paperCount": 1 }),
            ),
            build_payload(
                "project_created",
                "cli-release-contract-test",
                json!({ "local": true }),
            ),
            build_payload(
                "project_created",
                "cli-release-contract-test",
                json!({ "local": true, "creationMode": "blank" }),
            ),
            build_payload(
                "demo_welcome_choice",
                "cli-release-contract-test",
                json!({ "choice": "explore_demo" }),
            ),
            build_payload(
                "chat_session_started",
                "cli-release-contract-test",
                json!({ "harness": "codex" }),
            ),
            build_payload(
                "chat_message_sent",
                "cli-release-contract-test",
                json!({ "harness": "codex" }),
            ),
            build_payload(
                "chat_retry_started",
                "cli-release-contract-test",
                json!({ "harness": "codex", "owner": "orx", "reason": "provider_transient", "attempt": 1 }),
            ),
            build_payload(
                "chat_retry_exhausted",
                "cli-release-contract-test",
                json!({ "harness": "codex", "owner": "orx", "reason": "provider_transient", "attempt": 3 }),
            ),
            build_payload(
                "chat_recovery_action",
                "cli-release-contract-test",
                json!({ "harness": "codex", "owner": "orx", "reason": "terminal_turn", "attempt": 2, "action": "continue" }),
            ),
            build_payload(
                "skill_invoked",
                "cli-release-contract-test",
                json!({ "skill": "reproduce-paper", "source": "slash", "harness": "codex" }),
            ),
            build_payload(
                "experiment_started",
                "cli-release-contract-test",
                json!({ "kind": "run", "local": true, "computeTarget": "local" }),
            ),
        ];
        let launch_modes = [
            UpLaunchMode::Browser,
            UpLaunchMode::NoBrowser,
            UpLaunchMode::Ssh,
            UpLaunchMode::Remote,
            UpLaunchMode::RemoteHost,
        ];
        let launch_payloads = launch_modes.into_iter().flat_map(|mode| {
            [
                build_payload(
                    "command",
                    "cli-release-contract-test",
                    json!({ "command": "up", "mode": mode }),
                ),
                build_payload(
                    "browser_open_failed",
                    "cli-release-contract-test",
                    json!({ "mode": mode }),
                ),
            ]
        });
        let localized = ["app_started", "dashboard_locale"].map(|event| {
            let mut payload = build_payload(event, "cli-release-contract-test", json!({}));
            payload["context"]["locale"] = json!("zh-CN");
            payload
        });
        let signed_in = ["alphaxiv", "openresearch", "none"].map(|state| {
            let mut payload = build_payload("app_started", "cli-release-contract-test", json!({}));
            payload["context"]["signIn"] = json!(state);
            payload
        });
        let panes = WORKSPACE_PANES.map(|pane| {
            build_payload(
                "pane_opened",
                "cli-release-contract-test",
                json!({ "pane": pane }),
            )
        });
        let swarms = ["swarm_proposed", "swarm_started"]
            .map(|event| {
                build_payload(
                    event,
                    "cli-release-contract-test",
                    swarm_roster(3, ["codex", "claude-code", "codex"], Some("ssh_job")),
                )
            })
            .into_iter()
            .chain(SWARM_CONTROL_ACTIONS.map(|action| {
                build_payload(
                    "swarm_control",
                    "cli-release-contract-test",
                    json!({ "action": action }),
                )
            }))
            .chain(SWARM_END_REASONS.map(|reason| {
                build_payload(
                    "swarm_ended",
                    "cli-release-contract-test",
                    json!({ "reason": reason, "durationMinutes": 42, "members": 3 }),
                )
            }));
        for payload in payloads
            .into_iter()
            .chain(launch_payloads)
            .chain(localized)
            .chain(signed_in)
            .chain(panes)
            .chain(swarms)
        {
            assert_eq!(post_payload(&payload).await, DeliveryOutcome::Acknowledged);
        }
    }
}
