use std::collections::HashMap;
use std::future::Future;
use std::io::SeekFrom;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, RequestExt as _, Router};
use futures::stream::{try_unfold, TryStreamExt as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs::File;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio::sync::{watch, Mutex, RwLock, Semaphore};
use tokio::task::JoinHandle;
use tower::ServiceExt as _;

use crate::events::relay::unless_silent;
use crate::host::{
    ControlResponse, HostDescriptor, RestartReq, ATTACHED_MARKER, HOST_MARKER, HOST_NOT_RESPONDING,
    RESTART_REFUSED,
};
use crate::ssh::{HostKeyPolicy, SshTarget};
use crate::BoxFuture;
use base64::Engine as _;
use session::{LinkFailure, Record, Refused, Reply, Session, LOGIN_PATH_LIMIT};
use system::error::{anyhow, bail, Context, Error, Result};
use system::process::sh_quote;

mod session;

const HEALTH_TIMEOUT: Duration = Duration::from_secs(60);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const PREPARE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const FILE_SILENT_TICKS: u32 = 10;
const QUICK_ANSWER: Duration = Duration::from_secs(2);
const PICTURES_AT_ONCE: usize = 6;
const LATE_FILES_AT_ONCE: usize = 2;
static LATE_FILES: Semaphore = Semaphore::const_new(LATE_FILES_AT_ONCE);
const UPLOAD_PIECE: usize = 64 * 1024;
const FIRST_ROUND: f64 = 256.0 * 1024.0;
const ROUND_KEPT: Duration = Duration::from_secs(10);
const QUESTION_LEAD: Duration = Duration::from_millis(5);
pub const DASHBOARD_PROTOCOL: u32 = 10;
pub const BUILD_HEADER: &str = "x-orx-build";
pub const PROTOCOL_HEADER: &str = "x-orx-protocol";

pub trait Laptop: Send + Sync {
    fn build_id(&self) -> &'static str;
    fn canary_tag(&self) -> Option<&'static str>;
    fn build_channel(&self) -> &'static str;
    fn build_is_newer(&self, theirs: (&semver::Version, &str)) -> bool;
    fn repo_url(&self) -> &'static str;
    fn latest_canary_tag(&self, timeout: Duration) -> BoxFuture<'static, Result<String>>;
    fn canary_cli_url(&self, tag: &str, target: &str) -> String;
    fn published_sha256<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Option<String>>>;
    fn handing_off(&self) -> bool;
    fn alphaxiv_access(&self) -> BoxFuture<'static, Result<Option<serde_json::Value>>>;
    fn spa(&self, uri: axum::http::Uri) -> BoxFuture<'static, Response>;
    fn workspace_routes(&self, session: Arc<RemoteSession>) -> Router;
    fn gateway_router(&self, workspace: Router, session: Arc<RemoteSession>) -> Router;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Build {
    Same,
    Older,
    Newer,
}

fn compatible(build: Build, protocol: Option<u32>) -> bool {
    match protocol {
        Some(protocol) => protocol == DASHBOARD_PROTOCOL,
        None => build == Build::Same,
    }
}

fn compare_build(laptop: &dyn Laptop, version: &str, build_id: Option<&str>) -> Build {
    let ours = laptop.build_id();
    let theirs = build_id.unwrap_or(version);
    if theirs == ours {
        return Build::Same;
    }
    let newer = semver::Version::parse(version)
        .is_ok_and(|version| laptop.build_is_newer((&version, theirs)));
    if newer {
        Build::Newer
    } else {
        Build::Older
    }
}

pub fn updates_itself(host: &str, binary: &str) -> bool {
    keeps_matched(host) && !is_desktop_app_path(binary)
}

fn keeps_matched(host: &str) -> bool {
    match system::settings::read() {
        Ok(settings) => settings.matched_remotes.iter().any(|saved| saved == host),
        Err(error) => {
            eprintln!("orx up: not updating {host} to match: {error:#}");
            false
        }
    }
}

pub fn set_keeps_matched(host: &str, keep: bool) -> Result<()> {
    system::settings::update(|settings| {
        settings.matched_remotes.retain(|saved| saved != host);
        if keep {
            settings.matched_remotes.push(host.to_string());
        }
    })
    .with_context(|| format!("Could not save whether to keep '{host}' on this computer's version"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSessionStatus {
    Connecting,
    NeedsInstall,
    NeedsUpdate,
    NeedsLocalUpdate,
    Applying,
    Connected,
    Reconnecting,
    Restarting,
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NeedsUser {
    SignIn,
    HostKeyChanged,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteUiPreferences {
    pub theme: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInstallPathsInfo {
    pub binary: String,
    pub database: String,
    pub cache: String,
}

impl From<&RemoteInstallPaths> for RemoteInstallPathsInfo {
    fn from(paths: &RemoteInstallPaths) -> Self {
        Self {
            binary: paths.binary.clone(),
            database: paths.database.clone(),
            cache: paths.cache.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSshKey {
    pub account: String,
    pub offer: bool,
    pub in_use: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SshKeyResult {
    Done,
    WantsMore,
    Refused,
    Failed,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SshKeyStep {
    Make,
    Add,
    Check,
    Save,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshKeySetUp {
    pub result: SshKeyResult,
    pub step: Option<SshKeyStep>,
    pub reason: Option<String>,
    pub public_key: Option<String>,
    pub may_remain: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyStopped {
    pub public_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSessionInfo {
    pub id: String,
    pub host: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub user: Option<String>,
    pub status: RemoteSessionStatus,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub version: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub build_id: Option<String>,
    pub gateway_url: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub error: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub repair_command: Option<String>,
    #[schemars(schema_with = "system::schema::nullable::<NeedsUser>")]
    pub needs_user: Option<NeedsUser>,
    #[schemars(schema_with = "system::schema::nullable::<RemoteSshKey>")]
    pub ssh_key: Option<RemoteSshKey>,
    #[schemars(schema_with = "system::schema::nullable::<RemoteInstallPathsInfo>")]
    pub install_paths: Option<RemoteInstallPathsInfo>,
    pub ui_preferences: RemoteUiPreferences,
    pub can_start_new_host: bool,
    pub can_update: bool,
    pub connections: u64,
}

impl RemoteSessionInfo {
    fn set_build(&mut self, version: &str, build_id: Option<&str>) {
        self.version = Some(version.into());
        self.build_id = build_id.map(Into::into);
    }

    fn set_status(&mut self, status: RemoteSessionStatus, error: Option<String>) {
        self.status = status;
        self.error = error;
        self.repair_command = None;
        self.needs_user = None;
    }

    fn fail(&mut self, error: &system::error::Error) {
        let status = if error.is::<RemoteNewer>() {
            RemoteSessionStatus::NeedsLocalUpdate
        } else {
            RemoteSessionStatus::Disconnected
        };
        self.set_status(status, Some(error.to_string()));
        self.repair_command = repair_command_for(error);
        self.needs_user = error
            .downcast_ref::<Refused>()
            .and_then(|refused| refused.needs_user);
    }
}

#[derive(Clone)]
pub struct OverSocket;

#[derive(Clone)]
pub struct Upload {
    pub file: Arc<Mutex<File>>,
    pub sent: watch::Sender<u64>,
}

impl Upload {
    fn body(&self) -> Body {
        Body::from_stream(try_unfold((self.clone(), 0), |(upload, at)| async move {
            upload.sent.send_replace(at);

            let mut piece = vec![0; UPLOAD_PIECE];
            let mut file = upload.file.lock().await;
            file.seek(SeekFrom::Start(at)).await?;
            let length = file.read(&mut piece).await?;
            drop(file);

            piece.truncate(length);
            let next = (upload, at + length as u64);
            Ok::<_, std::io::Error>((length > 0).then_some((piece, next)))
        }))
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Contact {
    #[default]
    Heard,
    Asked,
    Silent,
}

#[derive(Clone)]
pub(crate) struct UpstreamRoute {
    port: u16,
    token: String,
    contact: Arc<watch::Sender<Contact>>,
    round: Arc<Mutex<Option<UploadRound>>>,
}

struct UploadRound {
    size: f64,
    sent: f64,
    used: Instant,
    first_answer: JoinHandle<Result<Instant>>,
}

impl UpstreamRoute {
    pub(crate) fn heard(&self) {
        self.contact
            .send_if_modified(|contact| std::mem::take(contact) != Contact::Heard);
    }
}

#[derive(Clone, Default)]
pub(crate) struct Upstream {
    pub(crate) route: Option<UpstreamRoute>,
    pub(crate) instance: String,
    pub(crate) stalls: u64,
}

struct ConnectionControl {
    cancel: watch::Sender<bool>,
    task: JoinHandle<()>,
}

pub struct RemoteSession {
    laptop: Arc<dyn Laptop>,
    pub target: SshTarget,
    client: reqwest::Client,
    pub info: RwLock<RemoteSessionInfo>,
    pub pictures: Arc<Semaphore>,
    late_files: Semaphore,
    pub(crate) upstream: watch::Sender<Upstream>,
    operation: Mutex<()>,
    connection: Mutex<Option<ConnectionControl>>,
    gateway_task: Mutex<Option<JoinHandle<()>>>,
    generation: AtomicU64,
    dev_origin: Option<String>,
    expected_instance: std::sync::RwLock<Option<String>>,
    refused_without_key: AtomicBool,
    key_change: Mutex<()>,
    closed: watch::Sender<bool>,
}

impl RemoteSession {
    pub async fn closed(&self) {
        let mut closed = self.closed.subscribe();
        let _ = closed.wait_for(|closed| *closed).await;
    }

    fn is_current(&self, route: &UpstreamRoute) -> bool {
        let current = self.upstream.borrow();
        current
            .route
            .as_ref()
            .is_some_and(|current| current.token == route.token)
    }

    pub(crate) fn events_request(&self, route: &UpstreamRoute) -> reqwest::RequestBuilder {
        let origin = format!("http://127.0.0.1:{}", route.port);
        let accept = (
            header::ACCEPT,
            HeaderValue::from_static("text/event-stream"),
        );
        let headers = sanitized_request_headers(
            HeaderMap::from_iter([accept]),
            &origin,
            Some(&route.token),
            self.laptop.build_id(),
        );
        self.client
            .get(format!("{origin}/api/events"))
            .headers(headers)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedRemoteSession {
    id: String,
    host: String,
    instance: String,
    preferences: RemoteUiPreferences,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<String>,
}

pub(crate) fn saved_sessions_dir() -> std::path::PathBuf {
    system::paths::data_dir().join("remote-sessions")
}

fn save_session(
    session: &RemoteSession,
    info: &RemoteSessionInfo,
    refused: Option<String>,
) -> Result<()> {
    let instance = session.expected_instance.read().unwrap().clone();
    let Some(instance) = instance else {
        return Ok(());
    };
    let dir = saved_sessions_dir();
    std::fs::create_dir_all(&dir)?;
    system::paths::atomic_write_with_mode(
        &dir.join(format!("{}.json", info.id)),
        &serde_json::to_vec(&SavedRemoteSession {
            id: info.id.clone(),
            host: info.host.clone(),
            instance,
            preferences: info.ui_preferences.clone(),
            refused,
        })?,
        Some(0o600),
    )
}

#[derive(Default)]
struct RemoteSessionRegistry {
    by_id: HashMap<String, Arc<RemoteSession>>,
    by_host: HashMap<String, String>,
}

#[derive(Clone)]
pub struct RemoteSessionManager {
    laptop: Arc<dyn Laptop>,
    registry: Arc<Mutex<RemoteSessionRegistry>>,
}

impl RemoteSessionManager {
    pub fn new(laptop: Arc<dyn Laptop>) -> Self {
        Self {
            laptop,
            registry: Arc::new(Mutex::new(RemoteSessionRegistry::default())),
        }
    }

    pub async fn list(&self) -> Vec<RemoteSessionInfo> {
        let sessions = {
            let registry = self.registry.lock().await;
            registry.by_id.values().cloned().collect::<Vec<_>>()
        };
        let mut infos = Vec::with_capacity(sessions.len());
        for session in sessions {
            infos.push(session.info.read().await.clone());
        }
        infos.sort_by(|left, right| left.host.cmp(&right.host));
        infos
    }

    pub async fn get(&self, id: &str) -> Option<RemoteSessionInfo> {
        let session = {
            let registry = self.registry.lock().await;
            registry.by_id.get(id).cloned()
        }?;
        let info = session.info.read().await.clone();
        Some(info)
    }

    pub async fn serve_workspace(&self, id: &str, mut request: Request) -> Response {
        let session = match self.session(id).await {
            Ok(session) => session,
            Err(error) => return gateway_error(StatusCode::NOT_FOUND, error.to_string()),
        };
        let prefix = format!("/_orx/workspaces/{id}");
        let Some(path) = request
            .uri()
            .path_and_query()
            .and_then(|path| path.as_str().strip_prefix(&prefix))
        else {
            return gateway_error(StatusCode::BAD_REQUEST, "Invalid workspace path.".into());
        };
        let uri = match path.parse() {
            Ok(uri) => uri,
            Err(_) => {
                return gateway_error(StatusCode::BAD_REQUEST, "Invalid workspace path.".into())
            }
        };
        *request.uri_mut() = uri;
        let browser_origin = request
            .headers()
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            .map(|host| format!("http://{host}"));
        let mut response = workspace_router(session).oneshot(request).await.unwrap();
        if let Some(location) = response
            .headers()
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
        {
            let path = browser_origin
                .as_deref()
                .and_then(|origin| location.strip_prefix(origin))
                .unwrap_or(location);
            if path.starts_with('/') && !path.starts_with("//") {
                if let Ok(value) = HeaderValue::from_str(&format!("{prefix}{path}")) {
                    response.headers_mut().insert(header::LOCATION, value);
                }
            }
        }
        response
    }

    pub async fn create(
        &self,
        host: String,
        preferences: RemoteUiPreferences,
        gateway_port: Option<u16>,
    ) -> Result<(bool, RemoteSessionInfo)> {
        self.create_inner(host, preferences, gateway_port, None)
            .await
    }

    async fn create_inner(
        &self,
        host: String,
        preferences: RemoteUiPreferences,
        gateway_port: Option<u16>,
        saved: Option<SavedRemoteSession>,
    ) -> Result<(bool, RemoteSessionInfo)> {
        let mut registry = self.registry.lock().await;
        if let Some(id) = registry.by_host.get(&host) {
            if let Some(session) = registry.by_id.get(id).cloned() {
                drop(registry);
                let reconnect = {
                    let mut info = session.info.write().await;
                    info.ui_preferences = preferences;
                    info.status == RemoteSessionStatus::Disconnected && info.needs_user.is_none()
                };
                let info = if reconnect {
                    reconnect_session(session).await
                } else {
                    session.info.read().await.clone()
                };
                return Ok((false, info));
            }
        }

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", gateway_port.unwrap_or(0)))
            .await
            .map_err(|error| {
                if let Some(port) = gateway_port {
                    anyhow!("Could not bind 127.0.0.1:{port}: {error}. Pass a different --port.")
                } else {
                    anyhow!("Could not allocate a local remote-workspace port: {error}")
                }
            })?;
        let port = listener.local_addr()?.port();
        let id = saved
            .as_ref()
            .map(|saved| saved.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut info = RemoteSessionInfo {
            id: id.clone(),
            host: host.clone(),
            user: None,
            status: RemoteSessionStatus::Connecting,
            version: None,
            build_id: None,
            gateway_url: format!("http://127.0.0.1:{port}"),
            error: None,
            repair_command: None,
            needs_user: None,
            ssh_key: None,
            install_paths: None,
            ui_preferences: preferences,
            can_start_new_host: false,
            can_update: false,
            connections: 0,
        };
        let refused = saved.as_ref().and_then(|saved| saved.refused.clone());
        let refused_without_key = refused.as_deref().is_some_and(crate::ssh::takes_keys);
        if let Some(message) = refused {
            info.fail(&system::error::Error::new(Refused::new(message)));
        }
        let client = system::net::loopback_client()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .http1_only();
        #[cfg(target_os = "linux")]
        let client = client.tcp_user_timeout(Duration::from_secs(120));
        let client = client.build()?;
        let session = Arc::new(RemoteSession {
            laptop: self.laptop.clone(),
            target: parse_remote_target(&host),
            client,
            info: RwLock::new(info.clone()),
            pictures: Arc::new(Semaphore::new(PICTURES_AT_ONCE)),
            late_files: Semaphore::new(LATE_FILES_AT_ONCE),
            upstream: watch::Sender::default(),
            operation: Mutex::new(()),
            connection: Mutex::new(None),
            gateway_task: Mutex::new(None),
            generation: AtomicU64::new(0),
            dev_origin: validated_dev_origin(),
            expected_instance: std::sync::RwLock::new(saved.map(|saved| saved.instance)),
            refused_without_key: AtomicBool::new(refused_without_key),
            key_change: Mutex::new(()),
            closed: watch::Sender::new(false),
        });
        registry.by_host.insert(host, id.clone());
        registry.by_id.insert(id, session.clone());
        drop(registry);

        let gateway_session = session.clone();
        let laptop = self.laptop.clone();
        let task = tokio::spawn(async move {
            if let Err(error) = axum::serve(
                listener,
                laptop.gateway_router(workspace_router(gateway_session.clone()), gateway_session),
            )
            .await
            {
                eprintln!("remote workspace gateway ended: {error}");
            }
        });
        *session.gateway_task.lock().await = Some(task);
        if info.status == RemoteSessionStatus::Connecting {
            let generation = advance_generation(&session, false);
            tokio::spawn(prepare_remote_session(session, generation));
        }
        Ok((true, info))
    }

    pub async fn restore(&self) -> Result<()> {
        let dir = saved_sessions_dir();
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(anyhow!(
                    "Could not read remote sessions at {}: {error}",
                    dir.display()
                ))
            }
        };
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let result = async {
                let saved: SavedRemoteSession = serde_json::from_slice(&std::fs::read(&path)?)?;
                uuid::Uuid::parse_str(&saved.id)?;
                self.create_inner(
                    saved.host.clone(),
                    saved.preferences.clone(),
                    None,
                    Some(saved),
                )
                .await?;
                Ok::<_, system::error::Error>(())
            }
            .await;
            if let Err(error) = result {
                eprintln!(
                    "orx up: could not restore remote session {}: {error:#}",
                    path.display()
                );
            }
        }
        Ok(())
    }

    pub async fn session(&self, id: &str) -> Result<Arc<RemoteSession>> {
        self.registry
            .lock()
            .await
            .by_id
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("Remote session not found."))
    }

    pub async fn reconnect(&self, id: &str) -> Result<RemoteSessionInfo> {
        let session = self.session(id).await?;
        Ok(reconnect_session(session).await)
    }

    pub async fn update_saved_remotes(&self) {
        let marker = system::paths::data_dir().join("remotes-updated-to");
        let build = self.laptop.build_id();
        match std::fs::read_to_string(&marker) {
            Ok(updated) if updated == build => return,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                eprintln!("orx up: could not read {}: {error}", marker.display());
                return;
            }
        }
        let matched = match system::settings::read() {
            Ok(settings) => settings.matched_remotes,
            Err(error) => {
                eprintln!("orx up: not updating saved remotes: {error:#}");
                return;
            }
        };
        if let Err(error) = system::paths::atomic_write_with_mode(&marker, build.as_bytes(), None) {
            eprintln!("orx up: could not write {}: {error:#}", marker.display());
            return;
        }
        let saved = match tokio::task::spawn_blocking(|| {
            crate::ssh::hosts::read(crate::ssh::hosts::List::Remotes)
        })
        .await
        {
            Ok(Ok(saved)) => saved,
            Ok(Err(error)) => {
                eprintln!("orx up: could not list saved remotes to update: {error:#}");
                return;
            }
            Err(error) => {
                eprintln!("orx up: could not list saved remotes to update: {error}");
                return;
            }
        };
        for block in saved {
            let host = block.host;
            if !matched.contains(&host) || self.registry.lock().await.by_host.contains_key(&host) {
                continue;
            }
            let laptop = self.laptop.clone();
            tokio::spawn(async move {
                if let Err(error) =
                    update_saved_remote(&*laptop, &host, None, RestartReq::default()).await
                {
                    eprintln!("orx up: could not update OpenResearch on {host}; it updates when you next connect: {error:#}");
                }
            });
        }
    }

    pub async fn disconnect(&self, id: &str) -> Result<RemoteSessionInfo> {
        let session = self.session(id).await?;
        disconnect_session(&session).await?;
        let info = session.info.read().await.clone();
        Ok(info)
    }

    pub async fn forget(&self, host: &str) -> Result<()> {
        let session = {
            let mut registry = self.registry.lock().await;
            let id = registry.by_host.remove(host);
            id.and_then(|id| registry.by_id.remove(&id))
        };
        let closed = match session {
            Some(session) => close_session(&session).await,
            None => Ok(()),
        };
        crate::ssh::forget_route(&parse_remote_target(host));

        match tokio::fs::remove_dir_all(pictures().join(machine_key(host))).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(error).with_context(|| format!("Couldn't delete the copied pictures of {host}"))
            }
            _ => closed,
        }
    }

    pub async fn shutdown(&self) {
        let sessions = {
            let registry = self.registry.lock().await;
            registry.by_id.values().cloned().collect::<Vec<_>>()
        };
        for session in sessions {
            if let Err(error) = close_session(&session).await {
                eprintln!("Could not disconnect a remote session during shutdown: {error}");
            }
        }
    }
}

pub fn pictures() -> std::path::PathBuf {
    system::paths::cache_root().join("pictures")
}

pub fn machine_key(host: &str) -> String {
    format!("{:x}", Sha256::digest(host))
}

async fn close_session(session: &Arc<RemoteSession>) -> Result<()> {
    session.closed.send_replace(true);
    let disconnected = disconnect_session(session).await;
    if let Some(task) = session.gateway_task.lock().await.take() {
        task.abort();
    }
    disconnected.map(drop)
}

pub fn validated_dev_origin() -> Option<String> {
    let value = std::env::var("ORX_UI_DEV_ORIGIN").ok()?;
    let url = reqwest::Url::parse(&value).ok()?;
    let loopback = url
        .host_str()
        .and_then(|host| host.parse::<std::net::IpAddr>().ok())
        .is_some_and(|ip| ip.is_loopback())
        || url.host_str() == Some("localhost");
    (url.scheme() == "http" && loopback && url.path() == "/")
        .then(|| value.trim_end_matches('/').to_string())
}

async fn set_session_state(
    session: &RemoteSession,
    status: RemoteSessionStatus,
    error: Option<String>,
) {
    session.info.write().await.set_status(status, error);
}

async fn set_session_state_if_current(
    session: &RemoteSession,
    generation: u64,
    status: RemoteSessionStatus,
    error: Option<String>,
) -> bool {
    update_session_if_current(session, generation, |info| info.set_status(status, error)).await
}

async fn fail_session_if_current(
    session: &RemoteSession,
    generation: u64,
    error: &system::error::Error,
    update: impl FnOnce(&mut RemoteSessionInfo),
) {
    update_session_if_current(session, generation, |info| {
        info.fail(error);
        update(info);

        if error.is::<Refused>() {
            session
                .refused_without_key
                .store(crate::ssh::takes_keys(&error.to_string()), Ordering::SeqCst);

            if let Err(failed) = save_session(session, info, Some(error.to_string())) {
                eprintln!(
                    "orx: could not record that {} refused the login: {failed:#}",
                    info.host
                );
            }
        }
    })
    .await;
}

async fn update_session_if_current(
    session: &RemoteSession,
    generation: u64,
    update: impl FnOnce(&mut RemoteSessionInfo),
) -> bool {
    let mut info = session.info.write().await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return false;
    }
    update(&mut info);
    if info.status != RemoteSessionStatus::Connected {
        info.ssh_key = ssh_key(session, &info.host, false);
    }
    true
}

fn advance_generation(session: &RemoteSession, clear_expected_instance: bool) -> u64 {
    let mut expected = session.expected_instance.write().unwrap();
    if clear_expected_instance {
        *expected = None;
    }
    session.generation.fetch_add(1, Ordering::SeqCst) + 1
}

fn set_expected_instance_if_current(
    session: &RemoteSession,
    generation: u64,
    instance_id: String,
) -> bool {
    let mut expected = session.expected_instance.write().unwrap();
    if session.generation.load(Ordering::SeqCst) != generation {
        return false;
    }
    *expected = Some(instance_id);
    true
}

fn prepare_remote_session(
    session: Arc<RemoteSession>,
    generation: u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        let host = session.info.read().await.host.clone();
        let timed_session = session.clone();
        if tokio::time::timeout(
            PREPARE_TIMEOUT,
            prepare_remote_session_inner(timed_session, generation),
        )
        .await
        .is_err()
        {
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Disconnected,
                Some(format!(
                    "Timed out preparing the remote OpenResearch host '{host}'."
                )),
            )
            .await;
        }
    })
}

pub fn laptop_outdated(
    laptop: &dyn Laptop,
    host: &str,
    build_id: Option<&str>,
    version: &str,
) -> String {
    format!(
        "'{host}' runs OpenResearch {}, newer than this computer's {}. Update OpenResearch on this computer, then reconnect.",
        build_id.unwrap_or(version),
        laptop.build_id()
    )
}

async fn prepare_remote_session_inner(session: Arc<RemoteSession>, generation: u64) {
    let operation = session.operation.lock().await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    if session.info.read().await.status != RemoteSessionStatus::Connecting {
        return;
    }
    if !set_session_state_if_current(&session, generation, RemoteSessionStatus::Connecting, None)
        .await
    {
        return;
    }
    session
        .upstream
        .send_modify(|upstream| upstream.route = None);

    let host = session.info.read().await.host.clone();
    let discovery = async {
        let mut ssh = Session::open(&session.target, &host, None, PREPARE_TIMEOUT).await?;
        let (paths, found) = discover(&mut ssh, true).await?;
        Ok::<_, system::error::Error>((ssh, paths, found))
    }
    .await;
    let (mut ssh, paths, found) = match discovery {
        Ok(result) => result,
        Err(error) => {
            fail_session_if_current(&session, generation, &error, |_| {}).await;
            return;
        }
    };
    if !update_session_if_current(&session, generation, |info| {
        info.user = Some(paths.user.clone());
    })
    .await
    {
        return;
    }
    let Some(remote_orx) = found else {
        if let Err(e) = ssh.quit().await {
            eprintln!("orx: {e}");
        }
        update_session_if_current(&session, generation, |info| {
            info.status = RemoteSessionStatus::NeedsInstall;
            info.error = None;
            info.install_paths = Some((&paths).into());
        })
        .await;
        return;
    };
    let expected_instance = session.expected_instance.read().unwrap().clone();
    let running = remote_host_status(&mut ssh, &remote_orx.path, &paths).await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    let running = match running {
        Ok(running) => running,
        Err(error) => {
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Disconnected,
                Some(error.to_string()),
            )
            .await;
            return;
        }
    };
    if let Some(descriptor) = running.as_ref().filter(|descriptor| {
        expected_instance
            .as_deref()
            .is_some_and(|expected| expected != descriptor.instance_id)
    }) {
        update_session_if_current(&session, generation, |info| {
            info.status = RemoteSessionStatus::Disconnected;
            info.can_start_new_host = true;
            info.error = Some(format!(
                "A different OpenResearch host is running on {}. Start a new connection explicitly.",
                descriptor.hostname
            ));
        })
        .await;
        return;
    }
    let attach = match &running {
        Some(descriptor) => RemoteOrx {
            path: remote_orx.path.clone(),
            version: descriptor.version.clone(),
            build_id: descriptor.build_id.clone(),
            protocol: Some(descriptor.dashboard_protocol),
        },
        None => remote_orx.clone(),
    };
    let build = compare_build(
        &*session.laptop,
        &attach.version,
        attach.build_id.as_deref(),
    );
    let installed_incompatible_newer = compare_build(
        &*session.laptop,
        &remote_orx.version,
        remote_orx.build_id.as_deref(),
    ) == Build::Newer
        && !compatible(Build::Newer, remote_orx.protocol);
    if !compatible(build, attach.protocol) {
        if let Err(e) = ssh.quit().await {
            eprintln!("orx: {e}");
        }
        let newer = build == Build::Newer || installed_incompatible_newer;
        let newest = if installed_incompatible_newer && build != Build::Newer {
            &remote_orx
        } else {
            &attach
        };
        let keep_matched = !newer && updates_itself(&host, &remote_orx.path);
        if !update_session_if_current(&session, generation, |info| {
            info.set_build(&newest.version, newest.build_id.as_deref());
            info.error = None;
            info.can_update = false;
            if newer {
                info.status = RemoteSessionStatus::NeedsLocalUpdate;
                info.error = Some(laptop_outdated(
                    &*session.laptop,
                    &host,
                    newest.build_id.as_deref(),
                    &newest.version,
                ));
                info.install_paths = None;
            } else {
                let mut update_paths = paths.clone();
                update_paths.binary = remote_orx.path.clone();
                info.status = RemoteSessionStatus::NeedsUpdate;
                info.install_paths = Some((&update_paths).into());
            }
        })
        .await
        {
            return;
        }
        if keep_matched {
            drop(operation);
            tokio::spawn(async move {
                if let Err(error) = install_and_connect(session, None, RestartReq::default()).await
                {
                    eprintln!("orx up: could not update OpenResearch on {host}: {error:#}");
                }
            });
        }
        return;
    }
    let can_update = build == Build::Older
        && !installed_incompatible_newer
        && !is_desktop_app_path(&remote_orx.path);
    let descriptor = match running {
        Some(descriptor) => descriptor,
        None => match ensure_remote_host(
            &mut ssh,
            &remote_orx.path,
            &paths,
            expected_instance.as_deref(),
        )
        .await
        {
            Ok(descriptor) => descriptor,
            Err(error) => {
                let error = error.to_string();
                update_session_if_current(&session, generation, |info| {
                    info.status = RemoteSessionStatus::Disconnected;
                    info.can_start_new_host =
                        can_start_new_host(&error, expected_instance.is_some());
                    info.error = Some(error);
                })
                .await;
                return;
            }
        },
    };
    if let Err(error) = ssh.quit().await {
        set_session_state_if_current(
            &session,
            generation,
            RemoteSessionStatus::Disconnected,
            Some(error.to_string()),
        )
        .await;
        return;
    }
    if !set_expected_instance_if_current(&session, generation, descriptor.instance_id.clone()) {
        return;
    }
    if !update_session_if_current(&session, generation, |info| {
        info.set_build(&descriptor.version, descriptor.build_id.as_deref());
        info.install_paths = None;
        info.can_start_new_host = false;
        info.can_update = can_update;
    })
    .await
    {
        return;
    }
    start_connection(
        session.clone(),
        remote_orx,
        paths,
        descriptor,
        generation,
        can_update && keeps_matched(&host),
    )
    .await;
}

async fn update_connected(session: Arc<RemoteSession>, stops: RestartReq) -> Result<()> {
    let generation = session.generation.load(Ordering::SeqCst);
    let _operation = session.operation.lock().await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return Ok(());
    }
    let (host, outdated) = {
        let mut info = session.info.write().await;
        (info.host.clone(), std::mem::take(&mut info.can_update))
    };

    let expected = session.expected_instance.read().unwrap().clone();
    let updated = if outdated {
        update_saved_remote(&*session.laptop, &host, expected.as_deref(), stops).await
    } else {
        update_desktop_app(&session.target, &host, expected.as_deref(), stops)
            .await
            .map(|()| true)
    };
    match updated {
        Ok(true) => recheck_session(session.clone(), generation).await,
        Ok(false) => {}
        Err(_) => {
            update_session_if_current(&session, generation, |info| info.can_update = outdated)
                .await;
        }
    }
    updated.map(|_| ())
}

async fn update_session(
    session: Arc<RemoteSession>,
    stops: RestartReq,
) -> Result<RemoteSessionInfo> {
    if session.info.read().await.status == RemoteSessionStatus::Connected {
        update_connected(session.clone(), stops).await?;
        return Ok(session.info.read().await.clone());
    }
    install_and_connect(session, None, stops).await
}

async fn install_matching_build(
    laptop: &dyn Laptop,
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
    expected_instance: Option<&str>,
    installed: Option<RemoteOrx>,
    stops: RestartReq,
) -> Result<RemoteOrx> {
    let host = ssh.host.clone();
    if dev_remote_registry().is_some() {
        return Err(anyhow!(
            "Update OpenResearch on '{host}' with node scripts/dev.ts remote {host}."
        ));
    }
    let installed = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let installed = match installed {
            Some(orx) => Some(orx),
            None => match probe_remote_orx_path(ssh, &paths.binary).await? {
                RemoteOrxProbe::Trusted(orx) => Some(orx),
                RemoteOrxProbe::Rejected(rejection) => {
                    return Err(remote_orx_rejection_error(&host, &rejection));
                }
                RemoteOrxProbe::Missing => None,
            },
        };
        let running = match &installed {
            Some(orx) => remote_host_status(ssh, &orx.path, paths)
                .await?
                .map(|running| RemoteOrx {
                    path: orx.path.clone(),
                    version: running.version,
                    build_id: running.build_id,
                    protocol: Some(running.dashboard_protocol),
                }),
            None => None,
        };
        if let Some(newer) = running
            .iter()
            .chain(
                installed
                    .iter()
                    .filter(|orx| !compatible(Build::Newer, orx.protocol)),
            )
            .find(|orx| {
                compare_build(laptop, &orx.version, orx.build_id.as_deref()) == Build::Newer
            })
        {
            return Err(system::error::Error::new(RemoteNewer(laptop_outdated(
                laptop,
                &host,
                newer.build_id.as_deref(),
                &newer.version,
            ))));
        }
        save_remote_install_paths(ssh, paths).await?;
        Ok(installed)
    })
    .await
    .map_err(|_| anyhow!("Timed out preparing OpenResearch on '{host}'."))??;
    let (keep_installed, use_canary_channel) = match &installed {
        Some(orx) => {
            let build = compare_build(laptop, &orx.version, orx.build_id.as_deref());
            let compatible = compatible(build, orx.protocol);
            (
                compatible && (build != Build::Older || is_desktop_app_path(&orx.path)),
                !compatible && laptop.canary_tag().is_some(),
            )
        }
        None => (false, false),
    };
    tokio::time::timeout(INSTALL_TIMEOUT, async {
        let (mut remote_orx, staged) = match installed {
            Some(orx) if keep_installed => (orx, false),
            Some(orx) if is_desktop_app_path(&orx.path) => {
                update_desktop_remote_orx(ssh, paths, &orx.path, use_canary_channel)
                    .await?
            }
            None if is_desktop_app_path(&paths.binary) => {
                return Err(anyhow!(
                    "No OpenResearch desktop app was found at {} on '{host}'.",
                    paths.binary
                ));
            }
            current => {
                let installed = current.as_ref().and_then(|orx| orx.build_id.as_deref());
                (install_remote_orx(laptop, ssh, paths, installed).await?, false)
            }
        };
        if staged {
            remote_orx = restart_into_staged_update(
                ssh,
                paths,
                remote_orx,
                expected_instance,
                use_canary_channel.then_some("canary"),
                stops,
            )
            .await?;
        }
        let build = compare_build(laptop, &remote_orx.version, remote_orx.build_id.as_deref());
        if !compatible(build, remote_orx.protocol) {
            return Err(anyhow!(
                "After installing, OpenResearch at {} on '{host}' runs {}, which doesn't work with this computer's {}. Replace that binary and try again.",
                remote_orx.path,
                remote_orx.build_id.as_deref().unwrap_or(&remote_orx.version),
                laptop.build_id()
            ));
        }
        Ok(remote_orx)
    })
    .await
    .map_err(|_| anyhow!("Timed out updating OpenResearch on '{host}'."))?
}

async fn restart_into_staged_update(
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
    before: RemoteOrx,
    expected_instance: Option<&str>,
    channel: Option<&str>,
    stops: RestartReq,
) -> Result<RemoteOrx> {
    let host = ssh.host.clone();
    let Some(live) = remote_host_status(ssh, &before.path, paths).await? else {
        return Err(anyhow!(
            "An update for the OpenResearch desktop app on '{host}' was staged and is waiting for \
             OpenResearch on '{host}' to restart. Restart OpenResearch on '{host}', then reconnect."
        ));
    };
    if expected_instance.is_some_and(|expected| expected != live.instance_id) {
        return Err(anyhow!(
            "A different OpenResearch host is running on {}. Start a new connection explicitly.",
            live.hostname
        ));
    }
    let manual = || {
        anyhow!(
            "An update for the OpenResearch desktop app on '{host}' was staged, but the older \
             running host cannot install it on restart. Restart OpenResearch on '{host}', then \
             reconnect."
        )
    };
    if !live.applies_staged_updates {
        return Err(manual());
    }

    restart_host_for_protocol(
        ssh,
        &before,
        paths,
        &live.instance_id,
        Some(DASHBOARD_PROTOCOL),
        channel,
        stops,
    )
    .await
    .map_err(|error| {
        let text = error.to_string();
        if text.contains("failed (exit 2)")
            && (text.contains("--require-dashboard-protocol") || text.contains("--channel"))
        {
            manual()
        } else {
            error
        }
    })?;
    ensure_remote_host(ssh, &before.path, paths, Some(&live.instance_id)).await?;

    match probe_remote_orx_path(ssh, &before.path).await? {
        RemoteOrxProbe::Trusted(updated)
            if updated.version == before.version && updated.build_id == before.build_id =>
        {
            Err(anyhow!(
                "An update for the OpenResearch desktop app on '{host}' was staged, but the older \
                 running host did not install it on restart. Restart OpenResearch on '{host}', \
                 then reconnect."
            ))
        }
        RemoteOrxProbe::Trusted(updated) => Ok(updated),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(&host, &rejection)),
        RemoteOrxProbe::Missing => Err(anyhow!(
            "After restarting to install the desktop app update, no working OpenResearch binary \
             was found at {} on '{host}'.",
            before.path
        )),
    }
}

async fn update_desktop_app(
    target: &SshTarget,
    host: &str,
    expected_instance: Option<&str>,
    stops: RestartReq,
) -> Result<()> {
    let (mut ssh, paths, orx) = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let mut ssh = Session::open(target, host, None, PREPARE_TIMEOUT).await?;
        let (mut paths, found) = discover(&mut ssh, true).await?;
        let orx = found
            .filter(|orx| is_desktop_app_path(&orx.path))
            .ok_or_else(|| anyhow!("OpenResearch on '{host}' is already up to date."))?;
        paths.binary = orx.path.clone();
        Ok::<_, system::error::Error>((ssh, paths, orx))
    })
    .await
    .map_err(|_| anyhow!("Timed out checking OpenResearch on '{host}'."))??;

    tokio::time::timeout(INSTALL_TIMEOUT, async {
        let (orx, staged) = update_desktop_remote_orx(&mut ssh, &paths, &orx.path, false).await?;
        if staged {
            restart_into_staged_update(&mut ssh, &paths, orx, expected_instance, None, stops)
                .await?;
            return ssh.quit().await;
        }

        let running = remote_host_status(&mut ssh, &orx.path, &paths)
            .await?
            .filter(|running| {
                orx.protocol == Some(DASHBOARD_PROTOCOL) && candidate_is_newer(&orx, running)
            })
            .ok_or_else(|| anyhow!("OpenResearch on '{host}' found no update it can install."))?;
        let instance = expected_instance.unwrap_or(&running.instance_id);
        restart_host(&mut ssh, &orx, &paths, instance, stops).await?;
        ssh.quit().await
    })
    .await
    .map_err(|_| anyhow!("Timed out updating OpenResearch on '{host}'."))?
}

fn parse_canary_id(id: &str) -> Option<(u32, u64)> {
    let (date, sequence) = id.strip_prefix("canary-")?.split_once('.')?;
    if date.len() != 8
        || !date.bytes().all(|byte| byte.is_ascii_digit())
        || sequence.starts_with('0')
    {
        return None;
    }
    Some((date.parse().ok()?, sequence.parse().ok()?))
}

fn candidate_is_newer(candidate: &RemoteOrx, running: &HostDescriptor) -> bool {
    if candidate.version == running.version && candidate.build_id == running.build_id {
        return false;
    }
    match (
        candidate.build_id.as_deref().and_then(parse_canary_id),
        running.build_id.as_deref().and_then(parse_canary_id),
    ) {
        (Some(cand), Some(run)) => cand > run,
        (cand, run) => match (
            semver::Version::parse(&candidate.version),
            semver::Version::parse(&running.version),
        ) {
            (Ok(cand_v), Ok(run_v)) => {
                cand_v > run_v || (cand_v == run_v && cand.is_some() && run.is_none())
            }
            _ => false,
        },
    }
}

async fn outdated_host(
    laptop: &dyn Laptop,
    ssh: &mut Session,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
) -> Result<Option<HostDescriptor>> {
    Ok(remote_host_status(ssh, &remote_orx.path, paths)
        .await?
        .filter(|running| {
            compare_build(laptop, &running.version, running.build_id.as_deref()) == Build::Older
                && candidate_is_newer(remote_orx, running)
        }))
}

#[derive(Debug)]
struct RemoteNewer(String);

impl std::fmt::Display for RemoteNewer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RemoteNewer {}

#[derive(Debug)]
struct RestartRefused(String);

impl std::fmt::Display for RestartRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RestartRefused {}

async fn restart_host(
    ssh: &mut Session,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    instance: &str,
    stops: RestartReq,
) -> Result<HostDescriptor> {
    restart_host_for_protocol(ssh, remote_orx, paths, instance, None, None, stops).await?;
    let running = ensure_remote_host(ssh, &remote_orx.path, paths, Some(instance)).await?;
    if running.instance_id != instance || running.dashboard_protocol != DASHBOARD_PROTOCOL {
        return Err(anyhow!(
            "OpenResearch on '{0}' didn't restart into the installed version. Restart OpenResearch on '{0}', then reconnect.",
            ssh.host
        ));
    }
    Ok(running)
}

async fn restart_host_for_protocol(
    ssh: &mut Session,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    instance: &str,
    required_protocol: Option<u32>,
    channel: Option<&str>,
    stops: RestartReq,
) -> Result<()> {
    let mut operation = format!(
        "restart --expected-instance {}",
        system::process::sh_quote(instance)
    );
    if let Some(protocol) = required_protocol {
        operation.push_str(&format!(" --require-dashboard-protocol {protocol}"));
    }
    if let Some(channel) = channel {
        operation.push_str(&format!(
            " --channel {}",
            system::process::sh_quote(channel)
        ));
    }
    if stops.stop_agents {
        operation.push_str(" --stop-agents");
    }
    if stops.stop_sessions {
        operation.push_str(" --stop-sessions");
    }

    ssh.run(
        Record::Restart,
        &remote_host_cmd(&remote_orx.path, paths, &operation)?,
    )
    .await
    .map(drop)
    .map_err(|error| {
        let text = error.to_string();
        match text.find(RESTART_REFUSED) {
            Some(at) => system::error::Error::new(RestartRefused(text[at..].to_string())),
            None => error,
        }
    })
}

async fn update_saved_remote(
    laptop: &dyn Laptop,
    host: &str,
    expected_instance: Option<&str>,
    stops: RestartReq,
) -> Result<bool> {
    let target = parse_remote_target(host);
    let (mut ssh, mut paths, before) = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let mut ssh = Session::open(&target, host, None, PREPARE_TIMEOUT).await?;
        let (paths, before) = discover(&mut ssh, true).await?;
        Ok::<_, system::error::Error>((ssh, paths, before))
    })
    .await
    .map_err(|_| anyhow!("Timed out checking OpenResearch on '{host}'."))??;
    let Some(before) = before.filter(|orx| !is_desktop_app_path(&orx.path)) else {
        ssh.quit().await?;
        return Ok(false);
    };
    paths.binary = before.path.clone();
    let after =
        match install_matching_build(laptop, &mut ssh, &paths, None, Some(before.clone()), stops)
            .await
        {
            Err(error) if error.is::<RemoteNewer>() => {
                ssh.quit().await?;
                return Ok(false);
            }
            result => result?,
        };
    let changed = after.version != before.version || after.build_id != before.build_id;
    tokio::time::timeout(PREPARE_TIMEOUT, async {
        let running = outdated_host(laptop, &mut ssh, &after, &paths).await?;
        if let Some(ref live) = running {
            let instance = expected_instance.unwrap_or(&live.instance_id);
            restart_host(&mut ssh, &after, &paths, instance, stops).await?;
        }
        ssh.quit().await?;
        Ok(changed || running.is_some())
    })
    .await
    .map_err(|_| anyhow!("Timed out restarting OpenResearch on '{host}'."))?
}

async fn install_and_connect(
    session: Arc<RemoteSession>,
    requested: Option<RemoteInstallPathsInfo>,
    stops: RestartReq,
) -> Result<RemoteSessionInfo> {
    let _operation = session.operation.lock().await;
    let (previous, gated_binary, host) = {
        let info = session.info.read().await;
        (
            info.status,
            info.install_paths
                .as_ref()
                .map(|paths| paths.binary.clone()),
            info.host.clone(),
        )
    };
    let update_binary = match previous {
        RemoteSessionStatus::NeedsInstall => None,
        RemoteSessionStatus::NeedsUpdate => Some(gated_binary.ok_or_else(|| {
            anyhow!("Reconnect to check the remote install path before updating.")
        })?),
        _ => return Ok(session.info.read().await.clone()),
    };
    if update_binary.is_none() && requested.is_none() {
        return Err(anyhow!("Choose where to install OpenResearch on '{host}'."));
    }
    let generation = advance_generation(&session, false);
    if !set_session_state_if_current(&session, generation, RemoteSessionStatus::Applying, None)
        .await
    {
        return Ok(session.info.read().await.clone());
    }
    let expected = session.expected_instance.read().unwrap().clone();
    let result = async {
        let (mut ssh, current) = tokio::time::timeout(PREPARE_TIMEOUT, async {
            let mut ssh = Session::open(&session.target, &host, None, PREPARE_TIMEOUT).await?;
            let (paths, _) = discover(&mut ssh, false).await?;
            Ok::<_, system::error::Error>((ssh, paths))
        })
        .await
        .map_err(|_| anyhow!("Timed out reading OpenResearch paths on '{host}'."))??;
        let paths = install_paths_for_request(current, requested, update_binary)?;
        let remote_orx = install_matching_build(
            &*session.laptop,
            &mut ssh,
            &paths,
            expected.as_deref(),
            None,
            stops,
        )
        .await?;
        Ok::<_, system::error::Error>((ssh, paths, remote_orx))
    }
    .await;
    let (mut ssh, paths, remote_orx) = match result {
        Ok(result) => result,
        Err(error) => {
            let refused = error.downcast_ref::<RestartRefused>().is_some();
            fail_session_if_current(&session, generation, &error, |info| {
                if refused {
                    info.status = RemoteSessionStatus::NeedsUpdate;
                } else {
                    info.install_paths = None;
                }
            })
            .await;
            return Err(error);
        }
    };
    if !update_session_if_current(&session, generation, |info| info.install_paths = None).await {
        return Ok(session.info.read().await.clone());
    }
    let result = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let descriptor = if let Some(running) =
            outdated_host(&*session.laptop, &mut ssh, &remote_orx, &paths).await?
        {
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Restarting,
                None,
            )
            .await;
            let instance = expected.as_deref().unwrap_or(&running.instance_id);
            restart_host(&mut ssh, &remote_orx, &paths, instance, stops).await?
        } else {
            ensure_remote_host(&mut ssh, &remote_orx.path, &paths, expected.as_deref()).await?
        };
        ssh.quit().await?;
        Ok(descriptor)
    })
    .await
    .map_err(|_| anyhow!("Timed out starting OpenResearch on '{host}'."))
    .and_then(|result| result);
    let descriptor = match result {
        Ok(descriptor) => descriptor,
        Err(error) => {
            let error_text = error.to_string();
            let refused = error.downcast_ref::<RestartRefused>().is_some();
            update_session_if_current(&session, generation, |info| {
                info.status = if refused {
                    RemoteSessionStatus::NeedsUpdate
                } else {
                    RemoteSessionStatus::Disconnected
                };
                info.install_paths = refused.then(|| (&paths).into());
                info.can_start_new_host = can_start_new_host(&error_text, expected.is_some());
                info.error = Some(error_text);
            })
            .await;
            return Err(error);
        }
    };
    if !set_expected_instance_if_current(&session, generation, descriptor.instance_id.clone()) {
        return Ok(session.info.read().await.clone());
    }
    update_session_if_current(&session, generation, |info| {
        info.set_build(&descriptor.version, descriptor.build_id.as_deref());
    })
    .await;
    start_connection(
        session.clone(),
        remote_orx,
        paths,
        descriptor,
        generation,
        false,
    )
    .await;
    Ok(session.info.read().await.clone())
}

