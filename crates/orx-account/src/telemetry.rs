use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use orx_store::Store;
use serde_json::json;

const EVENT_PREFIX: &str = "cli_";
pub const ANALYTICS_PATH: &str = "/analytics/v1/cli-events";

const BUILD_CHANNEL: &str = env!("ORX_BUILD_CHANNEL");

pub fn build_channel() -> &'static str {
    BUILD_CHANNEL
}

pub fn telemetry_host() -> String {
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

pub use orx_system::clock::iso8601_utc;
pub use orx_system::settings::*;

pub fn update_channel() -> crate::updates::ReleaseChannel {
    load_settings()
        .and_then(|settings| settings.update_channel)
        .and_then(|channel| serde_json::from_value(channel).ok())
        .unwrap_or_else(crate::updates::current_release_channel)
}

pub fn set_update_channel(channel: crate::updates::ReleaseChannel) -> std::io::Result<()> {
    mutate_settings(|settings| settings.update_channel = Some(serde_json::json!(channel)))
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

pub fn outbox_dir() -> PathBuf {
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

pub fn install_id() -> Option<String> {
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

pub enum DisabledReason {
    DevelopmentBuild,
    RuntimeEnvironment,
    Flag,
    Persisted,
    CorruptSettings,
}

impl DisabledReason {
    pub fn as_str(&self) -> &'static str {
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

pub fn disabled_reason(cli_flag: bool) -> Option<DisabledReason> {
    environment_disabled_reason().or_else(|| preference_disabled_reason(cli_flag))
}

pub fn effective_disabled_reason() -> Option<DisabledReason> {
    disabled_reason(flag())
}

pub fn preference_enabled() -> bool {
    preference_disabled_reason(false).is_none()
}

pub fn is_enabled(cli_flag: bool) -> bool {
    disabled_reason(cli_flag).is_none()
}

pub fn set_persisted_disabled(disabled: bool, open: OpenStore) -> std::io::Result<()> {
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
        transfer_pending_events(open);
    }
    result
}

fn purge_marker(outbox: &std::path::Path) -> PathBuf {
    outbox.join("purge-requested")
}

static NO_TELEMETRY_FLAG: OnceLock<bool> = OnceLock::new();

pub fn set_flag(no_telemetry: bool) {
    let _ = NO_TELEMETRY_FLAG.set(no_telemetry);
}

pub fn flag() -> bool {
    *NO_TELEMETRY_FLAG.get().unwrap_or(&false)
}

fn http() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| crate::net::remote_client().build().expect("http client"))
}

fn is_ci() -> bool {
    std::env::var_os("CI").is_some()
}

pub use orx_system::ids::HARNESS_IDS as IDS;

/// The label telemetry sends in place of `id`; analytics rows group by it, so it never changes.
const ACP_LABELS: [(&str, &str); 9] = [
    (
        "acp:dee4a440-fd64-4217-a4a7-1d4c148c0dd1",
        "acp:deepseek-harness",
    ),
    ("acp:a8b48911-e95c-42cb-bc35-bab3aa83e5e2", "acp:kimi"),
    ("acp:1dba9897-707b-4cd8-b595-c8c26115f563", "acp:minimax"),
    ("acp:2f1639e0-3f0f-4594-bb5b-a4078c36d5a4", "acp:zcode"),
    ("acp:467b1900-c3c3-47c1-8b87-09389e1c44b5", "acp:pi"),
    ("acp:3d392186-692e-4b90-93b4-bb398f40007a", "acp:oh-my-pi"),
    ("acp:565e351e-62c7-488f-a58a-914d30cc5776", "acp:devin"),
    ("acp:ac7f713b-b520-40d2-9b56-75deca1574c7", "acp:grok"),
    ("acp:c33b22bc-6d2e-44c6-a5d6-117dd6722f7f", "acp:fx"),
];

pub fn wire_id(id: &str) -> Option<&'static str> {
    if id.starts_with("acp:") {
        return Some(
            ACP_LABELS
                .iter()
                .find(|(builtin, label)| id == *builtin || id == *label)
                .map_or("acp:custom", |(_, label)| *label),
        );
    }
    IDS.into_iter().find(|known| *known == id)
}

pub fn build_payload_with_id(
    event: &str,
    install_id: &str,
    event_id: uuid::Uuid,
    mut properties: serde_json::Value,
) -> serde_json::Value {
    if let Some(id) = properties["harness"].as_str().and_then(wire_id) {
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

#[cfg(feature = "test-hooks")]
pub fn build_payload(
    event: &str,
    install_id: &str,
    properties: serde_json::Value,
) -> serde_json::Value {
    build_payload_with_id(event, install_id, uuid::Uuid::new_v4(), properties)
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeliveryOutcome {
    Acknowledged,
    Rejected,
    Retryable,
}

pub async fn post_payload(payload: &serde_json::Value) -> DeliveryOutcome {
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

pub fn persist_payload(
    dir: PathBuf,
    event_id: uuid::Uuid,
    payload: &serde_json::Value,
) -> Option<PathBuf> {
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{event_id}.json"));
    crate::paths::atomic_write_with_mode(&path, &serde_json::to_vec(payload).ok()?, Some(0o600))
        .ok()?;
    #[cfg(unix)]
    std::fs::File::open(&dir).ok()?.sync_all().ok()?;
    Some(path)
}

pub async fn deliver_payload(path: Option<PathBuf>, payload: serde_json::Value) {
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

pub fn register_pending(handle: tokio::task::JoinHandle<()>) {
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

pub fn accounting_reports_enabled() -> bool {
    is_enabled(flag())
}

pub fn chat_ref(chat_id: &str) -> Option<String> {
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

pub fn pending_event_payload(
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

fn transfer_pending_events(open: OpenStore) {
    if !crate::store::is_owner() {
        return;
    }
    let marker = purge_marker(&outbox_dir());
    let requested = marker.try_exists().unwrap_or(true);
    if requested || !preference_enabled() {
        let purged = open()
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
    let Ok(store) = open() else {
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

pub fn retry_outbox(open: OpenStore) {
    if environment_disabled_reason().is_some() || crate::invocation::in_local_session() {
        return;
    }
    transfer_pending_events(open);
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
    if crate::invocation::in_local_session() {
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

pub fn capture(event: impl Into<String>, extra: serde_json::Value) {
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

pub async fn record_consent(agreed: bool) {
    if environment_disabled_reason().is_some() {
        return;
    }
    let event_id = uuid::Uuid::new_v4();
    let payload = consent_payload(agreed, &consent_distinct_id(agreed), event_id);
    let path = persist_payload(outbox_dir(), event_id, &payload);
    let send = deliver_queued_payload(path, payload);
    let _ = tokio::time::timeout(Duration::from_secs(3), send).await;
}

pub fn capture_onboarding_completed() {
    capture("onboarding_completed", json!({}));
}

pub fn capture_onboarding_research_profile(profile: &ResearchProfile) {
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

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCreationMode {
    Blank,
    Folder,
    Paper,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpLaunchMode {
    Browser,
    NoBrowser,
    Ssh,
    Remote,
    RemoteHost,
}

pub fn capture_browser_open_failed(mode: UpLaunchMode) {
    capture("browser_open_failed", json!({ "mode": mode }));
}

pub fn capture_project_created(local: bool, mode: Option<ProjectCreationMode>) {
    let mut properties = json!({ "local": local });
    if let Some(mode) = mode {
        properties["creationMode"] = json!(mode);
    }
    capture("project_created", properties);
}

pub fn capture_demo_welcome_choice(choice: &str) {
    if !WELCOME_CHOICES.contains(&choice) {
        return;
    }
    capture("demo_welcome_choice", json!({ "choice": choice }));
}

pub fn capture_chat_session_started(harness: &str) {
    capture("chat_session_started", json!({ "harness": harness }));
}

pub fn capture_chat_message_sent(harness: &str) {
    capture("chat_message_sent", json!({ "harness": harness }));
}

pub fn capture_skill_invoked(skill: &str, source: &str, harness: Option<&str>) {
    let mut properties = json!({ "skill": skill, "source": source });
    if let Some(harness) = harness {
        properties["harness"] = json!(harness);
    }
    capture("skill_invoked", properties);
}

pub async fn flush_pending() {
    let handles: Vec<_> = match pending().lock() {
        Ok(mut v) => std::mem::take(&mut *v),
        Err(_) => return,
    };
    if handles.is_empty() {
        return;
    }
    let _ = tokio::time::timeout(flush_window(), futures::future::join_all(handles)).await;
}

pub type OpenStore = fn() -> crate::error::Result<Store>;

pub struct TelemetrySession {
    open: OpenStore,
}

impl TelemetrySession {
    pub fn start(
        command: Option<&str>,
        mode: Option<UpLaunchMode>,
        open: OpenStore,
    ) -> TelemetrySession {
        retry_outbox(open);
        if let Some(command) = command {
            let mut properties = json!({ "command": command });
            if let Some(mode) = mode {
                properties["mode"] = json!(mode);
            }
            capture("command", properties);
        }
        TelemetrySession { open }
    }

    #[cfg(desktop_app)]
    pub fn start_app(open: OpenStore) -> TelemetrySession {
        retry_outbox(open);
        capture("app_started", json!({}));
        TelemetrySession { open }
    }

    pub async fn finish(self, _success: bool) {
        retry_outbox(self.open);
        flush_pending().await;
    }
}

pub const ONBOARDING_STEPS: [&str; 3] = ["welcome", "environment", "profile"];
pub const WELCOME_CHOICES: [&str; 3] = ["explore_demo", "create_project", "dismiss"];
pub const DEMO_EXPERIMENT_KINDS: [&str; 2] = ["curated", "run"];
pub const STARTER_SLOTS: std::ops::RangeInclusive<u8> = 1..=8;
pub const FIRST_ACTION_SURFACES: [&str; 2] = ["demo", "project"];
pub const FIRST_ACTIONS: [&str; 7] = [
    "starter_click",
    "typed_prompt",
    "open_experiment",
    "open_file",
    "run_experiment",
    "create_experiment",
    "open_settings",
];

pub const MODEL_CALLOUT_KINDS: [&str; 2] = ["release", "free"];
pub const MODEL_CALLOUT_ACTIONS: [&str; 3] = ["shown", "opened", "dismissed"];
pub const ANNOUNCEMENT_ACTIONS: [&str; 3] = ["shown", "clicked", "dismissed"];
pub const MODEL_PICKER_SECTIONS: [&str; 5] = ["free", "favorites", "lab", "older", "search"];
pub const WORKSPACE_PANES: [&str; 10] = [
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

pub const LABEL_CHARS: usize = 64;

pub fn bounded_label(text: &str) -> Option<&str> {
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

pub fn capture_model_callout(kind: &str, action: &str, model: &str, harness: &str) {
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

pub fn capture_announcement(id: &str, action: &str) {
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

pub fn capture_model_picked(section: &str, model: &str, harness: &str, new: bool, free: bool) {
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

pub fn capture_pane_opened(pane: &str) {
    if !WORKSPACE_PANES.contains(&pane) {
        return;
    }
    capture("pane_opened", json!({ "pane": pane }));
}

pub const SWARM_CONTROL_ACTIONS: [&str; 8] = [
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
pub const SWARM_END_REASONS: [&str; 5] = [
    "stopped",
    "archived",
    "deleted",
    "time_limit",
    "spend_limit",
];

pub fn swarm_roster<'a>(
    members: u64,
    harnesses: impl IntoIterator<Item = &'a str>,
    compute_backend: Option<&str>,
) -> serde_json::Value {
    let harnesses: std::collections::BTreeSet<&str> =
        harnesses.into_iter().filter_map(wire_id).collect();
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

pub fn capture_swarm_proposed<'a>(
    members: u64,
    harnesses: impl IntoIterator<Item = &'a str>,
    compute_backend: Option<&str>,
) {
    capture(
        "swarm_proposed",
        swarm_roster(members, harnesses, compute_backend),
    );
}

pub fn capture_swarm_started<'a>(
    members: u64,
    harnesses: impl IntoIterator<Item = &'a str>,
    compute_backend: Option<&str>,
) {
    capture(
        "swarm_started",
        swarm_roster(members, harnesses, compute_backend),
    );
}

pub fn capture_swarm_control(action: &str) {
    if !SWARM_CONTROL_ACTIONS.contains(&action) {
        return;
    }
    capture("swarm_control", json!({ "action": action }));
}

pub fn capture_swarm_ended(reason: &str, duration_ms: i64, members: usize) {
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

pub fn capture_onboarding_step_viewed(step: &str) {
    if !ONBOARDING_STEPS.contains(&step) {
        return;
    }
    capture("onboarding_step_viewed", json!({ "step": step }));
}

pub fn capture_demo_experiment_started(kind: &str, experiment: &str) {
    if !DEMO_EXPERIMENT_KINDS.contains(&kind) || experiment.is_empty() {
        return;
    }
    capture(
        "demo_experiment_started",
        json!({ "kind": kind, "experiment": experiment }),
    );
}

pub fn capture_project_starter_clicked(slot: u8) {
    if !STARTER_SLOTS.contains(&slot) {
        return;
    }
    capture("project_starter_clicked", json!({ "slot": slot }));
}

pub fn capture_first_action(surface: &str, action: &str) {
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

pub fn capture_experiment_started(kind: &str, local: bool, target: Option<&str>) {
    let mut extra = json!({ "kind": kind, "local": local });
    if let (Some(obj), Some(t)) = (extra.as_object_mut(), target) {
        obj.insert("computeTarget".to_string(), json!(t));
    }
    capture("experiment_started", extra);
}
