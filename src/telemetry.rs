//! Opt-out usage analytics → the first-party OpenResearch API.
//!
//! Why this exists: `orx` shipped with no telemetry, so we had no way to see
//! installs, DAU/WAU, retention, or which commands people actually use. This
//! module sends events under a random per-install UUID that is not tied to an
//! account. The onboarding research profile includes selected categories and
//! user-entered area/background text; paper identifiers stay local.
//!
//! Guarantees, enforced by this module:
//! - **Official builds only.** Source builds never send production telemetry or
//!   generate an install id. The official release workflow embeds the immutable
//!   production build channel; a runtime override may only disable it.
//! - **Opt-out.** A `--no-telemetry` flag and a persistent `orx telemetry off`
//!   (also toggleable from `orx up`). Disabled product telemetry sends nothing
//!   and generates no install id. The telemetry choice itself is the sole
//!   exception: it is queued durably so opt-outs are observable; see
//!   `record_consent`.
//! - **Never blocks or crashes the CLI.** Events enter a disk-backed outbox,
//!   then send on a background task with a bounded flush window. Failed sends
//!   retry on the next run; telemetry errors never enter a command's `?` chain.
//! - **musl-safe.** Reuses a rustls `reqwest` client; adds no TLS/C dependency.

pub(crate) mod harness;

use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

/// Prefix stamped onto every event name by the single wire encoder.
const EVENT_PREFIX: &str = "cli_";
const ANALYTICS_PATH: &str = "/analytics/v1/cli-events";

const BUILD_CHANNEL: &str = env!("ORX_BUILD_CHANNEL");

pub(crate) fn build_channel() -> &'static str {
    BUILD_CHANNEL
}

/// First-party API origin. Overridable with `ORX_TELEMETRY_HOST` so tests can point
/// at a throwaway local listener instead of production.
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

/// Flush window granted to an in-flight send before `#[tokio::main]` tears the
/// runtime down (which cancels un-awaited spawned tasks). On an interactive
/// terminal we can afford the fuller window; on a pipe/CI/cron run we still
/// grant a small one rather than skipping — unlike the update checker (whose
/// dropped cache-warm is a harmless skipped optimization), a dropped telemetry
/// event is *lost data*, and much of this CLI's usage is non-interactive
/// (agents driving `orx` with redirected stderr). Skipping entirely would bias
/// DAU toward humans at a TTY. The bound stays small so scripted runs pay only
/// a tiny tail.
const FLUSH_GRACE_TTY: Duration = Duration::from_millis(250);
const FLUSH_GRACE_PIPE: Duration = Duration::from_millis(120);

/// The flush window appropriate to the current stderr (fuller on a TTY, small
/// on a pipe/CI). Single source of truth for the two constants.
fn flush_window() -> Duration {
    if std::io::stderr().is_terminal() {
        FLUSH_GRACE_TTY
    } else {
        FLUSH_GRACE_PIPE
    }
}

// ---------------------------------------------------------------------------
// Settings — install id + persisted opt-out, at config_dir()/settings.json
// ---------------------------------------------------------------------------

/// Machine-local CLI settings. Lives at `$XDG_CONFIG_HOME/openresearch/
/// settings.json` (the config dir, NOT the R2-snapshotted data dir) so the
/// anonymous install id stays per-install rather than travelling with an agent
/// box's data snapshot. Beyond telemetry, this is the one file for user-level
/// config: the data-dir/compute defaults and the onboarding researcher profile.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_zoom_percent: Option<i32>,
    #[serde(default)]
    pub acp_harnesses: Vec<crate::local::acp::Definition>,
    #[serde(default)]
    pub ssh: crate::config::SshSettings,
    /// Random anonymous id (uuid v4), generated once on first enabled run.
    #[serde(default)]
    pub install_id: Option<String>,
    /// The download page's click id, looked up once when the install id is created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_click_id: Option<String>,
    /// Set by `orx telemetry off`. `Some(true)` = user opted out persistently.
    #[serde(default)]
    pub telemetry_disabled: Option<bool>,
    /// User-chosen data directory (Storage settings). Absent = fall back to the
    /// env/XDG/default chain in `store::data_dir()`. Persisted here — in the one
    /// `settings.json` — so a write can't clobber `install_id`/`telemetry_disabled`
    /// (each mutation re-reads and patches only its own field via `mutate_settings`).
    #[serde(default)]
    pub data_dir: Option<String>,
    /// Legacy repository migration source, retained for remote-install compatibility.
    #[serde(default)]
    pub cache_dir: Option<String>,
    /// Binary selected by the remote installer. The local SSH launcher uses a
    /// separate compatibility file, but retaining this avoids dropping it.
    #[serde(default)]
    pub orx_binary_path: Option<String>,
    /// Default compute target for local-mode launches (Settings → Compute).
    /// Absent = no default: local launches require an explicit `--backend`.
    #[serde(default)]
    pub default_backend: Option<String>,
    /// Default `--flavor`, only meaningful alongside `default_backend` and only
    /// applied when a launch resolves to that same backend without a flavor.
    #[serde(default)]
    pub default_flavor: Option<String>,
    /// Research areas selected in onboarding.
    #[serde(default)]
    pub research_areas: Vec<String>,
    /// Free-text specialization supplied when `Other` is selected.
    #[serde(default)]
    pub other_area: Option<String>,
    /// Free-text researcher background captured in onboarding (Settings →
    /// profile). Optional; absent/empty = never provided.
    #[serde(default)]
    pub background: Option<String>,
    /// alphaXiv/arXiv papers the user linked to their profile in onboarding.
    #[serde(default)]
    pub linked_papers: Vec<ProfilePaper>,
    /// Automatically create and push a private GitHub repository after a new
    /// local project is registered. Existing projects are never changed.
    #[serde(default)]
    pub github_for_new_projects: Option<bool>,
    /// Whether the one-time post-publication default prompt has been answered.
    #[serde(default)]
    pub github_default_prompt_seen: Option<bool>,
    /// Whether the user confirmed Claude full access on this machine while orx runs as root.
    #[serde(default)]
    pub claude_root_full_access: Option<bool>,
    /// Literature sources the user turned off (Settings → Literature sources).
    /// Values are `LitSource::as_str()` names; empty = all sources enabled, so a
    /// source added later defaults to enabled. Enforced by discovery and paper reading.
    #[serde(default)]
    pub disabled_lit_sources: Vec<String>,
    /// Whether orx may install updates on its own (Settings → Updates). Absent =
    /// enabled. Turning it off still leaves the outdated-version warning in
    /// place; only the silent apply stops.
    #[serde(default)]
    pub auto_update: Option<bool>,
    /// Raw, so a channel added by a newer orx reads as this build's channel
    /// instead of making the whole file unreadable.
    #[serde(default)]
    update_channel: Option<serde_json::Value>,
    /// Surfaces whose `first_action` event has already been sent, so a restart
    /// cannot re-report a later action as the user's first one.
    #[serde(default)]
    pub first_action_reported: Vec<String>,
    /// Language the dashboard last reported it is displaying (e.g. `zh-CN`).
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

/// A paper the user linked to their researcher profile.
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

/// The persisted data-dir choice, if any (non-empty). Read by `store::data_dir()`
/// on every open — so it goes through the plain `load_settings` reader, not the
/// locked RMW path. `crate::config` re-exports this as `settings_data_dir`.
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

/// Set or clear the persisted data dir, preserving every other settings field.
/// Routes through `mutate_settings` so it inherits the in-process mutex, the
/// cross-process flock, the atomic temp+rename, and the corrupt-file refusal —
/// the same guarantees `orx telemetry off` relies on. `crate::config` re-exports
/// this as `set_settings_data_dir`.
pub(crate) fn set_persisted_data_dir(data_dir: Option<String>) -> std::io::Result<()> {
    mutate_settings(|s| s.data_dir = data_dir.filter(|v| !v.is_empty()))
}

/// The persisted default compute target, if any: `(backend, flavor)`. A flavor
/// without a backend is meaningless and is dropped. `crate::config` re-exports
/// this as `compute_default`.
pub(crate) fn compute_default() -> Option<(String, Option<String>)> {
    let s = load_settings()?;
    let backend = s.default_backend.filter(|b| !b.is_empty())?;
    Some((backend, s.default_flavor.filter(|f| !f.is_empty())))
}

/// Set or clear the default compute target, preserving every other settings
/// field (same `mutate_settings` guarantees as the data dir). Clearing the
/// backend also clears the flavor — a dangling flavor must not resurface if a
/// different backend is chosen later. `crate::config` re-exports this as
/// `set_compute_default`.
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

/// The persisted researcher profile. Read by the profile settings endpoint and
/// blank-project starter prompts.
pub(crate) fn load_profile() -> ResearchProfile {
    let s = load_settings().unwrap_or_default();
    ResearchProfile {
        research_areas: s.research_areas,
        other_area: s.other_area.filter(|value| !value.trim().is_empty()),
        background: s.background.filter(|value| !value.trim().is_empty()),
        papers: s.linked_papers,
    }
}