async fn start_connection(
    session: Arc<RemoteSession>,
    remote_orx: RemoteOrx,
    paths: RemoteInstallPaths,
    descriptor: HostDescriptor,
    generation: u64,
    update_when_connected: bool,
) {
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    let mut connection = session.connection.lock().await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    if let Some(control) = connection.take() {
        stop_connection(control).await;
    }
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    if !set_session_state_if_current(&session, generation, RemoteSessionStatus::Connecting, None)
        .await
    {
        return;
    }
    let (cancel, cancelled) = watch::channel(false);
    let saved = save_session(&session, &*session.info.read().await, None);
    if let Err(error) = saved {
        set_session_state_if_current(
            &session,
            generation,
            RemoteSessionStatus::Disconnected,
            Some(format!("Could not save the remote connection: {error}")),
        )
        .await;
        return;
    }
    let task_session = session.clone();
    let task = tokio::spawn(async move {
        supervise_connection(
            task_session,
            remote_orx,
            paths,
            descriptor,
            generation,
            cancelled,
            update_when_connected,
        )
        .await;
    });
    *connection = Some(ConnectionControl { cancel, task });
}

async fn disconnect_session(session: &Arc<RemoteSession>) -> Result<u64> {
    let generation = advance_generation(session, false);
    if let Some(control) = session.connection.lock().await.take() {
        stop_connection(control).await;
    }
    let forget = if session.laptop.handing_off() {
        Ok(())
    } else {
        let id = session.info.read().await.id.clone();
        let path = saved_sessions_dir().join(format!("{id}.json"));
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(anyhow!(
                "Could not forget remote session {}: {error}",
                path.display()
            )),
        }
    };
    session
        .upstream
        .send_modify(|upstream| upstream.route = None);
    set_session_state(session, RemoteSessionStatus::Disconnected, None).await;
    forget?;
    Ok(generation)
}

