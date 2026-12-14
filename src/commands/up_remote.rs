use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, RequestExt as _, Router};
use futures::TryStreamExt as _;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::{watch, Mutex, RwLock};
use tower::ServiceExt as _;

use crate::commands::remote_host::{
    ControlResponse, HostDescriptor, ATTACHED_MARKER, HOST_MARKER, HOST_NOT_RESPONDING,
};
use crate::commands::up::cmd::frozen;
use crate::error::{anyhow, Context, Result};
use crate::jobs::ssh::{HostKeyPolicy, SshTarget};
use crate::{browser, UpArgs};

const HEALTH_TIMEOUT: Duration = Duration::from_secs(60);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const PREPARE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub(crate) const DASHBOARD_PROTOCOL: u32 = 9;
pub(crate) const BUILD_HEADER: &str = "x-orx-build";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Build {
    Same,
    Older,
    Newer,
}

fn compare_build(version: &str, build_id: Option<&str>) -> Build {
    let ours = crate::updates::current_build_id();
    let theirs = build_id.unwrap_or(version);
    if theirs == ours {
        return Build::Same;
    }
    let newer = semver::Version::parse(version).is_ok_and(|version| {
        crate::updates::build_is_newer((&version, theirs), env!("CARGO_PKG_VERSION"), Some(ours))
    });
    if newer {
        Build::Newer
    } else {
        Build::Older
    }
}

fn keeps_matched(host: &str) -> bool {
    crate::telemetry::load_settings()
        .is_some_and(|settings| settings.matched_remotes.iter().any(|saved| saved == host))
}

pub(crate) use orx_remote::session::set_keeps_matched;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RemoteSessionStatus {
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
pub(crate) struct RemoteUiPreferences {
    pub theme: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "RemoteInstallPaths")]