/// Set the researcher profile, preserving every other settings field (same
/// `mutate_settings` guarantees as the data dir).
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

/// Literature sources the user has disabled (their `LitSource::as_str()` names).
/// Read by discovery and paper reading; `crate::config` re-exports this as
/// `disabled_lit_sources`.
pub(crate) fn disabled_lit_sources() -> Vec<String> {
    load_settings()
        .map(|s| s.disabled_lit_sources)
        .unwrap_or_default()
}

/// Persist the disabled-source set, preserving every other settings field (same
/// `mutate_settings` guarantees as the data dir).
pub(crate) fn set_disabled_lit_sources(disabled: Vec<String>) -> std::io::Result<()> {
    mutate_settings(|s| s.disabled_lit_sources = disabled)
}

pub(crate) fn github_for_new_projects() -> bool {
    load_settings()
        .and_then(|settings| settings.github_for_new_projects)
        .unwrap_or(false)
}

pub(crate) fn set_github_for_new_projects(enabled: bool) -> std::io::Result<()> {
    mutate_settings(|settings| settings.github_for_new_projects = Some(enabled))
}

/// Whether orx may apply updates on its own. Defaults to enabled — the whole
/// point is that an install nobody tends stays current.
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

/// How this computer is signed in, as a label that names no account, or
/// `None` when the credential files cannot be checked.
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

/// Where a command run in a chat leaves its events for `orx up` to send: orx lets an
/// agent's sandbox write the data directory, not the config directory.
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

/// A chat command's event is about a kilobyte; anything far larger was not queued by orx.
const CHAT_OUTBOX_MAX_BYTES: u64 = 1 << 20;

/// The queued payload at `path`, or `None` for a file that is not one.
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
    /// File doesn't exist — never configured. Safe to create fresh.
    Absent,
    /// Parsed cleanly.
    Loaded(Box<Settings>),
    /// File exists but didn't parse. Treat as "present but unknown".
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

/// Loads settings, or `None` when the file is absent or unreadable/corrupt.
/// A corrupt file is treated as absent for *reads* — telemetry must never
/// surface a hard failure over its own bookkeeping. (Writes are more careful;
/// see `mutate_settings`.)
pub(crate) fn load_settings() -> Option<Settings> {
    match read_settings_state() {
        SettingsState::Loaded(s) => Some(*s),
        _ => None,
    }
}

/// Atomically persist settings: write a uuid-named temp in the same dir, then
/// rename into place (atomic on the same filesystem). This is the pattern
/// `updates::write_check_cache` uses, and for the same reason — separate `orx`
/// processes can write `settings.json` concurrently (the in-process
/// `SETTINGS_LOCK` doesn't guard across PIDs), and a bare `fs::write` can leave
/// a torn file that then parses as corrupt.
#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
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

/// Serializes settings mutations *within this process*. Multiple concurrent
/// read-modify-write callers exist here — the background `cli_command` send
/// (which lazily generates the install id) and the `telemetry` subcommand
/// (which flips `telemetry_disabled`) can run at once. Without this, one
/// whole-object write clobbers the other's field. The mutex makes each mutation
/// re-read, patch only its own field, and write back, so updates merge.
static SETTINGS_LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();

fn settings_lock_path() -> PathBuf {
    crate::config::config_dir().join("settings.lock")
}

/// Acquire the cross-process advisory lock guarding the settings RMW. Returns
/// the held guard (kept alive for the critical section), or `None` if the lock
/// file can't be opened/locked — in which case we proceed unlocked rather than
/// abandon the mutation (best-effort: the in-process mutex still holds, and a
/// lost cross-process update is strictly better than a dropped one). `flock` is
/// advisory and released when the fd closes at end of scope.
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

/// Read-modify-write `settings.json`. `f` patches the current settings; the
/// result is persisted atomically (temp + rename).
///
/// Held across the whole read→modify→write: the in-process `SETTINGS_LOCK`
/// (serializes threads) AND a cross-process `flock` on `settings.lock`. The
/// flock is what prevents a *lost update* between two `orx` PROCESSES — e.g. a
/// concurrent `cli_command` install-id write silently reverting an `orx
/// telemetry off` after it reported success. The atomic rename alone only
/// prevents torn files, not lost updates; the flock closes that gap by making
/// each process's read+write mutually exclusive. (We take a *blocking* `write()`
/// to serialize contending writers, unlike `update.rs`'s `try_write()`, which
/// wants to reject a second concurrent updater — a different intent.) If the
/// file is corrupt the
/// mutation is REFUSED (writes nothing) so a persisted opt-out hiding in an
/// unparseable file is never silently dropped — the caller's change is lost,
/// but the user's privacy choice is preserved.
pub(crate) fn mutate_settings<F: FnOnce(&mut Settings)>(f: F) -> std::io::Result<()> {
    let _guard = SETTINGS_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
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

/// The anonymous installation ID: an existing install id, or a freshly generated
/// one persisted on first use. Returns `None` only if the id can't be persisted
/// (so a run that couldn't write never invents a throwaway id that would inflate
/// install counts on every invocation).
pub(crate) fn install_id() -> Option<String> {
    install_id_or_create(installer_click_id)
}

/// `click_id` runs only for an install without an id, and before the settings lock.
fn install_id_or_create(click_id: impl FnOnce() -> Option<String>) -> Option<String> {
    // Fast path: already generated.
    if let Some(id) = load_settings().and_then(|s| s.install_id) {
        return Some(id);
    }
    let click_id = click_id();
    // Generate + persist under the lock, re-checking inside in case a
    // concurrent caller won the race and already wrote one.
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

/// A click id as openresearch.sh issues and accepts it: a UUIDv7.
fn valid_click_id(text: &str) -> Option<uuid::Uuid> {
    uuid::Uuid::try_parse(text.trim())
        .ok()
        .filter(|id| id.get_version_num() == 7 && id.get_variant() == uuid::Variant::RFC4122)
}

/// The latest click id among the `openresearch.sh/download?c=<id>` URLs quoted in `text`.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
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

/// The pages Spotlight recorded downloads as coming from, read from its index so
/// the Downloads folder is never opened.
#[cfg(target_os = "macos")]
#[cfg_attr(
    target_os = "macos",
    expect(
        clippy::let_underscore_must_use,
        reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
    )
)]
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
    // The first launch waits on this, so a stalled Spotlight costs it at most this long.
    let bytes = receiver.recv_timeout(Duration::from_secs(2)).ok();
    let _ = child.kill();
    let _ = child.wait();
    Some(String::from_utf8_lossy(&bytes?).into_owned())
}

/// The click id of the download page this desktop app's installer came from.
#[cfg(target_os = "macos")]
fn installer_click_id() -> Option<String> {
    let crate::updates::InstallChannel::AppBundle(_) = crate::updates::current_channel().ok()?
    else {
        return None;
    };
    latest_click_id(&spotlight_download_pages()?).map(|id| id.to_string())
}

/// windows/OpenResearch.iss saves the click id beside the desktop app.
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

// Linux browsers don't reliably record the page a download started from.
#[cfg(not(any(target_os = "macos", windows)))]
fn installer_click_id() -> Option<String> {
    None
}

// ---------------------------------------------------------------------------
// Opt-out decision
// ---------------------------------------------------------------------------

/// Why telemetry is off, for `orx telemetry status`. `None` = enabled.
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