async fn reconnect_session(session: Arc<RemoteSession>) -> RemoteSessionInfo {
    reconnect_session_inner(session, false).await
}

async fn reconnect_session_inner(
    session: Arc<RemoteSession>,
    clear_expected_instance: bool,
) -> RemoteSessionInfo {
    let (generation, stalled_login) = {
        let mut info = session.info.write().await;
        let stalled_login =
            info.status == RemoteSessionStatus::Reconnecting && info.needs_user.is_some();
        if !stalled_login
            && !matches!(
                info.status,
                RemoteSessionStatus::Disconnected
                    | RemoteSessionStatus::NeedsInstall
                    | RemoteSessionStatus::NeedsUpdate
                    | RemoteSessionStatus::NeedsLocalUpdate
            )
        {
            return info.clone();
        }
        info.set_status(RemoteSessionStatus::Connecting, None);
        (
            advance_generation(&session, clear_expected_instance),
            stalled_login,
        )
    };
    let reconnecting = session.clone();
    tokio::spawn(async move {
        if stalled_login {
            let mut connection = reconnecting.connection.lock().await;
            if let Some(control) = connection.take() {
                stop_connection(control).await;
            }
            if reconnecting.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            if let Err(error) = crate::ssh::abandon_login(&reconnecting.target).await {
                fail_session_if_current(&reconnecting, generation, &error, |_| {}).await;
                return;
            }
        }
        prepare_remote_session(reconnecting, generation).await;
    });
    session.info.read().await.clone()
}

