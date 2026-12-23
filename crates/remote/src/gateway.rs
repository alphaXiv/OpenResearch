use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, RequestExt as _, Router};
use futures::TryStreamExt as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::sync::{watch, Mutex, RwLock};
use tower::ServiceExt as _;

use crate::host::{
    ControlResponse, HostDescriptor, ATTACHED_MARKER, HOST_MARKER, HOST_NOT_RESPONDING,
};
use crate::ssh::{HostKeyPolicy, SshTarget};
use crate::BoxFuture;
use system::error::{anyhow, Context, Result};

const HEALTH_TIMEOUT: Duration = Duration::from_secs(60);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const PREPARE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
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

pub fn keeps_matched(host: &str) -> bool {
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
    #[schemars(schema_with = "system::schema::nullable::<RemoteInstallPathsInfo>")]
    pub install_paths: Option<RemoteInstallPathsInfo>,
    pub ui_preferences: RemoteUiPreferences,
    pub can_start_new_host: bool,
    pub can_update: bool,
}

impl RemoteSessionInfo {
    fn set_build(&mut self, version: &str, build_id: Option<&str>) {
        self.version = Some(version.into());
        self.build_id = build_id.map(Into::into);
    }
}

#[derive(Clone)]
struct UpstreamRoute {
    port: u16,
    token: String,
}

struct ConnectionControl {
    cancel: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

pub struct RemoteSession {
    laptop: Arc<dyn Laptop>,
    pub target: SshTarget,
    client: reqwest::Client,
    pub info: RwLock<RemoteSessionInfo>,
    route: RwLock<Option<UpstreamRoute>>,
    operation: Mutex<()>,
    connection: Mutex<Option<ConnectionControl>>,
    gateway_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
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