/// Resolves whether telemetry is disabled and why. Build/runtime eligibility
/// is checked before flags or settings so source builds never read telemetry
/// state merely to decide whether they may send.
/// `cli_flag` is the `--no-telemetry` global flag.
///
/// User preference controls are intentionally minimal: the `--no-telemetry`
/// flag and persistent `orx telemetry off`. `ORX_TELEMETRY_ENV` is a separate
/// eligibility downgrade for testing official binaries. Automated/CI runs are
/// not otherwise auto-disabled — the `ci` property on every event lets those
/// be filtered at query time instead.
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
    // Persisted state is the only branch that reads disk.
    match read_settings_state() {
        SettingsState::Loaded(s) if s.telemetry_disabled == Some(true) => {
            Some(DisabledReason::Persisted)
        }
        // A present-but-unreadable file might hold an opt-out we can't parse;
        // fail safe (disabled) rather than track someone who may have opted out.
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

/// Convenience: `true` when events should be sent.
fn is_enabled(cli_flag: bool) -> bool {
    disabled_reason(cli_flag).is_none()
}

/// Persist the opt-out flag (used by `orx telemetry on|off`). `true` writes
/// `telemetry_disabled = Some(true)`; `false` clears it. Goes through the same
/// lock as every other mutation so a concurrent install-id write can't clobber
/// it. Returns the io result so the command can report a write failure.
#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
pub(crate) fn set_persisted_disabled(disabled: bool) -> std::io::Result<()> {
    let result = mutate_settings(|s| {
        s.telemetry_disabled = if disabled { Some(true) } else { None };
    });
    if result.is_ok() && disabled {
        cancel_pending();
        remove_queued_product_events();
        let _ = crate::store::Store::open().and_then(|store| store.purge_pending_telemetry());
    }
    result
}

/// Process-global capture of the `--no-telemetry` flag, set once in `main`
/// before any command runs. Command modules fire events without having to
/// thread the global flag through their `run(args)` signatures — they read it
/// here, mirroring the codebase's "read global state at point of use" idiom
/// (cf. env-var reads scattered across modules).
static NO_TELEMETRY_FLAG: OnceLock<bool> = OnceLock::new();

/// Record the parsed `--no-telemetry` flag. Called once from `main`.
#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
pub(crate) fn set_flag(no_telemetry: bool) {
    let _ = NO_TELEMETRY_FLAG.set(no_telemetry);
}

/// The recorded flag (defaults to `false` if `set_flag` was never called, e.g.
/// in unit tests).
fn flag() -> bool {
    *NO_TELEMETRY_FLAG.get().unwrap_or(&false)
}

// ---------------------------------------------------------------------------
// Event construction + send
// ---------------------------------------------------------------------------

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
            // Hosted cloud agents were retired; released CLI installs are human-driven.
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

/// Format epoch milliseconds as a UTC ISO-8601 timestamp
/// (`YYYY-MM-DDTHH:MM:SS.mmmZ`). Pure civil-date math on the UTC timeline — no
/// timezone or DST involved — so no date crate is needed (the codebase has
/// none). Uses the standard days-from-civil algorithm.
pub(crate) fn iso8601_utc(ms: i64) -> String {
    let ms = ms.max(0);
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (hh, mm, ss) = (tod / 3600, (tod % 3600) / 60, tod % 60);

    // days-from-civil inverse (Howard Hinnant's algorithm), epoch 1970-01-01.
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

#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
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

#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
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

/// A chat's id in usage reports: the same for each of its turns, and not the chat's own id.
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

#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
fn transfer_pending_events() {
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

// Stat each path once: concurrent orx processes delete outbox files mid-sort, and a key
// that changes between comparisons breaks total order, which makes `sort` panic.
fn sort_oldest_first(
    paths: &mut [PathBuf],
    mtime: impl FnMut(&PathBuf) -> Option<std::time::SystemTime>,
) {
    paths.sort_by_cached_key(mtime);
}

#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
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
    // ponytail: no eviction preserves retryable events; move to SQLite if queue scans become costly.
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
        // Stable event IDs make concurrent retries harmless at the API dedupe constraint.
        register_pending(tokio::spawn(deliver_retry_payload(path, payload)));
    }
}

/// Queue an event and spawn its send, returning the handle (or `None` when disabled).
/// Not awaited here — callers hold the handle and optionally grant it a flush
/// window at shutdown. Reads the `--no-telemetry` flag from the process-global
/// set in `main`, so there is exactly one flag-access idiom.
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

/// Handles of spawned event sends that haven't been flushed yet. Draining +
/// flushing happens once, at `TelemetrySession::finish` (i.e. process exit), so
/// firing an event never blocks the command's own user-facing output. A
/// key-event `capture` returns immediately; the send races the command's
/// remaining work and is given its landing window only at the end.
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

/// Observe events at the telemetry boundary in an isolated router test, without
/// enabling network sends or changing the user's telemetry preference.
#[cfg(test)]
pub(crate) static TEST_CAPTURE: OnceLock<std::sync::mpsc::Sender<(String, serde_json::Value)>> =
    OnceLock::new();

/// Queue an event on disk, spawn the send, and register its handle for the
/// single exit-time flush. Crucially does NOT await the flush window here —
/// awaiting inline would delay the caller's next `println!` (the "✓ …" success
/// line) by up to the flush duration. Safe to call unconditionally — no-ops when
/// telemetry is disabled. Deliberately not `async` beyond the spawn: nothing to
/// await.
pub(crate) fn capture(event: impl Into<String>, extra: serde_json::Value) {
    #[cfg(test)]
    let event = {
        let event = event.into();
        if let Some(events) = TEST_CAPTURE.get() {
            let _ = events.send((event.clone(), extra.clone()));
        }
        event
    };
    if let Some(handle) = spawn_event(event, extra) {
        register_pending(handle);
    }
}

/// Shared installation ID for consent events that must not touch the install id
/// (declines, and agrees whose id could not be persisted). A fixed sentinel keeps
/// declines from becoming unique installations while remaining unlinkable to a
/// real install.
const CONSENT_SENTINEL_ID: &str = "cli-consent-anonymous";

/// Resolve the consent event's installation ID per the identity policy on
/// [`record_consent`] below. Split out so the identity rules are unit-testable
/// without a network send. NB the `agreed` path calls `install_id()`, which
/// generates + persists an id if absent — acceptable precisely because the
/// user agreed.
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
    // An opt-out carries no dimension beyond the choice itself.
    if !agreed {
        if let Some(context) = payload["context"].as_object_mut() {
            context.remove("locale");
            context.remove("downloadClickId");
            context.remove("signIn");
        }
    }
    payload
}