async fn stop_connection(control: ConnectionControl) {
    let _ = control.cancel.send(true);
    let mut task = control.task;
    if tokio::time::timeout(Duration::from_secs(10), &mut task)
        .await
        .is_err()
    {
        task.abort();
    }
}

async fn supervise_connection(
    session: Arc<RemoteSession>,
    remote_orx: RemoteOrx,
    paths: RemoteInstallPaths,
    descriptor: HostDescriptor,
    generation: u64,
    cancelled: watch::Receiver<bool>,
    mut update_when_connected: bool,
) {
    const BACKOFF: [u64; 5] = [1, 2, 5, 10, 20];
    let route = crate::ssh::route(&session.target);
    let mut retry = 0_usize;
    let mut needs_user = None;
    loop {
        if *cancelled.borrow() || session.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        if retry > 0
            && !update_session_if_current(&session, generation, |info| {
                info.set_status(RemoteSessionStatus::Reconnecting, None);
                info.needs_user = needs_user;
            })
            .await
        {
            return;
        }
        let end = connect_once(
            &session,
            &remote_orx,
            &paths,
            &descriptor,
            cancelled.clone(),
            Attempt {
                generation,
                route: route.as_deref(),
                retrying: retry > 0,
                update: &mut update_when_connected,
            },
        )
        .await;
        let error = match end {
            ConnectionEnd::Cancelled => return,
            ConnectionEnd::Recheck => {
                recheck_session(session, generation).await;
                return;
            }
            ConnectionEnd::Terminal(error) => {
                fail_session_if_current(&session, generation, &error, |info| {
                    info.can_start_new_host = can_start_new_host(&error.to_string(), true);
                })
                .await;
                return;
            }
            ConnectionEnd::Retryable(error) => error,
            ConnectionEnd::Dropped(error) => {
                retry = 0;
                needs_user = None;
                error
            }
            ConnectionEnd::Stalled(error) => {
                retry = 0;
                needs_user =
                    (typed_login(&session).await != Some(false)).then_some(NeedsUser::SignIn);
                error
            }
        };
        if !update_session_if_current(&session, generation, |info| {
            let error = (!error.is_empty()).then_some(error);
            info.set_status(RemoteSessionStatus::Reconnecting, error);
            info.needs_user = needs_user;
        })
        .await
        {
            return;
        }
        let delay = BACKOFF[retry.min(BACKOFF.len() - 1)];
        retry += 1;
        let mut wait_cancel = cancelled.clone();
        tokio::select! {
            _ = tokio::time::sleep(system::clock::paced(Duration::from_secs(delay))) => {}
            changed = wait_cancel.changed() => {
                if changed.is_err() || *wait_cancel.borrow() { return; }
            }
        }
    }
}

async fn typed_login(session: &RemoteSession) -> Option<bool> {
    crate::ssh::signed_in(&session.target)
        .await
        .inspect_err(|error| {
            eprintln!(
                "orx: could not check the SSH login to {}: {error:#}",
                session.target.dest
            );
        })
        .ok()
}

fn ssh_key(session: &RemoteSession, host: &str, offer: bool) -> Option<RemoteSshKey> {
    let account = crate::ssh::account(&session.target)?;
    match system::settings::read() {
        Ok(settings) => {
            let answer = settings.uses_ssh_key(host, &account);
            Some(RemoteSshKey {
                account,
                offer: offer && answer != Some(false),
                in_use: answer == Some(true),
            })
        }
        Err(error) => {
            eprintln!("orx: could not check whether {host} uses the SSH key: {error:#}");
            None
        }
    }
}

async fn refresh_ssh_key(session: &RemoteSession, host: &str) {
    let mut info = session.info.write().await;
    info.ssh_key = ssh_key(session, host, false);
}

pub async fn set_up_ssh_key(
    session: Arc<RemoteSession>,
    host: String,
    account: String,
) -> Result<Option<SshKeySetUp>> {
    let set_up = async move {
        let _change = session.key_change.lock().await;
        let set_up =
            crate::ssh::set_up_key(&session.target, &host, &account, &session.closed).await?;
        if !matches!(set_up.result, SshKeyResult::Failed) {
            refresh_ssh_key(&session, &host).await;
        }
        if matches!(set_up.result, SshKeyResult::Done)
            && session.info.read().await.needs_user == Some(NeedsUser::SignIn)
        {
            reconnect_session(session.clone()).await;
        }
        Some(set_up)
    };
    Ok(tokio::spawn(set_up).await?)
}

pub async fn stop_ssh_key(
    session: &RemoteSession,
    host: &str,
    account: &str,
    only_if_not_in_use: bool,
) -> Result<Option<SshKeyStopped>> {
    let _change = if only_if_not_in_use {
        None
    } else {
        Some(session.key_change.lock().await)
    };
    if crate::ssh::account(&session.target).as_deref() != Some(account) {
        return Ok(None);
    }
    if !only_if_not_in_use && session.info.read().await.status != RemoteSessionStatus::Connected {
        crate::ssh::stop_own_login(&session.target).await?;
    }

    let mut declined = false;
    system::settings::update(|settings| {
        declined = settings.decline_ssh_key(host, account, only_if_not_in_use);
    })?;
    if declined {
        refresh_ssh_key(session, host).await;
    }
    if only_if_not_in_use {
        return Ok(Some(SshKeyStopped { public_key: None }));
    }

    let public_key = crate::ssh::public_key().await.unwrap_or_else(|error| {
        eprintln!("orx: could not read the public SSH key: {error:#}");
        None
    });
    Ok(Some(SshKeyStopped { public_key }))
}

async fn recheck_session(session: Arc<RemoteSession>, generation: u64) {
    session
        .upstream
        .send_modify(|upstream| upstream.route = None);
    let next = {
        let mut info = session.info.write().await;
        if session.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        info.set_status(RemoteSessionStatus::Connecting, None);
        advance_generation(&session, false)
    };
    tokio::spawn(prepare_remote_session(session, next));
}

enum ConnectionEnd {
    Cancelled,
    Recheck,
    Retryable(String),
    Dropped(String),
    Stalled(String),
    Terminal(system::error::Error),
}

struct Attempt<'a> {
    generation: u64,
    route: Option<&'a std::path::Path>,
    retrying: bool,
    update: &'a mut bool,
}

async fn connect_once(
    session: &Arc<RemoteSession>,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    expected: &HostDescriptor,
    mut cancelled: watch::Receiver<bool>,
    attempt: Attempt<'_>,
) -> ConnectionEnd {
    let local_port = match reserve_loopback_port() {
        Ok(port) => port,
        Err(error) => return ConnectionEnd::Terminal(error),
    };
    let forward = forward_spec(local_port, expected.port);
    let host = session.info.read().await.host.clone();
    let retrying = attempt.retrying;
    let mut requested = false;
    let mut opened = false;
    let connect = async {
        if retrying
            && matches!(
                crate::ssh::master_running(&session.target).await,
                Ok(Some(false))
            )
        {
            let mut master = Session::open(&session.target, &host, None, PREPARE_TIMEOUT).await?;
            master.quit().await?;
        }
        let reuse_login = retrying && typed_login(session).await != Some(false);
        requested = true;
        let forward = crate::ssh::Forward {
            spec: &forward,
            reuse_login,
        };
        let mut ssh = Session::open(&session.target, &host, Some(forward), PREPARE_TIMEOUT).await?;
        opened = true;
        if crate::ssh::route(&session.target).as_deref() != attempt.route {
            ssh.quit().await?;
            return Ok(ConnectionEnd::Recheck);
        }
        let descriptor = ensure_remote_host(
            &mut ssh,
            &remote_orx.path,
            paths,
            Some(&expected.instance_id),
        )
        .await?;
        if descriptor.instance_id != expected.instance_id
            || descriptor.version != expected.version
            || descriptor.build_id != expected.build_id
            || descriptor.dashboard_protocol != expected.dashboard_protocol
            || descriptor.port != expected.port
        {
            ssh.quit().await?;
            return Ok(ConnectionEnd::Recheck);
        }
        let cmd = remote_host_cmd(
            &remote_orx.path,
            paths,
            &format!(
                "attach --expected-instance {}",
                sh_quote(&expected.instance_id)
            ),
        )?;
        let token = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let (child, stdout) = ssh.attach(&cmd, &token).await?;
        Ok::<_, system::error::Error>(
            attach(
                session,
                (child, stdout),
                local_port,
                &descriptor,
                token,
                attempt,
            )
            .await,
        )
    };
    let result = tokio::select! {
        end = connect => end,
        _ = cancelled.changed() => Ok(ConnectionEnd::Cancelled),
    };
    let end = match result {
        Ok(end) => end,
        Err(error) => {
            let text = error.to_string();
            let dropped = error.is::<LinkFailure>();
            if dropped
                && !opened
                && !retrying
                && !matches!(
                    crate::ssh::master_running(&session.target).await,
                    Ok(Some(true))
                )
            {
                let detail = text
                    .split_once("): ")
                    .map_or(text.as_str(), |(_, said)| said);
                ConnectionEnd::Terminal(anyhow!(
                    "SSH closed before the remote dashboard became ready: {detail}"
                ))
            } else if dropped
                || opened
                    && (text.contains(HOST_NOT_RESPONDING)
                        || text.contains("host is stopping")
                        || text.contains("host to restart"))
            {
                ConnectionEnd::Retryable(text)
            } else {
                ConnectionEnd::Terminal(error)
            }
        }
    };
    let stalled = matches!(end, ConnectionEnd::Stalled(_));
    session.upstream.send_modify(|upstream| {
        upstream.route = None;
        upstream.stalls += u64::from(stalled);
    });
    if !requested {
        return end;
    }
    if let Err(error) = crate::ssh::close_forward(&session.target, &forward, stalled).await {
        eprintln!(
            "orx: could not close the SSH forward to {}: {error:#}",
            session.target.dest
        );
    }
    end
}

fn wake_detector() -> impl FnMut() -> bool {
    let start = std::time::Instant::now();
    #[cfg(unix)]
    let clock = move || {
        use rustix::time::{clock_gettime, ClockId};
        #[cfg(target_os = "linux")]
        let continuous = ClockId::Boottime;
        #[cfg(not(target_os = "linux"))]
        let continuous = ClockId::Monotonic;
        let uptime = Duration::try_from(clock_gettime(continuous)).expect("nonnegative uptime");
        uptime.saturating_sub(start.elapsed())
    };
    #[cfg(not(unix))]
    let clock = move || start.elapsed();

    let mut previous = clock();
    move || {
        let now = clock();
        let gap = now.saturating_sub(previous);
        previous = now;
        gap > system::clock::CLOCK_JUMP
    }
}

async fn attach(
    session: &Arc<RemoteSession>,
    (mut child, stdout): (tokio::process::Child, tokio::process::ChildStdout),
    local_port: u16,
    descriptor: &HostDescriptor,
    token: String,
    Attempt {
        generation,
        retrying,
        update,
        ..
    }: Attempt<'_>,
) -> ConnectionEnd {
    use tokio::io::AsyncReadExt as _;
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = tokio::io::BufReader::new(stdout.take(64 * 1024));
    let ready = async {
        loop {
            let mut line = String::new();
            let read = tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line).await?;
            if read == 0 {
                return Ok::<bool, std::io::Error>(false);
            }
            if line.trim() == ATTACHED_MARKER {
                return Ok(true);
            }
        }
    };
    let ready = matches!(
        tokio::time::timeout(HEALTH_TIMEOUT, ready).await,
        Ok(Ok(true))
    );
    if !ready {
        let error = "SSH closed before the remote dashboard became ready.";
        return if retrying {
            ConnectionEnd::Retryable(error.into())
        } else {
            ConnectionEnd::Terminal(anyhow!(error))
        };
    }
    let host = session.info.read().await.host.clone();
    let health = || authenticated_health(&session.client, &host, local_port, &token, descriptor);
    match tokio::time::timeout(Duration::from_secs(5), health()).await {
        Ok(Ok(())) => {}
        Ok(Err(end)) => return end,
        Err(_) => {
            return ConnectionEnd::Retryable(
                "Timed out checking the remote OpenResearch process.".into(),
            )
        }
    }
    if session.generation.load(Ordering::SeqCst) != generation {
        return ConnectionEnd::Cancelled;
    }
    tokio::spawn(async move {
        let mut sink = tokio::io::sink();
        let _ = tokio::io::copy(&mut reader.into_inner().into_inner(), &mut sink).await;
    });
    let route = UpstreamRoute {
        port: local_port,
        token: token.clone(),
        contact: Arc::default(),
        round: Arc::default(),
    };
    let route = &route;
    session.upstream.send_modify(|upstream| {
        upstream.route = Some(route.clone());
        upstream.instance.clone_from(&descriptor.instance_id);
    });
    let offer = session.refused_without_key.load(Ordering::SeqCst)
        && typed_login(session).await == Some(true);
    let connected = update_session_if_current(session, generation, |info| {
        info.set_status(RemoteSessionStatus::Connected, None);
        info.ssh_key = ssh_key(session, &host, offer);
        info.connections += 1;
    })
    .await;
    if !connected {
        return ConnectionEnd::Cancelled;
    }

    if std::mem::take(update) {
        let session = session.clone();
        let host = host.clone();
        tokio::spawn(async move {
            if let Err(error) = update_connected(session, RestartReq::default()).await {
                eprintln!("orx up: could not update OpenResearch on {host}; it updates when you next connect: {error:#}");
            }
        });
    }
    let sharing = crate::ssh::setup_connection_sharing(&session.target);
    tokio::pin!(sharing);
    let mut sharing_pending = true;
    let alphaxiv = forward_alphaxiv(&*session.laptop, &session.client, &host, local_port, &token);
    tokio::pin!(alphaxiv);
    let monitor = |mut wake: Option<String>| async move {
        loop {
            let (deadline, message) = if let Some(message) = wake.take() {
                (Duration::from_secs(3), message)
            } else {
                tokio::time::sleep(system::clock::paced(Duration::from_secs(15))).await;
                (system::clock::paced(Duration::from_secs(20)), String::new())
            };
            let failure = match tokio::time::timeout(deadline, health()).await {
                Ok(Ok(())) => {
                    route.heard();
                    continue;
                }
                Ok(Err(ConnectionEnd::Retryable(error))) => error,
                Ok(Err(end)) => break end,
                Err(_) => match crate::ssh::forward_responds(&session.target).await {
                    Ok(true) => continue,
                    Ok(false) => break ConnectionEnd::Stalled(message),
                    Err(error) => format!("{error:#}"),
                },
            };
            eprintln!(
                "orx: lost the connection to {}: {failure}",
                session.target.dest
            );
            break ConnectionEnd::Dropped(message);
        }
    };
    let stalled = monitor(None);
    tokio::pin!(stalled);
    let mut woke = wake_detector();
    let mut heartbeat = tokio::time::interval(system::clock::paced(Duration::from_secs(5)));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = heartbeat.tick() => {
                if woke() {
                    stalled.set(monitor(Some(format!(
                        "This computer was asleep, so its connection to '{host}' closed."
                    ))));
                }
                if tokio::io::AsyncWriteExt::write_all(&mut stdin, b"ping\n").await.is_err()
                    || tokio::io::AsyncWriteExt::flush(&mut stdin).await.is_err()
                {
                    eprintln!("orx: the SSH heartbeat to {} failed", session.target.dest);
                    return ConnectionEnd::Dropped(String::new());
                }
            }
            never = &mut alphaxiv => match never {},
            end = &mut stalled => return end,
            warning = &mut sharing, if sharing_pending => {
                sharing_pending = false;
                if let Some(warning) = warning {
                    eprintln!("orx: warning: {warning}");
                }
            }
            status = child.wait() => {
                match status {
                    Ok(status) => eprintln!("orx: SSH to {} ended ({status})", session.target.dest),
                    Err(error) => eprintln!("orx: could not wait for SSH to {}: {error}", session.target.dest),
                }
                return ConnectionEnd::Dropped(String::new());
            }
        }
    }
}