    pub(crate) async fn events_request(&self) -> Result<reqwest::RequestBuilder> {
        let route = self.route.read().await.clone();
        let route = route.ok_or_else(|| anyhow!("it is not connected"))?;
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
        Ok(self
            .client
            .get(format!("{origin}/api/events"))
            .headers(headers))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedRemoteSession {
    id: String,
    host: String,
    instance: String,
    preferences: RemoteUiPreferences,
}

fn saved_sessions_dir() -> std::path::PathBuf {
    system::paths::data_dir().join("remote-sessions")
}

async fn save_session(session: &RemoteSession) -> Result<()> {
    let info = session.info.read().await;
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
                    matches!(info.status, RemoteSessionStatus::Disconnected)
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
        let info = RemoteSessionInfo {
            id: id.clone(),
            host: host.clone(),
            user: None,
            status: RemoteSessionStatus::Connecting,
            version: None,
            build_id: None,
            gateway_url: format!("http://127.0.0.1:{port}"),
            error: None,
            repair_command: None,
            install_paths: None,
            ui_preferences: preferences,
            can_start_new_host: false,
            can_update: false,
        };
        let client = system::net::loopback_client()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .http1_only()
            .build()?;
        let session = Arc::new(RemoteSession {
            laptop: self.laptop.clone(),
            target: parse_remote_target(&host),
            client,
            info: RwLock::new(info.clone()),
            route: RwLock::new(None),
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
        let preparing = session.clone();
        let generation = advance_generation(&session, false);
        tokio::spawn(async move {
            prepare_remote_session(preparing, generation).await;
        });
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

    pub async fn update(&self, id: &str) -> Result<RemoteSessionInfo> {
        let session = self.session(id).await?;
        set_keeps_matched(&session.info.read().await.host, true)?;
        update_session(session).await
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
                if let Err(error) = update_saved_remote(&*laptop, &host).await {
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
            let Some(id) = registry.by_host.remove(host) else {
                return Ok(());
            };
            registry.by_id.remove(&id)
        };
        match session {
            Some(session) => close_session(&session).await,
            None => Ok(()),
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
    let mut info = session.info.write().await;
    info.status = status;
    info.error = error;
    info.repair_command = None;
}

async fn set_session_state_if_current(
    session: &RemoteSession,
    generation: u64,
    status: RemoteSessionStatus,
    error: Option<String>,
) -> bool {
    update_session_if_current(session, generation, |info| {
        info.status = status;
        info.error = error;
        info.repair_command = None;
    })
    .await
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

fn prepare_remote_session(
    session: Arc<RemoteSession>,
    generation: u64,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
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
                Some("Timed out preparing the remote OpenResearch host.".into()),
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
    *session.route.write().await = None;

    let host = session.info.read().await.host.clone();
    let paths = match remote_install_paths(&session.target, &host).await {
        Ok(paths) => paths,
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
    if !update_session_if_current(&session, generation, |info| {
        info.user = Some(paths.user.clone());
    })
    .await
    {
        return;
    }
    let remote_orx_result = find_remote_orx(&session.target, &host).await;
    if session.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    let remote_orx = match remote_orx_result {
        Ok(Some(orx)) => orx,
        Ok(None) => {
            update_session_if_current(&session, generation, |info| {
                info.status = RemoteSessionStatus::NeedsInstall;
                info.error = None;
                info.install_paths = Some((&paths).into());
            })
            .await;
            return;
        }
        Err(error) => {
            let repair_command = repair_command_for(&error);
            update_session_if_current(&session, generation, |info| {
                info.status = RemoteSessionStatus::Disconnected;
                info.error = Some(error.to_string());
                info.repair_command = repair_command;
            })
            .await;
            return;
        }
    };
    let expected_instance = session.expected_instance.read().unwrap().clone();
    let running = remote_host_status(&session.target, &remote_orx.path, &paths).await;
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
    let installed_newer = compare_build(
        &*session.laptop,
        &remote_orx.version,
        remote_orx.build_id.as_deref(),
    ) == Build::Newer;
    if !compatible(build, attach.protocol) {
        let newer = installed_newer || build == Build::Newer;
        let newest = if installed_newer {
            &remote_orx
        } else {
            &attach
        };
        let keep_matched = !newer && keeps_matched(&host);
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
                if let Err(error) = install_and_connect(session, None).await {
                    eprintln!("orx up: could not update OpenResearch on {host}: {error:#}");
                }
            });
        }
        return;
    }
    let can_update =
        build == Build::Older && !installed_newer && !is_desktop_app_path(&remote_orx.path);
    let descriptor = match running {
        Some(descriptor) => descriptor,
        None => match ensure_remote_host(
            &session.target,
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
        false,
    )
    .await;
    if can_update && keeps_matched(&host) {
        drop(operation);
        tokio::spawn(async move {
            if let Err(error) = update_connected(session).await {
                eprintln!("orx up: could not update OpenResearch on {host}; it updates when you next connect: {error:#}");
            }
        });
    }
}

async fn update_connected(session: Arc<RemoteSession>) -> Result<()> {
    let _operation = session.operation.lock().await;
    let (host, generation) = {
        let mut info = session.info.write().await;
        if !info.can_update {
            return Ok(());
        }
        info.can_update = false;
        (info.host.clone(), session.generation.load(Ordering::SeqCst))
    };
    let updated = update_saved_remote(&*session.laptop, &host).await;
    match updated {
        Ok(true) => recheck_session(session.clone(), generation).await,
        Ok(false) => {}
        Err(_) => {
            update_session_if_current(&session, generation, |info| info.can_update = true).await;
        }
    }
    updated.map(|_| ())
}

async fn update_session(session: Arc<RemoteSession>) -> Result<RemoteSessionInfo> {
    if session.info.read().await.can_update {
        update_connected(session.clone()).await?;
        return Ok(session.info.read().await.clone());
    }
    install_and_connect(session, None).await
}

async fn install_matching_build(
    laptop: &dyn Laptop,
    target: &SshTarget,
    host: &str,
    paths: &RemoteInstallPaths,
    expected_instance: Option<&str>,
) -> Result<RemoteOrx> {
    if dev_remote_registry().is_some() {
        return Err(anyhow!(
            "Update OpenResearch on '{host}' with node dev.ts remote {host}."
        ));
    }
    let installed = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let installed = match probe_remote_orx_path(target, host, &paths.binary).await? {
            RemoteOrxProbe::Trusted(orx) => Some(orx),
            RemoteOrxProbe::Rejected(rejection) => {
                return Err(remote_orx_rejection_error(host, &rejection));
            }
            RemoteOrxProbe::Missing => None,
        };
        let running = match &installed {
            Some(orx) => remote_host_status(target, &orx.path, paths)
                .await?
                .map(|running| RemoteOrx {
                    path: orx.path.clone(),
                    version: running.version,
                    build_id: running.build_id,
                    protocol: Some(running.dashboard_protocol),
                }),
            None => None,
        };
        if let Some(newer) = installed.iter().chain(&running).find(|orx| {
            compare_build(laptop, &orx.version, orx.build_id.as_deref()) == Build::Newer
        }) {
            return Err(system::error::Error::new(RemoteNewer(laptop_outdated(
                laptop,
                host,
                newer.build_id.as_deref(),
                &newer.version,
            ))));
        }
        save_remote_install_paths(target, host, paths).await?;
        Ok(installed)
    })
    .await
    .map_err(|_| anyhow!("Timed out preparing OpenResearch on '{host}'."))??;
    let installed_compatible = installed.as_ref().is_some_and(|orx| {
        compatible(
            compare_build(laptop, &orx.version, orx.build_id.as_deref()),
            orx.protocol,
        )
    });
    let use_canary_channel =
        installed.is_some() && !installed_compatible && laptop.canary_tag().is_some();
    let remote_orx = tokio::time::timeout(INSTALL_TIMEOUT, async {
        let (mut remote_orx, staged) = match installed {
            Some(orx)
                if compare_build(laptop, &orx.version, orx.build_id.as_deref()) == Build::Same
                    || (is_desktop_app_path(&orx.path) && installed_compatible) =>
            {
                (orx, false)
            }
            Some(orx) if is_desktop_app_path(&orx.path) => {
                update_desktop_remote_orx(target, host, paths, &orx.path, use_canary_channel)
                    .await?
            }
            None if is_desktop_app_path(&paths.binary) => {
                return Err(anyhow!(
                    "No OpenResearch desktop app was found at {} on '{host}'.",
                    paths.binary
                ));
            }
            _ => (
                install_remote_orx(laptop, target, host, paths).await?,
                false,
            ),
        };
        if staged {
            let before_restart = remote_orx.clone();
            let Some(live) = remote_host_status(target, &remote_orx.path, paths).await? else {
                return Err(anyhow!(
                    "An update for the OpenResearch desktop app on '{host}' was staged and is \
                     waiting for OpenResearch on '{host}' to restart. Restart OpenResearch on \
                     '{host}', then reconnect."
                ));
            };
            if expected_instance.is_some_and(|expected| expected != live.instance_id) {
                return Err(anyhow!(
                    "A different OpenResearch host is running on {}. Start a new connection \
                     explicitly.",
                    live.hostname
                ));
            }
            if !live.applies_staged_updates {
                return Err(anyhow!(
                    "An update for the OpenResearch desktop app on '{host}' was staged, but the \
                     older running host cannot install it on restart. Restart OpenResearch on \
                     '{host}', then reconnect."
                ));
            }
            restart_host_for_protocol(
                target,
                &remote_orx,
                paths,
                &live.instance_id,
                Some(DASHBOARD_PROTOCOL),
                use_canary_channel.then_some("canary"),
            )
            .await?;
            let _ = ensure_remote_host(target, &remote_orx.path, paths, Some(&live.instance_id))
                .await?;
            match probe_remote_orx_path(target, host, &remote_orx.path).await? {
                RemoteOrxProbe::Trusted(updated) => {
                    if updated.version == before_restart.version
                        && updated.build_id == before_restart.build_id
                    {
                        return Err(anyhow!(
                            "An update for the OpenResearch desktop app on '{host}' was staged, \
                             but the older running host did not install it on restart. Restart \
                             OpenResearch on '{host}', then reconnect."
                        ));
                    }
                    remote_orx = updated;
                }
                RemoteOrxProbe::Rejected(rejection) => {
                    return Err(remote_orx_rejection_error(host, &rejection));
                }
                RemoteOrxProbe::Missing => {
                    return Err(anyhow!(
                        "After restarting to install the desktop app update, no working \
                         OpenResearch binary was found at {} on '{host}'.",
                        remote_orx.path
                    ));
                }
            }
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
    .map_err(|_| anyhow!("Timed out updating OpenResearch on '{host}'."))
    .and_then(|result| result)?;
    Ok(remote_orx)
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
    target: &SshTarget,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
) -> Result<Option<HostDescriptor>> {
    Ok(remote_host_status(target, &remote_orx.path, paths)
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

async fn restart_host(
    target: &SshTarget,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    instance: &str,
) -> Result<()> {
    restart_host_for_protocol(target, remote_orx, paths, instance, None, None).await
}

async fn restart_host_for_protocol(
    target: &SshTarget,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    instance: &str,
    required_protocol: Option<u32>,
    channel: Option<&str>,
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
    crate::ssh::direct_run(
        target,
        &remote_host_cmd(&remote_orx.path, paths, &operation)?,
        None,
    )
    .await?;
    Ok(())
}

async fn update_saved_remote(laptop: &dyn Laptop, host: &str) -> Result<bool> {
    let target = parse_remote_target(host);
    let Some((before, paths)) = tokio::time::timeout(PREPARE_TIMEOUT, async {
        let Some(before) = find_remote_orx(&target, host).await? else {
            return Ok(None);
        };
        let mut paths = remote_install_paths(&target, host).await?;
        paths.binary = before.path.clone();
        let running = remote_host_status(&target, &before.path, &paths).await?;
        let newer = |version: &str, build_id: Option<&str>| {
            compare_build(laptop, version, build_id) == Build::Newer
        };
        if newer(&before.version, before.build_id.as_deref())
            || running
                .as_ref()
                .is_some_and(|running| newer(&running.version, running.build_id.as_deref()))
        {
            return Ok(None);
        }
        Ok::<_, system::error::Error>(Some((before, paths)))
    })
    .await
    .map_err(|_| anyhow!("Timed out checking OpenResearch on '{host}'."))??
    else {
        return Ok(false);
    };
    let after = install_matching_build(laptop, &target, host, &paths, None).await?;
    let mut changed = after.version != before.version || after.build_id != before.build_id;
    let restarted = tokio::time::timeout(PREPARE_TIMEOUT, async {
        if let Some(running) = outdated_host(laptop, &target, &after, &paths).await? {
            restart_host(&target, &after, &paths, &running.instance_id).await?;
            return Ok::<_, system::error::Error>(true);
        }
        Ok(false)
    })
    .await
    .map_err(|_| anyhow!("Timed out restarting OpenResearch on '{host}'."))??;
    if restarted {
        changed = true;
    }
    Ok(changed)
}

async fn install_and_connect(
    session: Arc<RemoteSession>,
    requested: Option<RemoteInstallPathsInfo>,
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
        let current = tokio::time::timeout(
            PREPARE_TIMEOUT,
            remote_install_paths(&session.target, &host),
        )
        .await
        .map_err(|_| anyhow!("Timed out reading OpenResearch paths on '{host}'."))??;
        let paths = install_paths_for_request(current, requested, update_binary);
        let remote_orx = install_matching_build(
            &*session.laptop,
            &session.target,
            &host,
            &paths,
            expected.as_deref(),
        )
        .await?;
        Ok::<_, system::error::Error>((paths, remote_orx))
    }
    .await;
    let (paths, remote_orx) = match result {
        Ok(result) => result,
        Err(error) => {
            let repair_command = repair_command_for(&error);
            let newer = error.downcast_ref::<RemoteNewer>().is_some();
            update_session_if_current(&session, generation, |info| {
                info.status = if newer {
                    RemoteSessionStatus::NeedsLocalUpdate
                } else {
                    RemoteSessionStatus::Disconnected
                };
                info.install_paths = None;
                info.error = Some(error.to_string());
                info.repair_command = repair_command;
            })
            .await;
            return Err(error);
        }
    };
    if !update_session_if_current(&session, generation, |info| {
        info.set_build(&remote_orx.version, remote_orx.build_id.as_deref());
        info.install_paths = None;
    })
    .await
    {
        return Ok(session.info.read().await.clone());
    }
    let result = tokio::time::timeout(PREPARE_TIMEOUT, async {
        if let Some(running) =
            outdated_host(&*session.laptop, &session.target, &remote_orx, &paths).await?
        {
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Restarting,
                None,
            )
            .await;
            let instance = expected.as_deref().unwrap_or(&running.instance_id);
            restart_host(&session.target, &remote_orx, &paths, instance).await?;
        }
        ensure_remote_host(
            &session.target,
            &remote_orx.path,
            &paths,
            expected.as_deref(),
        )
        .await
    })
    .await
    .map_err(|_| anyhow!("Timed out starting OpenResearch on '{host}'."))
    .and_then(|result| result);
    let descriptor = match result {
        Ok(descriptor) => descriptor,
        Err(error) => {
            let error_text = error.to_string();
            update_session_if_current(&session, generation, |info| {
                info.status = RemoteSessionStatus::Disconnected;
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
    reconnecting: bool,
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
    if !set_session_state_if_current(
        &session,
        generation,
        if reconnecting {
            RemoteSessionStatus::Reconnecting
        } else {
            RemoteSessionStatus::Connecting
        },
        None,
    )
    .await
    {
        return;
    }
    let (cancel, cancelled) = watch::channel(false);
    if let Err(error) = save_session(&session).await {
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
    *session.route.write().await = None;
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
    let generation = {
        let mut info = session.info.write().await;
        if !matches!(
            info.status,
            RemoteSessionStatus::Disconnected
                | RemoteSessionStatus::NeedsInstall
                | RemoteSessionStatus::NeedsUpdate
                | RemoteSessionStatus::NeedsLocalUpdate
        ) {
            return info.clone();
        }
        info.status = RemoteSessionStatus::Connecting;
        info.error = None;
        advance_generation(&session, clear_expected_instance)
    };
    let reconnecting = session.clone();
    tokio::spawn(async move {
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
) {
    const BACKOFF: [u64; 5] = [1, 2, 5, 10, 20];
    let mut retry = 0_usize;
    loop {
        if *cancelled.borrow() || session.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        if retry > 0
            && !set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Reconnecting,
                None,
            )
            .await
        {
            return;
        }
        let end = connect_once(
            &session,
            &remote_orx,
            &paths,
            &descriptor,
            generation,
            cancelled.clone(),
            retry > 0,
        )
        .await;
        let error = match end {
            ConnectionEnd::Cancelled => return,
            ConnectionEnd::Recheck => {
                recheck_session(session, generation).await;
                return;
            }
            ConnectionEnd::Terminal(error) => {
                update_session_if_current(&session, generation, |info| {
                    info.status = RemoteSessionStatus::Disconnected;
                    info.can_start_new_host = can_start_new_host(&error, true);
                    info.error = Some(error);
                })
                .await;
                return;
            }
            ConnectionEnd::Retryable(error) => error,
            ConnectionEnd::Dropped(error) | ConnectionEnd::Stalled(error) => {
                retry = 0;
                error
            }
        };
        if !set_session_state_if_current(
            &session,
            generation,
            RemoteSessionStatus::Reconnecting,
            (!error.is_empty()).then_some(error),
        )
        .await
        {
            return;
        }
        let delay = BACKOFF[retry.min(BACKOFF.len() - 1)];
        retry += 1;
        let mut wait_cancel = cancelled.clone();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            changed = wait_cancel.changed() => {
                if changed.is_err() || *wait_cancel.borrow() { return; }
            }
        }
    }
}

async fn recheck_session(session: Arc<RemoteSession>, generation: u64) {
    *session.route.write().await = None;
    let next = {
        let mut info = session.info.write().await;
        if session.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        info.status = RemoteSessionStatus::Connecting;
        info.error = None;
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
    Terminal(String),
}

async fn connect_once(
    session: &RemoteSession,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    expected: &HostDescriptor,
    generation: u64,
    cancelled: watch::Receiver<bool>,
    retrying: bool,
) -> ConnectionEnd {
    let descriptor = match ensure_remote_host(
        &session.target,
        &remote_orx.path,
        paths,
        Some(&expected.instance_id),
    )
    .await
    {
        Ok(descriptor) => descriptor,
        Err(error) => {
            let error = error.to_string();
            return if retryable_ssh_transport_error(&error)
                || error.contains("host is stopping")
                || error.contains("host to restart")
            {
                ConnectionEnd::Retryable(error)
            } else {
                ConnectionEnd::Terminal(error)
            };
        }
    };
    if (&descriptor.version, &descriptor.build_id) != (&expected.version, &expected.build_id) {
        return ConnectionEnd::Recheck;
    }
    let local_port = match reserve_loopback_port() {
        Ok(port) => port,
        Err(error) => return ConnectionEnd::Terminal(error.to_string()),
    };
    let forward = forward_spec(local_port, descriptor.port);
    let remote_cmd = match remote_attach_cmd(&remote_orx.path, &descriptor.instance_id, paths) {
        Ok(command) => command,
        Err(error) => return ConnectionEnd::Terminal(error.to_string()),
    };
    let mut command = match ssh_forward_command(&session.target, &forward, &remote_cmd) {
        Ok(command) => command,
        Err(error) => return ConnectionEnd::Terminal(error.to_string()),
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let error = ssh_spawn_error(error, "remote access").to_string();
            return ConnectionEnd::Terminal(error);
        }
    };
    let end = attach(
        session,
        &mut child,
        local_port,
        &descriptor,
        generation,
        cancelled,
        retrying,
    )
    .await;
    *session.route.write().await = None;
    let _ = child.start_kill();
    let _ = child.wait().await;
    let stalled = matches!(end, ConnectionEnd::Stalled(_));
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
    session: &RemoteSession,
    child: &mut tokio::process::Child,
    local_port: u16,
    descriptor: &HostDescriptor,
    generation: u64,
    mut cancelled: watch::Receiver<bool>,
    retrying: bool,
) -> ConnectionEnd {
    let token = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let Some(mut stdin) = child.stdin.take() else {
        return ConnectionEnd::Terminal("Could not open the SSH session input.".into());
    };
    if tokio::io::AsyncWriteExt::write_all(&mut stdin, format!("{token}\n").as_bytes())
        .await
        .is_err()
        || tokio::io::AsyncWriteExt::flush(&mut stdin).await.is_err()
    {
        return ConnectionEnd::Terminal(
            "Could not authenticate the remote OpenResearch process.".into(),
        );
    }
    let Some(stdout) = child.stdout.take() else {
        return ConnectionEnd::Terminal("Could not read remote OpenResearch startup.".into());
    };
    let mut reader = tokio::io::BufReader::new(stdout);
    let ready = async {
        let mut bytes = 0_usize;
        loop {
            let mut line = String::new();
            let read = tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line).await?;
            if read == 0 {
                return Ok::<bool, std::io::Error>(false);
            }
            bytes += read;
            if bytes > 64 * 1024 {
                return Ok(false);
            }
            if line.trim() == ATTACHED_MARKER {
                return Ok(true);
            }
        }
    };
    let ready = tokio::select! {
        result = tokio::time::timeout(HEALTH_TIMEOUT, ready) => matches!(result, Ok(Ok(true))),
        changed = cancelled.changed() => {
            return if changed.is_ok() && *cancelled.borrow() { ConnectionEnd::Cancelled } else { ConnectionEnd::Terminal("Remote session cancelled.".into()) };
        }
    };
    if !ready {
        let error = "SSH closed before the remote dashboard became ready.".into();
        return if retrying {
            ConnectionEnd::Retryable(error)
        } else {
            ConnectionEnd::Terminal(error)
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
        let _ = tokio::io::copy(&mut reader, &mut sink).await;
    });
    *session.route.write().await = Some(UpstreamRoute {
        port: local_port,
        token: token.clone(),
    });
    if !set_session_state_if_current(session, generation, RemoteSessionStatus::Connected, None)
        .await
    {
        return ConnectionEnd::Cancelled;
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
                Ok(Ok(())) => continue,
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
            changed = cancelled.changed() => {
                return if changed.is_ok() && *cancelled.borrow() {
                    ConnectionEnd::Cancelled
                } else {
                    ConnectionEnd::Retryable("Remote session cancelled.".into())
                };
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

fn retryable_ssh_transport_error(error: &str) -> bool {
    if error.contains(HOST_NOT_RESPONDING) {
        return true;
    }
    error.contains("failed (exit 255)")
        && ![
            "Permission denied",
            "Host key verification failed",
            "REMOTE HOST IDENTIFICATION HAS CHANGED",
            "No matching host key",
            "no matching host key",
            "Too many authentication failures",
        ]
        .iter()
        .any(|terminal| error.contains(terminal))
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
        return Err(ConnectionEnd::Terminal(format!(
            "A different OpenResearch host is running on {host}. Start a new connection explicitly."
        )));
    }
    if version != expected.version {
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
    match install_and_connect(session, Some(paths)).await {
        Ok(info) => Json(serde_json::json!(info)).into_response(),
        Err(error) => gateway_error(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

async fn gateway_update(State(session): State<Arc<RemoteSession>>) -> Response {
    let host = session.info.read().await.host.clone();
    if let Err(error) = set_keeps_matched(&host, true) {
        return gateway_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    }
    match update_session(session).await {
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
    match remote_stop_context(&session).await {
        Ok((descriptor, preview, _, _)) => Json(serde_json::json!({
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
        let (_, _, remote_orx, paths) = remote_stop_context(&session).await?;
        let body = format!("{}\n", serde_json::to_string(&request)?);
        let output = crate::ssh::direct_run(
            &session.target,
            &remote_host_cmd(&remote_orx.path, &paths, "stop")?,
            Some(&body),
        )
        .await?;
        parse_control_response(&output)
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
    HostDescriptor,
    crate::host::StopPreview,
    RemoteOrx,
    RemoteInstallPaths,
)> {
    let host = session.info.read().await.host.clone();
    let paths = remote_install_paths(&session.target, &host).await?;
    let remote_orx = find_remote_orx(&session.target, &host)
        .await?
        .ok_or_else(|| anyhow!("OpenResearch is no longer installed on '{host}'."))?;
    let (descriptor, preview) =
        remote_host_control_status(&session.target, &remote_orx.path, &paths)
            .await?
            .ok_or_else(|| anyhow!("The persistent OpenResearch host is not running."))?;
    Ok((descriptor, preview, remote_orx, paths))
}

pub fn gateway_error(status: StatusCode, error: String) -> Response {
    (status, Json(serde_json::json!({ "error": error }))).into_response()
}

async fn gateway_fallback(State(session): State<Arc<RemoteSession>>, request: Request) -> Response {
    let path = request.uri().path();
    if path == "/api" || path.starts_with("/api/") {
        let unavailable = || {
            gateway_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "The remote OpenResearch connection is unavailable.".into(),
            )
        };
        let Some(route) = session.route.read().await.clone() else {
            return unavailable();
        };
        let response = proxy_request(
            &session.client,
            session.laptop.build_id(),
            request,
            &format!("http://127.0.0.1:{}", route.port),
            Some(&route.token),
        )
        .await;
        if response.status() == StatusCode::UNAUTHORIZED
            && (response.headers().contains_key(header::WWW_AUTHENTICATE)
                || session
                    .route
                    .read()
                    .await
                    .as_ref()
                    .is_none_or(|current| current.token != route.token))
        {
            return unavailable();
        }
        return response;
    }
    if let Some(origin) = &session.dev_origin {
        return proxy_request(
            &session.client,
            session.laptop.build_id(),
            request,
            origin,
            None,
        )
        .await;
    }
    session.laptop.spa(request.uri().clone()).await
}

async fn proxy_request(
    client: &reqwest::Client,
    build_id: &'static str,
    mut request: Request,
    origin: &str,
    bearer: Option<&str>,
) -> Response {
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
    let (parts, body) = if matches!(
        path.split('?').next(),
        Some("/api/projects/import" | "/api/chat/attachments")
    ) {
        request.into_parts()
    } else {
        request.with_limited_body().into_parts()
    };
    let mut headers = sanitized_request_headers(parts.headers, origin, bearer, build_id);
    if websocket {
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
    let mut upstream = client.request(method, &url).headers(headers);
    if !websocket {
        upstream = upstream.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let response = match upstream.send().await {
        Ok(response) => response,
        Err(error) => {
            return gateway_error(
                StatusCode::BAD_GATEWAY,
                format!("Remote request failed: {error}"),
            )
        }
    };
    if websocket {
        return proxy_websocket(
            response,
            downstream_upgrade.expect("upgrade present"),
            &browser_origin,
            origin,
        )
        .await;
    }
    proxy_http_response(response, &browser_origin, origin)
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
pub(crate) struct RemoteOrx {
    pub path: String,
    pub version: String,
    pub build_id: Option<String>,
    pub protocol: Option<u32>,
}

const REMOTE_PATH_MARKER: &str = "ORX_REMOTE_PATH=";
const REMOTE_VERSION_MARKER: &str = "ORX_REMOTE_VERSION=";
const REMOTE_BUILD_MARKER: &str = "ORX_REMOTE_BUILD=";
const REMOTE_PROTOCOL_MARKER: &str = "ORX_REMOTE_PROTOCOL=";
const REMOTE_UNAME_MARKER: &str = "ORX_REMOTE_UNAME=";
const CANARY_INSTALL_MARKER: &str = "ORX_CANARY_INSTALL=";
const REMOTE_REJECTED_MARKER: &str = "ORX_REMOTE_REJECTED=";
const REMOTE_REJECTED_OWNER_MARKER: &str = "ORX_REMOTE_REJECTED_OWNER=";
const REMOTE_REJECTED_WRITABLE_MARKER: &str = "ORX_REMOTE_REJECTED_WRITABLE=";
const REMOTE_INSTALL_PATH_MARKER: &str = "ORX_REMOTE_INSTALL_PATH=";
const REMOTE_DATABASE_PATH_MARKER: &str = "ORX_REMOTE_DATABASE_PATH=";
const REMOTE_CACHE_PATH_MARKER: &str = "ORX_REMOTE_CACHE_PATH=";
const REMOTE_SETTINGS_PATH_MARKER: &str = "ORX_REMOTE_SETTINGS_PATH=";
const REMOTE_USER_MARKER: &str = "ORX_REMOTE_USER=";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteInstallPaths {
    pub user: String,
    pub binary: String,
    pub database: String,
    pub cache: String,
    settings: String,
}

impl RemoteInstallPaths {
    pub fn with_requested(mut self, binary: String, database: String, cache: String) -> Self {
        self.binary = binary;
        self.database = database;
        self.cache = cache;
        self
    }
}

fn install_paths_for_request(
    mut current: RemoteInstallPaths,
    requested: Option<RemoteInstallPathsInfo>,
    update_binary: Option<String>,
) -> RemoteInstallPaths {
    match (update_binary, requested) {
        (Some(binary), _) => {
            current.binary = binary;
            current
        }
        (None, Some(requested)) => {
            current.with_requested(requested.binary, requested.database, requested.cache)
        }
        (None, None) => current,
    }
}

fn parse_remote_orx(output: &str) -> Option<RemoteOrx> {
    let path = output
        .lines()
        .find_map(|line| line.strip_prefix(REMOTE_PATH_MARKER))?
        .to_string();
    if !path.starts_with('/') {
        return None;
    }
    let version = output
        .lines()
        .find_map(|line| line.strip_prefix(REMOTE_VERSION_MARKER))?;
    let version = version.strip_prefix("orx ").unwrap_or(version).to_string();
    let build_id = marker_text(output, REMOTE_BUILD_MARKER);
    let protocol = marker_text(output, REMOTE_PROTOCOL_MARKER)
        .as_deref()
        .and_then(|line| line.strip_prefix("ORX_DASHBOARD_PROTOCOL="))
        .and_then(|protocol| protocol.parse().ok());
    (!version.is_empty()).then_some(RemoteOrx {
        path,
        version,
        build_id,
        protocol,
    })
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

fn parse_remote_orx_rejection(output: &str) -> Option<RemoteOrxRejection> {
    let path = marker_value(output, REMOTE_REJECTED_MARKER)?;
    let repairable = output
        .lines()
        .filter(|line| line.starts_with(REMOTE_REJECTED_MARKER))
        .count()
        == 1;
    // The probe's `find "$p" "$(dirname "$p")" -prune` can only report the
    // binary or its directory; any other writable marker is an injected line
    // and must not become a chmod target in the repair command.
    let parent = path
        .rsplit_once('/')
        .map(|(dir, _)| if dir.is_empty() { "/" } else { dir });
    Some(RemoteOrxRejection {
        writable: output
            .lines()
            .filter_map(|line| line.strip_prefix(REMOTE_REJECTED_WRITABLE_MARKER))
            .map(str::to_string)
            .filter(|entry| repairable && (entry == &path || Some(entry.as_str()) == parent))
            .collect(),
        path,
        not_owned: output
            .lines()
            .any(|line| line.starts_with(REMOTE_REJECTED_OWNER_MARKER)),
    })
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

fn marker_value(output: &str, marker: &str) -> Option<String> {
    output
        .lines()
        .find_map(|line| line.strip_prefix(marker))
        .filter(|path| path.starts_with('/'))
        .map(str::to_string)
}

fn marker_text(output: &str, marker: &str) -> Option<String> {
    output
        .lines()
        .find_map(|line| line.strip_prefix(marker))
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn parse_remote_install_paths(output: &str) -> Option<RemoteInstallPaths> {
    Some(RemoteInstallPaths {
        user: marker_text(output, REMOTE_USER_MARKER)?,
        binary: marker_value(output, REMOTE_INSTALL_PATH_MARKER)?,
        database: marker_value(output, REMOTE_DATABASE_PATH_MARKER)?,
        cache: marker_value(output, REMOTE_CACHE_PATH_MARKER)?,
        settings: marker_value(output, REMOTE_SETTINGS_PATH_MARKER)?,
    })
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

async fn read_remote_settings(
    target: &SshTarget,
    host: &str,
    path: &str,
) -> Result<serde_json::Value> {
    let quoted = system::process::sh_quote(path);
    let command = remote_orx_cmd(&format!(
        "if [ -f {quoted} ]; then cat {quoted}; else printf '{{}}'; fi"
    ));
    let raw = crate::ssh::direct_run(target, &command, None)
        .await
        .map_err(|error| anyhow!("Could not read OpenResearch settings on '{host}': {error}"))?;
    let settings: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|error| anyhow!("OpenResearch settings on '{host}' are invalid: {error}"))?;
    if !settings.is_object() {
        return Err(anyhow!("OpenResearch settings on '{host}' are invalid."));
    }
    Ok(settings)
}

pub(crate) async fn save_remote_install_paths(
    target: &SshTarget,
    host: &str,
    paths: &RemoteInstallPaths,
) -> Result<()> {
    let (data, cache) = validated_storage_roots(paths)?;
    let mut updates: Vec<(&str, Option<serde_json::Value>)> = vec![
        ("dataDir", Some(data.into())),
        ("cacheDir", Some(cache.into())),
    ];
    if !is_desktop_app_path(&paths.binary) {
        updates.push(("orxBinaryPath", Some(paths.binary.clone().into())));
    }
    mutate_remote_settings_fields(target, host, &paths.settings, &updates).await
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
                "Install this worktree's OpenResearch on '{host}' with node dev.ts remote {host}."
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
            "Invalid dev root for '{host}': {root}. Run node dev.ts remote {host} again."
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

pub(crate) async fn remote_install_paths(
    target: &SshTarget,
    host: &str,
) -> Result<RemoteInstallPaths> {
    if let Some(paths) = dev_remote_paths(host)? {
        return Ok(paths);
    }
    let probe = remote_login_orx_cmd(&format!(
        "abs_path() {{ case \"$1\" in /*) printf '%s' \"$1\" ;; *) printf '%s/%s' \"$HOME\" \"$1\" ;; esac; }}; \
         cargo_root=${{CARGO_HOME:-$HOME/.cargo}}; \
         data_root=${{ORX_DATA_DIR:-${{XDG_DATA_HOME:-$HOME/.local/share}}/openresearch}}; \
         cache_root=${{ORX_CACHE_DIR:-$HOME/.cache/openresearch}}; \
         settings_root=${{XDG_CONFIG_HOME:-$HOME/.config}}; \
         printf '{REMOTE_USER_MARKER}%s\n{REMOTE_INSTALL_PATH_MARKER}%s/bin/orx\n{REMOTE_DATABASE_PATH_MARKER}%s/store.db\n{REMOTE_CACHE_PATH_MARKER}%s/repos\n{REMOTE_SETTINGS_PATH_MARKER}%s/openresearch/settings.json\n' \
         \"$(id -un)\" \"$(abs_path \"$cargo_root\")\" \"$(abs_path \"$data_root\")\" \
         \"$(abs_path \"$cache_root\")\" \"$(abs_path \"$settings_root\")\"",
    ));
    let output = crate::ssh::direct_run(target, &probe, None)
        .await
        .map_err(|error| anyhow!("Can't resolve OpenResearch paths on '{host}': {error}"))?;
    let paths = parse_remote_install_paths(&output)
        .ok_or_else(|| anyhow!("Could not resolve OpenResearch paths on '{host}'."))?;
    let settings = read_remote_settings(target, host, &paths.settings).await?;
    Ok(apply_remote_settings(paths, &settings))
}

fn apply_remote_settings(
    mut paths: RemoteInstallPaths,
    settings: &serde_json::Value,
) -> RemoteInstallPaths {
    if let Some(binary) = settings
        .get("orxBinaryPath")
        .and_then(|value| value.as_str())
    {
        if is_posix_absolute(binary) {
            paths.binary = binary.to_string();
        }
    }
    if let Some(data) = settings.get("dataDir").and_then(|value| value.as_str()) {
        if is_posix_absolute(data) {
            paths.database = posix_join(data, store::STORE_FILE);
        }
    }
    if let Some(cache) = settings.get("cacheDir").and_then(|value| value.as_str()) {
        if is_posix_absolute(cache) {
            paths.cache = posix_join(cache, "repos");
        }
    }
    paths
}

pub(crate) async fn find_remote_orx(target: &SshTarget, host: &str) -> Result<Option<RemoteOrx>> {
    if let Some(paths) = dev_remote_paths(host)? {
        return match probe_remote_orx_path(target, host, &paths.binary).await? {
            RemoteOrxProbe::Trusted(orx) => Ok(Some(orx)),
            RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(host, &rejection)),
            RemoteOrxProbe::Missing => Err(anyhow!(
                "Could not find the dev build at {} on '{host}'. Run node dev.ts remote {host} again.",
                paths.binary
            )),
        };
    }
    let probe = remote_login_orx_cmd(&remote_orx_probe(
        "p=''; \
         apps=\"${ORX_APPS_DIR:-/Applications}\"; \
         if [ -x \"$apps/OpenResearch.app/Contents/MacOS/orx\" ]; then \
           p=\"$apps/OpenResearch.app/Contents/MacOS/orx\"; \
         elif [ -x \"$HOME/Applications/OpenResearch.app/Contents/MacOS/orx\" ]; then \
           p=\"$HOME/Applications/OpenResearch.app/Contents/MacOS/orx\"; \
         elif [ -f \"${XDG_DATA_HOME:-$HOME/.local/share}/applications/openresearch.desktop\" ]; then \
           te=$(awk -F= '$1==\"TryExec\"{sub(/^TryExec=/,\"\"); print; exit}' \"${XDG_DATA_HOME:-$HOME/.local/share}/applications/openresearch.desktop\" 2>/dev/null || true); \
           if [ -n \"$te\" ] && [ -x \"$te\" ]; then p=\"$te\"; fi; \
         fi; \
         if [ -z \"$p\" ]; then p=$(command -v orx 2>/dev/null || true); fi; \
         p=$(readlink -f \"$p\" 2>/dev/null || realpath \"$p\" 2>/dev/null || true);",
    ));
    let output = crate::ssh::direct_run(target, &probe, None)
        .await
        .map_err(|e| anyhow!("Can't reach '{host}' over SSH: {e}"))?;
    let discovery_rejection = match classify_probe_output(&output) {
        RemoteOrxProbe::Trusted(orx) => return Ok(Some(orx)),
        RemoteOrxProbe::Rejected(rejection) => Some(rejection),
        RemoteOrxProbe::Missing => None,
    };
    let paths = remote_install_paths(target, host).await?;
    match probe_remote_orx_path(target, host, &paths.binary).await? {
        RemoteOrxProbe::Trusted(orx) => Ok(Some(orx)),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(host, &rejection)),
        RemoteOrxProbe::Missing => match discovery_rejection {
            Some(rejection) => Err(remote_orx_rejection_error(host, &rejection)),
            None => Ok(None),
        },
    }
}

fn remote_orx_probe(resolve_candidate: &str) -> String {
    format!(
        "orx_probe_emit() {{ while IFS= read -r orx_line; do printf '%s%s\\n' \"$1\" \"$orx_line\"; done; }}; \
         {resolve_candidate} \
         if [ -n \"$p\" ] && [ -x \"$p\" ]; then \
         owner=$(find \"$p\" -prune \\( -user \"$(id -u)\" -o -user 0 \\) -print 2>/dev/null); \
         if [ \"$(id -gn 2>/dev/null)\" = \"$(id -un)\" ]; then \
         unsafe=$(find \"$p\" \"$(dirname \"$p\")\" -prune \\( -perm -002 -o \\( -perm -020 ! -group \"$(id -g)\" \\) \\) -print 2>/dev/null); \
         else \
         unsafe=$(find \"$p\" \"$(dirname \"$p\")\" -prune \\( -perm -020 -o -perm -002 \\) -print 2>/dev/null); \
         fi; \
         if [ -n \"$owner\" ] && [ -z \"$unsafe\" ]; then \
         case \"$p\" in \
           *.[Aa][Pp][Pp][Ii][Mm][Aa][Gg][Ee]) \
             v=$(\"$p\" server --version 2>/dev/null || true); \
             b=$(\"$p\" server --no-telemetry version --build-id 2>/dev/null || true); \
             d=$(\"$p\" server --no-telemetry version --dashboard-protocol 2>/dev/null || true); ;; \
           *) \
             v=$(\"$p\" --version 2>/dev/null || true); \
             b=$(\"$p\" --no-telemetry version --build-id 2>/dev/null || true); \
             d=$(\"$p\" --no-telemetry version --dashboard-protocol 2>/dev/null || true); ;; \
         esac; \
         printf '%s\\n' \"$p\" | orx_probe_emit '{REMOTE_PATH_MARKER}'; \
         printf '%s\\n' \"$v\" | orx_probe_emit '{REMOTE_VERSION_MARKER}'; \
         printf '%s\\n' \"$b\" | orx_probe_emit '{REMOTE_BUILD_MARKER}'; \
         printf '%s\\n' \"$d\" | orx_probe_emit '{REMOTE_PROTOCOL_MARKER}'; \
         else \
         printf '%s\\n' \"$p\" | orx_probe_emit '{REMOTE_REJECTED_MARKER}'; \
         if [ -z \"$owner\" ]; then printf '%s\\n' \"$p\" | orx_probe_emit '{REMOTE_REJECTED_OWNER_MARKER}'; fi; \
         if [ -n \"$unsafe\" ]; then \
         printf '%s\\n' \"$unsafe\" | orx_probe_emit '{REMOTE_REJECTED_WRITABLE_MARKER}'; \
         fi; fi; fi",
    )
}

/// Classify one probe result. Rejection markers take precedence over
/// PATH/VERSION markers: the probe never prints both for one candidate, so a
/// trusted-looking line next to a REJECTED marker was smuggled inside a value
/// the probe echoed back, not emitted by the checks.
fn classify_probe_output(output: &str) -> RemoteOrxProbe {
    if let Some(rejection) = parse_remote_orx_rejection(output) {
        RemoteOrxProbe::Rejected(rejection)
    } else if let Some(orx) = parse_remote_orx(output) {
        RemoteOrxProbe::Trusted(orx)
    } else {
        RemoteOrxProbe::Missing
    }
}

async fn probe_remote_orx_path(
    target: &SshTarget,
    host: &str,
    path: &str,
) -> Result<RemoteOrxProbe> {
    let path = system::process::sh_quote(path);
    let resolve = if dev_remote_registry().is_some() {
        "[ \"$resolved\" = \"$p\" ] || p=;"
    } else {
        "p=$resolved;"
    };
    let probe = remote_login_orx_cmd(&remote_orx_probe(&format!(
        "p={path}; resolved=$(readlink -f \"$p\" 2>/dev/null || realpath \"$p\" 2>/dev/null || true); {resolve}"
    )));
    let output = crate::ssh::direct_run(target, &probe, None)
        .await
        .map_err(|error| anyhow!("Can't check OpenResearch on '{host}': {error}"))?;
    Ok(classify_probe_output(&output))
}

const REMOTE_SETTINGS_NO_PYTHON_MARKER: &str = "ORX_REMOTE_NO_PYTHON=1";

async fn mutate_remote_settings_fields(
    target: &SshTarget,
    host: &str,
    settings_path: &str,
    updates: &[(&str, Option<serde_json::Value>)],
) -> Result<()> {
    let parent_dir = posix_path_parent(settings_path)
        .ok_or_else(|| anyhow!("Remote settings path has no parent directory"))?;
    let lock_path = posix_join(&parent_dir, "settings.lock");
    let mut ops = serde_json::Map::new();
    for (key, value) in updates {
        ops.insert(
            (*key).to_string(),
            match value {
                Some(value) => serde_json::json!({ "set": value }),
                None => serde_json::json!({ "delete": true }),
            },
        );
    }
    let ops_json = serde_json::to_string(&ops)?;
    let script = r#"
import fcntl, json, os, sys
settings_path, lock_path, ops_raw = sys.argv[1:4]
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
    for key, op in json.loads(ops_raw).items():
        if op.get("delete"):
            data.pop(key, None)
        else:
            data[key] = op["set"]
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
    let command = remote_orx_cmd(&format!(
        "if command -v python3 >/dev/null 2>&1; then \
           python3 -c {} {} {} {}; \
         else \
           printf '{REMOTE_SETTINGS_NO_PYTHON_MARKER}\\n'; \
         fi",
        system::process::sh_quote(script),
        system::process::sh_quote(settings_path),
        system::process::sh_quote(&lock_path),
        system::process::sh_quote(&ops_json),
    ));
    let output = crate::ssh::direct_run(target, &command, None)
        .await
        .map_err(|error| anyhow!("Could not save OpenResearch settings on '{host}': {error}"))?;
    if output
        .lines()
        .any(|line| line == REMOTE_SETTINGS_NO_PYTHON_MARKER)
    {
        let existing = read_remote_settings(target, host, settings_path).await?;
        let object = existing
            .as_object()
            .ok_or_else(|| anyhow!("OpenResearch settings on '{host}' are invalid."))?;
        let already_matches = updates
            .iter()
            .all(|(key, value)| object.get(*key) == value.as_ref());
        if already_matches {
            return Ok(());
        }
        if object.is_empty() {
            let mut fresh = serde_json::Map::new();
            for (key, value) in updates {
                if let Some(value) = value {
                    fresh.insert((*key).to_string(), value.clone());
                }
            }
            let body = format!(
                "{}\n",
                serde_json::to_string_pretty(&serde_json::Value::Object(fresh))?
            );
            let quoted_path = system::process::sh_quote(settings_path);
            let quoted_parent = system::process::sh_quote(&parent_dir);
            let quoted_lock = system::process::sh_quote(&lock_path);
            let create_cmd = remote_orx_cmd(&format!(
                "mkdir -p {quoted_parent} && umask 077 && \
                 create_fresh() {{ \
                   tmp={quoted_path}.tmp.$$ && trap 'rm -f \"$tmp\"' EXIT && \
                   cat > \"$tmp\" && chmod 600 \"$tmp\" && \
                   if ln \"$tmp\" {quoted_path} 2>/dev/null; then \
                     rm -f \"$tmp\" && trap - EXIT; \
                   else \
                     printf 'ORX_SETTINGS_EXISTS\\n'; \
                   fi; \
                 }}; \
                 if command -v flock >/dev/null 2>&1; then \
                   ( flock -x 9 && create_fresh ) 9>{quoted_lock}; \
                 else \
                   create_fresh; \
                 fi"
            ));
            let created = crate::ssh::direct_run(target, &create_cmd, Some(&body))
                .await
                .map_err(|error| {
                    anyhow!("Could not save OpenResearch settings on '{host}': {error}")
                })?;
            if !created.lines().any(|line| line == "ORX_SETTINGS_EXISTS") {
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
    target: &SshTarget,
    host: &str,
    paths: &RemoteInstallPaths,
    verified_binary: &str,
    use_canary: bool,
) -> Result<(RemoteOrx, bool)> {
    let (data, cache) = validated_storage_roots(paths)?;
    let invoke = remote_orx_exec(verified_binary);
    let channel_flag = if use_canary { " --channel canary" } else { "" };
    let command = remote_login_orx_cmd(&format!(
        "export ORX_DATA_DIR={} ORX_CACHE_DIR={}; exec {invoke} update --require-dashboard-protocol {DASHBOARD_PROTOCOL}{channel_flag}",
        system::process::sh_quote(&data),
        system::process::sh_quote(&cache),
    ));
    let output = crate::ssh::direct_run(target, &command, None)
        .await
        .map_err(|error| {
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
    let staged = output.contains("is ready. The running app installs it when it restarts.");
    match probe_remote_orx_path(target, host, verified_binary).await? {
        RemoteOrxProbe::Trusted(orx) => Ok((orx, staged)),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(host, &rejection)),
        RemoteOrxProbe::Missing => Err(anyhow!(
            "The desktop app updater finished, but no working OpenResearch binary was found at {verified_binary} on '{host}'."
        )),
    }
}

pub(crate) async fn install_remote_orx(
    laptop: &dyn Laptop,
    target: &SshTarget,
    host: &str,
    paths: &RemoteInstallPaths,
) -> Result<RemoteOrx> {
    let _ = validated_storage_roots(paths)?;
    if let Some(tag) = laptop.canary_tag() {
        install_canary_orx(laptop, target, host, &paths.binary, tag).await?;
    } else if laptop.build_channel() != "production" {
        let tag = laptop
            .latest_canary_tag(Duration::from_secs(15))
            .await
            .with_context(|| {
                format!("Could not find the latest canary build to install on '{host}'")
            })?;
        install_canary_orx(laptop, target, host, &paths.binary, &tag).await?;
    } else {
        let cargo = system::process::sh_quote(&validated_cargo_root(&paths.binary)?);
        let version = env!("CARGO_PKG_VERSION");
        let installer = remote_installer(laptop, version);
        let command = remote_login_orx_cmd(&format!("export CARGO_HOME={cargo}; {installer}"));
        crate::ssh::direct_run(target, &command, None)
            .await
            .map_err(|error| anyhow!("Could not install OpenResearch on '{host}': {error}"))?;
    }
    match probe_remote_orx_path(target, host, &paths.binary).await? {
        RemoteOrxProbe::Trusted(orx) => Ok(orx),
        RemoteOrxProbe::Rejected(rejection) => Err(remote_orx_rejection_error(host, &rejection)),
        RemoteOrxProbe::Missing => Err(anyhow!(
            "The installer finished, but no working `orx` binary was found on '{host}'."
        )),
    }
}

pub(crate) fn remote_installer(laptop: &dyn Laptop, version: &str) -> String {
    format!(
        "curl --proto '=https' --tlsv1.2 -LsSf {}/releases/download/v{version}/openresearch-cli-installer.sh | sh",
        laptop.repo_url()
    )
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
    target: &SshTarget,
    host: &str,
    binary: &str,
    tag: &str,
) -> Result<()> {
    let installed = match probe_remote_orx_path(target, host, binary).await? {
        RemoteOrxProbe::Trusted(orx) => orx.build_id,
        _ => None,
    };
    if installed.as_deref() == Some(tag) {
        return Ok(());
    }

    let command = remote_orx_cmd(&format!(
        "printf '{REMOTE_UNAME_MARKER}%s\\n' \"$(uname -sm)\""
    ));
    let output = crate::ssh::direct_run(target, &command, None)
        .await
        .map_err(|error| anyhow!("Can't check the platform of '{host}': {error}"))?;
    let uname = marker_text(&output, REMOTE_UNAME_MARKER).ok_or_else(|| {
        anyhow!("Can't check the platform of '{host}': `uname -sm` printed nothing.")
    })?;
    let triple = canary_cli_target(&uname).ok_or_else(|| {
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
                return Err(canary_cli_missing(host, tag, triple, true));
            }
            let latest = laptop
                .latest_canary_tag(Duration::from_secs(15))
                .await
                .with_context(|| {
                    format!("Could not find the latest canary build to install on '{host}'")
                })?;
            if installed.as_deref() == Some(latest.as_str()) {
                return Ok(());
            }
            let latest_url = laptop.canary_cli_url(&latest, triple);
            match laptop.published_sha256(&latest_url).await? {
                Some(sha256) if latest != tag => (latest, latest_url, sha256),
                _ => return Err(canary_cli_missing(host, tag, triple, false)),
            }
        }
    };

    let command = remote_login_orx_cmd(&canary_cli_installer(&url, &sha256, binary)?);
    let output = crate::ssh::direct_run(target, &command, None)
        .await
        .map_err(|error| anyhow!("Could not install OpenResearch on '{host}': {error}"))?;
    canary_install_result(laptop, host, &tag, &url, &sha256, binary, &output)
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

/// A POSIX script that downloads `url`, checks it against `sha256` and renames
/// its `orx` over `binary`. It always exits 0 and reports one
/// [`CANARY_INSTALL_MARKER`] line, since a failing SSH command keeps only stderr.
fn canary_cli_installer(url: &str, sha256: &str, binary: &str) -> Result<String> {
    let dir = posix_path_parent(binary)
        .ok_or_else(|| anyhow!("OpenResearch binary has no install directory"))?;
    let url = system::process::sh_quote(url);
    let sha256 = system::process::sh_quote(sha256);
    let binary = system::process::sh_quote(binary);
    let staged = system::process::sh_quote(&posix_join(&dir, ".orx-install"));
    let dir = system::process::sh_quote(&dir);
    Ok(format!(
        "report() {{ printf '{CANARY_INSTALL_MARKER}%s\\n' \"$*\"; exit 0; }}; \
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
    output: &str,
) -> Result<()> {
    let report = output
        .lines()
        .find_map(|line| line.strip_prefix(CANARY_INSTALL_MARKER))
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
    Ok(remote_orx_cmd(&format!(
        "export ORX_DATA_DIR={} ORX_CACHE_DIR={}; exec {invoke} remote-host {operation}",
        system::process::sh_quote(&data),
        system::process::sh_quote(&cache),
    )))
}

fn remote_attach_cmd(path: &str, instance_id: &str, paths: &RemoteInstallPaths) -> Result<String> {
    remote_host_cmd(
        path,
        paths,
        &format!(
            "attach --expected-instance {}",
            system::process::sh_quote(instance_id)
        ),
    )
}

async fn remote_host_status(
    target: &SshTarget,
    path: &str,
    paths: &RemoteInstallPaths,
) -> Result<Option<HostDescriptor>> {
    Ok(remote_host_control_status(target, path, paths)
        .await?
        .map(|(descriptor, _)| descriptor))
}

async fn remote_host_control_status(
    target: &SshTarget,
    path: &str,
    paths: &RemoteInstallPaths,
) -> Result<Option<(HostDescriptor, crate::host::StopPreview)>> {
    let command = format!(
        "{} 2>/dev/null || true",
        remote_host_cmd(path, paths, "status")?
    );
    let output = crate::ssh::direct_run(target, &command, None).await?;
    Ok(
        parse_control_response(&output).and_then(|response| match response {
            ControlResponse::Status {
                descriptor,
                preview,
            } => Some((descriptor, preview)),
            _ => None,
        }),
    )
}

async fn ensure_remote_host(
    target: &SshTarget,
    path: &str,
    paths: &RemoteInstallPaths,
    expected_instance: Option<&str>,
) -> Result<HostDescriptor> {
    let operation = expected_instance.map_or_else(
        || "ensure".to_string(),
        |instance| {
            format!(
                "ensure --expected-instance {}",
                system::process::sh_quote(instance)
            )
        },
    );
    let command = remote_host_cmd(path, paths, &operation)?;
    let output = retry_busy_host(|| crate::ssh::direct_run(target, &command, None)).await?;
    output
        .lines()
        .find_map(|line| line.strip_prefix(HOST_MARKER))
        .and_then(|json| serde_json::from_str(json).ok())
        .ok_or_else(|| anyhow!("The remote OpenResearch host returned an invalid descriptor."))
}

async fn retry_busy_host<T, F, Fut>(mut run: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut retries = 2;
    loop {
        match run().await {
            Err(error) if retries > 0 && error.to_string().contains(HOST_NOT_RESPONDING) => {
                retries -= 1;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            result => return result,
        }
    }
}

fn parse_control_response(output: &str) -> Option<ControlResponse> {
    output
        .lines()
        .find_map(|line| line.strip_prefix(HOST_MARKER))
        .and_then(|json| serde_json::from_str(json).ok())
}

fn remote_orx_cmd(cmd: &str) -> String {
    let body = format!(r#"export PATH="{REMOTE_ORX_PATH}:$PATH"; {cmd}"#);
    // `sh -c '<body>'`: the login shell sees three plain words and execs /bin/sh,
    // which parses the POSIX body. sh_quote wraps the body so its own quotes,
    // `$…`, and `;` reach `sh` intact rather than being eaten by the login shell.
    format!("sh -c {}", system::process::sh_quote(&body))
}

pub(crate) fn remote_login_orx_cmd(cmd: &str) -> String {
    let body = format!(r#"export PATH="{REMOTE_ORX_PATH}:$PATH"; {cmd}"#);
    let login_command = format!("exec /bin/sh -c {}", system::process::sh_quote(&body));
    let outer = format!(
        "exec \"${{SHELL:-/bin/sh}}\" -ilc {}",
        system::process::sh_quote(&login_command)
    );
    format!("sh -c {}", system::process::sh_quote(&outer))
}

pub(crate) fn forward_spec(local_port: u16, remote_port: u16) -> String {
    format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}")
}

pub(crate) fn ssh_forward_command(
    target: &SshTarget,
    forward: &str,
    remote_cmd: &str,
) -> Result<Command> {
    let mut cmd = system::process::tokio_command("ssh");
    cmd.env("ORX_SSH_PROBE", "1");
    cmd.args(crate::ssh::forward_args(target, forward, remote_cmd)?)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    Ok(cmd)
}

pub(crate) fn ssh_spawn_error(error: std::io::Error, purpose: &str) -> system::error::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        anyhow!("`ssh` not found on PATH — {purpose} needs the OpenSSH client.")
    } else {
        anyhow!("Could not run ssh: {error}")
    }
}
