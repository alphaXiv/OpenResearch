use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

pub use crate::db::telemetry::stage;
use crate::db::AccountDb;
use serde_json::json;
use system::error::Result;
use system::settings::{InitialSnapshot, ResearchProfile};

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

fn sign_in() -> Option<&'static str> {
    if crate::alphaxiv::signed_in_checked().ok()? {
        Some("alphaxiv")
    } else if crate::credentials::credentials_present().ok()? {
        Some("openresearch")
    } else {
        Some("none")
    }
}

fn outbox_dir() -> PathBuf {
    system::paths::config_dir().join("telemetry-outbox")
}

fn chat_outbox_dir() -> PathBuf {
    system::paths::data_dir().join("telemetry-outbox")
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
    if let Some(id) = system::settings::read().ok().and_then(|s| s.install_id) {
        return Some(id);
    }
    let click_id = click_id();
    let mut result = None;
    system::settings::update(|s| {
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

    let mut child = system::process::command("/usr/bin/mdfind")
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
    let exe = system::paths::canonicalize(std::env::current_exe().ok()?).ok()?;
    let Some(system::paths::AppInstall::Bundle(_)) = system::paths::app_install(&exe) else {
        return None;
    };
    latest_click_id(&spotlight_download_pages()?).map(|id| id.to_string())
}

#[cfg(windows)]
fn installer_click_id() -> Option<String> {
    let exe = system::paths::canonicalize(std::env::current_exe().ok()?).ok()?;
    let Some(system::paths::AppInstall::Portable(dir)) = system::paths::app_install(&exe) else {
        return None;
    };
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
    match system::settings::read() {
        Ok(s) if s.telemetry_disabled == Some(true) => Some(DisabledReason::Persisted),
        Ok(_) => None,
        Err(_) => Some(DisabledReason::CorruptSettings),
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

pub fn set_persisted_disabled(owners: store::Owners, disabled: bool) -> Result<()> {
    if disabled {
        let dir = outbox_dir();
        std::fs::create_dir_all(&dir)?;
        std::fs::write(purge_marker(&dir), [])?;
    }
    let result = system::settings::update(|s| {
        s.telemetry_disabled = if disabled { Some(true) } else { None };
    });
    if result.is_ok() && disabled {
        cancel_pending();
        remove_queued_product_events();
        transfer_pending_events(owners);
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
    CLIENT.get_or_init(|| system::net::remote_client().build().expect("http client"))
}

fn is_ci() -> bool {
    std::env::var_os("CI").is_some()
}

fn build_payload_with_id(
    event: &str,
    install_id: &str,
    event_id: uuid::Uuid,
    properties: serde_json::Value,
) -> serde_json::Value {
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
            "occurredAt": system::iso8601_utc(system::now_ms()),
            "properties": properties,
        }],
    });
    if let Some(sign_in) = sign_in() {
        payload["context"]["signIn"] = json!(sign_in);
    }
    let settings = system::settings::read().ok();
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

fn persist_payload(
    dir: PathBuf,
    event_id: uuid::Uuid,
    payload: &serde_json::Value,
) -> Option<PathBuf> {
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{event_id}.json"));
    system::paths::atomic_write_with_mode(&path, &serde_json::to_vec(payload).ok()?, Some(0o600))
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

pub fn staged(event: Event<'_>) -> Option<(String, serde_json::Value)> {
    if !is_enabled(flag()) {
        return None;
    }
    let (name, properties) = event.wire()?;
    let event_id = uuid::Uuid::new_v4();
    let payload = build_payload_with_id(name, &install_id()?, event_id, properties);
    Some((event_id.to_string(), payload))
}

pub fn initial_state_snapshot(
    install: &str,
    states: impl Iterator<Item = serde_json::Value>,
) -> InitialSnapshot {
    let event_id = uuid::Uuid::new_v4();
    let mut payload = build_payload_with_id("harness_initial_state", install, event_id, json!({}));
    let template = payload["events"][0].clone();
    payload["events"] = serde_json::Value::Array(
        states
            .map(|properties| {
                let mut event = template.clone();
                event["eventId"] = json!(uuid::Uuid::new_v4().to_string());
                event["properties"] = properties;
                event
            })
            .collect(),
    );
    InitialSnapshot {
        event_id: event_id.to_string(),
        payload,
        queued: false,
        unknown: Default::default(),
    }
}

pub fn send_initial_state_snapshots() {
    let mut queued = Vec::new();
    let saved = system::settings::update(|settings| {
        for snapshot in [
            &mut settings.harness_snapshot,
            &mut settings.acp_harness_snapshot,
        ]
        .into_iter()
        .filter_map(Option::as_mut)
        .filter(|snapshot| !snapshot.queued)
        {
            if let Some(path) = uuid::Uuid::parse_str(&snapshot.event_id)
                .ok()
                .and_then(|id| persist_payload(outbox_dir(), id, &snapshot.payload))
            {
                snapshot.queued = true;
                queued.push((path, snapshot.payload.clone()));
            }
        }
    });
    if saved.is_ok() {
        for (path, payload) in queued {
            register_pending(tokio::spawn(deliver_payload(Some(path), payload)));
        }
    }
}

fn transfer_pending_events(owners: store::Owners) {
    if !store::is_owner() {
        return;
    }
    let marker = purge_marker(&outbox_dir());
    let requested = marker.try_exists().unwrap_or(true);
    if requested || !preference_enabled() {
        let purged = store::Store::open()
            .and_then(|store| AccountDb(&store).purge_pending_telemetry(owners))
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
    let Ok(store) = store::Store::open() else {
        return;
    };
    let Ok(events) = AccountDb(&store).pending_telemetry() else {
        return;
    };
    for (id, payload) in events {
        let Ok(event_id) = uuid::Uuid::parse_str(&id) else {
            continue;
        };
        if persist_payload(outbox_dir(), event_id, &payload).is_some() {
            let _ = AccountDb(&store).acknowledge_pending_telemetry(&id);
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

pub fn retry_outbox(owners: store::Owners) {
    if environment_disabled_reason().is_some() || system::shell_env::in_local_session() {
        return;
    }
    transfer_pending_events(owners);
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
    if system::shell_env::in_local_session() {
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

fn emit(event: impl Into<String>, extra: serde_json::Value) {
    if let Some(handle) = spawn_event(event, extra) {
        register_pending(handle);
    }
}

#[derive(Clone)]
pub struct Harness<'a>(std::borrow::Cow<'a, str>);

impl Harness<'static> {
    pub fn new(harness: &agents_contract::Harness) -> Self {
        Self(std::borrow::Cow::Borrowed(match harness {
            agents_contract::Harness::Acp(_) => "acp:custom",
            agents_contract::Harness::Unknown(_) => "unknown",
            builtin => builtin.builtin_id().unwrap_or("unknown"),
        }))
    }

    pub fn unknown() -> Self {
        Self(std::borrow::Cow::Borrowed("unknown"))
    }

    pub fn acp_preset(label: &'static str) -> Self {
        Self(std::borrow::Cow::Borrowed(label))
    }
}

impl Harness<'_> {
    pub fn id(&self) -> &str {
        &self.0
    }
}

pub struct Retry<'a> {
    pub harness: Harness<'a>,
    pub owner: &'a str,
    pub reason: &'a str,
    pub attempt: i64,
}

impl Retry<'_> {
    fn properties(&self) -> serde_json::Value {
        json!({
            "harness": self.harness.0,
            "owner": self.owner,
            "reason": self.reason,
            "attempt": self.attempt,
        })
    }
}

pub struct HarnessSetup<'a> {
    pub attempt_id: uuid::Uuid,
    pub harness: Harness<'a>,
    pub action: &'a str,
    pub trigger: &'a str,
    pub outcome: &'a str,
    pub stage: &'a str,
    pub reason: Option<&'a str>,
    pub exit_code: Option<u32>,
    pub duration_ms: u64,
    pub error_excerpt: Option<String>,
}

pub enum Event<'a> {
    OnboardingCompleted,
    OnboardingResearchProfile(&'a ResearchProfile),
    OnboardingStepViewed(&'a str),
    BrowserOpenFailed(UpLaunchMode),
    AgentOutputLimitHit {
        harness: Harness<'a>,
        request: Option<&'a str>,
        agent_version: Option<&'a str>,
    },
    ProjectCreated {
        local: bool,
        mode: Option<ProjectCreationMode>,
    },
    ProjectStarterClicked(u8),
    DemoWelcomeChoice(&'a str),
    DemoExperimentStarted {
        kind: &'a str,
        experiment: &'a str,
    },
    FirstAction {
        surface: &'a str,
        action: &'a str,
    },
    ExperimentStarted {
        kind: &'a str,
        local: bool,
        target: Option<&'a str>,
    },
    ChatSessionStarted {
        harness: Harness<'a>,
    },
    ChatMessageSent {
        harness: Harness<'a>,
    },
    ChatRetryStarted(Retry<'a>),
    ChatRetryExhausted(Retry<'a>),
    ChatRecoveryAction {
        retry: Retry<'a>,
        action: &'a str,
    },
    SkillInvoked {
        skill: &'a str,
        source: &'a str,
        harness: Option<Harness<'a>>,
    },
    ModelCallout {
        kind: &'a str,
        action: &'a str,
        model: &'a str,
        harness: Harness<'a>,
    },
    ModelPicked {
        section: &'a str,
        model: &'a str,
        harness: Harness<'a>,
        new: bool,
        free: bool,
    },
    Announcement {
        id: &'a str,
        action: &'a str,
    },
    PaneOpened(&'a str),
    DashboardLocale,
    SwarmProposed(SwarmRoster<'a>),
    SwarmStarted(SwarmRoster<'a>),
    SwarmControl(&'a str),
    SwarmEnded {
        reason: &'a str,
        duration_ms: i64,
        members: usize,
    },
    ResearchStarted {
        chat: &'a str,
        trigger: &'a str,
        harness: Harness<'a>,
    },
    ResearchReviewRequested {
        chat: &'a str,
    },
    ResearchReviewerStarted {
        chat: &'a str,
        harness: Harness<'a>,
    },
    ResearchEnded {
        chat: &'a str,
        reason: &'a str,
    },
    HarnessSetup(HarnessSetup<'a>),
    HarnessDetect {
        fill_id: uuid::Uuid,
        pass: &'a str,
        duration_ms: u64,
        first_ready_ms: Option<u64>,
        installed: usize,
        ready: usize,
    },
    ChatModelUsage {
        harness: Harness<'a>,
        properties: serde_json::Value,
    },
    ExperimentFinished {
        harness: Option<Harness<'a>>,
        properties: serde_json::Value,
    },
}

pub struct SwarmRoster<'a> {
    pub members: u64,
    pub harnesses: Vec<Harness<'a>>,
    pub compute_backend: Option<&'a str>,
}

impl Event<'_> {
    fn wire(self) -> Option<(&'static str, serde_json::Value)> {
        Some(match self {
            Self::OnboardingCompleted => ("onboarding_completed", json!({})),
            Self::OnboardingResearchProfile(profile) => (
                "onboarding_research_profile_submitted",
                json!({
                    "researchAreas": profile.research_areas,
                    "otherArea": profile.other_area,
                    "background": profile.background,
                    "paperCount": profile.papers.len(),
                }),
            ),
            Self::OnboardingStepViewed(step) => {
                if !ONBOARDING_STEPS.contains(&step) {
                    return None;
                }
                ("onboarding_step_viewed", json!({ "step": step }))
            }
            Self::BrowserOpenFailed(mode) => ("browser_open_failed", json!({ "mode": mode })),
            Self::AgentOutputLimitHit {
                harness,
                request,
                agent_version,
            } => (
                "agent_output_limit_hit",
                json!({
                    "harness": harness.0,
                    "request": request.and_then(bounded_label),
                    "agentVersion": agent_version.and_then(bounded_label),
                }),
            ),
            Self::ProjectCreated { local, mode } => {
                let mut properties = json!({ "local": local });
                if let Some(mode) = mode {
                    properties["creationMode"] = json!(mode);
                }
                ("project_created", properties)
            }
            Self::ProjectStarterClicked(slot) => {
                if !STARTER_SLOTS.contains(&slot) {
                    return None;
                }
                ("project_starter_clicked", json!({ "slot": slot }))
            }
            Self::DemoWelcomeChoice(choice) => {
                if !WELCOME_CHOICES.contains(&choice) {
                    return None;
                }
                ("demo_welcome_choice", json!({ "choice": choice }))
            }
            Self::DemoExperimentStarted { kind, experiment } => {
                if !DEMO_EXPERIMENT_KINDS.contains(&kind) || experiment.is_empty() {
                    return None;
                }
                (
                    "demo_experiment_started",
                    json!({ "kind": kind, "experiment": experiment }),
                )
            }
            Self::FirstAction { surface, action } => {
                if !FIRST_ACTION_SURFACES.contains(&surface) || !FIRST_ACTIONS.contains(&action) {
                    return None;
                }
                // Check enablement before claiming: `capture` drops the event when telemetry
                // is off, and claiming first would burn the slot for a later opt-in.
                if !is_enabled(flag()) {
                    return None;
                }
                if !claim_first_action_surface(surface) {
                    return None;
                }
                (
                    "first_action",
                    json!({ "surface": surface, "action": action }),
                )
            }
            Self::ExperimentStarted {
                kind,
                local,
                target,
            } => {
                let mut extra = json!({ "kind": kind, "local": local });
                if let (Some(obj), Some(t)) = (extra.as_object_mut(), target) {
                    obj.insert("computeTarget".to_string(), json!(t));
                }
                ("experiment_started", extra)
            }
            Self::ChatSessionStarted { harness } => {
                ("chat_session_started", json!({ "harness": harness.0 }))
            }
            Self::ChatMessageSent { harness } => {
                ("chat_message_sent", json!({ "harness": harness.0 }))
            }
            Self::ChatRetryStarted(retry) => ("chat_retry_started", retry.properties()),
            Self::ChatRetryExhausted(retry) => ("chat_retry_exhausted", retry.properties()),
            Self::ChatRecoveryAction { retry, action } => {
                let mut properties = retry.properties();
                properties["action"] = json!(action);
                ("chat_recovery_action", properties)
            }
            Self::SkillInvoked {
                skill,
                source,
                harness,
            } => {
                let mut properties = json!({ "skill": skill, "source": source });
                if let Some(harness) = harness {
                    properties["harness"] = json!(harness.0);
                }
                ("skill_invoked", properties)
            }
            Self::ModelCallout {
                kind,
                action,
                model,
                harness,
            } => {
                let (Some(model), Some(harness)) = (model_label(model), bounded_label(&harness.0))
                else {
                    return None;
                };
                if !MODEL_CALLOUT_KINDS.contains(&kind) || !MODEL_CALLOUT_ACTIONS.contains(&action)
                {
                    return None;
                }
                (
                    "model_callout",
                    json!({ "kind": kind, "action": action, "model": model, "harness": harness }),
                )
            }
            Self::ModelPicked {
                section,
                model,
                harness,
                new,
                free,
            } => {
                let (Some(model), Some(harness)) = (model_label(model), bounded_label(&harness.0))
                else {
                    return None;
                };
                if !MODEL_PICKER_SECTIONS.contains(&section) {
                    return None;
                }
                (
                    "model_picked",
                    json!({ "section": section, "model": model, "harness": harness, "new": new, "free": free }),
                )
            }
            Self::Announcement { id, action } => {
                let id = bounded_label(id)?;
                if !ANNOUNCEMENT_ACTIONS.contains(&action) {
                    return None;
                }
                (
                    "announcement",
                    json!({ "announcement": id, "action": action }),
                )
            }
            Self::PaneOpened(pane) => {
                if !WORKSPACE_PANES.contains(&pane) {
                    return None;
                }
                ("pane_opened", json!({ "pane": pane }))
            }
            Self::DashboardLocale => ("dashboard_locale", json!({})),
            Self::SwarmProposed(roster) => (
                "swarm_proposed",
                swarm_roster(
                    roster.members,
                    roster.harnesses.iter().map(Harness::id),
                    roster.compute_backend,
                ),
            ),
            Self::SwarmStarted(roster) => (
                "swarm_started",
                swarm_roster(
                    roster.members,
                    roster.harnesses.iter().map(Harness::id),
                    roster.compute_backend,
                ),
            ),
            Self::SwarmControl(action) => {
                if !SWARM_CONTROL_ACTIONS.contains(&action) {
                    return None;
                }
                ("swarm_control", json!({ "action": action }))
            }
            Self::SwarmEnded {
                reason,
                duration_ms,
                members,
            } => {
                if !SWARM_END_REASONS.contains(&reason) {
                    return None;
                }
                (
                    "swarm_ended",
                    json!({
                        "reason": reason,
                        "durationMinutes": duration_ms.max(0) / 60_000,
                        "members": members,
                    }),
                )
            }
            Self::ResearchStarted {
                chat,
                trigger,
                harness,
            } => {
                if !RESEARCH_TRIGGERS.contains(&trigger) {
                    return None;
                }
                (
                    "research_started",
                    json!({ "chatRef": chat_ref(chat)?, "trigger": trigger, "harness": harness.0 }),
                )
            }
            Self::ResearchReviewRequested { chat } => (
                "research_review_requested",
                json!({ "chatRef": chat_ref(chat)? }),
            ),
            Self::ResearchReviewerStarted { chat, harness } => (
                "research_reviewer_started",
                json!({ "chatRef": chat_ref(chat)?, "harness": harness.0 }),
            ),
            Self::ResearchEnded { chat, reason } => {
                if !RESEARCH_END_REASONS.contains(&reason) {
                    return None;
                }
                (
                    "research_ended",
                    json!({ "chatRef": chat_ref(chat)?, "reason": reason }),
                )
            }
            Self::HarnessSetup(setup) => (
                "harness_setup",
                json!({
                    "attemptId": setup.attempt_id.to_string(), "harness": setup.harness.0, "action": setup.action, "trigger": setup.trigger,
                    "outcome": setup.outcome, "stage": setup.stage, "reason": setup.reason,
                    "exitCode": setup.exit_code, "durationMs": setup.duration_ms,
                    "errorExcerpt": setup.error_excerpt,
                }),
            ),
            Self::HarnessDetect {
                fill_id,
                pass,
                duration_ms,
                first_ready_ms,
                installed,
                ready,
            } => (
                "harness_detect",
                json!({
                    "fillId": fill_id.to_string(),
                    "pass": pass,
                    "durationMs": duration_ms.min(9_007_199_254_740_991),
                    "firstReadyMs": first_ready_ms.map(|ms| ms.min(9_007_199_254_740_991)),
                    "installed": installed.min(64),
                    "ready": ready.min(64),
                }),
            ),
            Self::ChatModelUsage {
                harness,
                properties,
            } => ("chat_model_usage", with_harness(properties, Some(harness))?),
            Self::ExperimentFinished {
                harness,
                properties,
            } => ("experiment_finished", with_harness(properties, harness)?),
        })
    }
}

pub fn capture(event: Event<'_>) {
    if let Some((name, properties)) = event.wire() {
        emit(name, properties);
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

pub struct TelemetrySession {
    owners: store::Owners,
}

impl TelemetrySession {
    pub fn start(
        owners: store::Owners,
        command: Option<&str>,
        mode: Option<UpLaunchMode>,
    ) -> TelemetrySession {
        retry_outbox(owners);
        if let Some(command) = command {
            let mut properties = json!({ "command": command });
            if let Some(mode) = mode {
                properties["mode"] = json!(mode);
            }
            emit("command", properties);
        }
        TelemetrySession { owners }
    }

    pub fn start_app(owners: store::Owners) -> TelemetrySession {
        retry_outbox(owners);
        emit("app_started", json!({}));
        TelemetrySession { owners }
    }

    pub async fn finish(self, _success: bool) {
        retry_outbox(self.owners);
        flush_pending().await;
    }
}

const ONBOARDING_STEPS: [&str; 3] = ["welcome", "environment", "profile"];
const WELCOME_CHOICES: [&str; 3] = ["explore_demo", "create_project", "dismiss"];
const DEMO_EXPERIMENT_KINDS: [&str; 2] = ["curated", "run"];
const STARTER_SLOTS: std::ops::RangeInclusive<u8> = 1..=8;
const FIRST_ACTION_SURFACES: [&str; 2] = ["demo", "project"];
const FIRST_ACTIONS: [&str; 7] = [
    "starter_click",
    "typed_prompt",
    "open_experiment",
    "open_file",
    "run_experiment",
    "create_experiment",
    "open_settings",
];

const MODEL_CALLOUT_KINDS: [&str; 2] = ["release", "free"];
const MODEL_CALLOUT_ACTIONS: [&str; 3] = ["shown", "opened", "dismissed"];
const ANNOUNCEMENT_ACTIONS: [&str; 3] = ["shown", "clicked", "dismissed"];
const MODEL_PICKER_SECTIONS: [&str; 5] = ["free", "favorites", "lab", "older", "search"];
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

fn with_harness(
    mut properties: serde_json::Value,
    harness: Option<Harness<'_>>,
) -> Option<serde_json::Value> {
    let carried = !properties["harness"].is_null();
    debug_assert!(!carried, "telemetry properties carry a raw harness");
    if carried {
        eprintln!("orx: telemetry event dropped: its properties carry a raw harness");
        return None;
    }
    properties["harness"] = json!(harness.map(|harness| harness.0));
    Some(properties)
}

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

pub const RESEARCH_TRIGGERS: [&str; 2] = ["agent", "resume"];
pub const RESEARCH_END_REASONS: [&str; 6] = [
    "agent",
    "user_stopped",
    "user_paused",
    "setting_off",
    "archived",
    "deleted",
];

pub fn swarm_roster<'a>(
    members: u64,
    harnesses: impl IntoIterator<Item = &'a str>,
    compute_backend: Option<&str>,
) -> serde_json::Value {
    let harnesses: std::collections::BTreeSet<&str> = harnesses.into_iter().collect();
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

fn claim_first_action_surface(surface: &str) -> bool {
    let mut claimed = false;
    let _ = system::settings::update(|settings| {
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