/// Keeps the host's copy of this laptop's alphaXiv access token current while
/// attached. The refresh token never leaves the laptop: two machines refreshing
/// one sign-in would each retire the other's token.
async fn forward_alphaxiv(
    laptop: &dyn Laptop,
    client: &reqwest::Client,
    host: &str,
    port: u16,
    token: &str,
) -> std::convert::Infallible {
    let url = format!("http://127.0.0.1:{port}/_orx/alphaxiv");
    let mut forwarded = None;
    loop {
        match laptop.alphaxiv_access().await {
            Err(error) => {
                eprintln!("orx: could not renew the alphaXiv sign-in for {host}: {error}")
            }
            Ok(access) if forwarded.as_ref() != Some(&access) => {
                let request = match &access {
                    Some(access) => client.put(&url).json(access),
                    None => client.delete(&url),
                };
                let sent = request
                    .bearer_auth(token)
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await;
                match sent {
                    Ok(response) => {
                        let status = response.status();
                        if !status.is_success() {
                            let error = response.text().await.unwrap_or_default();
                            eprintln!("orx: {host} refused this laptop's alphaXiv sign-in ({status}): {error}");
                        }
                        if !status.is_server_error() {
                            forwarded = Some(access);
                        }
                    }
                    Err(error) => eprintln!(
                        "orx: could not forward the alphaXiv sign-in to {host}: {}",
                        error.without_url()
                    ),
                }
            }
            Ok(_) => {}
        }
        tokio::time::sleep(system::clock::paced(Duration::from_secs(10))).await;
    }
}

fn can_start_new_host(error: &str, expected_instance: bool) -> bool {
    expected_instance
        && (error.contains("The expected OpenResearch host is no longer running.")
            || error.contains("A different OpenResearch host is running"))
}

fn reserve_loopback_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

async fn authenticated_health(
    client: &reqwest::Client,
    host: &str,
    port: u16,
    token: &str,
    expected: &HostDescriptor,
) -> Result<(), ConnectionEnd> {
    let health = client
        .get(format!("http://127.0.0.1:{port}/api/health"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| ConnectionEnd::Retryable(error.to_string()))?
        .json::<serde_json::Value>()
        .await
        .map_err(|error| ConnectionEnd::Retryable(error.to_string()))?;
    if health.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(ConnectionEnd::Retryable(format!(
            "'{host}' did not report a healthy OpenResearch."
        )));
    }
    let version = health
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    if health.get("instanceId").and_then(serde_json::Value::as_str)
        != Some(expected.instance_id.as_str())
    {
        return Err(ConnectionEnd::Terminal(anyhow!(
            "A different OpenResearch host is running on {host}. Start a new connection explicitly."
        )));
    }
    if version != expected.version
        || health
            .get("dashboardProtocol")
            .and_then(serde_json::Value::as_u64)
            != Some(u64::from(expected.dashboard_protocol))
    {
        return Err(ConnectionEnd::Recheck);
    }
    Ok(())
}

fn workspace_router(session: Arc<RemoteSession>) -> Router {
    Router::new()
        .route("/_orx/runtime", get(gateway_runtime))
        .route("/_orx/install", post(gateway_install))
        .route("/_orx/update", post(gateway_update))
        .route("/_orx/reconnect", post(gateway_reconnect))
        .route("/_orx/start-host", post(gateway_start_new_host))
        .route("/_orx/disconnect", post(gateway_disconnect))
        .route(
            "/_orx/stop-host",
            get(gateway_stop_host_preview).post(gateway_stop_host),
        )
        .fallback(gateway_fallback)
        .with_state(session.clone())
        .merge(session.laptop.clone().workspace_routes(session))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
}

async fn gateway_runtime(State(session): State<Arc<RemoteSession>>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "kind": "ssh",
        "version": env!("CARGO_PKG_VERSION"),
        "buildChannel": session.laptop.build_channel(),
        "session": session.info.read().await.clone(),
    }))
}