pub(crate) struct RemoteInstallPathsInfo {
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
pub(crate) struct RemoteSessionInfo {
    pub id: String,
    pub host: String,
    pub user: Option<String>,
    pub status: RemoteSessionStatus,
    pub version: Option<String>,
    pub build_id: Option<String>,
    pub gateway_url: String,
    pub error: Option<String>,
    pub repair_command: Option<String>,
    pub install_paths: Option<RemoteInstallPathsInfo>,
    pub ui_preferences: RemoteUiPreferences,
    pub can_start_new_host: bool,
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

pub(super) struct RemoteSession {
    target: SshTarget,
    client: reqwest::Client,
    info: RwLock<RemoteSessionInfo>,
    route: RwLock<Option<UpstreamRoute>>,
    operation: Mutex<()>,
    connection: Mutex<Option<ConnectionControl>>,
    gateway_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    generation: AtomicU64,
    dev_origin: Option<String>,
    expected_instance: std::sync::RwLock<Option<String>>,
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
    crate::store::data_dir().join("remote-sessions")
}

async fn save_session(session: &RemoteSession) -> Result<()> {
    let info = session.info.read().await;
    let instance = session.expected_instance.read().unwrap().clone();
    let Some(instance) = instance else {
        return Ok(());
    };
    let dir = saved_sessions_dir();
    std::fs::create_dir_all(&dir)?;
    crate::local::git::atomic_write_with_mode(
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
pub(crate) struct RemoteSessionManager {
    registry: Arc<Mutex<RemoteSessionRegistry>>,
}

impl RemoteSessionManager {
    pub(crate) fn new() -> Self {
        Self {
            registry: Arc::new(Mutex::new(RemoteSessionRegistry::default())),
        }
    }

    pub(crate) async fn list(&self) -> Vec<RemoteSessionInfo> {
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

    pub(crate) async fn get(&self, id: &str) -> Option<RemoteSessionInfo> {
        let session = {
            let registry = self.registry.lock().await;
            registry.by_id.get(id).cloned()
        }?;
        let info = session.info.read().await.clone();
        Some(info)
    }

    pub(crate) async fn serve_workspace(&self, id: &str, mut request: Request) -> Response {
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

    pub(crate) async fn create(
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
        };
        let client = crate::net::loopback_client()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .http1_only()
            .build()?;
        let session = Arc::new(RemoteSession {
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
        });
        registry.by_host.insert(host, id.clone());
        registry.by_id.insert(id, session.clone());
        drop(registry);

        let gateway_session = session.clone();
        let task = tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, gateway_router(gateway_session)).await {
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

    pub(crate) async fn restore(&self) -> Result<()> {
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
                Ok::<_, crate::error::Error>(())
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

    async fn session(&self, id: &str) -> Result<Arc<RemoteSession>> {
        self.registry
            .lock()
            .await
            .by_id
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("Remote session not found."))
    }

    pub(crate) async fn reconnect(&self, id: &str) -> Result<RemoteSessionInfo> {
        let session = self.session(id).await?;
        Ok(reconnect_session(session).await)
    }

    pub(crate) async fn update(&self, id: &str) -> Result<RemoteSessionInfo> {
        let session = self.session(id).await?;
        set_keeps_matched(&session.info.read().await.host, true)?;
        install_and_connect(session, None).await
    }

    pub(crate) async fn update_saved_remotes(&self) {
        let marker = crate::store::data_dir().join("remotes-updated-to");
        let build = crate::updates::current_build_id();
        match std::fs::read_to_string(&marker) {
            Ok(updated) if updated == build => return,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                eprintln!("orx up: could not read {}: {error}", marker.display());
                return;
            }
        }
        if let Err(error) =
            crate::local::git::atomic_write_with_mode(&marker, build.as_bytes(), None)
        {
            eprintln!("orx up: could not write {}: {error:#}", marker.display());
            return;
        }
        let matched = crate::telemetry::load_settings()
            .map(|settings| settings.matched_remotes)
            .unwrap_or_default();
        let saved = match tokio::task::spawn_blocking(|| {
            crate::jobs::ssh::hosts::read(crate::jobs::ssh::hosts::List::Remotes)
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
            tokio::spawn(async move {
                if let Err(error) = update_saved_remote(&host).await {
                    eprintln!("orx up: could not update OpenResearch on {host}; it updates when you next connect: {error:#}");
                }
            });
        }
    }

    pub(crate) async fn disconnect(&self, id: &str) -> Result<RemoteSessionInfo> {
        let session = self.session(id).await?;
        disconnect_session(&session).await?;
        let info = session.info.read().await.clone();
        Ok(info)
    }

    pub(crate) async fn forget(&self, host: &str) -> Result<()> {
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

    pub(crate) async fn shutdown(&self) {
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
    let disconnected = disconnect_session(session).await;
    if let Some(task) = session.gateway_task.lock().await.take() {
        task.abort();
    }
    disconnected.map(drop)
}

fn validated_dev_origin() -> Option<String> {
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

fn laptop_outdated(host: &str, build_id: Option<&str>, version: &str) -> String {
    format!(
        "'{host}' runs OpenResearch {}, newer than this computer's {}. Update OpenResearch on this computer, then reconnect.",
        build_id.unwrap_or(version),
        crate::updates::current_build_id()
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
    let installed_newer =
        compare_build(&remote_orx.version, remote_orx.build_id.as_deref()) == Build::Newer;
    let (version, build_id) = match &running {
        Some(descriptor) if !installed_newer => {
            (descriptor.version.clone(), descriptor.build_id.clone())
        }
        _ => (remote_orx.version.clone(), remote_orx.build_id.clone()),
    };
    let build = compare_build(&version, build_id.as_deref());
    if build != Build::Same {
        let keep_matched = build == Build::Older && keeps_matched(&host);
        if !update_session_if_current(&session, generation, |info| {
            info.set_build(&version, build_id.as_deref());
            info.error = None;
            if build == Build::Newer {
                info.status = RemoteSessionStatus::NeedsLocalUpdate;
                info.error = Some(laptop_outdated(&host, build_id.as_deref(), &version));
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
}

async fn install_matching_build(
    target: &SshTarget,
    host: &str,
    paths: &RemoteInstallPaths,
) -> Result<RemoteOrx> {
    let probed = probe_remote_orx_path(target, host, &paths.binary).await?;
    let installed = match &probed {
        RemoteOrxProbe::Trusted(orx) => Some(orx.clone()),
        _ => None,
    };
    let running = match &installed {
        Some(orx) => remote_host_status(target, &orx.path, paths)
            .await?
            .map(|running| RemoteOrx {
                path: orx.path.clone(),
                version: running.version,
                build_id: running.build_id,
            }),
        None => None,
    };
    if let Some(newer) = installed
        .iter()
        .chain(&running)
        .find(|orx| compare_build(&orx.version, orx.build_id.as_deref()) == Build::Newer)
    {
        return Err(crate::error::Error::new(RemoteNewer(laptop_outdated(
            host,
            newer.build_id.as_deref(),
            &newer.version,
        ))));
    }
    save_remote_install_paths(target, host, paths).await?;
    let remote_orx = match installed {
        Some(orx) if compare_build(&orx.version, orx.build_id.as_deref()) == Build::Same => orx,
        _ => install_remote_orx(target, host, paths).await?,
    };
    if compare_build(&remote_orx.version, remote_orx.build_id.as_deref()) != Build::Same {
        return Err(anyhow!(
            "After installing, OpenResearch at {} on '{host}' runs {}, not this computer's {}. Replace that binary and try again.",
            remote_orx.path,
            remote_orx.build_id.as_deref().unwrap_or(&remote_orx.version),
            crate::updates::current_build_id()
        ));
    }
    Ok(remote_orx)
}

async fn outdated_host(
    target: &SshTarget,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
) -> Result<Option<HostDescriptor>> {
    Ok(remote_host_status(target, &remote_orx.path, paths)
        .await?
        .filter(|running| {
            compare_build(&running.version, running.build_id.as_deref()) == Build::Older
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
    let operation = format!(
        "restart --expected-instance {}",
        crate::jobs::ssh::sh_quote(instance)
    );
    crate::jobs::ssh::direct_run(
        target,
        &remote_host_cmd(&remote_orx.path, paths, &operation)?,
        None,
    )
    .await?;
    Ok(())
}

async fn update_saved_remote(host: &str) -> Result<()> {
    let target = parse_remote_target(host);
    let Some(remote_orx) = find_remote_orx(&target, host).await? else {
        return Ok(());
    };
    let mut paths = remote_install_paths(&target, host).await?;
    paths.binary = remote_orx.path.clone();
    let running = remote_host_status(&target, &remote_orx.path, &paths).await?;
    let newer =
        |version: &str, build_id: Option<&str>| compare_build(version, build_id) == Build::Newer;
    if newer(&remote_orx.version, remote_orx.build_id.as_deref())
        || running
            .as_ref()
            .is_some_and(|running| newer(&running.version, running.build_id.as_deref()))
    {
        return Ok(());
    }
    let remote_orx = install_matching_build(&target, host, &paths).await?;
    if let Some(running) = outdated_host(&target, &remote_orx, &paths).await? {
        restart_host(&target, &remote_orx, &paths, &running.instance_id).await?;
    }
    Ok(())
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
    let result = tokio::time::timeout(INSTALL_TIMEOUT, async {
        let current = remote_install_paths(&session.target, &host).await?;
        let paths = install_paths_for_request(current, requested, update_binary);
        let remote_orx = install_matching_build(&session.target, &host, &paths).await?;
        Ok::<_, crate::error::Error>((paths, remote_orx))
    })
    .await
    .map_err(|_| anyhow!("Timed out installing OpenResearch on '{host}'."))
    .and_then(|result| result);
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
    let expected = session.expected_instance.read().unwrap().clone();
    let result = async {
        if let Some(running) = outdated_host(&session.target, &remote_orx, &paths).await? {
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
    }
    .await;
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
    let forget = if crate::keep::handing_off() {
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
        match connect_once(
            &session,
            &remote_orx,
            &paths,
            &descriptor,
            generation,
            cancelled.clone(),
            retry > 0,
        )
        .await
        {
            ConnectionEnd::Cancelled => return,
            ConnectionEnd::Recheck => {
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
                return;
            }
            ConnectionEnd::Terminal(error) => {
                *session.route.write().await = None;
                update_session_if_current(&session, generation, |info| {
                    info.status = RemoteSessionStatus::Disconnected;
                    info.can_start_new_host = can_start_new_host(&error, true);
                    info.error = Some(error);
                })
                .await;
                return;
            }
            ConnectionEnd::Retryable(error) => {
                *session.route.write().await = None;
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
    }
}

enum ConnectionEnd {
    Cancelled,
    Recheck,
    Retryable(String),
    Terminal(String),
}

async fn connect_once(
    session: &RemoteSession,
    remote_orx: &RemoteOrx,
    paths: &RemoteInstallPaths,
    expected: &HostDescriptor,
    generation: u64,
    mut cancelled: watch::Receiver<bool>,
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
    if compare_build(&descriptor.version, descriptor.build_id.as_deref()) != Build::Same {
        return ConnectionEnd::Recheck;
    }
    let local_port = match reserve_loopback_port() {
        Ok(port) => port,
        Err(error) => return ConnectionEnd::Terminal(error.to_string()),
    };
    let token = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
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
    let mut stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return ConnectionEnd::Terminal("Could not open the SSH session input.".into());
        }
    };
    if tokio::io::AsyncWriteExt::write_all(&mut stdin, format!("{token}\n").as_bytes())
        .await
        .is_err()
        || tokio::io::AsyncWriteExt::flush(&mut stdin).await.is_err()
    {
        let _ = child.start_kill();
        let _ = child.wait().await;
        return ConnectionEnd::Terminal(
            "Could not authenticate the remote OpenResearch process.".into(),
        );
    }
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return ConnectionEnd::Terminal("Could not read remote OpenResearch startup.".into());
        }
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
            let _ = child.start_kill();
            let _ = child.wait().await;
            return if changed.is_ok() && *cancelled.borrow() { ConnectionEnd::Cancelled } else { ConnectionEnd::Terminal("Remote session cancelled.".into()) };
        }
    };
    if !ready {
        let _ = child.start_kill();
        let _ = child.wait().await;
        let error = "SSH closed before the remote dashboard became ready.".into();
        return if retrying {
            ConnectionEnd::Retryable(error)
        } else {
            ConnectionEnd::Terminal(error)
        };
    }
    let host = session.info.read().await.host.clone();
    if let Err(end) =
        authenticated_health(&session.client, &host, local_port, &token, &descriptor).await
    {
        let _ = child.start_kill();
        let _ = child.wait().await;
        return end;
    }
    if session.generation.load(Ordering::SeqCst) != generation {
        let _ = child.start_kill();
        let _ = child.wait().await;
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
        *session.route.write().await = None;
        let _ = child.start_kill();
        let _ = child.wait().await;
        return ConnectionEnd::Cancelled;
    }

    let sharing = crate::jobs::ssh::setup_connection_sharing(&session.target);
    tokio::pin!(sharing);
    let mut sharing_pending = true;
    let alphaxiv = forward_alphaxiv(&session.client, &host, local_port, &token);
    tokio::pin!(alphaxiv);
    let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            never = &mut alphaxiv => match never {},
            warning = &mut sharing, if sharing_pending => {
                sharing_pending = false;
                if let Some(warning) = warning {
                    eprintln!("orx: warning: {warning}");
                }
            }
            status = child.wait() => {
                return ConnectionEnd::Retryable(match status {
                    Ok(status) => format!("SSH connection ended ({status})."),
                    Err(error) => format!("Could not wait for SSH: {error}"),
                });
            }
            _ = heartbeat.tick() => {
                if tokio::io::AsyncWriteExt::write_all(&mut stdin, b"ping\n").await.is_err()
                    || tokio::io::AsyncWriteExt::flush(&mut stdin).await.is_err()
                {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    return ConnectionEnd::Retryable("The SSH heartbeat failed.".into());
                }
            }
            changed = cancelled.changed() => {
                let _ = child.start_kill();
                let _ = child.wait().await;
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
    client: &reqwest::Client,
    host: &str,
    port: u16,
    token: &str,
) -> std::convert::Infallible {
    let url = format!("http://127.0.0.1:{port}/_orx/alphaxiv");
    let mut forwarded = None;
    loop {
        match crate::alphaxiv::forwardable().await {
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
        tokio::time::sleep(crate::config::paced(Duration::from_secs(10))).await;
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
    let response = tokio::time::timeout(
        Duration::from_secs(5),
        client
            .get(format!("http://127.0.0.1:{port}/api/health"))
            .bearer_auth(token)
            .send(),
    )
    .await
    .map_err(|_| {
        ConnectionEnd::Retryable("Timed out checking the remote OpenResearch process.".into())
    })?
    .map_err(|error| ConnectionEnd::Retryable(error.to_string()))?;
    let health = response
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

fn gateway_router(session: Arc<RemoteSession>) -> Router {
    workspace_router(session)
        .layer(middleware::from_fn(super::up::track_active))
        .layer(middleware::from_fn(gateway_loopback_guard))
}

fn workspace_router(session: Arc<RemoteSession>) -> Router {
    let router = Router::new()
        .route(
            "/api/account/openresearch",
            get(|| async {
                super::up::compute_settings::openresearch_account()
                    .await
                    .map(Json)
                    .map_err(super::up::RawError::from)
            }),
        )
        .route(
            "/api/settings/openresearch/logout",
            post(|| async {
                super::up::compute_settings::openresearch_logout()
                    .await
                    .map(Json)
                    .map_err(super::up::RawError::from)
            }),
        )
        .route(
            "/api/settings/openresearch/login",
            get(super::up::openresearch_login),
        )
        .route(
            "/api/settings/alphaxiv/login",
            get(super::up::alphaxiv_login),
        )
        .route("/api/alphaxiv/folders", get(super::up::alphaxiv_folders))
        .route("/api/alphaxiv/papers", get(super::up::alphaxiv_papers));
    let router = frozen::gateway_runtime(router);
    let router = frozen::ssh_connect(router);
    let router = frozen::ssh_repair(router);
    let router = frozen::install(router);
    let router = frozen::update(router);
    let router = frozen::reconnect(router);
    let router = frozen::start_host(router);
    let router = frozen::disconnect(router);
    let router = frozen::stop_host_preview(router);
    frozen::stop_host(router)
        .fallback(gateway_fallback)
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(session)
}

pub(super) async fn gateway_ssh_connect(
    State(session): State<Arc<RemoteSession>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    Query(req): Query<super::up::SshConnectReq>,
) -> Response {
    let expected_host = session.info.read().await.host.clone();
    if req.host.trim() != expected_host {
        return gateway_error(
            StatusCode::BAD_REQUEST,
            "SSH host does not match this session.".into(),
        );
    }
    super::up::ssh_connect_to_target(headers, ws, req, session.target.clone()).await
}

pub(super) async fn gateway_ssh_repair(
    State(session): State<Arc<RemoteSession>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let (host, command) = {
        let info = session.info.read().await;
        (info.host.clone(), info.repair_command.clone())
    };
    let Some(command) = command else {
        return gateway_error(
            StatusCode::BAD_REQUEST,
            "No repair is pending for this session.".into(),
        );
    };
    super::up::ssh_run_to_target(headers, ws, host, session.target.clone(), command).await
}

#[derive(Clone, Copy)]
pub(crate) enum Reach {
    Loopback,
    Lan,
}

pub(crate) async fn dashboard_guard(
    State(reach): State<Reach>,
    request: Request,
    next: Next,
) -> Response {
    loopback_guard_inner(request, next, true, reach).await
}

async fn gateway_loopback_guard(request: Request, next: Next) -> Response {
    loopback_guard_inner(request, next, false, Reach::Loopback).await
}

async fn loopback_guard_inner(
    request: Request,
    next: Next,
    allow_dev_origin: bool,
    reach: Reach,
) -> Response {
    if let Reach::Lan = reach {
        let peer = request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|info| info.0.ip());
        if !peer.is_some_and(private_address) {
            return secure_response(gateway_error(
                StatusCode::FORBIDDEN,
                "This dashboard only serves its private network.".into(),
            ));
        }
    }
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    let Some(host) = host.filter(|value| host_allowed(value, reach)) else {
        return secure_response(gateway_error(
            StatusCode::BAD_REQUEST,
            "Invalid Host header.".into(),
        ));
    };
    let websocket = request
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let unsafe_method = !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    if (unsafe_method || websocket)
        && request
            .headers()
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("cross-site"))
    {
        return secure_response(gateway_error(
            StatusCode::FORBIDDEN,
            "Cross-site requests are not allowed.".into(),
        ));
    }
    if unsafe_method || websocket {
        let origin = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok());
        let expected = format!("http://{host}");
        let allowed_dev = allow_dev_origin.then(validated_dev_origin).flatten();
        let valid = origin.is_none() && !websocket
            || origin
                .is_some_and(|value| value == expected || allowed_dev.as_deref() == Some(value));
        if !valid {
            return secure_response(gateway_error(
                StatusCode::FORBIDDEN,
                "Invalid Origin header.".into(),
            ));
        }
    }
    secure_response(next.run(request).await)
}

fn secure_response(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"))
    {
        headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
        headers.insert(
            "content-security-policy",
            HeaderValue::from_static("frame-ancestors 'none'"),
        );
    }
    response
}

/// A literal address or `localhost`, never another name, which defeats DNS rebinding.
pub(crate) fn host_allowed(value: &str, reach: Reach) -> bool {
    let host = if value.starts_with('[') {
        value
            .split_once(']')
            .map(|(host, _)| host.trim_start_matches('['))
            .unwrap_or(value)
    } else {
        value.split_once(':').map(|(host, _)| host).unwrap_or(value)
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| match reach {
                Reach::Loopback => address.is_loopback(),
                Reach::Lan => private_address(address),
            })
}

fn private_address(address: std::net::IpAddr) -> bool {
    let std::net::IpAddr::V4(v4) = address else {
        return false;
    };
    let [first, second, ..] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || (first == 100 && second & 0xc0 == 64)
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RuntimeKind {
    Local,
    Ssh,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Runtime {
    pub kind: RuntimeKind,
    pub version: &'static str,
    pub build_channel: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<RemoteSessionInfo>,
}

pub(super) async fn gateway_runtime(State(session): State<Arc<RemoteSession>>) -> Json<Runtime> {
    Json(Runtime {
        kind: RuntimeKind::Ssh,
        version: env!("CARGO_PKG_VERSION"),
        build_channel: crate::telemetry::build_channel(),
        session: Some(session.info.read().await.clone()),
    })
}

type GatewayResult<T> = std::result::Result<T, super::up::RawError>;

fn gateway_refusal(status: StatusCode, error: String) -> super::up::RawError {
    super::up::ApiError(status, error).into()
}

pub(super) async fn gateway_install(
    State(session): State<Arc<RemoteSession>>,
    Json(paths): Json<RemoteInstallPathsInfo>,
) -> GatewayResult<Json<RemoteSessionInfo>> {
    install_and_connect(session, Some(paths))
        .await
        .map(Json)
        .map_err(|error| gateway_refusal(StatusCode::BAD_REQUEST, error.to_string()))
}

pub(super) async fn gateway_update(
    State(session): State<Arc<RemoteSession>>,
) -> GatewayResult<Json<RemoteSessionInfo>> {
    let host = session.info.read().await.host.clone();
    if let Err(error) = set_keeps_matched(&host, true) {
        return Err(gateway_refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            error.to_string(),
        ));
    }
    install_and_connect(session, None)
        .await
        .map(Json)
        .map_err(|error| gateway_refusal(StatusCode::BAD_REQUEST, error.to_string()))
}

pub(super) async fn gateway_reconnect(
    State(session): State<Arc<RemoteSession>>,
) -> Json<RemoteSessionInfo> {
    Json(reconnect_session(session).await)
}

pub(super) async fn gateway_start_new_host(
    State(session): State<Arc<RemoteSession>>,
) -> Json<RemoteSessionInfo> {
    {
        let mut info = session.info.write().await;
        info.can_start_new_host = false;
    }
    Json(reconnect_session_inner(session, true).await)
}

pub(super) async fn gateway_disconnect(
    State(session): State<Arc<RemoteSession>>,
) -> GatewayResult<Json<RemoteSessionInfo>> {
    match disconnect_session(&session).await {
        Ok(_) => Ok(Json(session.info.read().await.clone())),
        Err(error) => Err(gateway_refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            error.to_string(),
        )),
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StopHostPreview {
    instance_id: String,
    #[serde(flatten)]
    preview: crate::commands::remote_host::StopPreview,
}

#[derive(Serialize)]
pub(super) struct StopHostConflict {
    error: String,
    #[serde(flatten)]
    preview: StopHostPreview,
}

pub(super) enum StopHostRefusal {
    Busy(StopHostConflict),
    Failed(super::up::RawError),
}

impl IntoResponse for StopHostRefusal {
    fn into_response(self) -> Response {
        match self {
            Self::Busy(conflict) => (StatusCode::CONFLICT, Json(conflict)).into_response(),
            Self::Failed(error) => error.into_response(),
        }
    }
}

impl From<super::up::RawError> for StopHostRefusal {
    fn from(error: super::up::RawError) -> Self {
        Self::Failed(error)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct StopHostAccepted {
    accepted: bool,
}

pub(super) async fn gateway_stop_host_preview(
    State(session): State<Arc<RemoteSession>>,
) -> GatewayResult<Json<StopHostPreview>> {
    match remote_stop_context(&session).await {
        Ok((descriptor, preview, _, _)) => Ok(Json(StopHostPreview {
            instance_id: descriptor.instance_id,
            preview,
        })),
        Err(error) => Err(gateway_refusal(StatusCode::CONFLICT, error.to_string())),
    }
}

pub(super) async fn gateway_stop_host(
    State(session): State<Arc<RemoteSession>>,
    Json(request): Json<crate::commands::remote_host::StopRequest>,
) -> std::result::Result<frozen::Accepted<Json<StopHostAccepted>>, StopHostRefusal> {
    let result = async {
        let (_, _, remote_orx, paths) = remote_stop_context(&session).await?;
        let body = format!("{}\n", serde_json::to_string(&request)?);
        let output = crate::jobs::ssh::direct_run(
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
                    return Err(gateway_refusal(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        error.to_string(),
                    )
                    .into())
                }
            };
            update_session_if_current(&session, generation, |info| {
                info.can_start_new_host = true;
            })
            .await;
            Ok(frozen::Accepted(Json(StopHostAccepted { accepted: true })))
        }
        Ok(ControlResponse::Conflict {
            error,
            descriptor,
            preview,
        }) => Err(StopHostRefusal::Busy(StopHostConflict {
            error,
            preview: StopHostPreview {
                instance_id: descriptor.instance_id,
                preview,
            },
        })),
        Ok(ControlResponse::Error { error }) => {
            Err(gateway_refusal(StatusCode::CONFLICT, error).into())
        }
        Ok(_) => Err(gateway_refusal(
            StatusCode::BAD_GATEWAY,
            "Unexpected remote OpenResearch stop response.".into(),
        )
        .into()),
        Err(error) => Err(gateway_refusal(StatusCode::BAD_GATEWAY, error.to_string()).into()),
    }
}

async fn remote_stop_context(
    session: &RemoteSession,
) -> Result<(
    HostDescriptor,
    crate::commands::remote_host::StopPreview,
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

fn gateway_error(status: StatusCode, error: String) -> Response {
    crate::commands::up::cmd::respond((
        status,
        crate::commands::up::cmd::ErrorBody::Message(crate::commands::up::cmd::Message { error }),
    ))
}

async fn gateway_fallback(State(session): State<Arc<RemoteSession>>, request: Request) -> Response {
    let path = request.uri().path();
    if path == "/api" || path.starts_with("/api/") {
        let Some(route) = session.route.read().await.clone() else {
            return gateway_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "The remote OpenResearch connection is unavailable.".into(),
            );
        };
        return proxy_request(
            &session.client,
            request,
            &format!("http://127.0.0.1:{}", route.port),
            Some(&route.token),
        )
        .await;
    }
    if let Some(origin) = &session.dev_origin {
        return proxy_request(&session.client, request, origin, None).await;
    }
    crate::commands::up::spa(request.uri().clone()).await
}

async fn proxy_request(
    client: &reqwest::Client,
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
    let (parts, body) = if path.split('?').next() == Some("/api/projects/import") {
        request.into_parts()
    } else {
        request.with_limited_body().into_parts()
    };
    let mut headers = sanitized_request_headers(parts.headers, origin, bearer);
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

fn sanitized_request_headers(source: HeaderMap, origin: &str, bearer: Option<&str>) -> HeaderMap {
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
        headers.insert(
            BUILD_HEADER,
            HeaderValue::from_static(crate::updates::current_build_id()),
        );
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

pub async fn run(host: &str, args: UpArgs) -> Result<()> {
    let manager = RemoteSessionManager::new();
    eprintln!("orx up --remote: preparing {host}…");
    let (_, session) = manager
        .create(
            host.to_string(),
            RemoteUiPreferences::default(),
            Some(args.port),
        )
        .await?;
    let session = loop {
        let current = manager
            .get(&session.id)
            .await
            .ok_or_else(|| anyhow!("Remote session ended before it started."))?;
        match current.status {
            RemoteSessionStatus::Connected => break current,
            RemoteSessionStatus::NeedsInstall => {
                return Err(anyhow!(
                    "OpenResearch is not installed for {} on {host}. Open the local dashboard to install it with configurable paths.",
                    current.user.as_deref().unwrap_or("the selected user")
                ));
            }
            RemoteSessionStatus::NeedsUpdate if !keeps_matched(host) => {
                return Err(anyhow!(
                    "'{host}' runs OpenResearch {}, older than this computer's {}. Open the local dashboard (`orx up`), reconnect it and choose Update; its running work is kept.",
                    current
                        .build_id
                        .as_deref()
                        .or(current.version.as_deref())
                        .unwrap_or("unknown"),
                    crate::updates::current_build_id()
                ));
            }
            RemoteSessionStatus::NeedsLocalUpdate => {
                return Err(anyhow!(laptop_outdated(
                    host,
                    current.build_id.as_deref(),
                    current.version.as_deref().unwrap_or("unknown"),
                )));
            }
            RemoteSessionStatus::Disconnected => {
                return Err(anyhow!(
                    "Could not open {host}: {}",
                    current
                        .error
                        .as_deref()
                        .unwrap_or("remote connection failed")
                ));
            }
            _ => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    };
    eprintln!("orx up --remote: dashboard on {}", session.gateway_url);
    if !args.no_browser {
        browser::open_dashboard(&session.gateway_url, crate::telemetry::UpLaunchMode::Remote);
    }
    eprintln!("orx up --remote: press Ctrl-C to stop.");
    let _ = tokio::signal::ctrl_c().await;
    manager.shutdown().await;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteOrx {
    pub path: String,
    pub version: String,
    pub build_id: Option<String>,
}

const REMOTE_PATH_MARKER: &str = "ORX_REMOTE_PATH=";
const REMOTE_VERSION_MARKER: &str = "ORX_REMOTE_VERSION=";
const REMOTE_BUILD_MARKER: &str = "ORX_REMOTE_BUILD=";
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
    pub(crate) fn with_requested(
        mut self,
        binary: String,
        database: String,
        cache: String,
    ) -> Self {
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
    (!version.is_empty()).then_some(RemoteOrx {
        path,
        version,
        build_id,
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
                    .map(|path| crate::jobs::ssh::sh_quote(path))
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

fn repair_command_for(error: &crate::error::Error) -> Option<String> {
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

fn remote_orx_rejection_error(host: &str, rejection: &RemoteOrxRejection) -> crate::error::Error {
    crate::error::Error::new(RemoteOrxRejected {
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
        .map(|path| crate::jobs::ssh::sh_quote(path))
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

fn validated_roots(paths: &RemoteInstallPaths) -> Result<(String, String, String)> {
    let bin = storage_root(&paths.binary, "orx", "OpenResearch binary")?;
    let (cargo, last) = bin
        .rsplit_once('/')
        .ok_or_else(|| anyhow!("OpenResearch binary has no install directory"))?;
    if last != "bin" {
        return Err(anyhow!("OpenResearch binary must end in /bin/orx"));
    }
    let cargo = posix_parent(cargo);
    let data = storage_root(&paths.database, crate::store::STORE_FILE, "Database")?;
    let cache = storage_root(&paths.cache, "repos", "Repository storage path")?;
    Ok((cargo, data, cache))
}

async fn read_remote_settings(
    target: &SshTarget,
    host: &str,
    path: &str,
) -> Result<serde_json::Value> {
    let quoted = crate::jobs::ssh::sh_quote(path);
    let command = remote_orx_cmd(&format!(
        "if [ -f {quoted} ]; then cat {quoted}; else printf '{{}}'; fi"
    ));
    let raw = crate::jobs::ssh::direct_run(target, &command, None)
        .await
        .map_err(|error| anyhow!("Could not read OpenResearch settings on '{host}': {error}"))?;
    let settings: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|error| anyhow!("OpenResearch settings on '{host}' are invalid: {error}"))?;
    if !settings.is_object() {
        return Err(anyhow!("OpenResearch settings on '{host}' are invalid."));
    }
    Ok(settings)
}

async fn write_remote_json(
    target: &SshTarget,
    host: &str,
    path: &str,
    value: &serde_json::Value,
) -> Result<()> {
    let body = format!("{}\n", serde_json::to_string_pretty(value)?);
    let quoted_path = crate::jobs::ssh::sh_quote(path);
    let parent = posix_path_parent(path)
        .ok_or_else(|| anyhow!("Remote settings path has no parent directory"))?;
    let parent = crate::jobs::ssh::sh_quote(&parent);
    let command = remote_orx_cmd(&format!(
        "mkdir -p {parent} && umask 077 && tmp={quoted_path}.tmp.$$ && \
         trap 'rm -f \"$tmp\"' EXIT && cat > \"$tmp\" && chmod 600 \"$tmp\" && \
         mv \"$tmp\" {quoted_path} && trap - EXIT"
    ));
    crate::jobs::ssh::direct_run(target, &command, Some(&body))
        .await
        .map_err(|error| anyhow!("Could not save OpenResearch settings on '{host}': {error}"))?;
    Ok(())
}

pub(crate) async fn save_remote_install_paths(
    target: &SshTarget,
    host: &str,
    paths: &RemoteInstallPaths,
) -> Result<()> {
    let (_, data, cache) = validated_roots(paths)?;
    let mut settings = read_remote_settings(target, host, &paths.settings).await?;
    let object = settings
        .as_object_mut()
        .ok_or_else(|| anyhow!("OpenResearch settings on '{host}' are invalid."))?;
    object.insert("orxBinaryPath".into(), paths.binary.clone().into());
    object.insert("dataDir".into(), data.clone().into());
    object.insert("cacheDir".into(), cache.clone().into());
    write_remote_json(target, host, &paths.settings, &settings).await
}

pub(crate) async fn remote_install_paths(
    target: &SshTarget,
    host: &str,
) -> Result<RemoteInstallPaths> {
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
    let output = crate::jobs::ssh::direct_run(target, &probe, None)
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
            paths.database = posix_join(data, crate::store::STORE_FILE);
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
    let probe = remote_login_orx_cmd(&remote_orx_probe(
        "p=$(command -v orx 2>/dev/null || true); \
         p=$(readlink -f \"$p\" 2>/dev/null || realpath \"$p\" 2>/dev/null || true);",
    ));
    let output = crate::jobs::ssh::direct_run(target, &probe, None)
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
         v=$(\"$p\" --version 2>/dev/null || true); \
         b=$(\"$p\" --no-telemetry version --build-id 2>/dev/null || true); \
         printf '%s\\n' \"$p\" | orx_probe_emit '{REMOTE_PATH_MARKER}'; \
         printf '%s\\n' \"$v\" | orx_probe_emit '{REMOTE_VERSION_MARKER}'; \
         printf '%s\\n' \"$b\" | orx_probe_emit '{REMOTE_BUILD_MARKER}'; \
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
    let path = crate::jobs::ssh::sh_quote(path);
    let probe = remote_login_orx_cmd(&remote_orx_probe(&format!(
        "p={path}; p=$(readlink -f \"$p\" 2>/dev/null || realpath \"$p\" 2>/dev/null || true);"
    )));
    let output = crate::jobs::ssh::direct_run(target, &probe, None)
        .await
        .map_err(|error| anyhow!("Can't check OpenResearch on '{host}': {error}"))?;
    Ok(classify_probe_output(&output))
}

pub(crate) async fn install_remote_orx(
    target: &SshTarget,
    host: &str,
    paths: &RemoteInstallPaths,
) -> Result<RemoteOrx> {
    let (cargo, _, _) = validated_roots(paths)?;
    if let Some(tag) = option_env!("ORX_DESKTOP_CANARY_TAG") {
        install_canary_orx(target, host, &paths.binary, tag).await?;
    } else if crate::telemetry::build_channel() != "production" {
        let tag = crate::updates::latest_canary_tag(Duration::from_secs(15))
            .await
            .with_context(|| {
                format!("Could not find the latest canary build to install on '{host}'")
            })?;
        install_canary_orx(target, host, &paths.binary, &tag).await?;
    } else {
        let cargo = crate::jobs::ssh::sh_quote(&cargo);
        let version = env!("CARGO_PKG_VERSION");
        let installer = remote_installer(version);
        let command = remote_login_orx_cmd(&format!("export CARGO_HOME={cargo}; {installer}"));
        crate::jobs::ssh::direct_run(target, &command, None)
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

pub(crate) fn remote_installer(version: &str) -> String {
    format!(
        "curl --proto '=https' --tlsv1.2 -LsSf {}/releases/download/v{version}/openresearch-cli-installer.sh | sh",
        crate::updates::REPO_URL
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

async fn install_canary_orx(target: &SshTarget, host: &str, binary: &str, tag: &str) -> Result<()> {
    if let RemoteOrxProbe::Trusted(orx) = probe_remote_orx_path(target, host, binary).await? {
        if orx.build_id.as_deref() == Some(tag) {
            return Ok(());
        }
    }

    let command = remote_orx_cmd(&format!(
        "printf '{REMOTE_UNAME_MARKER}%s\\n' \"$(uname -sm)\""
    ));
    let output = crate::jobs::ssh::direct_run(target, &command, None)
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

    let url = crate::updates::canary_cli_url(tag, triple);
    let sha256 = match crate::updates::published_sha256(&url).await? {
        Some(sha256) => sha256,
        None => {
            let reference = crate::updates::canary_cli_url(tag, CANARY_REFERENCE_TARGET);
            let published = reference != url
                && crate::updates::published_sha256(&reference)
                    .await?
                    .is_some();
            return Err(canary_cli_missing(host, tag, triple, published));
        }
    };

    let command = remote_login_orx_cmd(&canary_cli_installer(&url, &sha256, binary)?);
    let output = crate::jobs::ssh::direct_run(target, &command, None)
        .await
        .map_err(|error| anyhow!("Could not install OpenResearch on '{host}': {error}"))?;
    canary_install_result(host, &url, &sha256, binary, &output)
}

fn canary_cli_missing(
    host: &str,
    tag: &str,
    triple: &str,
    build_published: bool,
) -> crate::error::Error {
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
    let url = crate::jobs::ssh::sh_quote(url);
    let sha256 = crate::jobs::ssh::sh_quote(sha256);
    let binary = crate::jobs::ssh::sh_quote(binary);
    let staged = crate::jobs::ssh::sh_quote(&posix_join(&dir, ".orx-install"));
    let dir = crate::jobs::ssh::sh_quote(&dir);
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
         {{ mkdir -p {dir} && staged=$(mktemp {staged}.XXXXXX) && cat \"$tmp/orx\" > \"$staged\" && chmod 755 \"$staged\" && mv -f \"$staged\" {binary}; }} 2>\"$tmp/err\" \
         || {{ [ -z \"$staged\" ] || rm -f \"$staged\"; report write \"$(tail -n 1 \"$tmp/err\")\"; }}; \
         report ok"
    ))
}

fn canary_install_result(
    host: &str,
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
    let (_, data, cache) = validated_roots(paths)?;
    Ok(remote_orx_cmd(&format!(
        "export ORX_DATA_DIR={} ORX_CACHE_DIR={}; exec {} remote-host {operation}",
        crate::jobs::ssh::sh_quote(&data),
        crate::jobs::ssh::sh_quote(&cache),
        crate::jobs::ssh::sh_quote(path),
    )))
}

fn remote_attach_cmd(path: &str, instance_id: &str, paths: &RemoteInstallPaths) -> Result<String> {
    remote_host_cmd(
        path,
        paths,
        &format!(
            "attach --expected-instance {}",
            crate::jobs::ssh::sh_quote(instance_id)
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
) -> Result<Option<(HostDescriptor, crate::commands::remote_host::StopPreview)>> {
    let command = format!(
        "{} 2>/dev/null || true",
        remote_host_cmd(path, paths, "status")?
    );
    let output = crate::jobs::ssh::direct_run(target, &command, None).await?;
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
                crate::jobs::ssh::sh_quote(instance)
            )
        },
    );
    let command = remote_host_cmd(path, paths, &operation)?;
    let output = retry_busy_host(|| crate::jobs::ssh::direct_run(target, &command, None)).await?;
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
    format!("sh -c {}", crate::jobs::ssh::sh_quote(&body))
}

pub(crate) fn remote_login_orx_cmd(cmd: &str) -> String {
    let body = format!(r#"export PATH="{REMOTE_ORX_PATH}:$PATH"; {cmd}"#);
    let login_command = format!("exec /bin/sh -c {}", crate::jobs::ssh::sh_quote(&body));
    let outer = format!(
        "exec \"${{SHELL:-/bin/sh}}\" -ilc {}",
        crate::jobs::ssh::sh_quote(&login_command)
    );
    format!("sh -c {}", crate::jobs::ssh::sh_quote(&outer))
}

pub(crate) fn forward_spec(local_port: u16, remote_port: u16) -> String {
    format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}")
}

pub(crate) fn ssh_forward_command(
    target: &SshTarget,
    forward: &str,
    remote_cmd: &str,
) -> Result<Command> {
    let mut cmd = crate::process::tokio_command("ssh");
    cmd.env("ORX_SSH_PROBE", "1");
    cmd.args(crate::jobs::ssh::forward_args(target, forward, remote_cmd)?)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    Ok(cmd)
}

pub(crate) fn ssh_spawn_error(error: std::io::Error, purpose: &str) -> crate::error::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        anyhow!("`ssh` not found on PATH — {purpose} needs the OpenSSH client.")
    } else {
        anyhow!("Could not run ssh: {error}")
    }
}