/// Record a telemetry toggle choice — `cli_telemetry_consent` with
/// `{ agreed: bool }`. Within an eligible official build, this is the ONE event
/// that ignores the user's telemetry preference: it must land even when the
/// user chose to disable telemetry, otherwise off choices would be invisible.
///
/// Identity policy (phantom-free by construction):
/// - `agreed` → the persistent install id. The user just consented to
///   analytics, so tying the consent to the same id their other events use is
///   fine — and it makes opt-ins joinable with the active-install population.
/// - declined (or the id couldn't be persisted) → [`CONSENT_SENTINEL_ID`]. A
///   user opting out must not get a persisted anonymous id as a side effect,
///   and must not mint a phantom person either.
///
/// Awaited with a bounded timeout so a caller (the `orx up` settings handler or
/// the `orx telemetry on/off` command) can fire-and-confirm without hanging.
/// Errors are swallowed — recording consent must never fail the action.
#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
pub(crate) async fn record_consent(agreed: bool) {
    if environment_disabled_reason().is_some() {
        return;
    }
    let event_id = uuid::Uuid::new_v4();
    let payload = consent_payload(agreed, &consent_distinct_id(agreed), event_id);
    let path = persist_payload(outbox_dir(), event_id, &payload);
    let send = deliver_queued_payload(path, payload);
    // Cap the wait so the settings POST / command return promptly even if the
    // network is slow; the send itself also has its own 3s request timeout.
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

/// How `orx up` presents the dashboard. The desktop app reports `app_started` instead.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UpLaunchMode {
    Browser,
    NoBrowser,
    /// Plain `orx up` inside an SSH session, which prints forwarding steps instead.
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

/// Flush every pending event send (the session's `cli_command` plus any key
/// events fired during the command) within ONE shared window — the sends run
/// concurrently, so total tail latency is bounded by a single `FLUSH_GRACE`, not
/// N×. Called once from `TelemetrySession::finish`.
#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
async fn flush_pending() {
    let handles: Vec<_> = match pending().lock() {
        Ok(mut v) => std::mem::take(&mut *v),
        Err(_) => return,
    };
    if handles.is_empty() {
        return;
    }
    // Await all handles together under one deadline. `join_all` completes when
    // every send finishes; the timeout caps the wait if any is slow.
    let _ = tokio::time::timeout(flush_window(), futures::future::join_all(handles)).await;
}

// ---------------------------------------------------------------------------
// Per-invocation session — the DAU/retention/command-usage backbone
// ---------------------------------------------------------------------------

/// Starts CLI or desktop telemetry and, in `finish`, grants all pending sends a
/// brief window to land. Modeled on
/// [`crate::updates::UpdateWarning`].
pub(crate) struct TelemetrySession;

impl TelemetrySession {
    /// Drain queued events and optionally fire the invocation event now.
    /// `command` is a stable event label (see `command_name` in `main.rs`), not
    /// raw user input. Inert when disabled.
    /// The `--no-telemetry` flag is read from the process-global (set in `main`
    /// before this is called), matching every other event path. The handle is
    /// registered in the pending set and flushed by `finish`.
    pub(crate) fn start(command: Option<&str>, mode: Option<UpLaunchMode>) -> TelemetrySession {
        retry_outbox();
        if let Some(command) = command {
            // Bare base name; `build_payload` prefixes it → wire event `cli_command`.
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

    /// Grant every pending send (this session's `cli_command` plus any key
    /// events fired during the command) one shared flush window to land before
    /// the runtime is torn down. Never touches stdout or the exit code.
    /// `_success` is accepted for a future `cli_command_failed` split (the call
    /// site in `main` already threads it, so keeping the param avoids
    /// re-touching main).
    pub(crate) async fn finish(self, _success: bool) {
        retry_outbox();
        flush_pending().await;
    }
}

// ---------------------------------------------------------------------------
// Key event: experiment started
// ---------------------------------------------------------------------------

/// The motivating key event. Fire only on success.
///
/// - `kind`: `"create"` (a node was created) or `"run"` (a run was launched).
/// - `local`: `true` when dispatched via the local `orx up` store path.
///   This is a dispatch axis, not a "runs on this machine" axis — for example,
///   `target="openresearch"` provisions an ephemeral OpenResearch box. Every
///   current dispatch uses the local store path, so callers pass `true` today.
/// - `target`: for a run, a COARSE compute label — the backend/provider name
///   (`"hf"`, `"modal"`, `"k8s"`, `"ssh"`, `"slurm"`, `"ray"`, `"vercel"`, `"openresearch"`,
///   `"local"`) for local-mode runs. `None` for `create` (no compute).
///   Always a fixed enum label, never an id, name, or path.
///
/// One vocabulary axis per property: `target` is always "what compute", `local`
/// is always "which dispatch path". `kind`+`local` tell you how to read `target`.
///
/// Non-blocking: the send is spawned and registered for the exit-time flush, so
/// this returns immediately and never delays the command's own success output.
/// Onboarding screens, in order; must match the API's
/// `CLI_ANALYTICS_ONBOARDING_STEPS` or the event is rejected at ingest.
pub(crate) const ONBOARDING_STEPS: [&str; 3] = ["welcome", "environment", "profile"];
pub(crate) const WELCOME_CHOICES: [&str; 3] = ["explore_demo", "create_project", "dismiss"];
pub(crate) const DEMO_EXPERIMENT_KINDS: [&str; 2] = ["curated", "run"];
/// Starter prompts are usually model-generated, so only the slot position is stable.
/// The upper bound is headroom — the UI renders whatever the model returns.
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

/// `text` as the API's bounded label, which a longer one would fail with the whole batch it rides in.
fn bounded_label(text: &str) -> Option<&str> {
    let text = text.trim();
    (1..=64).contains(&text.chars().count()).then_some(text)
}

/// `model` as the API accepts a model label: an identifier, never a path or URL, which would fail the whole
/// batch it rides in. Stricter than the API, as plain ASCII, so a label it passes always passes there.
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

/// The model button's popup pointing at a newly released model or the feed's free one.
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

/// A model chosen in the picker, with the section its row was in.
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

pub(crate) fn capture_onboarding_step_viewed(step: &str) {
    if !ONBOARDING_STEPS.contains(&step) {
        return;
    }
    capture("onboarding_step_viewed", json!({ "step": step }));
}

/// `curated` replays a recorded demo conversation; `run` launches real compute.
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

/// First action on a surface, sent at most once per surface for the life of the
/// install, so quitting and relaunching cannot promote a later action.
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

/// Claim `surface`'s single first-action slot; true only for the winning caller.
#[expect(
    clippy::let_underscore_must_use,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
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

    #[test]
    fn environment_policy_is_fail_closed_and_downgrade_only() {
        assert!(matches!(
            environment_disabled_reason_for("development", None),
            Some(DisabledReason::DevelopmentBuild)
        ));
        assert!(matches!(
            environment_disabled_reason_for("development", Some("production")),
            Some(DisabledReason::DevelopmentBuild)
        ));
        assert!(environment_disabled_reason_for("production", None).is_none());
        assert!(environment_disabled_reason_for("production", Some("production")).is_none());
        for value in ["development", "test", "off", "", "unexpected"] {
            assert!(matches!(
                environment_disabled_reason_for("production", Some(value)),
                Some(DisabledReason::RuntimeEnvironment)
            ));
        }
        assert!(matches!(
            preference_disabled_reason(true),
            Some(DisabledReason::Flag)
        ));
    }

    #[test]
    fn persisted_opt_out() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }

        assert!(preference_enabled());

        // Persist an opt-out and confirm it disables.
        set_persisted_disabled(true).unwrap();
        assert!(matches!(
            preference_disabled_reason(false),
            Some(DisabledReason::Persisted)
        ));
        assert!(!preference_enabled());

        // Clearing it re-enables (and doesn't wipe the install id via the lock).
        let _ = install_id();
        set_persisted_disabled(false).unwrap();
        assert!(preference_enabled());
        assert!(
            load_settings().and_then(|s| s.install_id).is_some(),
            "clearing opt-out must not clobber the install id"
        );
    }

    #[test]
    fn opt_out_preserves_consent_and_never_consumes_temporary_files() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        std::fs::create_dir_all(outbox_dir()).unwrap();

        let product = outbox_dir().join("product.json");
        let consent = outbox_dir().join("consent.json");
        let malformed = outbox_dir().join("malformed.json");
        let active = outbox_dir().join(".active.tmp");
        #[cfg(unix)]
        let unreadable = outbox_dir().join("unreadable.json");
        std::fs::write(
            &product,
            serde_json::to_vec(&build_payload("command", "did", json!({ "command": "up" })))
                .unwrap(),
        )
        .unwrap();
        std::fs::write(
            &consent,
            serde_json::to_vec(&build_payload(
                "telemetry_consent",
                CONSENT_SENTINEL_ID,
                json!({ "agreed": false }),
            ))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(&malformed, b"not-json").unwrap();
        std::fs::write(&active, b"partial").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("missing", &unreadable).unwrap();

        set_persisted_disabled(true).unwrap();
        assert!(!product.exists());
        assert!(!malformed.exists());
        assert!(consent.exists());
        assert!(active.exists());
        #[cfg(unix)]
        assert!(std::fs::symlink_metadata(unreadable).is_ok());
    }

    #[test]
    fn every_setter_keeps_the_other_fields_even_ones_from_a_newer_orx() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let read = || -> serde_json::Map<String, serde_json::Value> {
            serde_json::from_str(&std::fs::read_to_string(settings_path()).unwrap()).unwrap()
        };
        const ACP_ID: &str = "acp:5b0c3e4e-8f43-4a8e-9a43-1d2f0c6b7a10";
        type Setter = (&'static [&'static str], fn());
        let setters: &[Setter] = &[
            (&["telemetryDisabled"], || {
                set_persisted_disabled(true).unwrap()
            }),
            (&["installId"], || drop(install_id().unwrap())),
            (&["dataDir"], || {
                set_persisted_data_dir(Some("/tmp/orx-moved".into())).unwrap()
            }),
            (&["defaultBackend", "defaultFlavor"], || {
                set_compute_default(Some("modal".into()), Some("a10g".into())).unwrap()
            }),
            (
                &["researchAreas", "otherArea", "background", "linkedPapers"],
                || {
                    set_profile(ResearchProfile {
                        research_areas: vec!["Other".into()],
                        other_area: Some("AI for theorem proving".into()),
                        background: Some("I study RL".into()),
                        papers: vec![ProfilePaper {
                            paper_id: "1706.03762".into(),
                            title: None,
                            unknown: Default::default(),
                        }],
                    })
                    .unwrap()
                },
            ),
            (&["disabledLitSources"], || {
                set_disabled_lit_sources(vec!["biorxiv".into()]).unwrap()
            }),
            (&["githubForNewProjects"], || {
                set_github_for_new_projects(true).unwrap()
            }),
            (&["githubDefaultPromptSeen"], || {
                set_github_default_prompt_seen(true).unwrap()
            }),
            (&["claudeRootFullAccess"], || {
                set_claude_root_full_access(true).unwrap()
            }),
            (&["autoUpdate"], || set_auto_update_enabled(false).unwrap()),
            (&["updateChannel"], || {
                set_update_channel(crate::updates::ReleaseChannel::Canary).unwrap()
            }),
            (&["dashboardLocale"], || {
                set_dashboard_locale("zh-CN").unwrap()
            }),
            (&["firstActionReported"], || {
                assert!(claim_first_action_surface("project"))
            }),
            (&["ssh"], || {
                set_ssh_host("lab".into(), crate::config::SshHostSettings::default()).unwrap()
            }),
            (&["ssh"], || set_ssh_default(Some("lab".into())).unwrap()),
            (&["acpHarnesses"], || {
                crate::local::acp::save(
                    crate::local::acp::Definition {
                        id: ACP_ID.into(),
                        name: "Edited".into(),
                        executable: "agent".into(),
                        arguments: vec![],
                        unknown: Default::default(),
                    },
                    false,
                )
                .unwrap()
            }),
            (&["dataDir"], || set_persisted_data_dir(None).unwrap()),
            (&["defaultBackend", "defaultFlavor"], || {
                set_compute_default(None, None).unwrap()
            }),
            (&["telemetryDisabled"], || {
                set_persisted_disabled(false).unwrap()
            }),
        ];

        let newer = json!({"kept": [1]});
        let seed = json!({
            "fieldFromANewerOrx": newer,
            "updateChannel": "nightly",
            "ssh": {
                "defaultHost": null,
                "hosts": {"lab": {"container": "research", "fieldFromANewerOrx": newer}},
                "fieldFromANewerOrx": newer,
            },
            "acpHarnesses": [{
                "id": ACP_ID,
                "name": "Custom",
                "executable": "agent",
                "arguments": [],
                "fieldFromANewerOrx": newer,
            }],
            "linkedPapers": [{"paperId": "1706.03762", "title": null, "fieldFromANewerOrx": newer}],
            "harnessSnapshot": {
                "event_id": "0b7c1d2e-3f40-4a5b-8c6d-7e8f9a0b1c2d",
                "payload": {},
                "queued": true,
                "fieldFromANewerOrx": newer,
            },
        });
        std::fs::create_dir_all(settings_path().parent().unwrap()).unwrap();
        std::fs::write(settings_path(), seed.to_string()).unwrap();
        assert_eq!(update_channel(), crate::updates::current_release_channel());
        for (owned, set) in setters {
            let before = read();
            set();
            let after = read();
            assert!(
                owned.iter().any(|key| after.get(*key) != before.get(*key)),
                "{owned:?} did not change"
            );
            for (key, value) in before
                .iter()
                .filter(|(key, _)| !owned.contains(&key.as_str()))
            {
                assert_eq!(
                    after.get(key),
                    Some(value),
                    "setting {owned:?} changed {key}"
                );
            }
        }
        let after = serde_json::Value::Object(read());
        for pointer in [
            "/ssh/fieldFromANewerOrx",
            "/ssh/hosts/lab/fieldFromANewerOrx",
            "/acpHarnesses/0/fieldFromANewerOrx",
            "/linkedPapers/0/fieldFromANewerOrx",
            "/harnessSnapshot/fieldFromANewerOrx",
        ] {
            assert_eq!(after.pointer(pointer), Some(&newer), "{pointer}");
        }
    }

    #[test]
    fn acp_definitions_are_independent() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let first = crate::local::acp::Definition {
            id: format!("acp:{}", uuid::Uuid::new_v4()),
            name: "First".into(),
            executable: "agent-one".into(),
            arguments: vec!["a b".into(), "'quoted'".into()],
            unknown: Default::default(),
        };
        let second = crate::local::acp::Definition {
            id: format!("acp:{}", uuid::Uuid::new_v4()),
            name: "Second".into(),
            executable: "agent-two".into(),
            arguments: vec![],
            unknown: Default::default(),
        };
        crate::local::acp::save(first.clone(), true).unwrap();
        crate::local::acp::save(second.clone(), true).unwrap();
        assert_eq!(
            crate::local::acp::definitions(),
            [first.clone(), second.clone()]
        );
        assert!(crate::local::acp::save(first.clone(), true).is_err());
        let mut edited = first.clone();
        edited.executable = "new-agent".into();
        crate::local::acp::save(edited.clone(), false).unwrap();
        assert_eq!(crate::local::acp::definitions(), [edited, second.clone()]);
        crate::local::acp::remove(&first.id).unwrap();
        assert_eq!(crate::local::acp::definitions(), [second]);
        assert!(crate::local::acp::save(first, false).is_err());
    }

    #[test]
    fn blank_profile_text_clears_and_papers_can_be_emptied() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        set_profile(ResearchProfile {
            research_areas: vec!["AI/ML".into(), "Other".into()],
            other_area: Some("AI for theorem proving".into()),
            background: Some("I study RL".into()),
            papers: vec![ProfilePaper {
                paper_id: "1706.03762".into(),
                title: Some("Attention Is All You Need".into()),
                unknown: Default::default(),
            }],
        })
        .unwrap();
        let profile = load_profile();
        assert_eq!(profile.research_areas, vec!["AI/ML", "Other"]);
        assert_eq!(
            profile.other_area.as_deref(),
            Some("AI for theorem proving")
        );
        assert_eq!(profile.background.as_deref(), Some("I study RL"));
        assert_eq!(profile.papers[0].paper_id, "1706.03762");

        set_profile(ResearchProfile {
            research_areas: vec!["Physics".into()],
            other_area: Some("   ".into()),
            background: Some("   ".into()),
            papers: vec![],
        })
        .unwrap();
        let profile = load_profile();
        assert_eq!(profile.research_areas, vec!["Physics"]);
        assert!(profile.other_area.is_none());
        assert!(profile.background.is_none());
        assert!(profile.papers.is_empty());
    }

    #[test]
    fn ssh_settings_round_trip_and_reject_corrupt_config() {
        use crate::config::SshHostSettings;
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        assert!(ssh_settings().unwrap().hosts.is_empty());
        let options = SshHostSettings {
            container: Some("research".into()),
            remote_root: Some("/scratch/lab/orx".into()),
            keep_remote_runs: true,
            ..Default::default()
        };
        set_ssh_host("lab".into(), options.clone()).unwrap();
        set_ssh_default(Some("lab".into())).unwrap();
        let settings = ssh_settings().unwrap();
        assert_eq!(settings.default_host.as_deref(), Some("lab"));
        assert_eq!(settings.hosts["lab"], options);
        for raw in [
            r#"{"ssh":null}"#,
            r#"{"ssh":{"hosts":{"lab":{"container":""}}}}"#,
            r#"{"ssh":{"hosts":[]}}"#,
            "{",
        ] {
            std::fs::write(settings_path(), raw).unwrap();
            assert!(ssh_settings().is_err(), "{raw}");
        }
    }

    #[cfg(desktop_app)]
    #[test]
    fn desktop_zoom_falls_back_outside_its_range() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        assert_eq!(crate::config::desktop_zoom_percent(), 100);
        crate::config::set_desktop_zoom_percent(130).unwrap();
        assert_eq!(crate::config::desktop_zoom_percent(), 130);
        for invalid in [0, 250] {
            mutate_settings(|settings| settings.desktop_zoom_percent = Some(invalid)).unwrap();
            assert_eq!(crate::config::desktop_zoom_percent(), 100);
        }
        std::fs::write(settings_path(), r#"{"telemetryDisabled":true}"#).unwrap();
        assert_eq!(crate::config::desktop_zoom_percent(), 100);
    }

    #[test]
    fn compute_default_never_keeps_a_flavor_without_its_backend() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        set_compute_default(Some("modal".into()), Some("a10g".into())).unwrap();
        assert_eq!(
            compute_default(),
            Some(("modal".to_string(), Some("a10g".to_string())))
        );
        set_compute_default(Some("local".into()), Some(String::new())).unwrap();
        assert_eq!(compute_default(), Some(("local".to_string(), None)));
        set_compute_default(None, Some("dangling".into())).unwrap();
        assert!(load_settings().unwrap().default_flavor.is_none());
        assert!(compute_default().is_none());

        std::fs::write(
            settings_path(),
            r#"{"installId":"abc","telemetryDisabled":false}"#,
        )
        .unwrap();
        assert!(compute_default().is_none());
    }

    #[test]
    fn a_chat_ref_is_stable_per_chat_and_hides_the_chat_id() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let chat = "chat_d4ebbf67-e2b6-4a9a-a51e-67d8a47608cb";
        let first = hashed_chat_ref("install", chat);
        assert_eq!(hashed_chat_ref("install", chat), first);
        assert_ne!(hashed_chat_ref("install", "chat_other"), first);
        assert_ne!(hashed_chat_ref("other-install", chat), first);
        assert!(!first.contains("d4ebbf67"));
        // openresearch.sh accepts only a UUID here.
        assert!(uuid::Uuid::parse_str(&first).is_ok());

        // Telemetry is off in tests: no ref, and no install id minted for one.
        assert_eq!(chat_ref(chat), None);
        assert!(load_settings().and_then(|s| s.install_id).is_none());
    }

    #[test]
    fn install_id_is_stable() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }

        let first = install_id_or_create(|| Some(CLICK.into())).expect("id generated");
        let second = install_id_or_create(|| panic!("an existing install looked its click up"))
            .expect("id persisted");
        assert_eq!(first, second, "install id must be stable across calls");
        // A valid uuid.
        assert!(uuid::Uuid::parse_str(&first).is_ok());
        let click = load_settings().and_then(|s| s.download_click_id);
        assert_eq!(click.as_deref(), Some(CLICK));
    }

    const CLICK: &str = "0193a1b2-c3d4-7e5f-8a6b-0123456789ab";
    const LATER_CLICK: &str = "0193a1b2-c3d5-7e5f-8a6b-0123456789ab";

    #[test]
    fn latest_click_id_comes_from_the_newest_download_page() {
        let hit = |page: &str| {
            format!(
                "/Users/me/Downloads/OpenResearch.dmg   kMDItemWhereFroms = (\n    \
                 \"https://release-assets.githubusercontent.com/asset?c={LATER_CLICK}&sig=x\",\n    \
                 \"{page}\"\n)\n"
            )
        };
        let page =
            |host: &str, click: &str| hit(&format!("https://{host}/download?start=mac&c={click}"));
        let latest = |text: String| latest_click_id(&text).map(|id| id.to_string());

        let both = page("openresearch.sh", CLICK) + &page("www.openresearch.sh", LATER_CLICK);
        assert_eq!(latest(both).as_deref(), Some(LATER_CLICK));
        assert_eq!(
            latest(page("openresearch.sh", CLICK)).as_deref(),
            Some(CLICK)
        );
        for ignored in [
            String::new(),
            hit("https://openresearch.sh/"),
            page("openresearch.sh.example.com", CLICK),
            hit(&format!("https://openresearch.sh/pricing?c={CLICK}")),
            page("openresearch.sh", "not-a-uuid"),
            page("openresearch.sh", "ffffffff-ffff-ffff-ffff-ffffffffffff"),
        ] {
            assert_eq!(latest(ignored.clone()), None, "{ignored}");
        }
    }

    #[test]
    fn standard_payload_shape_excludes_sensitive_fields() {
        let payload = build_payload(
            "experiment_started",
            "test-distinct-id",
            json!({ "kind": "run", "local": false, "computeTarget": "modal" }),
        );

        assert_eq!(payload["schemaVersion"], 1);
        assert_eq!(payload["installId"], "test-distinct-id");
        assert_eq!(payload["events"][0]["name"], "cli_experiment_started");
        assert!(payload["events"][0]["eventId"].is_string());

        let context = &payload["context"];
        assert!(context["cliVersion"].is_string());
        assert_eq!(context["buildChannel"], build_channel());
        assert!(context["os"].is_string());
        assert!(context["arch"].is_string());
        assert!(context["ci"].is_boolean());
        assert_eq!(context["installKind"], "human");
        let props = &payload["events"][0]["properties"];
        // Event-specific coarse props.
        assert_eq!(props["kind"], "run");
        assert_eq!(props["local"], false);
        assert_eq!(props["computeTarget"], "modal");

        assert!(payload["events"][0]["occurredAt"].is_string());

        // Standard product events must not automatically add obvious
        // identifying fields.
        let text = serde_json::to_string(&payload).unwrap();
        for banned in ["email", "token", "path", "repo", "prompt", "title", "home"] {
            assert!(
                !text.contains(banned),
                "payload leaked a `{banned}` field: {text}"
            );
        }
    }

    #[test]
    fn extra_cannot_overwrite_base_context() {
        // A caller passing base keys in `extra` must not corrupt identity/context.
        let payload = build_payload(
            "command",
            "did",
            json!({
                "source": "EVIL",
                "buildChannel": "EVIL",
                "ci": "EVIL",
                "command": "login"
            }),
        );
        let context = &payload["context"];
        assert_eq!(
            context["buildChannel"],
            build_channel(),
            "embedded build channel must win"
        );
        assert!(context["ci"].is_boolean(), "base ci must win");
        // Non-colliding extra keys still land.
        assert_eq!(payload["events"][0]["properties"]["command"], "login");
    }

    #[test]
    fn consent_identity_is_phantom_free() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }

        // Decline: the fixed sentinel, never a fresh UUID, and no persisted id.
        assert_eq!(consent_distinct_id(false), CONSENT_SENTINEL_ID);
        assert_eq!(consent_distinct_id(false), CONSENT_SENTINEL_ID);
        assert!(
            load_settings().and_then(|s| s.install_id).is_none(),
            "a decline must not generate a persisted install id"
        );

        // Agree: the real (now persisted) install id, stable across calls, so
        // opt-ins join the active-install population instead of minting a
        // one-off person.
        let agreed_id = consent_distinct_id(true);
        assert_eq!(
            load_settings().and_then(|s| s.install_id).as_deref(),
            Some(agreed_id.as_str()),
            "an agree ties consent to the persisted install id"
        );
        assert_eq!(consent_distinct_id(true), agreed_id);
    }

    #[test]
    fn first_action_claims_each_surface_once() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }

        assert!(claim_first_action_surface("project"));
        assert!(!claim_first_action_surface("project"));
        assert!(claim_first_action_surface("demo"));
        assert_eq!(
            load_settings()
                .map(|s| s.first_action_reported)
                .unwrap_or_default(),
            vec!["project".to_string(), "demo".to_string()],
        );
    }

    #[test]
    fn a_disabled_first_action_does_not_burn_the_surface() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        set_persisted_disabled(true).unwrap();

        capture_first_action("project", "typed_prompt");
        assert!(
            load_settings()
                .map(|s| s.first_action_reported.is_empty())
                .unwrap_or(true),
            "an opt-out must leave the slot free for a later opt-in"
        );
    }

    #[test]
    fn dimension_events_reject_values_outside_the_allowlists() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }

        capture_first_action("website", "typed_prompt");
        capture_first_action("project", "danced");
        assert!(
            load_settings()
                .map(|s| s.first_action_reported.is_empty())
                .unwrap_or(true),
            "an unknown surface or action must never claim a slot"
        );
        assert!(!STARTER_SLOTS.contains(&0) && !STARTER_SLOTS.contains(&9));
    }

    #[test]
    fn every_event_name_is_cli_prefixed() {
        // Event names remain stable across the first-party migration.
        for (bare, wire) in [
            ("command", "cli_command"),
            ("app_started", "cli_app_started"),
            ("dashboard_locale", "cli_dashboard_locale"),
            ("onboarding_completed", "cli_onboarding_completed"),
            (
                "onboarding_research_profile_submitted",
                "cli_onboarding_research_profile_submitted",
            ),
            ("project_created", "cli_project_created"),
            ("chat_session_started", "cli_chat_session_started"),
            ("chat_message_sent", "cli_chat_message_sent"),
            ("chat_retry_started", "cli_chat_retry_started"),
            ("chat_retry_exhausted", "cli_chat_retry_exhausted"),
            ("chat_recovery_action", "cli_chat_recovery_action"),
            ("skill_invoked", "cli_skill_invoked"),
            ("experiment_started", "cli_experiment_started"),
            ("telemetry_consent", "cli_telemetry_consent"),
            ("onboarding_step_viewed", "cli_onboarding_step_viewed"),
            ("demo_experiment_started", "cli_demo_experiment_started"),
            ("project_starter_clicked", "cli_project_starter_clicked"),
            ("first_action", "cli_first_action"),
            ("demo_welcome_choice", "cli_demo_welcome_choice"),
            ("model_callout", "cli_model_callout"),
            ("model_picked", "cli_model_picked"),
            ("pane_opened", "cli_pane_opened"),
        ] {
            let p = build_payload(bare, "did", json!({}));
            assert_eq!(
                p["events"][0]["name"], wire,
                "`{bare}` must serialize as `{wire}`"
            );
        }
    }

    #[test]
    fn a_model_label_is_an_identifier_the_api_accepts() {
        for model in [
            "claude-fable-5-2",
            "opencode/deepseek-v4.1-flash-free",
            "openrouter/anthropic/claude-opus-5.5",
            "opus[1m]",
        ] {
            assert_eq!(model_label(model), Some(model));
        }
        let long = "m".repeat(257);
        for path in [
            "",
            "/models/llama.gguf",
            "~/llama",
            "file:llama",
            "local//llama",
            "./llama",
            "C:\\llama",
            "llamá",
            long.as_str(),
        ] {
            assert_eq!(model_label(path), None, "{path}");
        }
    }

    #[test]
    fn payloads_reuse_the_supplied_client_event_id() {
        let event_id = uuid::Uuid::new_v4();
        let first = build_payload_with_id("command", "did", event_id, json!({ "command": "run" }));
        let second = build_payload_with_id("command", "did", event_id, json!({ "command": "run" }));
        assert_eq!(
            first["events"][0]["eventId"],
            second["events"][0]["eventId"]
        );
    }

    /// Read one whole HTTP request off `stream`: on Windows, closing with unread data
    /// resets the connection and the client never sees the reply.
    async fn drain_request(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
        use tokio::io::AsyncReadExt as _;

        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = stream.read(&mut buffer).await.unwrap();
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..read]);
            if let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(str::to_owned)
                    })
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap();
                if bytes.len() >= header_end + 4 + content_length {
                    break;
                }
            }
        }
        bytes
    }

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
    async fn sender_posts_the_first_party_endpoint() {
        use tokio::io::AsyncWriteExt;

        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        std::env::set_var("ORX_TELEMETRY_HOST", format!("http://{address}"));
        let event_id = uuid::Uuid::new_v4();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let bytes = drain_request(&mut stream).await;
            stream
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            bytes
        });

        let payload =
            build_payload_with_id("command", "install", event_id, json!({ "command": "run" }));
        assert_eq!(post_payload(&payload).await, DeliveryOutcome::Acknowledged);
        let request = String::from_utf8(server.await.unwrap()).unwrap();
        assert!(request.starts_with("POST /analytics/v1/cli-events HTTP/1.1\r\n"));
        let body = request.split("\r\n\r\n").nth(1).unwrap();
        let payload: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(payload["events"][0]["eventId"], event_id.to_string());
        assert_eq!(payload["events"][0]["name"], "cli_command");
    }

    #[tokio::test]
    async fn outbox_deletes_terminal_responses_and_retries_transient_responses() {
        use tokio::io::AsyncWriteExt;

        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        std::env::set_var(
            "ORX_TELEMETRY_HOST",
            format!("http://{}", listener.local_addr().unwrap()),
        );
        let server = tokio::spawn(async move {
            for status in [
                "400 Bad Request",
                "413 Payload Too Large",
                "408 Request Timeout",
                "429 Too Many Requests",
                "500 Internal Server Error",
                "202 Accepted",
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                drain_request(&mut stream).await;
                let response =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        std::fs::create_dir_all(outbox_dir()).unwrap();
        for should_remain in [false, false, true, true, true, false] {
            let event_id = uuid::Uuid::new_v4();
            let payload =
                build_payload_with_id("command", "install", event_id, json!({ "command": "run" }));
            let path = outbox_dir().join(format!("{event_id}.json"));
            std::fs::write(&path, serde_json::to_vec(&payload).unwrap()).unwrap();
            deliver_queued_payload(Some(path.clone()), payload).await;
            assert_eq!(path.exists(), should_remain);
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn consent_retry_bypasses_persisted_opt_out() {
        use tokio::io::AsyncWriteExt;

        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        std::env::set_var(
            "ORX_TELEMETRY_HOST",
            format!("http://{}", listener.local_addr().unwrap()),
        );
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            drain_request(&mut stream).await;
            stream
                .write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        });
        std::fs::create_dir_all(outbox_dir()).unwrap();
        set_persisted_disabled(true).unwrap();

        let product_path = outbox_dir().join("product.json");
        let product = build_payload("command", "install", json!({ "command": "run" }));
        std::fs::write(&product_path, serde_json::to_vec(&product).unwrap()).unwrap();
        deliver_retry_payload(product_path.clone(), product).await;
        assert!(product_path.exists());

        let consent_path = outbox_dir().join("consent.json");
        let consent = build_payload(
            "telemetry_consent",
            CONSENT_SENTINEL_ID,
            json!({ "agreed": false }),
        );
        std::fs::write(&consent_path, serde_json::to_vec(&consent).unwrap()).unwrap();
        deliver_retry_payload(consent_path.clone(), consent).await;
        assert!(!consent_path.exists());

        server.await.unwrap();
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
        for payload in payloads
            .into_iter()
            .chain(launch_payloads)
            .chain(localized)
            .chain(signed_in)
            .chain(panes)
        {
            assert_eq!(post_payload(&payload).await, DeliveryOutcome::Acknowledged);
        }
    }

    #[test]
    fn telemetry_host_override_only_accepts_loopback_origins() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        std::env::set_var("ORX_TELEMETRY_HOST", "http://127.0.0.1:4000");
        assert_eq!(telemetry_host(), "http://127.0.0.1:4000");
        std::env::set_var("ORX_TELEMETRY_HOST", "https://example.com");
        assert_eq!(telemetry_host(), "https://api.openresearch.sh");
        std::env::set_var("ORX_TELEMETRY_HOST", "http://localhost:4000/path");
        assert_eq!(telemetry_host(), "https://api.openresearch.sh");
    }

    #[test]
    fn payload_context_carries_the_dashboard_locale_once_reported() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let before = build_payload("app_started", "did", json!({}));
        assert!(before["context"].get("locale").is_none());
        set_dashboard_locale("zh-CN").unwrap();
        let after = build_payload("app_started", "did", json!({}));
        assert_eq!(after["context"]["locale"], "zh-CN");
    }

    #[test]
    fn payload_context_carries_only_a_valid_download_click_id() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let click_id = |stored: Option<&str>| {
            mutate_settings(|s| s.download_click_id = stored.map(str::to_string)).unwrap();
            build_payload("app_started", "did", json!({}))["context"]["downloadClickId"].clone()
        };
        assert!(click_id(None).is_null());
        assert!(click_id(Some("not-a-uuid")).is_null());
        assert_eq!(click_id(Some(CLICK)), CLICK);
    }

    #[test]
    fn payload_context_reports_how_this_computer_is_signed_in() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let sign_in =
            || build_payload("app_started", "did", json!({}))["context"]["signIn"].clone();
        assert_eq!(sign_in(), "none");
        let config = crate::config::config_dir();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("credentials.json"), "{}").unwrap();
        assert_eq!(sign_in(), "openresearch");
        std::fs::write(config.join("alphaxiv-forwarded.json"), "{}").unwrap();
        assert_eq!(sign_in(), "alphaxiv");
        std::fs::remove_file(config.join("alphaxiv-forwarded.json")).unwrap();
        std::fs::write(config.join("alphaxiv.json"), "{}").unwrap();
        assert_eq!(sign_in(), "alphaxiv");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let unsearchable = std::fs::Permissions::from_mode(0o000);
            std::fs::set_permissions(&config, unsearchable).unwrap();
            let unknown = sign_in();
            std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(
                unknown.is_null(),
                "unchecked sign-in was reported as {unknown}"
            );
        }
    }

    #[test]
    fn consent_payload_carries_agreed_flag() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        set_dashboard_locale("es").unwrap();
        mutate_settings(|s| s.download_click_id = Some(CLICK.into())).unwrap();
        for agreed in [true, false] {
            let p = consent_payload(agreed, "did", uuid::Uuid::new_v4());
            assert_eq!(p["events"][0]["name"], "cli_telemetry_consent");
            assert_eq!(p["events"][0]["properties"]["agreed"], agreed);
            assert_eq!(p["context"].get("locale").is_some(), agreed);
            assert_eq!(p["context"].get("downloadClickId").is_some(), agreed);
            assert_eq!(p["context"].get("signIn").is_some(), agreed);
        }
    }

    #[test]
    fn product_event_payloads_have_expected_properties() {
        let onboarding = build_payload("onboarding_completed", "did", json!({}));
        assert_eq!(onboarding["events"][0]["name"], "cli_onboarding_completed");
        assert!(property_keys(&onboarding).is_empty());

        let app = build_payload("app_started", "did", json!({}));
        assert_eq!(app["events"][0]["name"], "cli_app_started");
        assert!(property_keys(&app).is_empty());

        let research_profile = build_payload(
            "onboarding_research_profile_submitted",
            "did",
            json!({
                "researchAreas": ["AI/ML", "Other"],
                "otherArea": "AI for theorem proving",
                "background": "I study formal reasoning systems.",
                "paperCount": 1,
            }),
        );
        assert_eq!(
            research_profile["events"][0]["name"],
            "cli_onboarding_research_profile_submitted"
        );
        assert_eq!(
            research_profile["events"][0]["properties"]["researchAreas"][1],
            "Other"
        );
        assert_eq!(
            research_profile["events"][0]["properties"]["otherArea"],
            "AI for theorem proving"
        );
        assert_eq!(
            research_profile["events"][0]["properties"]["background"],
            "I study formal reasoning systems."
        );
        assert_eq!(research_profile["events"][0]["properties"]["paperCount"], 1);
        let profile_text = serde_json::to_string(&research_profile).unwrap();
        for forbidden in ["paperId", "title"] {
            assert!(!profile_text.contains(forbidden));
        }

        let project = build_payload("project_created", "did", json!({ "local": true }));
        assert_eq!(project["events"][0]["name"], "cli_project_created");
        assert_eq!(project["events"][0]["properties"]["local"], true);
        assert_eq!(property_keys(&project), vec!["local"]);

        let chat = build_payload("chat_session_started", "did", json!({ "harness": "codex" }));
        assert_eq!(chat["events"][0]["name"], "cli_chat_session_started");
        assert_eq!(chat["events"][0]["properties"]["harness"], "codex");
        assert_eq!(property_keys(&chat), vec!["harness"]);

        let message = build_payload("chat_message_sent", "did", json!({ "harness": "codex" }));
        assert_eq!(message["events"][0]["name"], "cli_chat_message_sent");
        assert_eq!(property_keys(&message), vec!["harness"]);

        let skill = build_payload(
            "skill_invoked",
            "did",
            json!({ "skill": "reproduce-paper", "source": "slash", "harness": "codex" }),
        );
        assert_eq!(skill["events"][0]["name"], "cli_skill_invoked");
        assert_eq!(skill["events"][0]["properties"]["skill"], "reproduce-paper");
        assert_eq!(skill["events"][0]["properties"]["source"], "slash");
        assert_eq!(skill["events"][0]["properties"]["harness"], "codex");
        assert_eq!(property_keys(&skill), vec!["harness", "skill", "source"]);
    }

    fn property_keys(payload: &serde_json::Value) -> Vec<&str> {
        let mut keys: Vec<_> = payload["events"][0]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn project_creation_modes_are_allowlisted() {
        for mode in ["blank", "folder", "paper"] {
            let parsed: ProjectCreationMode = serde_json::from_value(json!(mode)).unwrap();
            assert_eq!(json!(parsed), json!(mode));
        }
        assert!(serde_json::from_value::<ProjectCreationMode>(json!("/private/path")).is_err());
    }

    #[test]
    fn up_launch_modes_follow_the_dashboard_code_paths() {
        if !crate::config::in_test_child(&["SSH_CONNECTION", "SSH_TTY", "SSH_CLIENT"]) {
            return;
        }
        let args = |argv: &[&str]| {
            use clap::Parser;
            match crate::Cli::parse_from(argv).command {
                Some(crate::Command::Up(args)) => UpLaunchMode::of(&args),
                _ => unreachable!(),
            }
        };
        let cases = [
            (&["orx", "up"][..], "browser"),
            (&["orx", "up", "--no-browser"], "no_browser"),
            (&["orx", "up", "--remote", "box"], "remote"),
            (
                &["orx", "up", "--no-browser", "--remote-host"],
                "remote_host",
            ),
        ];
        for (argv, mode) in cases {
            assert_eq!(json!(args(argv)), json!(mode), "{argv:?}");
        }
        std::env::set_var("SSH_CONNECTION", "1.2.3.4 5 6.7.8.9 22");
        assert_eq!(args(&["orx", "up"]), UpLaunchMode::Ssh);
        assert_eq!(json!(UpLaunchMode::Ssh), json!("ssh"));
    }

    #[tokio::test]
    async fn environment_disabled_consent_never_creates_an_install_id() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        if build_channel() == "production" {
            std::env::set_var("ORX_TELEMETRY_ENV", "off");
        }
        assert!(environment_disabled_reason().is_some());

        record_consent(false).await;
        record_consent(true).await;
        assert!(
            load_settings().and_then(|s| s.install_id).is_none(),
            "environment-disabled consent must not generate a persisted install id"
        );
    }

    #[tokio::test]
    async fn environment_disabled_all_capture_paths_stay_inert() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        if build_channel() == "production" {
            std::env::set_var("ORX_TELEMETRY_ENV", "off");
        }
        assert!(environment_disabled_reason().is_some());

        let session = TelemetrySession::start(Some("up"), Some(UpLaunchMode::Browser));
        harness::capture_initial(&json!({"harnesses":[]}));
        harness::SetupAttempt::new("opencode", "install", "automatic");
        capture_onboarding_completed();
        capture_onboarding_research_profile(&ResearchProfile::default());
        capture_project_created(true, Some(ProjectCreationMode::Blank));
        capture_browser_open_failed(UpLaunchMode::Browser);
        capture_demo_welcome_choice("explore_demo");
        capture_chat_session_started("codex");
        capture_chat_message_sent("codex");
        capture_skill_invoked("reproduce-paper", "slash", Some("codex"));
        capture_experiment_started("run", true, Some("local"));

        assert!(pending().lock().unwrap().is_empty());
        session.finish(true).await;
        assert!(load_settings().and_then(|s| s.install_id).is_none());
    }

    #[test]
    fn iso8601_is_correct() {
        // 0 ms → the Unix epoch.
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00.000Z");
        // A known instant: 2021-01-01T00:00:00.000Z = 1_609_459_200_000 ms.
        assert_eq!(iso8601_utc(1_609_459_200_000), "2021-01-01T00:00:00.000Z");
        // Millis + time-of-day: 2021-01-01T00:00:00.123Z + 1h2m3s.
        let ms = 1_609_459_200_000 + 123 + ((3600 + 2 * 60 + 3) * 1000);
        assert_eq!(iso8601_utc(ms), "2021-01-01T01:02:03.123Z");
        // Leap-year day: 2020-02-29T12:00:00.000Z = 1_582_977_600_000 ms.
        assert_eq!(iso8601_utc(1_582_977_600_000), "2020-02-29T12:00:00.000Z");
        // Negative clamps to epoch rather than panicking.
        assert_eq!(iso8601_utc(-5), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn corrupt_settings_fails_safe_and_is_not_clobbered() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }

        let path = settings_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ this is not json").unwrap();

        // Fail safe: an unreadable file is treated as "disabled", not "enabled".
        assert!(matches!(
            preference_disabled_reason(false),
            Some(DisabledReason::CorruptSettings)
        ));

        // A mutation must REFUSE rather than overwrite the corrupt file, so a
        // persisted opt-out potentially hiding in it is never silently dropped.
        assert!(set_persisted_disabled(true).is_err());
        let after = std::fs::read(&path).unwrap();
        assert_eq!(
            after, b"{ this is not json",
            "corrupt file must be preserved"
        );
    }

    #[tokio::test]
    async fn capture_respects_the_embedded_build_channel() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        // Dead endpoint: the send will fail fast; we only care about registration
        // and that flush_pending returns (bounded, never hangs).
        std::env::set_var("ORX_TELEMETRY_HOST", "http://127.0.0.1:9");
        // Start clean in case another capture-path test ran first.
        pending().lock().unwrap().clear();

        // Disabled (persisted opt-out) → nothing registered. Using the persisted
        // flag rather than the process-global `--no-telemetry` flag, which is a
        // write-once OnceLock another test may already have set.
        set_persisted_disabled(true).unwrap();
        capture("experiment_started", json!({ "kind": "run" }));
        assert!(
            pending().lock().unwrap().is_empty(),
            "disabled capture must register nothing"
        );
        set_persisted_disabled(false).unwrap();

        // With the preference on, capture follows the embedded build channel.
        capture("experiment_started", json!({ "kind": "run" }));
        if build_channel() == "production" {
            assert_eq!(pending().lock().unwrap().len(), 1);
            flush_pending().await;
        } else {
            assert!(pending().lock().unwrap().is_empty());
            assert!(load_settings().and_then(|s| s.install_id).is_none());
        }
        assert!(
            pending().lock().unwrap().is_empty(),
            "flush_pending must drain the pending set"
        );
    }

    #[tokio::test]
    async fn chat_commands_leave_delivery_to_orx_up() {
        if !crate::config::in_test_child(&[crate::local::chat::LOCAL_SESSION_ENV]) {
            return;
        }
        std::env::set_var(crate::local::chat::LOCAL_SESSION_ENV, "1");
        let event_id = uuid::Uuid::new_v4();
        let payload =
            build_payload_with_id("command", "install", event_id, json!({ "command": "exp" }));

        assert!(send_or_stage(event_id, payload.clone()).is_none());
        let staged = chat_outbox_dir().join(format!("{event_id}.json"));
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&staged).unwrap()).unwrap();
        assert_eq!(written, payload);
        assert_eq!(queued_payload_paths(), vec![staged.clone()]);
        assert!(!outbox_dir().exists());
        assert!(!crate::store::data_dir().join("orx.db").exists());

        set_persisted_disabled(true).unwrap();
        assert!(!staged.exists());
    }

    #[test]
    fn the_chat_outbox_reads_only_events_queued_under_their_own_name() {
        if !crate::config::in_test_child(TELEMETRY_ENV) {
            return;
        }
        let event_id = uuid::Uuid::new_v4();
        let payload =
            build_payload_with_id("command", "install", event_id, json!({ "command": "exp" }));
        std::fs::create_dir_all(chat_outbox_dir()).unwrap();
        let queued = chat_outbox_dir().join(format!("{event_id}.json"));
        std::fs::write(&queued, serde_json::to_vec(&payload).unwrap()).unwrap();
        assert_eq!(read_queued_payload(&queued).unwrap(), Some(payload.clone()));

        let renamed = chat_outbox_dir().join(format!("{}.json", uuid::Uuid::new_v4()));
        std::fs::rename(&queued, &renamed).unwrap();
        assert_eq!(read_queued_payload(&renamed).unwrap(), None);

        // A setup snapshot names its file for the batch, not its first event.
        let snapshot = outbox_dir().join("batch.json");
        std::fs::create_dir_all(outbox_dir()).unwrap();
        std::fs::write(&snapshot, serde_json::to_vec(&payload).unwrap()).unwrap();
        assert_eq!(
            read_queued_payload(&snapshot).unwrap(),
            Some(payload.clone())
        );

        #[cfg(unix)]
        {
            let private = chat_outbox_dir().join("private.txt");
            std::fs::write(&private, serde_json::to_vec(&payload).unwrap()).unwrap();
            std::os::unix::fs::symlink(&private, &queued).unwrap();
            assert!(read_queued_payload(&queued).is_err());

            let pipe = chat_outbox_dir().join(format!("{}.json", uuid::Uuid::new_v4()));
            let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            assert_eq!(read_queued_payload(&pipe).unwrap(), None);
        }
    }

    #[test]
    fn outbox_sort_stats_each_file_once() {
        let mut paths: Vec<PathBuf> = (0..64)
            .map(|i| PathBuf::from(format!("{i}.json")))
            .collect();
        let mut stats = 0;
        sort_oldest_first(&mut paths, |_| {
            stats += 1;
            None
        });
        assert_eq!(stats, paths.len());
    }
}