async fn gateway_install(
    State(session): State<Arc<RemoteSession>>,
    Json(paths): Json<RemoteInstallPathsInfo>,
) -> Response {
    match install_and_connect(session, Some(paths), RestartReq::default()).await {
        Ok(info) => Json(serde_json::json!(info)).into_response(),
        Err(error) => gateway_error(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

async fn gateway_update(
    State(session): State<Arc<RemoteSession>>,
    stops: Option<Json<Option<RestartReq>>>,
) -> Response {
    let host = session.info.read().await.host.clone();
    if let Err(error) = set_keeps_matched(&host, true) {
        return gateway_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    }
    let stops = stops.and_then(|Json(stops)| stops).unwrap_or_default();
    match update_session(session, stops).await {
        Ok(info) => Json(serde_json::json!(info)).into_response(),
        Err(error) => gateway_error(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

async fn gateway_reconnect(State(session): State<Arc<RemoteSession>>) -> Response {
    Json(serde_json::json!(reconnect_session(session).await)).into_response()
}

async fn gateway_start_new_host(State(session): State<Arc<RemoteSession>>) -> Response {
    {
        let mut info = session.info.write().await;
        info.can_start_new_host = false;
    }
    Json(serde_json::json!(
        reconnect_session_inner(session, true).await
    ))
    .into_response()
}

async fn gateway_disconnect(State(session): State<Arc<RemoteSession>>) -> Response {
    match disconnect_session(&session).await {
        Ok(_) => Json(serde_json::json!(session.info.read().await.clone())).into_response(),
        Err(error) => gateway_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}

async fn gateway_stop_host_preview(State(session): State<Arc<RemoteSession>>) -> Response {
    match tokio::time::timeout(system::clock::paced(HEALTH_TIMEOUT), async {
        let (mut ssh, descriptor, preview, _, _) = remote_stop_context(&session).await?;
        ssh.quit().await?;
        Ok::<_, system::error::Error>((descriptor, preview))
    })
    .await
    .unwrap_or_else(|_| {
        Err(anyhow!(
            "ssh {0} failed (exit 255): Timed out checking the OpenResearch host on '{0}'.",
            session.target.dest
        ))
    }) {
        Ok((descriptor, preview)) => Json(serde_json::json!({
            "instanceId": descriptor.instance_id,
            "activeTurnCount": preview.active_turn_count,
            "queuedMessageCount": preview.queued_message_count,
            "pendingPermissionCount": preview.pending_permission_count,
            "activeRunCount": preview.active_run_count,
            "attachmentCount": preview.attachment_count,
        }))
        .into_response(),
        Err(error) => gateway_error(StatusCode::CONFLICT, error.to_string()),
    }
}

async fn gateway_stop_host(
    State(session): State<Arc<RemoteSession>>,
    Json(request): Json<crate::host::StopRequest>,
) -> Response {
    let result = async {
        let (mut ssh, _, _, remote_orx, paths) = remote_stop_context(&session).await?;
        let body = sh_quote(&serde_json::to_string(&request)?);
        let cmd = remote_host_cmd(&remote_orx.path, &paths, "stop")?;
        let output = ssh
            .run(
                Record::Stop,
                &format!("printf '%s\\n' {body} | {{ {cmd}; }}"),
            )
            .await?;
        ssh.quit().await?;
        parse_control_response(&output.stdout)
            .ok_or_else(|| anyhow!("The remote OpenResearch host returned an invalid response."))
    }
    .await;
    match result {
        Ok(ControlResponse::Accepted) => {
            let generation = match disconnect_session(&session).await {
                Ok(generation) => generation,
                Err(error) => {
                    return gateway_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
                }
            };
            update_session_if_current(&session, generation, |info| {
                info.can_start_new_host = true;
            })
            .await;
            (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({ "accepted": true })),
            )
                .into_response()
        }
        Ok(ControlResponse::Conflict {
            error,
            descriptor,
            preview,
        }) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": error,
                "instanceId": descriptor.instance_id,
                "activeTurnCount": preview.active_turn_count,
                "queuedMessageCount": preview.queued_message_count,
                "pendingPermissionCount": preview.pending_permission_count,
                "activeRunCount": preview.active_run_count,
                "attachmentCount": preview.attachment_count,
            })),
        )
            .into_response(),
        Ok(ControlResponse::Error { error }) => gateway_error(StatusCode::CONFLICT, error),
        Ok(_) => gateway_error(
            StatusCode::BAD_GATEWAY,
            "Unexpected remote OpenResearch stop response.".into(),
        ),
        Err(error) => gateway_error(StatusCode::BAD_GATEWAY, error.to_string()),
    }
}

async fn remote_stop_context(
    session: &RemoteSession,
) -> Result<(
    Session,
    HostDescriptor,
    crate::host::StopPreview,
    RemoteOrx,
    RemoteInstallPaths,
)> {
    let info = session.info.read().await.clone();
    if info.status == RemoteSessionStatus::Disconnected && info.needs_user.is_some() {
        return Err(anyhow!("{}", info.error.unwrap_or_default()));
    }
    let host = info.host;
    let mut ssh = Session::open(&session.target, &host, None, HEALTH_TIMEOUT).await?;
    let (paths, remote_orx) = discover(&mut ssh, true).await?;
    let remote_orx =
        remote_orx.ok_or_else(|| anyhow!("OpenResearch is no longer installed on '{host}'."))?;
    let (descriptor, preview) = remote_host_control_status(&mut ssh, &remote_orx.path, &paths)
        .await?
        .ok_or_else(|| anyhow!("The persistent OpenResearch host is not running."))?;
    Ok((ssh, descriptor, preview, remote_orx, paths))
}

pub fn gateway_error(status: StatusCode, error: String) -> Response {
    (status, Json(serde_json::json!({ "error": error }))).into_response()
}

async fn gateway_fallback(State(session): State<Arc<RemoteSession>>, request: Request) -> Response {
    let path = request.uri().path();
    if path != "/api" && !path.starts_with("/api/") {
        let Some(origin) = &session.dev_origin else {
            return session.laptop.spa(request.uri().clone()).await;
        };
        let build_id = session.laptop.build_id();
        return proxy_request(&session.client, build_id, request, origin, None)
            .await
            .unwrap_or_else(|error| gateway_error(StatusCode::BAD_GATEWAY, error.to_string()));
    }

    let unavailable = || {
        gateway_error(
            StatusCode::BAD_GATEWAY,
            "The remote OpenResearch connection is unavailable.".into(),
        )
    };
    let upload = request.extensions().get::<Upload>().cloned();
    let streams_up = matches!(path, "/api/projects/import" | "/api/chat/attachments");
    let over_socket = request.extensions().get::<OverSocket>().is_some();
    let file = request.method() == Method::GET && !over_socket && serves_file(path);
    let read = matches!(*request.method(), Method::GET | Method::HEAD)
        && !request.headers().contains_key(header::UPGRADE);
    let request = if streams_up {
        request
    } else {
        request.with_limited_body()
    };
    let (parts, mut body) = request.into_parts();
    loop {
        let upstream = session.upstream.borrow().clone();
        let Some(route) = &upstream.route else {
            return unavailable();
        };
        let origin = format!("http://127.0.0.1:{}", route.port);
        let body = match &upload {
            Some(upload) => upload.body(),
            None => std::mem::take(&mut body),
        };
        let body = if streams_up {
            in_rounds(session.clone(), upstream.clone(), body)
        } else {
            body
        };
        let sent = proxy_request(
            &session.client,
            session.laptop.build_id(),
            Request::from_parts(parts.clone(), body),
            &origin,
            Some(&route.token),
        );
        let answer = if streams_up {
            Ok(sent.await.inspect(|_| route.heard()))
        } else if file && *route.contact.borrow() == Contact::Silent {
            drop(sent);
            Err(anyhow!("it still answers nothing"))
        } else {
            let crowded = LATE_FILES.available_permits() == 0
                && session.late_files.available_permits() < LATE_FILES_AT_ONCE;
            let patience = if crowded { 0 } else { FILE_SILENT_TICKS };
            unless_stuck(&session, &upstream, file.then_some(patience), sent).await
        };

        if upload.is_some() && matches!(answer, Ok(Err(_))) && !session.is_current(route) {
            use RemoteSessionStatus::{Connected, Connecting, Reconnecting};
            let deadline = Instant::now() + HEALTH_TIMEOUT;
            while Instant::now() < deadline
                && session.upstream.borrow().route.is_none()
                && matches!(
                    session.info.read().await.status,
                    Connected | Connecting | Reconnecting
                )
            {
                tokio::time::sleep(system::clock::paced(Duration::from_millis(250))).await;
            }
        }

        let (status, error) = match answer {
            Ok(Ok(response)) => {
                if response.status() == StatusCode::UNAUTHORIZED
                    && (response.headers().contains_key(header::WWW_AUTHENTICATE)
                        || !session.is_current(route))
                {
                    return unavailable();
                }
                if streams_up || response.status() == StatusCode::SWITCHING_PROTOCOLS {
                    return response;
                }
                let cut = file || !read && !over_socket;
                let patience = cut.then_some(FILE_SILENT_TICKS);
                let (head, body) = response.into_parts();
                let source = (session, upstream, body.into_data_stream());
                let body = try_unfold(source, move |(session, upstream, mut data)| async move {
                    let next =
                        unless_stuck(&session, &upstream, patience, data.try_next()).await??;
                    Ok::<_, Error>(next.map(|chunk| (chunk, (session, upstream, data))))
                });
                return Response::from_parts(head, Body::from_stream(body));
            }
            Ok(Err(_))
                if (upload.is_some() || read && !file)
                    && session
                        .upstream
                        .borrow()
                        .route
                        .as_ref()
                        .is_some_and(|current| current.token != route.token) =>
            {
                continue
            }
            Ok(Err(error)) => (StatusCode::BAD_GATEWAY, error.into()),
            Err(_) if read && !file => continue,
            Err(error) => (StatusCode::GATEWAY_TIMEOUT, error),
        };
        let host = &session.info.read().await.host;
        eprintln!("orx: a request to {host} failed: {error:#}");
        let text = if file && status == StatusCode::GATEWAY_TIMEOUT {
            if *route.contact.borrow() == Contact::Silent {
                format!("{host} isn't answering. Try again in a moment.")
            } else {
                format!("This file is taking too long to load from {host}. Try again in a moment.")
            }
        } else if read || upload.is_some() {
            format!("The connection to {host} dropped. Try again.")
        } else {
            format!("The connection to {host} dropped before it answered. Check there before you try again.")
        };
        return gateway_error(status, text);
    }
}

fn in_rounds(session: Arc<RemoteSession>, upstream: Upstream, body: Body) -> Body {
    let start = (session, upstream, body.into_data_stream(), Bytes::new());
    let pieces = try_unfold(
        start,
        |(session, upstream, mut data, mut rest)| async move {
            while rest.is_empty() {
                let Some(next) = data.try_next().await? else {
                    return Ok(None);
                };
                rest = next;
            }
            let piece = rest.split_to(rest.len().min(UPLOAD_PIECE));

            join_round(&session, &upstream, piece.len() as f64).await?;
            Ok::<_, Error>(Some((piece, (session, upstream, data, rest))))
        },
    );
    Body::from_stream(pieces)
}

async fn join_round(session: &Arc<RemoteSession>, upstream: &Upstream, piece: f64) -> Result<()> {
    let route = upstream.route.as_ref().context("it is not connected")?;
    let mut round = route.round.lock().await;
    if !session.is_current(route) {
        bail!("its SSH connection was replaced");
    }

    let mut size = FIRST_ROUND;
    let recent = round.as_mut().filter(|it| it.used.elapsed() < ROUND_KEPT);
    if let Some(recent) = recent {
        if recent.sent < recent.size {
            recent.sent += piece;
            recent.used = Instant::now();
            return Ok(());
        }

        size = 0.0;
        tokio::task::yield_now().await;
        if let Ok(last) = ask_health(session, upstream).await {
            if let Ok(Ok(first)) = (&mut recent.first_answer).await {
                let per_second = recent.sent / (last - first).as_secs_f64();
                size = per_second.min(2.0 * recent.sent);
            }
        }
    }

    let (asking, upstream) = (session.clone(), upstream.clone());
    *round = Some(UploadRound {
        size,
        sent: piece,
        used: Instant::now(),
        first_answer: tokio::spawn(async move { ask_health(&asking, &upstream).await }),
    });
    tokio::time::sleep(QUESTION_LEAD).await;
    if !session.is_current(route) {
        bail!("its SSH connection was replaced");
    }
    Ok(())
}

async fn unless_stuck<T, E>(
    session: &Arc<RemoteSession>,
    upstream: &Upstream,
    patience: Option<u32>,
    read: impl Future<Output = std::result::Result<T, E>>,
) -> Result<std::result::Result<T, E>> {
    let stuck = async {
        let take_place = || {
            let shared = LATE_FILES.try_acquire().ok()?;
            Some((shared, session.late_files.try_acquire().ok()?))
        };
        let mut patience = patience;
        let mut place = None;
        let mut waited = false;
        loop {
            still_answers(session, upstream, patience).await?;
            patience = Some(FILE_SILENT_TICKS);
            place = place.or_else(take_place);
            if place.is_some() {
                continue;
            }

            let quick = system::clock::paced(QUICK_ANSWER);
            tokio::time::sleep(quick).await;
            let asked = tokio::time::Instant::now();
            let answer = ask_health(session, upstream).await;
            if answer.is_err() {
                patience = Some(0);
            }
            let is_line_quick = answer.is_ok() && asked.elapsed() < quick;
            place = take_place();
            if place.is_none() && (is_line_quick || waited) {
                bail!("two late files are already waiting");
            }
            waited = true;
        }
    };
    tokio::select! {
        biased;
        read = unless_silent(session, upstream, None, read) => read,
        stuck = stuck, if patience.is_some() => stuck,
    }
}

async fn still_answers(
    session: &Arc<RemoteSession>,
    upstream: &Upstream,
    patience: Option<u32>,
) -> Result<()> {
    let silence = std::future::pending::<Result<()>>();
    let _ = unless_silent(session, upstream, patience, silence).await;

    let route = upstream.route.as_ref().context("it is not connected")?;
    if !session.is_current(route) {
        bail!("its connection ended");
    }
    let asks = route.contact.send_if_modified(|contact| {
        let asks = *contact == Contact::Heard;
        if asks {
            *contact = Contact::Asked;
        }
        asks
    });
    let mut contact = route.contact.subscribe();
    if asks {
        let (session, upstream) = (session.clone(), upstream.clone());
        let (route, mut heard) = (route.clone(), contact.clone());
        tokio::spawn(async move {
            let answer = tokio::select! {
                biased;
                _ = heard.changed() => return,
                answer = ask_health(&session, &upstream) => answer,
            };
            if answer.is_err() {
                route.contact.send_if_modified(|contact| {
                    let silent =
                        *contact == Contact::Asked && matches!(heard.has_changed(), Ok(false));
                    if silent {
                        *contact = Contact::Silent;
                    }
                    silent
                });
            }
        });
    }
    let contact = contact.wait_for(|contact| *contact != Contact::Asked);
    if *contact.await? == Contact::Silent {
        bail!("it stopped answering");
    }
    Ok(())
}

async fn ask_health(session: &RemoteSession, upstream: &Upstream) -> Result<Instant> {
    let route = upstream
        .route
        .as_ref()
        .filter(|route| session.is_current(route))
        .context("it is not connected")?;
    let answer = async {
        let request = session
            .client
            .get(format!("http://127.0.0.1:{}/api/health", route.port))
            .bearer_auth(&route.token)
            .timeout(HEALTH_TIMEOUT);
        let sent = tokio::spawn(request.send()).await;
        if !matches!(sent, Ok(Ok(answer)) if answer.status().is_success()) {
            std::future::pending::<()>().await;
        }
        Ok::<_, Error>(Instant::now())
    };
    unless_silent(session, upstream, Some(FILE_SILENT_TICKS), answer).await?
}

fn serves_file(path: &str) -> bool {
    let parts: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
    matches!(
        parts[..],
        ["projects", _, "file", "raw"]
            | ["projects", _, "files", "file"]
            | ["projects", _, "file", "overleaf", "upload"]
            | ["projects", _, "view", ..]
            | ["files", "abs", "raw"]
            | ["files", "abs", "view", ..]
            | ["chat", "attachments", _, ..]
            | ["runs", _, "media"]
    )
}

async fn proxy_request(
    client: &reqwest::Client,
    build_id: &'static str,
    mut request: Request,
    origin: &str,
    bearer: Option<&str>,
) -> reqwest::Result<Response> {
    let browser_origin = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(|host| format!("http://{host}"))
        .unwrap_or_default();
    let websocket = request
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let downstream_upgrade = websocket.then(|| hyper::upgrade::on(&mut request));
    let path = request
        .uri()
        .path_and_query()
        .map(axum::http::uri::PathAndQuery::as_str)
        .unwrap_or("/");
    let url = format!("{origin}{path}");
    let method = request.method().clone();
    let (parts, body) = request.into_parts();
    let mut headers = sanitized_request_headers(parts.headers, origin, bearer, build_id);
    if websocket {
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
    let mut upstream = client.request(method, &url).headers(headers);
    if !websocket {
        upstream = upstream.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let response = upstream.send().await?;
    Ok(if websocket {
        proxy_websocket(
            response,
            downstream_upgrade.expect("upgrade present"),
            &browser_origin,
            origin,
        )
        .await
    } else {
        proxy_http_response(response, &browser_origin, origin)
    })
}

fn connection_header_names(headers: &HeaderMap) -> Vec<HeaderName> {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|value| HeaderName::from_bytes(value.trim().as_bytes()).ok())
        .collect()
}

fn hop_by_hop(name: &HeaderName, nominated: &[HeaderName]) -> bool {
    nominated.iter().any(|candidate| candidate == name)
        || matches!(
            name.as_str(),
            "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
        )
}

fn sanitized_request_headers(
    source: HeaderMap,
    origin: &str,
    bearer: Option<&str>,
    build_id: &'static str,
) -> HeaderMap {
    let had_referer = source.contains_key(header::REFERER);
    let nominated = connection_header_names(&source);
    let mut headers = HeaderMap::new();
    for (name, value) in &source {
        if hop_by_hop(name, &nominated)
            || matches!(
                name.as_str(),
                "host"
                    | "authorization"
                    | "cookie"
                    | "forwarded"
                    | "x-forwarded-for"
                    | "x-forwarded-host"
                    | "x-forwarded-proto"
                    | "origin"
                    | "referer"
                    | BUILD_HEADER
                    | PROTOCOL_HEADER
            )
        {
            continue;
        }
        headers.append(name, value.clone());
    }
    if let Ok(value) = HeaderValue::from_str(origin) {
        headers.insert(header::ORIGIN, value);
    }
    if let Ok(url) = reqwest::Url::parse(origin) {
        if let Some(authority) = url.host_str().map(|host| match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        }) {
            if let Ok(value) = HeaderValue::from_str(&authority) {
                headers.insert(header::HOST, value);
            }
        }
    }
    if had_referer {
        if let Ok(value) = HeaderValue::from_str(&format!("{origin}/")) {
            headers.insert(header::REFERER, value);
        }
    }
    if let Some(token) = bearer {
        if let Ok(value) = HeaderValue::from_str(&format!("Bearer {token}")) {
            headers.insert(header::AUTHORIZATION, value);
        }
        headers.insert(BUILD_HEADER, HeaderValue::from_static(build_id));
        headers.insert(PROTOCOL_HEADER, HeaderValue::from(DASHBOARD_PROTOCOL));
    }
    headers
}

fn proxy_http_response(
    response: reqwest::Response,
    browser_origin: &str,
    upstream_origin: &str,
) -> Response {
    let status = response.status();
    let nominated = connection_header_names(response.headers());
    let mut builder = Response::builder().status(status);
    for (name, value) in response.headers() {
        if hop_by_hop(name, &nominated)
            || name == header::SET_COOKIE
            || name.as_str().starts_with("access-control-")
        {
            continue;
        }
        if name == header::LOCATION {
            if let Ok(location) = value.to_str() {
                if let Some(rewritten) =
                    rewrite_loopback_location(location, browser_origin, upstream_origin)
                {
                    builder = builder.header(name, rewritten);
                    continue;
                }
            }
        }
        builder = builder.header(name, value);
    }
    let stream = response.bytes_stream().map_err(std::io::Error::other);
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|error| gateway_error(StatusCode::BAD_GATEWAY, error.to_string()))
}

fn rewrite_loopback_location(
    location: &str,
    browser_origin: &str,
    upstream_origin: &str,
) -> Option<String> {
    let url = reqwest::Url::parse(location).ok()?;
    let upstream = reqwest::Url::parse(upstream_origin).ok()?;
    if url.port_or_known_default() != upstream.port_or_known_default()
        || !url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    {
        return None;
    }
    let mut rewritten = format!("{}{}", browser_origin, url.path());
    if let Some(query) = url.query() {
        rewritten.push('?');
        rewritten.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        rewritten.push('#');
        rewritten.push_str(fragment);
    }
    Some(rewritten)
}

async fn proxy_websocket(
    response: reqwest::Response,
    downstream_upgrade: hyper::upgrade::OnUpgrade,
    browser_origin: &str,
    upstream_origin: &str,
) -> Response {
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        return proxy_http_response(response, browser_origin, upstream_origin);
    }
    let headers = response.headers().clone();
    let upstream_upgrade = response.upgrade();
    tokio::spawn(async move {
        let (Ok(downstream), Ok(upstream)) = (downstream_upgrade.await, upstream_upgrade.await)
        else {
            return;
        };
        let mut downstream = hyper_util::rt::TokioIo::new(downstream);
        let mut upstream = upstream;
        let _ = tokio::io::copy_bidirectional(&mut downstream, &mut upstream).await;
    });
    let mut builder = Response::builder().status(StatusCode::SWITCHING_PROTOCOLS);
    for name in [
        header::CONNECTION,
        header::UPGRADE,
        header::SEC_WEBSOCKET_ACCEPT,
        header::SEC_WEBSOCKET_EXTENSIONS,
        header::SEC_WEBSOCKET_PROTOCOL,
    ] {
        if let Some(value) = headers.get(&name) {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Body::empty())
        .unwrap_or_else(|error| gateway_error(StatusCode::BAD_GATEWAY, error.to_string()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteOrx {
    path: String,
    version: String,
    build_id: Option<String>,
    protocol: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteInstallPaths {
    user: String,
    binary: String,
    database: String,
    cache: String,
    settings: String,
}

fn install_paths_for_request(
    mut current: RemoteInstallPaths,
    requested: Option<RemoteInstallPathsInfo>,
    update_binary: Option<String>,
) -> Result<RemoteInstallPaths> {
    if let Some(binary) = update_binary {
        current.binary = binary;
    } else if let Some(requested) = requested {
        for (field, value) in [
            ("Binary", &requested.binary),
            ("Database", &requested.database),
            ("Repository storage path", &requested.cache),
        ] {
            if value.bytes().any(|b| b.is_ascii_control()) {
                return Err(anyhow!(
                    "{field} contains a line break or control character."
                ));
            }
        }
        current.binary = requested.binary;
        current.database = requested.database;
        current.cache = requested.cache;
    }
    Ok(current)
}

enum RemoteOrxProbe {
    Missing,
    Trusted(RemoteOrx),
    Rejected(RemoteOrxRejection),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteOrxRejection {
    path: String,
    not_owned: bool,
    writable: Vec<String>,
}

impl RemoteOrxRejection {
    fn repair_command(&self) -> Option<String> {
        (!self.writable.is_empty()).then(|| {
            format!(
                "chmod go-w {}",
                self.writable
                    .iter()
                    .map(|path| system::process::sh_quote(path))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        })
    }
}

#[derive(Debug)]
struct RemoteOrxRejected {
    host: String,
    rejection: RemoteOrxRejection,
}

impl std::fmt::Display for RemoteOrxRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&remote_orx_rejection_message(&self.host, &self.rejection))
    }
}

impl std::error::Error for RemoteOrxRejected {}

fn repair_command_for(error: &system::error::Error) -> Option<String> {
    error
        .downcast_ref::<RemoteOrxRejected>()
        .and_then(|rejected| rejected.rejection.repair_command())
}

fn remote_orx_rejection_error(host: &str, rejection: &RemoteOrxRejection) -> system::error::Error {
    system::error::Error::new(RemoteOrxRejected {
        host: host.to_string(),
        rejection: rejection.clone(),
    })
}

fn remote_orx_rejection_message(host: &str, rejection: &RemoteOrxRejection) -> String {
    let mut problems = Vec::new();
    if rejection.not_owned {
        problems.push(format!(
            "{} is owned by neither the remote user nor root",
            rejection.path
        ));
    }
    problems.extend(
        rejection
            .writable
            .iter()
            .map(|entry| format!("{entry} is group- or world-writable")),
    );
    let problems = if problems.is_empty() {
        format!("{} failed the executable trust checks", rejection.path)
    } else {
        problems.join("; ")
    };
    let inspect = std::iter::once(&rejection.path)
        .chain(
            rejection
                .writable
                .iter()
                .filter(|entry| *entry != &rejection.path),
        )
        .map(|path| system::process::sh_quote(path))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "An `orx` binary exists on '{host}' at {path}, but OpenResearch will not run it: {problems}. \
         Inspect it over SSH with `ls -ld {inspect}` and repair the permissions or ownership yourself \
         (for example `chmod go-w` on writable paths); OpenResearch does not modify an intentionally shared directory.",
        path = rejection.path,
    )
}

fn is_posix_absolute(path: &str) -> bool {
    path.starts_with('/') && !path.split('/').any(|part| part == "..")
}

fn posix_join(dir: &str, file: &str) -> String {
    format!("{}/{}", dir.trim_end_matches('/'), file)
}

fn posix_path_parent(path: &str) -> Option<String> {
    if !is_posix_absolute(path) || path == "/" {
        return None;
    }
    path.rsplit_once('/')
        .map(|(parent, _)| posix_parent(parent))
}

fn storage_root(path: &str, filename: &str, label: &str) -> Result<String> {
    if !is_posix_absolute(path) {
        return Err(anyhow!("{label} must be an absolute path without . or .."));
    }
    let (parent, last) = path
        .rsplit_once('/')
        .expect("a leading slash guarantees one");
    if last != filename {
        return Err(anyhow!("{label} must end in /{filename}"));
    }
    Ok(posix_parent(parent))
}

fn posix_parent(parent: &str) -> String {
    if parent.is_empty() {
        "/".to_string()
    } else {
        parent.to_string()
    }
}

fn is_macos_app_path(path: &str) -> bool {
    path.ends_with(".app/Contents/MacOS/orx") || path.ends_with(".app/Contents/MacOS/OpenResearch")
}

fn is_appimage_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".appimage")
}

fn is_desktop_app_path(path: &str) -> bool {
    is_macos_app_path(path) || is_appimage_path(path)
}

fn remote_orx_exec(path: &str) -> String {
    if is_appimage_path(path) {
        format!("{} server", system::process::sh_quote(path))
    } else {
        system::process::sh_quote(path)
    }
}

fn validated_storage_roots(paths: &RemoteInstallPaths) -> Result<(String, String)> {
    let data = storage_root(&paths.database, store::STORE_FILE, "Database")?;
    let cache = storage_root(&paths.cache, "repos", "Repository storage path")?;
    Ok((data, cache))
}

fn validated_cargo_root(binary: &str) -> Result<String> {
    let bin = storage_root(binary, "orx", "OpenResearch binary")?;
    let (cargo, last) = bin
        .rsplit_once('/')
        .ok_or_else(|| anyhow!("OpenResearch binary has no install directory"))?;
    if last != "bin" {
        return Err(anyhow!("OpenResearch binary must end in /bin/orx"));
    }
    Ok(posix_parent(cargo))
}

fn dev_remote_registry() -> Option<std::ffi::OsString> {
    std::env::var_os("ORX_DEV_REMOTES")
        .filter(|_| option_env!("ORX_OFFICIAL_RELEASE_BUILD").is_none())
}

fn dev_remote_paths(host: &str) -> Result<Option<RemoteInstallPaths>> {
    let Some(registry) = dev_remote_registry() else {
        return Ok(None);
    };
    #[derive(Deserialize)]
    struct DevRemote {
        root: String,
        user: String,
    }
    let entry = std::path::PathBuf::from(registry).join(format!("{:x}", Sha256::digest(host)));
    let raw = match std::fs::read(&entry) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(anyhow!(
                "Install this worktree's OpenResearch on '{host}' with node scripts/dev.ts remote {host}."
            ));
        }
        result => result.with_context(|| {
            format!(
                "Could not read dev install for '{host}' at {}",
                entry.display()
            )
        })?,
    };
    let DevRemote { root, user } =
        serde_json::from_slice::<DevRemote>(&raw).with_context(|| {
            format!(
                "Could not parse dev install for '{host}' at {}",
                entry.display()
            )
        })?;
    if !is_posix_absolute(&root) || root == "/" {
        return Err(anyhow!(
            "Invalid dev root for '{host}': {root}. Run node scripts/dev.ts remote {host} again."
        ));
    }
    Ok(Some(RemoteInstallPaths {
        user,
        binary: posix_join(&root, "bin/orx"),
        database: posix_join(&root, "data/store.db"),
        cache: posix_join(&root, "cache/repos"),
        settings: posix_join(&root, "config/settings.json"),
    }))
}

