mod connect;
mod discover;
mod host_control;
mod install;
mod proxy;
mod routes;
mod session;
mod update;
mod version;

use std::collections::HashMap;
use std::io::SeekFrom;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use axum::Router;
use futures::stream::try_unfold;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs::File;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio::sync::{watch, Mutex, RwLock, Semaphore};
use tokio::task::JoinHandle;
use tower::ServiceExt as _;

use crate::host::RestartReq;
use connect::{disconnect_session, prepare_remote_session, reconnect_session};
use discover::{repair_command_for, RemoteInstallPaths};
use proxy::{sanitized_request_headers, LATE_FILES_AT_ONCE, PICTURES_AT_ONCE, UPLOAD_PIECE};
use routes::workspace_router;
use session::Refused;
use ssh::{BoxFuture, HostKeyPolicy, SshTarget};
use system::error::{anyhow, Context, Result};
use update::update_saved_remote;
use version::RemoteNewer;

pub use routes::{gateway_error, RuntimeInfo, StopHostPreview};
pub use version::{laptop_outdated, set_keeps_matched, updates_itself};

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

fn save_session(
    session: &RemoteSession,
    info: &RemoteSessionInfo,
    refused: Option<String>,
) -> Result<()> {
    let instance = session.expected_instance.read().unwrap().clone();
    let Some(instance) = instance else {
        return Ok(());
    };
    let dir = system::paths::remote_sessions_dir();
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
            install_paths: None,
            ui_preferences: preferences,
            can_start_new_host: false,
            can_update: false,
            connections: 0,
        };
        let refused = saved.as_ref().and_then(|saved| saved.refused.clone());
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
        let dir = system::paths::remote_sessions_dir();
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
        let saved =
            match tokio::task::spawn_blocking(|| ssh::hosts::read(ssh::hosts::List::Remotes)).await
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
        ssh::forget_route(&parse_remote_target(host));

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