async fn discover(
    ssh: &mut Session,
    find: bool,
) -> Result<(RemoteInstallPaths, Option<RemoteOrx>)> {
    let host = ssh.host.clone();
    if let Some(paths) = dev_remote_paths(&host)? {
        let found = match probe_remote_orx_path(ssh, &paths.binary).await? {
            RemoteOrxProbe::Trusted(orx) => orx,
            RemoteOrxProbe::Rejected(rejection) => return Err(remote_orx_rejection_error(&host, &rejection)),
            RemoteOrxProbe::Missing => return Err(anyhow!(
                "Could not find the dev build at {} on '{host}'. Run node scripts/dev.ts remote {host} again.",
                paths.binary
            )),
        };
        return Ok((paths, Some(found)));
    }
    let script = concat!(
        r#"root() { case "$2" in /*) field "$1" "$2$3";; *) field "$1" "$HOME/$2$3";; esac; }; "#,
        r#"field user "$(id -un)"; root cargo "${CARGO_HOME:-$HOME/.cargo}" /bin/orx; "#,
        r#"apps="${ORX_APPS_DIR:-/Applications}"; xdg="${XDG_DATA_HOME:-$HOME/.local/share}"; "#,
        r#"[ ${#PATH} -gt $limit ] || field path "$PATH"; p=''; "#,
        r#"root data "${ORX_DATA_DIR:-$xdg/openresearch}" /store.db; "#,
        r#"root cache "${ORX_CACHE_DIR:-$HOME/.cache/openresearch}" /repos; "#,
        r#"root config "${XDG_CONFIG_HOME:-$HOME/.config}" /openresearch/settings.json; "#,
        r#"if [ -x "$apps/OpenResearch.app/Contents/MacOS/orx" ]; then p="$apps/OpenResearch.app/Contents/MacOS/orx"; "#,
        r#"elif [ -x "$HOME/Applications/OpenResearch.app/Contents/MacOS/orx" ]; then p="$HOME/Applications/OpenResearch.app/Contents/MacOS/orx"; "#,
        r#"elif [ -f "$xdg/applications/openresearch.desktop" ]; then "#,
        r#"te=$(awk -F= '$1=="TryExec"{sub(/^TryExec=/,""); print; exit}' "$xdg/applications/openresearch.desktop" 2>/dev/null || true); "#,
        r#"if [ -n "$te" ] && [ -x "$te" ]; then p="$te"; fi; fi; "#,
        r#"if [ -z "$p" ]; then p=$(command -v orx 2>/dev/null || true); fi; "#,
        r#"case "$p" in ''|/*) ;; *) p="$PWD/$p";; esac; field candidate "$p""#,
    );
    let login = ssh.login(&format!("limit={LOGIN_PATH_LIMIT}; {script}"));
    let mut fields = ssh
        .run(Record::Login, &login)
        .await
        .map_err(|error| anyhow!("Can't resolve OpenResearch paths on '{host}': {error}"))?
        .fields;
    let mut required = |key: &str| {
        fields
            .remove(key)
            .filter(|value| !value.is_empty() && (key == "user" || value.starts_with('/')))
            .ok_or_else(|| anyhow!("Could not resolve OpenResearch paths on '{host}'."))
    };
    let mut paths = RemoteInstallPaths {
        user: required("user")?,
        binary: required("cargo")?,
        database: required("data")?,
        cache: required("cache")?,
        settings: required("config")?,
    };
    ssh.login_path = fields
        .remove("path")
        .filter(|path| !path.contains(|c: char| c.is_ascii_control() || c == '\u{fffd}'));
    let candidate = fields.remove("candidate").filter(|s| find && !s.is_empty());
    let probe = candidate.as_deref().map(|p| remote_orx_probe(ssh, p));
    let (settings, reply) = ssh.settings(&paths.settings, probe.as_deref()).await?;
    for (field, value) in settings.paths {
        let Some(value) = value.as_str() else {
            continue;
        };
        if value.bytes().any(|b| b.is_ascii_control()) {
            return Err(anyhow!(
                "{field} in {} on '{host}' contains a line break or control character. Fix it in that file, then reconnect.",
                paths.settings
            ));
        }
        if is_posix_absolute(value) {
            match field.as_str() {
                "orxBinaryPath" => paths.binary = value.to_owned(),
                "dataDir" => paths.database = posix_join(value, store::STORE_FILE),
                "cacheDir" => paths.cache = posix_join(value, "repos"),
                _ => unreachable!(),
            }
        }
    }
    if !find {
        return Ok((paths, None));
    }
    let mut probe = reply
        .map(classify_probe_output)
        .unwrap_or(RemoteOrxProbe::Missing);
    if !matches!(probe, RemoteOrxProbe::Trusted(_)) && candidate.as_ref() != Some(&paths.binary) {
        let fallback = probe_remote_orx_path(ssh, &paths.binary).await?;
        if !matches!(fallback, RemoteOrxProbe::Missing) {
            probe = fallback;
        }
    }
    match probe {
        RemoteOrxProbe::Trusted(orx) => Ok((paths, Some(orx))),
        RemoteOrxProbe::Missing => Ok((paths, None)),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(&host, &rejection)),
    }
}

fn remote_orx_probe(ssh: &Session, path: &str) -> String {
    let env = ssh
        .login_path
        .as_deref()
        .map(|p| format!("export PATH={}; ", sh_quote(p)))
        .unwrap_or_default();
    let resolve = if dev_remote_registry().is_some() {
        r#"[ "$resolved" = "$p" ] || p=;"#
    } else {
        "p=$resolved;"
    };
    let path = sh_quote(path);
    let probe = format!(
        "{env}p={path}; resolved=$(readlink -f \"$p\" 2>/dev/null || realpath \"$p\" 2>/dev/null || true); {resolve} \
         if [ -n \"$p\" ] && [ -x \"$p\" ]; then \
         owner=$(find \"$p\" -prune \\( -user \"$(id -u)\" -o -user 0 \\) -print 2>/dev/null); \
         dir=$(dirname \"$p\") || exit 1; \
         writable() {{ if [ \"$(id -gn 2>/dev/null)\" = \"$(id -un)\" ]; then \
         find \"$1\" -prune \\( -perm -002 -o \\( -perm -020 ! -group \"$(id -g)\" \\) \\) -print; \
         else find \"$1\" -prune \\( -perm -020 -o -perm -002 \\) -print; fi; }}; \
         bin=$(writable \"$p\") && parent=$(writable \"$dir\") || exit 1; \
         if [ -z \"$owner\" ] || [ -n \"$bin$parent\" ]; then \
         field rejected \"$p\"; if [ -z \"$owner\" ]; then field not_owned 1; fi; field writable_bin \"$bin\"; field writable_dir \"$parent\"; \
         else \
         case \"$p\" in *.[Aa][Pp][Pp][Ii][Mm][Aa][Gg][Ee]) set -- \"$p\" server;; *) set -- \"$p\";; esac; \
         v=; b=; d=; set -f; IFS=$NL; \
         if identity=$(\"$@\" --no-telemetry version --identity 2>/dev/null); then \
         for line in $identity; do case $line in ORX_VERSION=*) v=${{line#*=}};; ORX_BUILD_ID=*) b=${{line#*=}};; ORX_DASHBOARD_PROTOCOL=*) d=$line;; esac; done; fi; \
         if [ -z \"$v\" ] || [ -z \"$b\" ] || [ -z \"${{d#*=}}\" ]; then \
         v=$(\"$@\" --version 2>/dev/null || true); \
         b=$(\"$@\" --no-telemetry version --build-id 2>/dev/null || true); \
         d=$(\"$@\" --no-telemetry version --dashboard-protocol 2>/dev/null || true); fi; \
         field path \"$p\"; field version \"$v\"; field build \"$b\"; field protocol \"$d\"; fi; fi"
    );
    if ssh.login_path.is_some() {
        probe
    } else {
        ssh.login(&probe)
    }
}

fn classify_probe_output(reply: Reply) -> RemoteOrxProbe {
    let mut fields = reply.fields;
    if let Some(path) = fields.remove("rejected") {
        let parent = posix_path_parent(&path);
        let writable = [
            fields.remove("writable_bin").filter(|p| p == &path),
            fields
                .remove("writable_dir")
                .filter(|p| Some(p) == parent.as_ref()),
        ]
        .into_iter()
        .flatten()
        .collect();
        return RemoteOrxProbe::Rejected(RemoteOrxRejection {
            path,
            writable,
            not_owned: fields.contains_key("not_owned"),
        });
    }
    let Some(path) = fields.remove("path").filter(|p| p.starts_with('/')) else {
        return RemoteOrxProbe::Missing;
    };
    let Some(version) = fields
        .get("version")
        .map(|v| v.strip_prefix("orx ").unwrap_or(v))
        .filter(|v| !v.is_empty())
    else {
        return RemoteOrxProbe::Missing;
    };
    RemoteOrxProbe::Trusted(RemoteOrx {
        path,
        version: version.to_owned(),
        build_id: fields.remove("build").filter(|s| !s.is_empty()),
        protocol: fields
            .get("protocol")
            .and_then(|s| s.strip_prefix("ORX_DASHBOARD_PROTOCOL="))
            .and_then(|s| s.parse().ok()),
    })
}

async fn probe_remote_orx_path(ssh: &mut Session, path: &str) -> Result<RemoteOrxProbe> {
    let probe = remote_orx_probe(ssh, path);
    let output = ssh
        .run(Record::Probe, &probe)
        .await
        .map_err(|error| anyhow!("Can't check OpenResearch on '{}': {error}", ssh.host))?;
    Ok(classify_probe_output(output))
}

async fn save_remote_install_paths(ssh: &mut Session, paths: &RemoteInstallPaths) -> Result<()> {
    let host = ssh.host.clone();
    let (data, cache) = validated_storage_roots(paths)?;
    let mut updates = serde_json::Map::from_iter([
        ("dataDir".to_owned(), data.into()),
        ("cacheDir".to_owned(), cache.into()),
    ]);
    if !is_desktop_app_path(&paths.binary) {
        updates.insert("orxBinaryPath".to_owned(), paths.binary.clone().into());
    }
    let settings_path = &paths.settings;
    let parent_dir = posix_path_parent(settings_path)
        .ok_or_else(|| anyhow!("Remote settings path has no parent directory"))?;
    let lock_path = posix_join(&parent_dir, "settings.lock");
    let updates_json = serde_json::to_string(&updates)?;
    let script = r#"
import fcntl, json, os, sys
settings_path, lock_path, updates_raw = sys.argv[1:4]
os.makedirs(os.path.dirname(settings_path), exist_ok=True)
os.umask(0o077)
with open(lock_path, "a+") as lock_file:
    fcntl.flock(lock_file.fileno(), fcntl.LOCK_EX)
    if os.path.isfile(settings_path):
        with open(settings_path, "r", encoding="utf-8") as fh:
            data = json.load(fh)
    else:
        data = {}
    if not isinstance(data, dict):
        raise SystemExit("settings is not a JSON object")
    data.update(json.loads(updates_raw))
    tmp = f"{settings_path}.tmp.{os.getpid()}"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as out:
            json.dump(data, out, indent=2)
            out.write("\n")
        os.replace(tmp, settings_path)
    except Exception:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise
"#;
    let command = format!(
        "if command -v python3 >/dev/null 2>&1; then \
           python3 -c 'import base64,sys;exec(base64.b64decode(sys.argv.pop(1)))' {} {} {} {}; \
         else field python missing; fi",
        base64::engine::general_purpose::STANDARD.encode(script),
        sh_quote(settings_path),
        sh_quote(&lock_path),
        sh_quote(&updates_json),
    );
    let output = ssh
        .run(Record::SettingsWrite, &command)
        .await
        .map_err(|error| anyhow!("Could not save OpenResearch settings on '{host}': {error}"))?;
    if output.fields.contains_key("python") {
        let (existing, _) = ssh.settings(settings_path, None).await?;
        let already_matches = updates
            .iter()
            .all(|(key, value)| existing.paths.get(key) == Some(value));
        if already_matches {
            return Ok(());
        }
        if existing.empty {
            let body = serde_json::to_string_pretty(&updates)?
                .lines()
                .map(sh_quote)
                .collect::<Vec<_>>()
                .join(" ");
            let quoted_path = system::process::sh_quote(settings_path);
            let quoted_parent = system::process::sh_quote(&parent_dir);
            let quoted_lock = system::process::sh_quote(&lock_path);
            let create_cmd = format!(
                "mkdir -p {quoted_parent} && umask 077 && \
                 create_fresh() {{ \
                   tmp={quoted_path}.tmp.$$ && trap 'rm -f \"$tmp\"' EXIT && \
                   printf '%s\\n' {body} > \"$tmp\" && chmod 600 \"$tmp\" && \
                   if ln \"$tmp\" {quoted_path} 2>/dev/null; then \
                     rm -f \"$tmp\" && trap - EXIT; \
                   else \
                     field exists 1; \
                   fi; \
                 }}; \
                 if command -v flock >/dev/null 2>&1; then \
                   ( flock -x 9 && create_fresh ) 9>{quoted_lock}; \
                 else \
                   create_fresh; \
                 fi"
            );
            let created = ssh
                .run(Record::SettingsCreate, &create_cmd)
                .await
                .map_err(|error| {
                    anyhow!("Could not save OpenResearch settings on '{host}': {error}")
                })?;
            if !created.fields.contains_key("exists") {
                return Ok(());
            }
        }
        return Err(anyhow!(
            "Could not safely update existing OpenResearch settings on '{host}' because python3 \
             is not available to lock settings.json."
        ));
    }
    Ok(())
}

async fn update_desktop_remote_orx(
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
    verified_binary: &str,
    use_canary: bool,
) -> Result<(RemoteOrx, bool)> {
    let host = ssh.host.clone();
    let (data, cache) = validated_storage_roots(paths)?;
    let invoke = remote_orx_exec(verified_binary);
    let channel_flag = if use_canary { " --channel canary" } else { "" };
    let command = ssh.login(&format!(
        "export ORX_DATA_DIR={} ORX_CACHE_DIR={}; exec {invoke} update --require-dashboard-protocol {DASHBOARD_PROTOCOL}{channel_flag}",
        system::process::sh_quote(&data),
        system::process::sh_quote(&cache),
    ));
    let output = ssh.run(Record::Desktop, &command).await.map_err(|error| {
        let text = error.to_string();
        if text.contains("--require-dashboard-protocol") || text.contains("--channel") {
            anyhow!(
                "The installed OpenResearch desktop app on '{host}' is too old to verify \
                     protocol compatibility before updating. Update OpenResearch directly on \
                     '{host}', then reconnect."
            )
        } else {
            anyhow!("Could not update the OpenResearch desktop app on '{host}': {error}")
        }
    })?;
    let staged = output
        .stdout
        .contains("is ready. The running app installs it when it restarts.");
    match probe_remote_orx_path(ssh, verified_binary).await? {
        RemoteOrxProbe::Trusted(orx) => Ok((orx, staged)),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(&host, &rejection)),
        RemoteOrxProbe::Missing => Err(anyhow!(
            "The desktop app updater finished, but no working OpenResearch binary was found at {verified_binary} on '{host}'."
        )),
    }
}

async fn install_remote_orx(
    laptop: &dyn Laptop,
    ssh: &mut Session,
    paths: &RemoteInstallPaths,
    installed: Option<&str>,
) -> Result<RemoteOrx> {
    let host = ssh.host.clone();
    validated_storage_roots(paths)?;
    static INSTALLER: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| {
        if cfg!(debug_assertions) {
            std::env::var("ORX_TEST_REMOTE_INSTALLER").ok()
        } else {
            None
        }
    });
    if INSTALLER.is_some()
        || laptop.build_channel() == "production" && laptop.canary_tag().is_none()
    {
        let cargo = sh_quote(&validated_cargo_root(&paths.binary)?);
        let url = INSTALLER.clone().unwrap_or_else(|| {
            format!(
                "{}/releases/download/v{}/openresearch-cli-installer.sh",
                laptop.repo_url(),
                env!("CARGO_PKG_VERSION")
            )
        });
        let command = ssh.login(&format!(
            "d=$(mktemp -d \"${{TMPDIR:-/tmp}}/orx-install.XXXXXXXX\") || {{ field install tmp; exit 0; }}; trap 'rm -rf \"$d\"' EXIT; \
             export CARGO_HOME={cargo}; \
             curl --proto '=https' --tlsv1.2 -fLsS -o \"$d/install.sh\" {} || {{ field install download; exit 0; }}; \
             [ -s \"$d/install.sh\" ] || {{ field install empty; exit 0; }}; \
             sh \"$d/install.sh\" >&2; s=$?; [ \"$s\" = 0 ] || {{ field install \"failed $s\"; exit 0; }}; field install ok",
            sh_quote(&url)
        ));
        let reply = ssh
            .run(Record::Install, &command)
            .await
            .map_err(|error| anyhow!("Could not install OpenResearch on '{host}': {error}"))?;
        let detail = reply.stderr.lines().next_back().unwrap_or_default();
        match reply.fields.get("install").map(String::as_str) {
            Some("ok") => {}
            Some("tmp") => return Err(anyhow!(
                "Couldn't create a temporary directory on '{host}' to download OpenResearch. \
                 Check that its temporary directory is writable and has free space, then try again."
            )),
            Some("download") => return Err(anyhow!(
                "'{host}' couldn't download {url}: {detail}. Check that '{host}' can reach github.com, then try again."
            )),
            Some("empty") => return Err(anyhow!(
                "'{host}' downloaded an empty installer from {url}. Try again."
            )),
            Some(s) if s.starts_with("failed ") => return Err(anyhow!(
                "The OpenResearch installer failed on '{host}' (exit {}): {detail}. Try again.",
                &s[7..]
            )),
            _ => return Err(anyhow!(
                "The install on '{host}' stopped without reporting a result. Try again."
            )),
        }
    } else {
        let tag = match laptop.canary_tag() {
            Some(tag) => tag.to_owned(),
            None => laptop
                .latest_canary_tag(Duration::from_secs(15))
                .await
                .with_context(|| {
                    format!("Could not find the latest canary build to install on '{host}'")
                })?,
        };
        install_canary_orx(laptop, ssh, &paths.binary, &tag, installed).await?;
    }
    match probe_remote_orx_path(ssh, &paths.binary).await? {
        RemoteOrxProbe::Trusted(orx) => Ok(orx),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(&host, &rejection)),
        RemoteOrxProbe::Missing => Err(anyhow!(
            "The installer finished, but no working `orx` binary was found on '{host}'."
        )),
    }
}

const CANARY_REFERENCE_TARGET: &str = "x86_64-unknown-linux-musl";

fn canary_cli_target(uname: &str) -> Option<&'static str> {
    match uname.split_whitespace().collect::<Vec<_>>()[..] {
        ["Linux", "x86_64"] => Some("x86_64-unknown-linux-musl"),
        ["Linux", "aarch64" | "arm64"] => Some("aarch64-unknown-linux-musl"),
        ["Darwin", "x86_64"] => Some("x86_64-apple-darwin"),
        ["Darwin", "arm64"] => Some("aarch64-apple-darwin"),
        _ => None,
    }
}

async fn install_canary_orx(
    laptop: &dyn Laptop,
    ssh: &mut Session,
    binary: &str,
    tag: &str,
    installed: Option<&str>,
) -> Result<()> {
    let host = ssh.host.clone();
    if installed == Some(tag) {
        return Ok(());
    }

    let output = ssh
        .run(Record::Uname, r#"field uname "$(uname -sm)""#)
        .await
        .map_err(|error| anyhow!("Can't check the platform of '{host}': {error}"))?;
    let uname = output
        .fields
        .get("uname")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            anyhow!("Can't check the platform of '{host}': `uname -sm` printed nothing.")
        })?;
    let triple = canary_cli_target(uname).ok_or_else(|| {
        anyhow!(
            "OpenResearch has no build for '{host}', which runs {uname}. It runs on 64-bit Linux and macOS, on x86_64 or ARM."
        )
    })?;

    let url = laptop.canary_cli_url(tag, triple);
    let (tag, url, sha256) = match laptop.published_sha256(&url).await? {
        Some(sha256) => (tag.to_string(), url, sha256),
        None => {
            let reference = laptop.canary_cli_url(tag, CANARY_REFERENCE_TARGET);
            let published =
                reference != url && laptop.published_sha256(&reference).await?.is_some();
            if published {
                return Err(canary_cli_missing(&host, tag, triple, true));
            }
            let latest = laptop
                .latest_canary_tag(Duration::from_secs(15))
                .await
                .with_context(|| {
                    format!("Could not find the latest canary build to install on '{host}'")
                })?;
            if installed == Some(latest.as_str()) {
                return Ok(());
            }
            let latest_url = laptop.canary_cli_url(&latest, triple);
            match laptop.published_sha256(&latest_url).await? {
                Some(sha256) if latest != tag => (latest, latest_url, sha256),
                _ => return Err(canary_cli_missing(&host, tag, triple, false)),
            }
        }
    };

    let command = ssh.login(&canary_cli_installer(&url, &sha256, binary)?);
    let output = ssh
        .run(Record::Canary, &command)
        .await
        .map_err(|error| anyhow!("Could not install OpenResearch on '{host}': {error}"))?;
    canary_install_result(laptop, &host, &tag, &url, &sha256, binary, &output)
}

fn canary_cli_missing(
    host: &str,
    tag: &str,
    triple: &str,
    build_published: bool,
) -> system::error::Error {
    if build_published {
        anyhow!(
            "This computer runs OpenResearch {tag}, which has no {triple} build for '{host}'. Switch OpenResearch on this computer to stable releases, then reconnect."
        )
    } else {
        anyhow!(
            "This computer runs OpenResearch {tag}, which is no longer available to install on '{host}'. Update OpenResearch on this computer, then reconnect."
        )
    }
}

fn canary_cli_installer(url: &str, sha256: &str, binary: &str) -> Result<String> {
    let dir = posix_path_parent(binary)
        .ok_or_else(|| anyhow!("OpenResearch binary has no install directory"))?;
    let url = system::process::sh_quote(url);
    let sha256 = system::process::sh_quote(sha256);
    let binary = system::process::sh_quote(binary);
    let staged = system::process::sh_quote(&posix_join(&dir, ".orx-install"));
    let dir = system::process::sh_quote(&dir);
    Ok(format!(
        "report() {{ field canary \"$*\"; exit 0; }}; \
         tmp=$(mktemp -d 2>/dev/null) || report tmp; \
         trap 'rm -rf \"$tmp\"' EXIT; \
         curl --proto '=https' --tlsv1.2 -fLsS -o \"$tmp/orx.tar.gz\" {url} 2>\"$tmp/err\" \
         || report download \"$(tail -n 1 \"$tmp/err\")\"; \
         sum=$(sha256sum \"$tmp/orx.tar.gz\" 2>/dev/null || shasum -a 256 \"$tmp/orx.tar.gz\" 2>/dev/null) \
         || report no-sha256; \
         [ \"${{sum%% *}}\" = {sha256} ] || report checksum \"${{sum%% *}}\"; \
         tar -xzf \"$tmp/orx.tar.gz\" -C \"$tmp\" orx 2>\"$tmp/err\" \
         || report unpack \"$(tail -n 1 \"$tmp/err\")\"; \
         staged=; \
         {{ mkdir -p {dir} && staged=$(mktemp {staged}.XXXXXX) && cat \"$tmp/orx\" > \"$staged\" && chmod 755 \"$staged\"; }} 2>\"$tmp/err\" \
         || {{ [ -z \"$staged\" ] || rm -f \"$staged\"; report write \"$(tail -n 1 \"$tmp/err\")\"; }}; \
         protocol=$(\"$staged\" --no-telemetry version --dashboard-protocol 2>/dev/null); \
         [ \"$protocol\" = 'ORX_DASHBOARD_PROTOCOL={DASHBOARD_PROTOCOL}' ] || {{ rm -f \"$staged\"; report protocol; }}; \
         mv -f \"$staged\" {binary} 2>\"$tmp/err\" \
         || {{ rm -f \"$staged\"; report write \"$(tail -n 1 \"$tmp/err\")\"; }}; \
         report ok"
    ))
}

fn canary_install_result(
    laptop: &dyn Laptop,
    host: &str,
    tag: &str,
    url: &str,
    sha256: &str,
    binary: &str,
    output: &Reply,
) -> Result<()> {
    let report = output
        .fields
        .get("canary")
        .map(String::as_str)
        .ok_or_else(|| {
            anyhow!("The install on '{host}' stopped without reporting a result. Try again.")
        })?;
    let (outcome, detail) = report.split_once(' ').unwrap_or((report, ""));
    match outcome {
        "ok" => Ok(()),
        "tmp" => Err(anyhow!(
            "Couldn't create a temporary directory on '{host}' to download OpenResearch. Check that its temporary directory is writable and has free space, then try again."
        )),
        "download" => Err(anyhow!(
            "'{host}' couldn't download {url}: {detail}. Check that '{host}' can reach github.com, then try again."
        )),
        "no-sha256" => Err(anyhow!(
            "'{host}' has neither `sha256sum` nor `shasum`, so OpenResearch can't verify the download. Install coreutils on '{host}', then try again."
        )),
        "checksum" => Err(anyhow!(
            "The download of {url} on '{host}' doesn't match its published checksum (expected {sha256}, got {detail}). Try again."
        )),
        "unpack" => Err(anyhow!(
            "Couldn't unpack {url} on '{host}': {detail}. Try again."
        )),
        "write" => Err(anyhow!(
            "Couldn't install `orx` at {binary} on '{host}': {detail}. Choose a binary path you can write to, then try again."
        )),
        "protocol" => Err(anyhow!(
            "OpenResearch {tag} doesn't work with this computer's {}, so it wasn't installed on '{host}'. Update OpenResearch on this computer, then reconnect.",
            laptop.build_id()
        )),
        _ => Err(anyhow!(
            "The install on '{host}' reported an unknown result: {report}. Try again."
        )),
    }
}

fn parse_remote_target(host: &str) -> SshTarget {
    match split_host_port(host) {
        Some((dest, port)) => {
            let policy = if host_is_ip_literal(&dest) {
                HostKeyPolicy::AcceptNew
            } else {
                HostKeyPolicy::UserConfig
            };
            SshTarget::host_port(dest, port, policy)
        }
        None => SshTarget::alias(host),
    }
}

fn split_host_port(host: &str) -> Option<(String, u16)> {
    let (head, tail) = host.rsplit_once(':')?;
    if tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = tail.parse::<u16>().ok().filter(|&p| p != 0)?;
    let host_only = strip_user(head);
    let bracketed_v6 = host_only.starts_with('[') && host_only.ends_with(']');
    if host_only.contains(':') && !bracketed_v6 {
        return None;
    }
    Some((head.to_string(), port))
}

fn strip_user(dest: &str) -> &str {
    dest.rsplit_once('@').map_or(dest, |(_, h)| h)
}

fn host_is_ip_literal(dest: &str) -> bool {
    use std::net::IpAddr;
    let host = strip_user(dest);
    let host = match (host.strip_prefix('['), host.strip_suffix(']')) {
        (Some(_), Some(_)) => &host[1..host.len() - 1],
        _ => host,
    };
    host.parse::<IpAddr>().is_ok()
}

const REMOTE_ORX_PATH: &str = "${CARGO_HOME:-$HOME/.cargo}/bin:$HOME/.local/bin";

fn remote_host_cmd(path: &str, paths: &RemoteInstallPaths, operation: &str) -> Result<String> {
    let (data, cache) = validated_storage_roots(paths)?;
    let invoke = remote_orx_exec(path);
    Ok(format!(
        "export ORX_DATA_DIR={} ORX_CACHE_DIR={}; exec {invoke} remote-host {operation}",
        system::process::sh_quote(&data),
        system::process::sh_quote(&cache),
    ))
}

async fn remote_host_status(
    ssh: &mut Session,
    path: &str,
    paths: &RemoteInstallPaths,
) -> Result<Option<HostDescriptor>> {
    Ok(remote_host_control_status(ssh, path, paths)
        .await?
        .map(|(descriptor, _)| descriptor))
}

fn invalid_status(host: &str) -> system::error::Error {
    anyhow!("Couldn't read OpenResearch's status on '{host}'. Reconnect to try again.")
}

fn valid_descriptor(descriptor: &HostDescriptor) -> bool {
    !descriptor.instance_id.is_empty()
        && !descriptor
            .instance_id
            .bytes()
            .chain(descriptor.hostname.bytes())
            .any(|b| b.is_ascii_control())
}

async fn remote_host_control_status(
    ssh: &mut Session,
    path: &str,
    paths: &RemoteInstallPaths,
) -> Result<Option<(HostDescriptor, crate::host::StopPreview)>> {
    let output = ssh
        .run(Record::Status, &remote_host_cmd(path, paths, "status")?)
        .await?;
    if output.status != 0 && !output.stdout.contains(HOST_MARKER) {
        return Ok(None);
    }
    match parse_control_response(&output.stdout) {
        Some(ControlResponse::Status {
            descriptor,
            preview,
        }) if output.status == 0 && valid_descriptor(&descriptor) => {
            Ok(Some((descriptor, preview)))
        }
        Some(ControlResponse::Stopping { .. }) if output.status == 0 => Ok(None),
        _ => Err(invalid_status(&ssh.host)),
    }
}

async fn ensure_remote_host(
    ssh: &mut Session,
    path: &str,
    paths: &RemoteInstallPaths,
    expected_instance: Option<&str>,
) -> Result<HostDescriptor> {
    let operation = expected_instance.map_or_else(
        || "ensure".to_string(),
        |instance| format!("ensure --expected-instance {}", sh_quote(instance)),
    );
    let command = remote_host_cmd(path, paths, &operation)?;
    let mut retries = 2;
    let output = loop {
        let output = ssh.run(Record::Ensure, &command).await?;
        if output.status == 0 {
            break output;
        }
        if retries == 0 || !output.stderr.contains(HOST_NOT_RESPONDING) {
            return Err(anyhow!(
                ssh.failure(Some(output.status.into()), &output.stderr)
            ));
        }
        retries -= 1;
        tokio::time::sleep(system::clock::paced(Duration::from_secs(2))).await;
    };
    output
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix(HOST_MARKER))
        .and_then(|json| serde_json::from_str(json).ok())
        .filter(valid_descriptor)
        .ok_or_else(|| invalid_status(&ssh.host))
}

fn parse_control_response(output: &str) -> Option<ControlResponse> {
    output
        .lines()
        .find_map(|line| line.strip_prefix(HOST_MARKER))
        .and_then(|json| serde_json::from_str(json).ok())
}

fn remote_orx_cmd(cmd: &str) -> String {
    let body = format!(r#"set +evx; export PATH="{REMOTE_ORX_PATH}:$PATH"; {cmd}"#);
    // `sh -c '<body>'`: the login shell sees three plain words and execs /bin/sh,
    // which parses the POSIX body. sh_quote wraps the body so its own quotes,
    // `$…`, and `;` reach `sh` intact rather than being eaten by the login shell.
    format!("sh -c {}", system::process::sh_quote(&body))
}

fn forward_spec(local_port: u16, remote_port: u16) -> String {
    format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}")
}

fn ssh_spawn_error(error: std::io::Error, purpose: &str) -> system::error::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        anyhow!("`ssh` not found on PATH — {purpose} needs the OpenSSH client.")
    } else {
        anyhow!("Could not run ssh: {error}")
    }
}
