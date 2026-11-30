//! `orx up --remote <host>` — run `orx up` on a remote box and forward it here.
//!
//! This is the laptop-side half of remote access. Unlike a bare `orx up` on a
//! box you SSH'd into (which can only *print* an `ssh -L` command — see
//! `crate::remote`), here orx owns the SSH client, so it can set up the local
//! forward itself: it starts `orx up` on the remote, tunnels the port to this
//! machine, waits for the server to come up, and opens the browser.
//!
//! Transport is the `ssh` binary with the same multiplexing/BatchMode options
//! the SSH job backend uses (`crate::jobs::ssh`); auth is the user's own
//! `~/.ssh/config` + agent/keys — orx never reads a key.

#![expect(
    clippy::let_underscore_must_use,
    clippy::map_err_ignore,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]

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
    ControlResponse, HostDescriptor, ATTACHED_MARKER, CONTROL_PROTOCOL, HOST_MARKER,
    HOST_NOT_RESPONDING,
};
use crate::error::{anyhow, Result};
use crate::jobs::ssh::{HostKeyPolicy, SshTarget};
use crate::{browser, UpArgs};

/// How long to wait for the remote server to answer through the forward.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(60);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const PREPARE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The level of the remote API this build serves, which only grows from
/// [`MIN_DASHBOARD_PROTOCOL`] on. Bump it when the UI must know a route exists before calling it.
pub(crate) const DASHBOARD_PROTOCOL: u32 = 9;
/// The oldest remote API this laptop drives; every server from it on keeps each route and field it shipped.
const MIN_DASHBOARD_PROTOCOL: u32 = 8;

fn drivable(protocol: Option<u32>) -> bool {
    protocol.is_some_and(|protocol| protocol >= MIN_DASHBOARD_PROTOCOL)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RemoteSessionStatus {
    Connecting,
    NeedsInstall,
    NeedsUpdate,
    Applying,
    Connected,
    /// Connected and usable while this computer's build installs beside the running host.
    Updating,
    Reconnecting,
    Restarting,
    Disconnected,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteUiPreferences {
    pub theme: Option<String>,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteSessionInfo {
    pub id: String,
    pub host: String,
    pub user: Option<String>,
    pub status: RemoteSessionStatus,
    pub version: Option<String>,
    /// The remote's `orx version --build-id`: its version, or its canary tag.
    pub build_id: Option<String>,
    pub dashboard_protocol: Option<u32>,
    pub gateway_url: String,
    pub error: Option<String>,
    /// The repair command the dashboard can offer to run on the host when the
    /// current error is a permission rejection `chmod` can address.
    pub repair_command: Option<String>,
    pub install_paths: Option<RemoteInstallPathsInfo>,
    pub ui_preferences: RemoteUiPreferences,
    pub can_start_new_host: bool,
    /// The host runs a build older than this computer's, which can install its own there.
    pub update_available: bool,
}

impl RemoteSessionInfo {
    fn set_build(&mut self, version: &str, build_id: Option<&str>, protocol: Option<u32>) {
        self.version = Some(version.into());
        self.build_id = build_id.map(Into::into);
        self.dashboard_protocol = protocol;
        self.update_available = crate::telemetry::build_channel() == "production"
            && crate::updates::build_is_newer(
                (
                    &crate::updates::current_version(),
                    crate::updates::current_build_id(),
                ),
                version,
                build_id,
            );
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

struct RemoteSession {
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
            dashboard_protocol: None,
            gateway_url: format!("http://127.0.0.1:{port}"),
            error: None,
            repair_command: None,
            install_paths: None,
            ui_preferences: preferences,
            can_start_new_host: false,
            update_available: false,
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
            // One unreadable session must not keep the others, or the server, from starting.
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
        install_and_connect(self.session(id).await?, None).await
    }

    pub(crate) async fn disconnect(&self, id: &str) -> Result<RemoteSessionInfo> {
        let session = self.session(id).await?;
        disconnect_session(&session).await?;
        let info = session.info.read().await.clone();
        Ok(info)
    }

    /// Closes the host's session, if any, and drops it from the list.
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

async fn prepare_remote_session(session: Arc<RemoteSession>, generation: u64) {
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
}

fn protocol_too_old(
    host: &str,
    build_id: Option<&str>,
    version: &str,
    protocol: Option<u32>,
) -> String {
    let build = build_id.unwrap_or(version);
    let theirs = protocol.map_or("an unknown dashboard protocol".into(), |protocol| {
        format!("dashboard protocol {protocol}")
    });
    format!(
        "'{host}' runs OpenResearch {build} ({theirs}), too old for this computer's {}, which needs dashboard protocol {MIN_DASHBOARD_PROTOCOL} or newer. Reconnect it in the local dashboard (`orx up`) and choose Update; its running work is kept.",
        crate::updates::current_build_id()
    )
}

async fn prepare_remote_session_inner(session: Arc<RemoteSession>, generation: u64) {
    let _operation = session.operation.lock().await;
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
            let guidance = (crate::telemetry::build_channel() != "production").then(|| {
                "This development build cannot install an unreleased public version. Build this branch for the remote machine and place the binary at the path shown below."
                    .to_string()
            });
            update_session_if_current(&session, generation, |info| {
                info.status = RemoteSessionStatus::NeedsInstall;
                info.error = guidance;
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
    let descriptor = if let Some(descriptor) = running {
        if expected_instance
            .as_deref()
            .is_some_and(|expected| expected != descriptor.instance_id)
        {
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
        descriptor
    } else {
        let protocol =
            match remote_dashboard_protocol(&session.target, &host, &remote_orx.path).await {
                Ok(protocol) => protocol,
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
        if !drivable(protocol) {
            let mut update_paths = paths.clone();
            update_paths.binary = remote_orx.path.clone();
            let message = (crate::telemetry::build_channel() != "production").then(|| {
                "This development build cannot install an unreleased public version. Build this branch for the remote machine and replace the binary at the path shown below."
                    .to_string()
            });
            update_session_if_current(&session, generation, |info| {
                info.status = RemoteSessionStatus::NeedsUpdate;
                info.error = message;
                info.set_build(
                    &remote_orx.version,
                    remote_orx.build_id.as_deref(),
                    protocol,
                );
                info.install_paths = Some((&update_paths).into());
            })
            .await;
            return;
        }
        match ensure_remote_host(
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
        }
    };
    if !set_expected_instance_if_current(&session, generation, descriptor.instance_id.clone()) {
        return;
    }
    let protocol = Some(descriptor.dashboard_protocol);
    if !update_session_if_current(&session, generation, |info| {
        info.set_build(
            &descriptor.version,
            descriptor.build_id.as_deref(),
            protocol,
        );
    })
    .await
    {
        return;
    }
    if descriptor.control_protocol < CONTROL_PROTOCOL {
        update_session_if_current(&session, generation, |info| {
            info.status = RemoteSessionStatus::NeedsUpdate;
            info.install_paths = None;
            info.update_available = false;
            info.error = Some(format!(
                "'{host}' runs OpenResearch {}, which cannot restart into an update. Stop it before updating.",
                descriptor.build_id.as_deref().unwrap_or(&descriptor.version)
            ));
        })
        .await;
        return;
    }
    if !drivable(protocol) {
        let message = (crate::telemetry::build_channel() != "production").then(|| "Build this branch for the remote machine and replace its OpenResearch binary, then reconnect.".into());
        update_session_if_current(&session, generation, |info| {
            info.status = RemoteSessionStatus::NeedsUpdate;
            info.error = message;
            let mut update_paths = paths.clone();
            update_paths.binary = remote_orx.path.clone();
            info.install_paths = Some((&update_paths).into());
        })
        .await;
        return;
    }
    update_session_if_current(&session, generation, |info| {
        info.install_paths = None;
        info.can_start_new_host = false;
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
}

/// Installs this computer's build on the host, then connects to it. `requested` names the paths
/// for a first install; an update keeps the host's binary path and storage.
async fn install_and_connect(
    session: Arc<RemoteSession>,
    requested: Option<RemoteInstallPathsInfo>,
) -> Result<RemoteSessionInfo> {
    let _operation = session.operation.lock().await;
    let (previous, update_available, gated_binary, host) = {
        let info = session.info.read().await;
        (
            info.status,
            info.update_available,
            info.install_paths
                .as_ref()
                .map(|paths| paths.binary.clone()),
            info.host.clone(),
        )
    };
    let live = previous == RemoteSessionStatus::Connected;
    if !matches!(
        previous,
        RemoteSessionStatus::NeedsInstall | RemoteSessionStatus::NeedsUpdate
    ) && !(live && update_available)
    {
        return Ok(session.info.read().await.clone());
    }
    if crate::telemetry::build_channel() != "production" {
        return Err(anyhow!(
            "This development build cannot install an unreleased remote protocol. Build this branch for the remote machine and place the binary at the selected path."
        ));
    }
    let update_binary = match previous {
        RemoteSessionStatus::NeedsUpdate => Some(gated_binary.ok_or_else(|| {
            anyhow!("Reconnect to check the remote install path before updating.")
        })?),
        RemoteSessionStatus::Connected => Some(
            find_remote_orx(&session.target, &host)
                .await?
                .ok_or_else(|| {
                    anyhow!(
                        "OpenResearch is no longer installed on '{host}'. Reconnect to install it."
                    )
                })?
                .path,
        ),
        _ => None,
    };
    let requested = match (&update_binary, requested) {
        (None, None) => return Err(anyhow!("Choose where to install OpenResearch on '{host}'.")),
        (_, requested) => requested,
    };
    let generation = if live {
        session.generation.load(Ordering::SeqCst)
    } else {
        advance_generation(&session, false)
    };
    {
        let mut info = session.info.write().await;
        // The connection may have dropped while the binary was found.
        if session.generation.load(Ordering::SeqCst) != generation
            || live && info.status != previous
        {
            return Ok(info.clone());
        }
        info.status = if live {
            RemoteSessionStatus::Updating
        } else {
            RemoteSessionStatus::Applying
        };
        info.error = None;
        info.repair_command = None;
    }
    let result = tokio::time::timeout(INSTALL_TIMEOUT, async {
        let current = remote_install_paths(&session.target, &host).await?;
        let paths = install_paths_for_request(current, requested, update_binary);
        save_remote_install_paths(&session.target, &host, &paths).await?;
        let remote_orx = install_remote_orx(&session.target, &host, &paths).await?;
        let protocol = remote_dashboard_protocol(&session.target, &host, &remote_orx.path).await?;
        if !drivable(protocol) {
            return Err(anyhow!(
                "After installing, OpenResearch at {} on '{host}' is still too old for this computer. Replace that binary and try again.",
                remote_orx.path
            ));
        }
        Ok::<_, crate::error::Error>((paths, remote_orx, protocol))
    })
    .await
    .map_err(|_| anyhow!("Timed out installing OpenResearch on '{host}'."))
    .and_then(|result| result);
    let (paths, remote_orx, protocol) = match result {
        Ok(result) => result,
        Err(error) => {
            let repair_command = repair_command_for(&error);
            update_session_if_current(&session, generation, |info| {
                // A failed update leaves the running host, and this connection to it, as they were.
                if live {
                    if info.status == RemoteSessionStatus::Updating {
                        info.status = RemoteSessionStatus::Connected;
                    }
                    return;
                }
                info.status = RemoteSessionStatus::Disconnected;
                info.error = Some(error.to_string());
                info.repair_command = repair_command;
            })
            .await;
            return Err(error);
        }
    };
    if session.generation.load(Ordering::SeqCst) != generation {
        return Ok(session.info.read().await.clone());
    }
    {
        let mut info = session.info.write().await;
        if session.generation.load(Ordering::SeqCst) != generation {
            return Ok(info.clone());
        }
        info.set_build(
            &remote_orx.version,
            remote_orx.build_id.as_deref(),
            protocol,
        );
        info.install_paths = None;
    }
    // From here the host restarts, so the old connection must stop reporting on it.
    let generation = if live {
        let generation = advance_generation(&session, false);
        if let Some(control) = session.connection.lock().await.take() {
            stop_connection(control).await;
        }
        *session.route.write().await = None;
        generation
    } else {
        generation
    };
    let expected = session.expected_instance.read().unwrap().clone();
    let result = async {
        if let Some(instance) = &expected {
            let operation = format!(
                "restart --expected-instance {}",
                crate::jobs::ssh::sh_quote(instance)
            );
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Restarting,
                None,
            )
            .await;
            crate::jobs::ssh::direct_run(
                &session.target,
                &remote_host_cmd(&remote_orx.path, &paths, &operation)?,
                None,
            )
            .await?;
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
            set_session_state_if_current(
                &session,
                generation,
                RemoteSessionStatus::Disconnected,
                Some(error.to_string()),
            )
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
    let protocol = Some(descriptor.dashboard_protocol);
    if descriptor.control_protocol < CONTROL_PROTOCOL {
        return ConnectionEnd::Terminal(format!(
            "'{}' runs OpenResearch {}, which cannot restart into an update. Stop it before updating.",
            session.info.read().await.host,
            descriptor.build_id.as_deref().unwrap_or(&descriptor.version)
        ));
    }
    if !drivable(protocol) {
        return ConnectionEnd::Terminal(protocol_too_old(
            &session.info.read().await.host,
            descriptor.build_id.as_deref(),
            &descriptor.version,
            protocol,
        ));
    }
    // Another computer may have updated the host since this one last attached.
    update_session_if_current(session, generation, |info| {
        info.set_build(
            &descriptor.version,
            descriptor.build_id.as_deref(),
            protocol,
        );
    })
    .await;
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
#[expect(
    clippy::disallowed_methods,
    reason = "ORX-871: existing discards not yet triaged; remove when this module is cleaned up"
)]
async fn forward_alphaxiv(
    client: &reqwest::Client,
    host: &str,
    port: u16,
    token: &str,
) -> std::convert::Infallible {
    let url = format!("http://127.0.0.1:{port}/_orx/alphaxiv");
    // What the host last answered for; unknown until the first answer.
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
                        // An older host answers its dashboard page.
                        if status.is_success()
                            && status != StatusCode::NO_CONTENT
                            && access.is_some()
                        {
                            eprintln!("orx: OpenResearch on {host} can't use this laptop's alphaXiv sign-in. Update it so its agents can read your alphaXiv library.");
                        } else if !status.is_success() {
                            let error = response.text().await.unwrap_or_default();
                            eprintln!("orx: {host} refused this laptop's alphaXiv sign-in ({status}): {error}");
                        }
                        // A host that failed on its side is asked again.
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
    // A busy host that misses the control timeout is still running; give it another chance.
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
    let protocol = health
        .get("dashboardProtocol")
        .and_then(serde_json::Value::as_u64)
        .and_then(|protocol| u32::try_from(protocol).ok());
    if !drivable(protocol) {
        return Err(ConnectionEnd::Terminal(protocol_too_old(
            host, None, version, protocol,
        )));
    }
    if health.get("instanceId").and_then(serde_json::Value::as_str)
        != Some(expected.instance_id.as_str())
    {
        return Err(ConnectionEnd::Terminal(format!(
            "A different OpenResearch host is running on {host}. Start a new connection explicitly."
        )));
    }
    if version != expected.version {
        return Err(ConnectionEnd::Terminal(format!(
            "'{host}' changed from OpenResearch {} to {version} while connecting. Reconnect from the local dashboard.",
            expected.version
        )));
    }
    Ok(())
}

fn gateway_router(session: Arc<RemoteSession>) -> Router {
    workspace_router(session)
        .layer(middleware::from_fn(super::up::track_active))
        .layer(middleware::from_fn(gateway_loopback_guard))
}

fn workspace_router(session: Arc<RemoteSession>) -> Router {
    Router::new()
        .route("/_orx/runtime", get(gateway_runtime))
        .route(
            "/api/account/openresearch",
            get(super::up::compute_settings::openresearch_account),
        )
        .route(
            "/api/settings/openresearch/logout",
            post(super::up::compute_settings::openresearch_logout),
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
        .route("/api/alphaxiv/papers", get(super::up::alphaxiv_papers))
        .route("/_orx/ssh/connect", get(gateway_ssh_connect))
        .route("/_orx/ssh/repair", get(gateway_ssh_repair))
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
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(session)
}

async fn gateway_ssh_connect(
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

async fn gateway_ssh_repair(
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
    // The command stays server-derived: the client only asks for it to run.
    super::up::ssh_run_to_target(headers, ws, host, session.target.clone(), command).await
}

/// Who may reach `orx up`: its own machine, or with `--host 0.0.0.0` its private network too.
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

/// Loopback, RFC 1918, link-local and CGNAT (Tailscale) IPv4; a LAN bind is `0.0.0.0` only.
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

async fn gateway_runtime(State(session): State<Arc<RemoteSession>>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "kind": "ssh",
        "version": env!("CARGO_PKG_VERSION"),
        "buildChannel": crate::telemetry::build_channel(),
        // Read by older dashboards, which stay open across a laptop's update.
        "dashboardProtocol": DASHBOARD_PROTOCOL,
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
    match install_and_connect(session, None).await {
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
    Json(request): Json<crate::commands::remote_host::StopRequest>,
) -> Response {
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
    (status, Json(serde_json::json!({ "error": error }))).into_response()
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
        .map(|value| value.as_str())
        .unwrap_or("/");
    let url = format!("{origin}{path}");
    let method = request.method().clone();
    // A shared project upload streams past the JSON request cap; the dashboard bounds it.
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
            RemoteSessionStatus::NeedsUpdate => {
                return Err(anyhow!(current.error.unwrap_or_else(|| protocol_too_old(
                    host,
                    current.build_id.as_deref(),
                    current.version.as_deref().unwrap_or("unknown"),
                    current.dashboard_protocol,
                ))));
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
    /// `None` for a binary too old to report one.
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

/// What the remote trust probe found at one candidate path.
enum RemoteOrxProbe {
    /// Nothing executable there, or the candidate vanished mid-check.
    Missing,
    /// A binary that passed the ownership and permission checks.
    Trusted(RemoteOrx),
    /// A binary that exists but may not be executed; the reason it was refused.
    Rejected(RemoteOrxRejection),
}

/// A remote `orx` candidate the probe refused to run, with the remote-reported
/// reasons so the diagnostic can name the offending paths.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteOrxRejection {
    path: String,
    /// Not owned by the remote user or root.
    not_owned: bool,
    /// Group- or world-writable paths (the binary and/or its directory).
    writable: Vec<String>,
}

impl RemoteOrxRejection {
    /// The `chmod` that clears every writable entry, when the rejection is one
    /// chmod can address. Ownership problems still need a manual repair.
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

/// The rejection packaged as an error so the repair command travels with the
/// diagnostic to the session state that reports it.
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
    // Multiple path records mean a newline split the path; no fragment is safe to repair.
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

/// Explain a refused `orx` candidate: what is wrong, how to inspect it, and
/// that fixing ownership or permissions is an explicit manual step — a shared
/// install directory is never modified automatically.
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

/// The parent directory of a path on the *remote* machine, checked as a string: the remote
/// is POSIX, and Windows `Path` rules would reject it or rejoin it with backslashes.
fn storage_root(path: &str, filename: &str, label: &str) -> Result<String> {
    // Only `..` is refused; an interior `.` (which a probe can report) was always allowed.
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

/// An empty remainder from `rsplit_once` is the root itself.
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
    let data = storage_root(&paths.database, "orx.db", "Database")?;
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
         printf '{}%s\n{}%s/bin/orx\n{}%s/orx.db\n{}%s/repos\n{}%s/openresearch/settings.json\n' \
         \"$(id -un)\" \"$(abs_path \"$cargo_root\")\" \"$(abs_path \"$data_root\")\" \
         \"$(abs_path \"$cache_root\")\" \"$(abs_path \"$settings_root\")\"",
        REMOTE_USER_MARKER,
        REMOTE_INSTALL_PATH_MARKER,
        REMOTE_DATABASE_PATH_MARKER,
        REMOTE_CACHE_PATH_MARKER,
        REMOTE_SETTINGS_PATH_MARKER,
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
            paths.database = posix_join(data, "orx.db");
        }
    }
    if let Some(cache) = settings.get("cacheDir").and_then(|value| value.as_str()) {
        if is_posix_absolute(cache) {
            paths.cache = posix_join(cache, "repos");
        }
    }
    paths
}

/// Resolve the authenticated remote user's existing binary once, then launch
/// that exact path so a different non-interactive PATH cannot select another.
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

/// The remote trust probe shared by discovery and explicit-path checks.
/// `resolve_candidate` assigns the candidate path to `p`. For a candidate that
/// may be executed it prints the PATH/VERSION markers; for one that exists but
/// fails the ownership/permission checks it prints REJECTED markers instead —
/// the binary is never run, but the rejection reaches the user instead of
/// looking like "no binary installed".
///
/// Every value is emitted line-by-line through `orx_probe_emit`, which puts the
/// marker in front of *each* output line. A candidate path containing a newline
/// (a file an attacker could plant in a shared directory) therefore produces
/// extra marker-prefixed lines rather than raw lines that could forge a
/// trusted PATH/VERSION result.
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
         printf '%s\\n' \"$p\" | orx_probe_emit '{}'; \
         printf '%s\\n' \"$v\" | orx_probe_emit '{}'; \
         printf '%s\\n' \"$b\" | orx_probe_emit '{}'; \
         else \
         printf '%s\\n' \"$p\" | orx_probe_emit '{}'; \
         if [ -z \"$owner\" ]; then printf '%s\\n' \"$p\" | orx_probe_emit '{}'; fi; \
         if [ -n \"$unsafe\" ]; then \
         printf '%s\\n' \"$unsafe\" | orx_probe_emit '{}'; \
         fi; fi; fi",
        REMOTE_PATH_MARKER,
        REMOTE_VERSION_MARKER,
        REMOTE_BUILD_MARKER,
        REMOTE_REJECTED_MARKER,
        REMOTE_REJECTED_OWNER_MARKER,
        REMOTE_REJECTED_WRITABLE_MARKER,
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
    // A canary keeps the stable version number but may speak a newer protocol,
    // so it installs its own build rather than the release with that number.
    if let Some(tag) = option_env!("ORX_DESKTOP_CANARY_TAG") {
        install_canary_orx(target, host, &paths.binary, tag).await?;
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

/// The canary CLI target every canary publishes, so its absence means the
/// whole build is gone.
const CANARY_REFERENCE_TARGET: &str = "x86_64-unknown-linux-musl";

/// The canary CLI archive for a remote's `uname -sm`.
fn canary_cli_target(uname: &str) -> Option<&'static str> {
    match uname.split_whitespace().collect::<Vec<_>>()[..] {
        ["Linux", "x86_64"] => Some("x86_64-unknown-linux-musl"),
        ["Linux", "aarch64" | "arm64"] => Some("aarch64-unknown-linux-musl"),
        ["Darwin", "x86_64"] => Some("x86_64-apple-darwin"),
        ["Darwin", "arm64"] => Some("aarch64-apple-darwin"),
        _ => None,
    }
}

/// Install canary `tag`'s own headless `orx` at `binary`, unless it is already there.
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

/// Turn the `--remote` value into an [`SshTarget`], supporting a trailing
/// `:PORT` so boxes on a non-standard SSH port (RunPod / openresearch dev nodes,
/// reached as `root@1.2.3.4:38455`) work with no `~/.ssh/config` entry.
///
/// - `alias` / `user@host` (no port) → a bare alias: `~/.ssh/config` alone
///   decides everything, exactly as before.
/// - `user@<hostname>:PORT` → `-p PORT` only; the user's own config/known_hosts
///   still govern host-key checking, since a name they typed may be one they've
///   pinned. We must not silently weaken verification for it.
/// - `user@<ip>:PORT` → `-p PORT` plus `StrictHostKeyChecking=accept-new`
///   (trust-on-first-use against the real `known_hosts`). A raw IP is the
///   freshly-provisioned-box case (RunPod/openresearch): nothing is pinned yet,
///   so first-use auto-accept lets `orx up --remote` connect without a prompt,
///   while a later key change is still caught. Caveat: if a provider recycles
///   that IP:port onto a *different* box, the pin now mismatches and ssh refuses
///   until the user runs `ssh-keygen -R`; that loud failure is the safe choice
///   over silently trusting whatever answers.
///
/// A trailing `:PORT` is only recognized when it's `1..=65535` and the address
/// isn't a raw (unbracketed) IPv6 literal — so IPv6 hosts and aliases containing
/// colons are left untouched rather than mis-split into host + bogus port.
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

/// `(host, PORT)` when `host` ends in `:<port>` with `port` in `1..=65535` and
/// `host` is not a raw (unbracketed) IPv6 literal. Returns `None` for aliases,
/// bare `user@host`, `host:0`, out-of-range ports, and `2001:db8::1`-style
/// addresses, so those keep their exact prior behavior instead of being
/// mis-parsed into a host + spurious port.
fn split_host_port(host: &str) -> Option<(String, u16)> {
    let (head, tail) = host.rsplit_once(':')?;
    // Reject if the port isn't purely numeric and in range (0 and >65535 are
    // not usable ports, so treat them as "no port here", not a silent -p 0).
    if tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = tail.parse::<u16>().ok().filter(|&p| p != 0)?;
    // Disambiguate IPv6: a `:` remaining in the host means the split colon was
    // *inside* an address (raw `2001:db8::1`, or an unclosed `[…`), not a port
    // separator. Only a bracketed literal (`[2001:db8::1]`) is a valid host half
    // here — mirroring how ssh requires brackets for an IPv6 host with a port.
    // Check the part *after* any `user@`, so `user@[::1]:2222` isn't mistaken for
    // an unbracketed literal (its `head` starts with `user@`, not `[`).
    let host_only = strip_user(head);
    let bracketed_v6 = host_only.starts_with('[') && host_only.ends_with(']');
    if host_only.contains(':') && !bracketed_v6 {
        return None;
    }
    Some((head.to_string(), port))
}

/// The host portion of a destination, dropping an optional leading `user@`.
fn strip_user(dest: &str) -> &str {
    dest.rsplit_once('@').map_or(dest, |(_, h)| h)
}

/// Whether `dest` (an alias or `user@host`) resolves to a bare IP literal — the
/// signal that this is a freshly-provisioned box (nothing pinned) rather than a
/// hostname the user may already trust. Strips an optional `user@` and matched
/// IPv6 brackets before parsing.
fn host_is_ip_literal(dest: &str) -> bool {
    use std::net::IpAddr;
    let host = strip_user(dest);
    // Strip brackets only as a matched pair, so a malformed one-sided `[…`
    // doesn't parse as an IP.
    let host = match (host.strip_prefix('['), host.strip_suffix(']')) {
        (Some(_), Some(_)) => &host[1..host.len() - 1],
        _ => host,
    };
    host.parse::<IpAddr>().is_ok()
}

/// Dirs prepended to the remote `PATH` so `orx` is found on a non-interactive
/// shell. These are *POSIX shell words* expanded on the remote (`$CARGO_HOME`,
/// `$HOME`), not locally — so they adapt to the remote user and a relocated
/// `CARGO_HOME`, whether that's `root` or `runpod`.
///
/// `${CARGO_HOME:-$HOME/.cargo}/bin` is where our installer lands `orx`
/// (dist-workspace.toml sets `install-path = "CARGO_HOME"`, i.e. `~/.cargo/bin`
/// unless the box overrides `$CARGO_HOME`); `$HOME/.local/bin` covers pip/uv-style
/// drops. The "not installed" error above names these as `~/.cargo/bin` and
/// `~/.local/bin` — keep the two in step.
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

/// A host that misses one control timeout is busy, not gone: ask again before reporting it.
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

async fn remote_dashboard_protocol(
    target: &SshTarget,
    host: &str,
    path: &str,
) -> Result<Option<u32>> {
    let path = crate::jobs::ssh::sh_quote(path);
    let command = remote_orx_cmd(&format!(
        "{path} version --dashboard-protocol 2>/dev/null || true"
    ));
    let output = crate::jobs::ssh::direct_run(target, &command, None)
        .await
        .map_err(|error| {
            anyhow!("Could not check OpenResearch compatibility on '{host}': {error}")
        })?;
    Ok(output.lines().find_map(|line| {
        line.strip_prefix("ORX_DASHBOARD_PROTOCOL=")
            .and_then(|value| value.parse().ok())
    }))
}

/// Wrap a remote command so `orx` is found even though ssh runs it in a shell
/// that skips the box's `~/.bashrc`/`~/.profile`, and so it runs under POSIX
/// `sh` regardless of the remote user's login shell.
///
/// Two problems this solves, both hit on real boxes:
/// 1. **PATH.** ssh runs the command non-interactively, so `~/.bashrc`/`~/.profile`
///    aren't sourced; on a minimal image (RunPod's Ubuntu, etc.) `orx`'s install
///    dir isn't on the default `PATH`, so a bare `command -v orx` / `orx up` fails
///    even when `which orx` works when you're logged in. We prepend
///    [`REMOTE_ORX_PATH`].
/// 2. **Login shell.** ssh runs the command under the remote user's *login* shell,
///    which may be csh/tcsh/fish — none of which understand `export VAR=val`. We
///    hand the whole POSIX body to `sh -c` so it's interpreted by `/bin/sh`
///    whatever the login shell is. (This mirrors how the job backends run their
///    payload through an explicit `bash`/`sh`, never the bare login shell.)
///
/// The PATH dirs are left as literal `$…`/`${…}` shell words for the *inner* `sh`
/// to expand on the remote, so they adapt to that box's user and `CARGO_HOME`.
fn remote_orx_cmd(cmd: &str) -> String {
    let body = format!(r#"export PATH="{REMOTE_ORX_PATH}:$PATH"; {cmd}"#);
    // `sh -c '<body>'`: the login shell sees three plain words and execs /bin/sh,
    // which parses the POSIX body. sh_quote wraps the body so its own quotes,
    // `$…`, and `;` reach `sh` intact rather than being eaten by the login shell.
    format!("sh -c {}", crate::jobs::ssh::sh_quote(&body))
}

/// Discover through the account's login environment, then hand the probe back
/// to POSIX sh so custom bash/zsh/fish startup syntax cannot change its meaning.
pub(crate) fn remote_login_orx_cmd(cmd: &str) -> String {
    let body = format!(r#"export PATH="{REMOTE_ORX_PATH}:$PATH"; {cmd}"#);
    let login_command = format!("exec /bin/sh -c {}", crate::jobs::ssh::sh_quote(&body));
    let outer = format!(
        "exec \"${{SHELL:-/bin/sh}}\" -ilc {}",
        crate::jobs::ssh::sh_quote(&login_command)
    );
    format!("sh -c {}", crate::jobs::ssh::sh_quote(&outer))
}

/// The `-L` forward value. Local bind pinned to `127.0.0.1` (see the call site).
pub(crate) fn forward_spec(local_port: u16, remote_port: u16) -> String {
    format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}")
}

/// Build `ssh <opts> -L <forward> -- <dest> <remote_cmd>` over the settings
/// ControlMaster, where the platform has one. The session launcher replaces
/// stdin with its credential pipe.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_paths() -> RemoteInstallPaths {
        RemoteInstallPaths {
            user: "me".into(),
            binary: "/home/me/.cargo/bin/orx".into(),
            database: "/home/me/.local/share/openresearch/orx.db".into(),
            cache: "/scratch/me/openresearch/repos".into(),
            settings: "/home/me/.config/openresearch/settings.json".into(),
        }
    }

    fn sample_session() -> RemoteSession {
        RemoteSession {
            target: parse_remote_target("example"),
            client: crate::net::loopback_client().build().unwrap(),
            info: RwLock::new(RemoteSessionInfo {
                id: "session".into(),
                host: "example".into(),
                user: None,
                status: RemoteSessionStatus::Connecting,
                version: None,
                build_id: None,
                dashboard_protocol: None,
                gateway_url: "http://127.0.0.1:1".into(),
                error: None,
                repair_command: None,
                install_paths: None,
                ui_preferences: RemoteUiPreferences::default(),
                can_start_new_host: false,
                update_available: false,
            }),
            route: RwLock::new(None),
            operation: Mutex::new(()),
            connection: Mutex::new(None),
            gateway_task: Mutex::new(None),
            generation: AtomicU64::new(0),
            dev_origin: None,
            expected_instance: std::sync::RwLock::new(None),
        }
    }

    #[tokio::test]
    async fn disconnect_reports_a_session_record_it_cannot_remove() {
        if !crate::config::in_test_child(&[]) {
            return;
        }
        let session = Arc::new(sample_session());
        let record = saved_sessions_dir().join("session.json");
        std::fs::create_dir_all(&record).unwrap();
        let error = disconnect_session(&session).await.unwrap_err().to_string();
        assert!(error.contains(record.to_str().unwrap()), "{error}");
        assert_eq!(
            session.info.read().await.status,
            RemoteSessionStatus::Disconnected
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn startup_restores_page_id_and_pins_the_previous_host() {
        use std::os::unix::fs::PermissionsExt as _;
        if !crate::config::in_test_child(&["PATH"]) {
            return;
        }
        let fakes = crate::store::data_dir().join("fake-ssh");
        std::fs::create_dir_all(&fakes).unwrap();
        let ssh = fakes.join("ssh");
        std::fs::write(&ssh, "#!/bin/sh\nexit 255\n").unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", &fakes);
        let session = sample_session();
        let id = uuid::Uuid::new_v4().to_string();
        session.info.write().await.id = id.clone();
        *session.expected_instance.write().unwrap() = Some("previous-instance".into());
        save_session(&session).await.unwrap();
        let manager = RemoteSessionManager::new();
        manager.restore().await.unwrap();
        let restored = manager.session(&id).await.unwrap();
        assert_eq!(
            restored.info.read().await.host,
            session.info.read().await.host
        );
        assert_eq!(
            restored.expected_instance.read().unwrap().as_deref(),
            Some("previous-instance")
        );
        let response = manager
            .serve_workspace(
                &id,
                Request::builder()
                    .uri(format!("/_orx/workspaces/{id}/_orx/runtime"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        manager.shutdown().await;
        assert!(!saved_sessions_dir().join(format!("{id}.json")).exists());
    }

    #[tokio::test]
    async fn workspace_routes_pin_the_session_token_and_rewrite_redirects() {
        let manager = RemoteSessionManager::new();
        let mut servers = Vec::new();
        for id in ["alpha", "beta"] {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let app = Router::new().fallback(move |request: Request| async move {
                assert_eq!(request.headers()[header::AUTHORIZATION], format!("Bearer {id}"));
                if request.uri().path() == "/api/redirect" {
                    return (StatusCode::FOUND, [(header::LOCATION, "/api/file?path=plot.png")]).into_response();
                }
                Json(serde_json::json!({ "machine": id, "path": request.uri().to_string(), "method": request.method().as_str() })).into_response()
            });
            servers.push(tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            }));
            let session = sample_session();
            session.info.write().await.id = id.into();
            *session.route.write().await = Some(UpstreamRoute {
                port,
                token: id.into(),
            });
            manager
                .registry
                .lock()
                .await
                .by_id
                .insert(id.into(), Arc::new(session));
        }

        for id in ["alpha", "beta", "alpha"] {
            let request = Request::builder()
                .method("POST")
                .uri(format!("/_orx/workspaces/{id}/api/same-id?value=1"))
                .header(header::HOST, "127.0.0.1:4791")
                .body(Body::empty())
                .unwrap();
            let response = manager.serve_workspace(id, request).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["machine"], id);
            assert_eq!(value["path"], "/api/same-id?value=1");
            assert_eq!(value["method"], "POST");
        }
        let redirect = manager
            .serve_workspace(
                "alpha",
                Request::builder()
                    .uri("/_orx/workspaces/alpha/api/redirect")
                    .header(header::HOST, "127.0.0.1:4791")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(
            redirect.headers()[header::LOCATION],
            "/_orx/workspaces/alpha/api/file?path=plot.png"
        );
        // The page can't reach the host's alphaXiv sign-in, which bears the session's token.
        let browser = manager
            .serve_workspace(
                "alpha",
                Request::builder()
                    .method("PUT")
                    .uri("/_orx/workspaces/alpha/_orx/alphaxiv")
                    .header(header::HOST, "127.0.0.1:4791")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await;
        let body = axum::body::to_bytes(browser.into_body(), 1 << 20)
            .await
            .unwrap();
        assert!(serde_json::from_slice::<serde_json::Value>(&body).is_err());
        let missing = manager
            .serve_workspace("missing", Request::new(Body::empty()))
            .await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        for server in servers {
            server.abort();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_attachment_keeps_the_hosts_alphaxiv_token_current() {
        if !crate::config::in_test_child(&["ALPHAXIV_API_URL", "ORX_TEST_SPEEDUP"]) {
            return;
        }
        // Ticks every 10 ms; a token is renewed with under a second left.
        std::env::set_var("ORX_TEST_SPEEDUP", "600");

        let refreshes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let issued = refreshes.clone();
        let alphaxiv = Router::new()
            .route(
                "/auth/oauth2/token",
                post(move || async move {
                    let n = issued.fetch_add(1, Ordering::SeqCst) + 1;
                    Json(serde_json::json!({
                        "access_token": format!("access-{n}"),
                        "refresh_token": format!("refresh-{n}"),
                        "expires_in": 3600,
                    }))
                }),
            )
            .route("/auth/oauth2/revoke", post(|| async {}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, alphaxiv).await.unwrap() });

        // A host recording what reaches it. `older` answers the way a host
        // without the route does, with its dashboard page; `flaky` fails its
        // first answer.
        let host = |mode: &'static str| async move {
            let (sender, received) = tokio::sync::mpsc::unbounded_channel();
            let failed = Arc::new(std::sync::atomic::AtomicBool::new(mode != "flaky"));
            let app = Router::new().route(
                "/_orx/alphaxiv",
                axum::routing::any(move |request: Request| {
                    let sender = sender.clone();
                    let failed = failed.clone();
                    async move {
                        let method = request.method().to_string();
                        let bearer = request.headers()[header::AUTHORIZATION]
                            .to_str()
                            .unwrap()
                            .to_owned();
                        let body = axum::body::to_bytes(request.into_body(), 1 << 16)
                            .await
                            .unwrap();
                        let access = serde_json::from_slice::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|body| Some(body["accessToken"].as_str()?.to_owned()))
                            .unwrap_or_default();
                        sender.send((method, bearer, access)).unwrap();
                        if mode == "older" {
                            "<!doctype html>".into_response()
                        } else if !failed.swap(true, Ordering::SeqCst) {
                            StatusCode::SERVICE_UNAVAILABLE.into_response()
                        } else {
                            StatusCode::NO_CONTENT.into_response()
                        }
                    }
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            (port, received)
        };
        async fn next(
            received: &mut tokio::sync::mpsc::UnboundedReceiver<(String, String, String)>,
        ) -> (String, String, String) {
            tokio::time::timeout(Duration::from_secs(10), received.recv())
                .await
                .unwrap()
                .unwrap()
        }
        let sign_in = |access: &str, expires_in_ms: i64| {
            let config = crate::config::config_dir();
            std::fs::create_dir_all(&config).unwrap();
            let tokens = serde_json::json!({
                "apiUrl": api,
                "accessToken": access,
                "refreshToken": "refresh-0",
                "expiresAtMs": crate::store::now_ms() + expires_in_ms,
            });
            // Whole, as orx writes it, so the forwarder never reads half a file.
            crate::local::git::atomic_write_with_mode(
                &config.join("alphaxiv.json"),
                tokens.to_string().as_bytes(),
                Some(0o600),
            )
            .unwrap();
        };
        let client = crate::net::loopback_client().build().unwrap();

        // Signed out at attach: whatever an earlier laptop left is withdrawn.
        let (port, mut received) = host("ok").await;
        let forwarding = tokio::spawn({
            let client = client.clone();
            async move { forward_alphaxiv(&client, "box", port, "attachment").await }
        });
        let (method, bearer, _) = next(&mut received).await;
        assert_eq!(
            (method.as_str(), bearer.as_str()),
            ("DELETE", "Bearer attachment")
        );

        // Signed in: the access token goes over, and only it.
        sign_in("access-0", 3_600_000);
        let (method, _, access) = next(&mut received).await;
        assert_eq!((method.as_str(), access.as_str()), ("PUT", "access-0"));
        // Close to expiry: renewed once on the laptop, and the renewal follows.
        sign_in("access-0", 500);
        let (_, _, access) = next(&mut received).await;
        assert_eq!(access, "access-1");
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
        // Signing out on the laptop signs the host out too.
        crate::alphaxiv::sign_out().await.unwrap();
        let (method, _, _) = next(&mut received).await;
        assert_eq!(method, "DELETE");
        forwarding.abort();

        // A host that failed to save is asked again with the same token.
        sign_in("access-a", 3_600_000);
        let (port, mut received) = host("flaky").await;
        let forwarding = tokio::spawn({
            let client = client.clone();
            async move { forward_alphaxiv(&client, "box", port, "attachment").await }
        });
        assert_eq!(next(&mut received).await.2, "access-a");
        assert_eq!(next(&mut received).await.2, "access-a");
        forwarding.abort();

        // An older host is told once per token and the attachment carries on.
        let (port, mut received) = host("older").await;
        let forwarding =
            tokio::spawn(async move { forward_alphaxiv(&client, "box", port, "attachment").await });
        assert_eq!(next(&mut received).await.2, "access-a");
        sign_in("access-b", 3_600_000);
        assert_eq!(next(&mut received).await.2, "access-b");
        assert!(!forwarding.is_finished());
        forwarding.abort();
    }

    #[tokio::test]
    async fn forgetting_a_host_closes_its_session_and_drops_it_from_the_list() {
        let manager = RemoteSessionManager::new();
        let session = Arc::new(sample_session());
        let gateway = tokio::spawn(std::future::pending::<()>());
        let gateway_ended = gateway.abort_handle();
        *session.gateway_task.lock().await = Some(gateway);
        {
            let mut registry = manager.registry.lock().await;
            registry.by_host.insert("example".into(), "session".into());
            registry.by_id.insert("session".into(), session.clone());
        }

        manager.forget("other").await.unwrap();
        assert_eq!(manager.list().await.len(), 1);

        manager.forget("example").await.unwrap();
        assert!(manager.list().await.is_empty());
        assert!(manager.get("session").await.is_none());
        assert!(matches!(
            session.info.read().await.status,
            RemoteSessionStatus::Disconnected
        ));
        tokio::task::yield_now().await;
        assert!(gateway_ended.is_finished());
    }

    #[test]
    fn stale_prepare_cannot_restore_a_cleared_expected_instance() {
        let session = sample_session();
        let stale = advance_generation(&session, false);
        let current = advance_generation(&session, true);

        assert!(!set_expected_instance_if_current(
            &session,
            stale,
            "stale".into()
        ));
        assert_eq!(session.generation.load(Ordering::SeqCst), current);
        assert_eq!(*session.expected_instance.read().unwrap(), None);
    }

    #[test]
    fn forward_and_remote_attach_use_the_daemon_port() {
        assert_eq!(forward_spec(4899, 4900), "127.0.0.1:4899:127.0.0.1:4900");
        let command =
            remote_attach_cmd("/home/me/.cargo/bin/orx", "instance-1", &sample_paths()).unwrap();
        assert!(command.contains("/home/me/.cargo/bin/orx"));
        assert!(command.contains("remote-host attach --expected-instance"));
        assert!(command.contains("instance-1"));
        assert!(command.contains("ORX_DATA_DIR="));
        assert!(command.contains("ORX_CACHE_DIR="));
    }

    #[test]
    fn reconnect_retries_transport_but_not_authentication_failures() {
        assert!(retryable_ssh_transport_error(
            "ssh ini failed (exit 255): Connection timed out"
        ));
        assert!(!retryable_ssh_transport_error(
            "ssh ini failed (exit 255): Permission denied (publickey)"
        ));
        assert!(!retryable_ssh_transport_error(
            "ssh ini failed (exit 1): expected host is no longer running"
        ));
        assert!(retryable_ssh_transport_error(
            "ssh ini failed (exit 1): orx remote-host: The persistent OpenResearch host is not responding. Try again in a moment."
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_host_is_asked_again_before_it_is_reported() {
        let busy = || anyhow!("ssh ini failed (exit 1): orx remote-host: {HOST_NOT_RESPONDING}");
        let mut calls = 0;
        let recovered = retry_busy_host(|| {
            calls += 1;
            let result = if calls < 3 { Err(busy()) } else { Ok(calls) };
            async move { result }
        })
        .await;
        assert_eq!(recovered.unwrap(), 3);

        let mut calls = 0;
        let stuck = retry_busy_host(|| {
            calls += 1;
            async move { Err::<(), _>(busy()) }
        })
        .await;
        assert!(stuck.unwrap_err().to_string().contains(HOST_NOT_RESPONDING));
        assert_eq!(calls, 3);

        let mut calls = 0;
        let gone = retry_busy_host(|| {
            calls += 1;
            async move {
                Err::<(), _>(anyhow!(
                    "The expected OpenResearch host is no longer running."
                ))
            }
        })
        .await;
        assert!(gone.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn missing_or_replaced_expected_host_can_be_restarted() {
        assert!(can_start_new_host(
            "The expected OpenResearch host is no longer running.",
            true
        ));
        assert!(can_start_new_host(
            "A different OpenResearch host is running on node-2.",
            true
        ));
        assert!(!can_start_new_host(
            "A different OpenResearch host is running on node-2.",
            false
        ));
    }

    #[test]
    fn a_host_too_old_to_drive_is_named_with_both_builds_and_the_fix() {
        let older = protocol_too_old("box", Some("canary-9"), "0.1.0", Some(7));
        assert!(older.contains("'box'"));
        assert!(older.contains("canary-9"));
        assert!(older.contains("protocol 7"));
        assert!(older.contains(crate::updates::current_build_id()));
        assert!(older.contains("choose Update"));

        let unknown = protocol_too_old("box", None, "0.1.0", None);
        assert!(unknown.contains("0.1.0"));
        assert!(unknown.contains("unknown dashboard protocol"));
    }

    #[tokio::test]
    async fn an_attachment_to_a_host_on_another_protocol_ends_with_the_cause() {
        let expected = HostDescriptor {
            instance_id: "instance".into(),
            restarting_until: None,
            hostname: "box".into(),
            port: 1,
            version: "9.9.9".into(),
            build_id: None,
            dashboard_protocol: DASHBOARD_PROTOCOL,
            control_protocol: CONTROL_PROTOCOL,
        };
        let health = |protocol: u32, instance: &'static str, version: &'static str| {
            let expected = expected.clone();
            async move {
                let app = Router::new().route(
                    "/api/health",
                    get(move || async move {
                        Json(serde_json::json!({
                            "ok": true,
                            "version": version,
                            "dashboardProtocol": protocol,
                            "instanceId": instance,
                        }))
                    }),
                );
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
                let client = crate::net::loopback_client().build().unwrap();
                authenticated_health(&client, "box", port, "token", &expected).await
            }
        };

        assert!(health(DASHBOARD_PROTOCOL, "instance", "9.9.9")
            .await
            .is_ok());

        assert!(
            health(DASHBOARD_PROTOCOL + 1, "instance", "9.9.9")
                .await
                .is_ok(),
            "a newer API keeps every route this laptop calls"
        );

        let Err(ConnectionEnd::Terminal(older)) =
            health(MIN_DASHBOARD_PROTOCOL - 1, "instance", "0.1.0").await
        else {
            panic!("a protocol below the floor must end the attachment");
        };
        assert!(
            older.contains("'box'") && older.contains("0.1.0") && older.contains("choose Update")
        );

        let Err(ConnectionEnd::Terminal(replaced)) =
            health(DASHBOARD_PROTOCOL, "other", "9.9.9").await
        else {
            panic!("another instance must end the attachment");
        };
        assert!(can_start_new_host(&replaced, true));

        let Err(ConnectionEnd::Terminal(changed)) =
            health(DASHBOARD_PROTOCOL, "instance", "9.9.10").await
        else {
            panic!("a changed version must end the attachment");
        };
        assert!(changed.contains("9.9.9") && changed.contains("9.9.10"));
    }

    #[test]
    fn framing_headers_do_not_block_same_origin_file_previews() {
        let html = secure_response(
            Response::builder()
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .body(Body::empty())
                .unwrap(),
        );
        assert_eq!(html.headers()["x-frame-options"], "DENY");

        let pdf = secure_response(
            Response::builder()
                .header(header::CONTENT_TYPE, "application/pdf")
                .body(Body::empty())
                .unwrap(),
        );
        assert!(!pdf.headers().contains_key("x-frame-options"));
        assert!(!pdf.headers().contains_key("content-security-policy"));
    }

    #[test]
    fn remote_orx_cmd_forces_posix_sh_and_keeps_expansions_literal() {
        let wrapped = remote_orx_cmd("orx up");
        // Runs under an explicit POSIX `sh -c`, not the remote's login shell —
        // so a csh/tcsh/fish login shell can't choke on `export VAR=val`.
        assert!(wrapped.starts_with("sh -c "));
        // The installer dir (CARGO_HOME-aware) and ~/.local/bin are both on PATH,
        // and every `$…`/`${…}` stays LITERAL for the *remote* sh to expand — so
        // it adapts to the box's user (root or `runpod`) and its CARGO_HOME. The
        // presence of the raw tokens proves nothing was expanded on the laptop.
        assert!(wrapped.contains("${CARGO_HOME:-$HOME/.cargo}/bin"));
        assert!(wrapped.contains("$HOME/.local/bin"));
        assert!(wrapped.contains("orx up"));
    }

    #[test]
    fn discovery_probe_is_also_wrapped() {
        let probe = remote_login_orx_cmd("command -v orx");
        assert!(probe.starts_with("sh -c "));
        assert!(probe.contains("${SHELL:-/bin/sh}"));
        assert!(probe.contains("-ilc"));
        assert!(probe.contains("${CARGO_HOME:-$HOME/.cargo}/bin"));
        assert!(probe.contains("command -v orx"));
    }

    #[test]
    fn remote_install_uses_the_release_installer_in_the_login_environment() {
        let command = remote_login_orx_cmd(&remote_installer("1.2.3"));
        assert!(command.contains("openresearch-cli-installer.sh"));
        assert!(command.contains("/releases/download/v1.2.3/"));
        assert!(!command.contains("releases/latest"));
        assert!(command.contains("${CARGO_HOME:-$HOME/.cargo}/bin"));
    }

    #[test]
    fn loopback_hosts_are_narrow() {
        for host in [
            "localhost",
            "localhost:4791",
            "127.0.0.1:4791",
            "[::1]:4791",
        ] {
            assert!(host_allowed(host, Reach::Loopback), "{host}");
        }
        for host in [
            "example.com",
            "127.0.0.2.evil.test",
            "[2001:db8::1]:4791",
            "192.168.1.5:4791",
        ] {
            assert!(!host_allowed(host, Reach::Loopback), "{host}");
        }
    }

    #[test]
    fn lan_hosts_stay_private_and_literal() {
        for host in [
            "localhost:4791",
            "127.0.0.1:4791",
            "192.168.1.75:4791",
            "10.0.0.5",
            "172.16.3.4:4791",
            "100.92.54.38:4791",
            "169.254.1.1:4791",
        ] {
            assert!(host_allowed(host, Reach::Lan), "{host}");
        }
        for host in [
            "workstation.local:4791",
            "192.168.1.75.evil.test",
            "8.8.8.8:4791",
            "100.128.0.1:4791",
            "172.32.0.1:4791",
            "[fd7a:115c::1]:4791",
        ] {
            assert!(!host_allowed(host, Reach::Lan), "{host}");
        }
    }

    #[test]
    fn proxy_headers_strip_browser_credentials_and_connection_nominees() {
        let mut source = HeaderMap::new();
        source.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("browser secret"),
        );
        source.insert(header::COOKIE, HeaderValue::from_static("browser cookie"));
        source.insert(header::HOST, HeaderValue::from_static("127.0.0.1:5000"));
        source.insert(header::CONNECTION, HeaderValue::from_static("x-secret"));
        source.insert("x-secret", HeaderValue::from_static("remove me"));
        source.insert(
            header::REFERER,
            HeaderValue::from_static("http://127.0.0.1:5000/project"),
        );

        let headers = sanitized_request_headers(source, "http://127.0.0.1:6000", Some("session"));
        assert_eq!(
            headers.get(header::AUTHORIZATION).unwrap(),
            "Bearer session"
        );
        assert_eq!(
            headers.get(header::ORIGIN).unwrap(),
            "http://127.0.0.1:6000"
        );
        assert_eq!(
            headers.get(header::REFERER).unwrap(),
            "http://127.0.0.1:6000/"
        );
        assert!(!headers.contains_key(header::COOKIE));
        assert_eq!(headers.get(header::HOST).unwrap(), "127.0.0.1:6000");
        assert!(!headers.contains_key("x-secret"));
    }

    #[test]
    fn loopback_redirects_only_rewrite_the_selected_upstream_port() {
        assert_eq!(
            rewrite_loopback_location(
                "http://localhost:6000/project?p=1#files",
                "http://127.0.0.1:5000",
                "http://127.0.0.1:6000",
            )
            .as_deref(),
            Some("http://127.0.0.1:5000/project?p=1#files")
        );
        assert!(rewrite_loopback_location(
            "http://localhost:7000/project",
            "http://127.0.0.1:5000",
            "http://127.0.0.1:6000",
        )
        .is_none());
    }

    #[test]
    fn discovery_ignores_shell_noise_and_returns_the_exact_binary() {
        let found = parse_remote_orx(
            "welcome\nORX_REMOTE_PATH=/srv/users/me/bin/orx\nORX_REMOTE_VERSION=orx 1.2.3\n",
        )
        .unwrap();
        assert_eq!(found.path, "/srv/users/me/bin/orx");
        assert_eq!(found.version, "1.2.3");
        assert_eq!(found.build_id, None, "a binary too old to report its build");
    }

    #[test]
    fn canary_cli_targets_follow_uname() {
        for (uname, target) in [
            ("Linux x86_64", Some("x86_64-unknown-linux-musl")),
            ("Linux aarch64\n", Some("aarch64-unknown-linux-musl")),
            ("Darwin arm64", Some("aarch64-apple-darwin")),
            ("Darwin x86_64", Some("x86_64-apple-darwin")),
            ("Linux armv7l", None),
            ("Linux i686", None),
            ("FreeBSD amd64", None),
            ("Linux", None),
        ] {
            assert_eq!(canary_cli_target(uname), target, "{uname}");
        }
    }

    #[test]
    fn a_missing_canary_cli_says_whether_the_build_or_the_platform_is_gone() {
        let expired = canary_cli_missing("gpu", "canary-20261101.2", "aarch64-apple-darwin", false)
            .to_string();
        assert!(expired.contains("no longer available"), "{expired}");
        assert!(
            expired.contains("Update OpenResearch on this computer"),
            "{expired}"
        );

        let platform = canary_cli_missing("gpu", "canary-20261101.2", "aarch64-apple-darwin", true)
            .to_string();
        assert!(platform.contains("aarch64-apple-darwin"), "{platform}");
        assert!(platform.contains("stable releases"), "{platform}");
    }

    #[test]
    fn a_canary_install_without_a_report_is_not_success() {
        let error = canary_install_result("gpu", "https://x", "a", "/b/bin/orx", "welcome\n")
            .unwrap_err()
            .to_string();
        assert!(error.contains("without reporting a result"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn canary_installer_installs_only_the_verified_archive() {
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!("orx-canary-install-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let source = base.join("source");
        let fakes = base.join("fakes");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&fakes).unwrap();
        std::fs::write(source.join("orx"), "#!/bin/sh\necho canary\n").unwrap();
        std::fs::set_permissions(source.join("orx"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let archive = base.join("archive.tar.gz");
        let packed = crate::process::command("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("orx")
            .status()
            .unwrap();
        assert!(packed.success());
        let sha256 = format!("{:x}", Sha256::digest(std::fs::read(&archive).unwrap()));

        let curl = fakes.join("curl");
        std::fs::write(
            &curl,
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do [ \"$1\" = -o ] && out=$2; shift; done\n\
             if [ -n \"$ORX_TEST_CURL_FAILS\" ]; then echo 'curl: (22) The requested URL returned error: 404' >&2; exit 22; fi\n\
             cp \"$ORX_TEST_ARCHIVE\" \"$out\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();

        let url = "https://example.test/canary-20261112.3--OpenResearch-cli-x.tar.gz";
        let install = |sha256: &str, binary: &std::path::Path, curl_fails: bool| {
            let binary = binary.to_str().unwrap();
            let script = canary_cli_installer(url, sha256, binary).unwrap();
            let path = format!("{}:{}", fakes.display(), std::env::var("PATH").unwrap());
            let mut command = crate::process::command("sh");
            command
                .arg("-c")
                .arg(&script)
                .env("PATH", path)
                .env("ORX_TEST_ARCHIVE", &archive);
            if curl_fails {
                command.env("ORX_TEST_CURL_FAILS", "1");
            }
            let output = command.output().unwrap();
            assert!(output.status.success(), "{output:?}");
            canary_install_result(
                "gpu",
                url,
                sha256,
                binary,
                &String::from_utf8(output.stdout).unwrap(),
            )
        };

        let binary = base.join("home/.cargo/bin/orx");
        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, "old binary").unwrap();
        let mut running_image = std::fs::File::open(&binary).unwrap();
        install(&sha256, &binary, false).unwrap();
        let mut previous = String::new();
        std::io::Read::read_to_string(&mut running_image, &mut previous).unwrap();
        assert_eq!(previous, "old binary");
        assert_eq!(
            std::fs::read_to_string(&binary).unwrap(),
            "#!/bin/sh\necho canary\n"
        );
        assert_eq!(
            std::fs::metadata(&binary).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let leftovers: Vec<_> = std::fs::read_dir(binary.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, ["orx"]);

        std::fs::write(&binary, "previous").unwrap();
        let tampered = install(&"0".repeat(64), &binary, false)
            .unwrap_err()
            .to_string();
        assert!(
            tampered.contains("doesn't match its published checksum"),
            "{tampered}"
        );
        assert!(tampered.contains(&sha256), "{tampered}");
        assert_eq!(std::fs::read_to_string(&binary).unwrap(), "previous");

        let unreachable = install(&sha256, &binary, true).unwrap_err().to_string();
        assert!(
            unreachable.contains("'gpu' couldn't download"),
            "{unreachable}"
        );
        assert!(
            unreachable.contains(url) && unreachable.contains("404"),
            "{unreachable}"
        );
        assert_eq!(std::fs::read_to_string(&binary).unwrap(), "previous");

        std::fs::write(base.join("not-a-directory"), "").unwrap();
        let blocked = base.join("not-a-directory/bin/orx");
        let unwritable = install(&sha256, &blocked, false).unwrap_err().to_string();
        assert!(
            unwritable.contains("Couldn't install `orx` at"),
            "{unwritable}"
        );
        assert!(
            unwritable.contains(blocked.to_str().unwrap()),
            "{unwritable}"
        );

        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn discovery_reports_refused_candidates_with_the_reason() {
        let rejection = parse_remote_orx_rejection(
            "welcome\n\
             ORX_REMOTE_REJECTED=/srv/shared/bin/orx\n\
             ORX_REMOTE_REJECTED_WRITABLE=/srv/shared/bin\n",
        )
        .unwrap();
        assert_eq!(rejection.path, "/srv/shared/bin/orx");
        assert!(!rejection.not_owned);
        assert_eq!(rejection.writable, ["/srv/shared/bin".to_string()]);

        let rejection = parse_remote_orx_rejection(
            "ORX_REMOTE_REJECTED=/opt/orx\nORX_REMOTE_REJECTED_OWNER=/opt/orx\n",
        )
        .unwrap();
        assert!(rejection.not_owned);
        assert!(rejection.writable.is_empty());

        assert!(parse_remote_orx_rejection(
            "ORX_REMOTE_PATH=/srv/users/me/bin/orx\nORX_REMOTE_VERSION=orx 1.2.3\n"
        )
        .is_none());
        assert!(parse_remote_orx_rejection("garbage\n").is_none());

        let error = remote_orx_rejection_error(
            "example",
            &RemoteOrxRejection {
                path: "/srv/shared/bin/orx".into(),
                not_owned: false,
                writable: vec!["/srv/shared/bin".into()],
            },
        )
        .to_string();
        assert!(error.contains("/srv/shared/bin/orx"), "{error}");
        assert!(
            error.contains("/srv/shared/bin is group- or world-writable"),
            "{error}"
        );
        assert!(error.contains("chmod go-w"), "{error}");
    }

    #[test]
    fn probe_marks_refusals_without_running_the_binary() {
        let probe = remote_orx_probe("p=/candidate;");
        assert!(probe.contains("ORX_REMOTE_PATH="));
        assert!(probe.contains("ORX_REMOTE_REJECTED="));
        assert!(probe.contains("ORX_REMOTE_REJECTED_OWNER="));
        assert!(probe.contains("ORX_REMOTE_REJECTED_WRITABLE="));
        // `--version` runs the candidate: it must stay inside the trusted
        // branch, before the `else` that only reports the refusal.
        let version = probe.find("--version").unwrap();
        let refusal = probe.find("ORX_REMOTE_REJECTED=").unwrap();
        assert!(version < refusal);
    }

    #[test]
    fn rejection_markers_outrank_injected_trust_lines() {
        // A refused path can smuggle forged PATH/VERSION lines into the probe
        // output (e.g. inside a filename containing a newline); the rejection
        // must still win so the forged path is never executed.
        let output = "ORX_REMOTE_REJECTED=/srv/shared/orx\n\
                      ORX_REMOTE_PATH=/srv/shared/payload\n\
                      ORX_REMOTE_VERSION=orx 0.2.18\n";
        match classify_probe_output(output) {
            RemoteOrxProbe::Rejected(rejection) => {
                assert_eq!(rejection.path, "/srv/shared/orx")
            }
            _ => panic!("injected trust lines must not outrank a rejection"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn probe_executes_only_trusted_candidates() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!("orx-probe-{}", std::process::id()));
        let trusted_dir = base.join("trusted");
        let refused_dir = base.join("refused");
        std::fs::create_dir_all(&trusted_dir).unwrap();
        // A permissive umask must not turn the trusted fixture group-writable.
        std::fs::set_permissions(&trusted_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(&refused_dir).unwrap();
        // World-writable install directory: the scenario the probe must refuse.
        std::fs::set_permissions(&refused_dir, std::fs::Permissions::from_mode(0o777)).unwrap();

        let flag = base.join("ran");
        for dir in [&trusted_dir, &refused_dir] {
            let binary = dir.join("orx");
            orx_test_support::write_executable(
                &binary,
                format!(
                    "#!/bin/sh\ntouch {}\ncase \"$*\" in *--build-id*) echo canary-20261112.3 ;; *) echo 'orx 9.9.9' ;; esac\n",
                    crate::jobs::ssh::sh_quote(flag.to_str().unwrap())
                ),
                0o755,
            )
            .unwrap();
        }

        let run_probe = |binary: &std::path::Path| -> String {
            let probe = remote_orx_probe(&format!(
                "p={};",
                crate::jobs::ssh::sh_quote(binary.to_str().unwrap())
            ));
            let output = crate::process::command("sh")
                .arg("-c")
                .arg(&probe)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap()
        };

        let trusted = run_probe(&trusted_dir.join("orx"));
        let RemoteOrxProbe::Trusted(found) = classify_probe_output(&trusted) else {
            panic!("trusted candidate was not reported: {trusted}");
        };
        assert_eq!(found.version, "9.9.9");
        assert_eq!(found.build_id.as_deref(), Some("canary-20261112.3"));
        assert!(flag.exists(), "trusted candidate should have run");
        std::fs::remove_file(&flag).unwrap();

        let refused = run_probe(&refused_dir.join("orx"));
        assert!(refused.contains("ORX_REMOTE_REJECTED="), "{refused}");
        assert!(
            refused.contains("ORX_REMOTE_REJECTED_WRITABLE="),
            "{refused}"
        );
        assert!(
            !refused
                .lines()
                .any(|line| line.starts_with("ORX_REMOTE_PATH=")),
            "{refused}"
        );
        assert!(!flag.exists(), "refused candidate must not run");

        std::fs::remove_dir_all(&base).ok();
    }

    #[cfg(unix)]
    #[test]
    fn probe_trusts_group_writable_only_for_a_private_primary_group() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("orx-probe-group-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        let binary = dir.join("orx");
        orx_test_support::write_executable(&binary, "#!/bin/sh\necho 'orx 9.9.9'\n", 0o755)
            .unwrap();

        let probe = remote_orx_probe(&format!(
            "p={};",
            crate::jobs::ssh::sh_quote(binary.to_str().unwrap())
        ));
        let output = crate::process::command("sh")
            .arg("-c")
            .arg(&probe)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let output = String::from_utf8(output.stdout).unwrap();
        let group = crate::process::command("id").arg("-gn").output().unwrap();
        let user = crate::process::command("id").arg("-un").output().unwrap();
        assert!(group.status.success() && user.status.success());
        if group.stdout == user.stdout {
            assert!(output.contains("ORX_REMOTE_VERSION="), "{output}");
            assert!(!output.contains("ORX_REMOTE_REJECTED="), "{output}");
        } else {
            assert!(output.contains("ORX_REMOTE_REJECTED_WRITABLE="), "{output}");
            assert!(!output.contains("ORX_REMOTE_VERSION="), "{output}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn posix_path_parent_resolves_parents_without_local_os_rules() {
        assert_eq!(
            posix_path_parent("/home/user/.config/openresearch/settings.json"),
            Some("/home/user/.config/openresearch".into())
        );
        assert_eq!(posix_path_parent("/settings.json"), Some("/".into()));
        assert_eq!(posix_path_parent("/"), None);
        assert_eq!(posix_path_parent("relative/settings.json"), None);
        assert_eq!(posix_path_parent("/home/../etc"), None);
    }

    #[test]
    fn apply_remote_settings_honors_posix_paths_and_joins_cleanly() {
        let initial = sample_paths();
        let settings = serde_json::json!({
            "orxBinaryPath": "/custom/bin/orx",
            "dataDir": "/custom/data",
            "cacheDir": "/custom/cache",
        });
        let applied = apply_remote_settings(initial.clone(), &settings);
        assert_eq!(applied.binary, "/custom/bin/orx");
        assert_eq!(applied.database, "/custom/data/orx.db");
        assert_eq!(applied.cache, "/custom/cache/repos");

        let settings_slashes = serde_json::json!({
            "dataDir": "/custom/data/",
            "cacheDir": "/custom/cache/",
        });
        let applied_slashes = apply_remote_settings(initial.clone(), &settings_slashes);
        assert_eq!(applied_slashes.database, "/custom/data/orx.db");
        assert_eq!(applied_slashes.cache, "/custom/cache/repos");

        let invalid = serde_json::json!({
            "orxBinaryPath": "C:\\Program Files\\orx.exe",
            "dataDir": "relative/data",
            "cacheDir": "/escape/../cache",
        });
        let unapplied = apply_remote_settings(initial.clone(), &invalid);
        assert_eq!(unapplied.binary, initial.binary);
        assert_eq!(unapplied.database, initial.database);
        assert_eq!(unapplied.cache, initial.cache);
    }

    #[test]
    fn install_paths_ignore_shell_noise_and_require_absolute_paths() {
        let paths = parse_remote_install_paths(
            "welcome\nORX_REMOTE_USER=me\n\
             ORX_REMOTE_INSTALL_PATH=/home/me/.cargo/bin/orx\n\
             ORX_REMOTE_DATABASE_PATH=/home/me/.local/share/openresearch/orx.db\n\
             ORX_REMOTE_CACHE_PATH=/home/me/.cache/openresearch/repos\n\
             ORX_REMOTE_SETTINGS_PATH=/home/me/.config/openresearch/settings.json\n",
        )
        .unwrap();
        assert_eq!(paths.user, "me");
        assert_eq!(paths.binary, "/home/me/.cargo/bin/orx");
        assert_eq!(paths.database, "/home/me/.local/share/openresearch/orx.db");
        assert_eq!(paths.cache, "/home/me/.cache/openresearch/repos");

        assert!(parse_remote_install_paths(
            "ORX_REMOTE_USER=me\n\
             ORX_REMOTE_INSTALL_PATH=.cargo/bin/orx\n\
             ORX_REMOTE_DATABASE_PATH=/data/orx.db\n\
             ORX_REMOTE_CACHE_PATH=/cache/repos\n\
             ORX_REMOTE_SETTINGS_PATH=/home/me/.config/openresearch/settings.json\n"
        )
        .is_none());

        assert!(validated_roots(&sample_paths()).is_ok());
        assert!(validated_roots(&sample_paths().with_requested(
            "/home/me/orx".into(),
            "/data/orx.db".into(),
            "/cache/repos".into(),
        ))
        .is_err());
    }

    #[test]
    fn updates_keep_existing_storage_and_target_the_detected_binary() {
        let current = sample_paths();
        let updated = install_paths_for_request(
            current.clone(),
            Some(RemoteInstallPathsInfo {
                binary: "/ignored/bin/orx".into(),
                database: "/ignored/orx.db".into(),
                cache: "/ignored/repos".into(),
            }),
            Some("/opt/openresearch/bin/orx".into()),
        );
        assert_eq!(updated.binary, "/opt/openresearch/bin/orx");
        assert_eq!(updated.database, current.database);
        assert_eq!(updated.cache, current.cache);
    }

    #[test]
    fn rejection_error_carries_a_scoped_quoted_repair_command() {
        let rejection = RemoteOrxRejection {
            path: "/home/u/.cargo/bin/orx".into(),
            not_owned: false,
            writable: vec!["/home/u/.cargo/bin/orx".into(), "/home/u/.cargo/bin".into()],
        };
        assert_eq!(
            rejection.repair_command().as_deref(),
            Some("chmod go-w '/home/u/.cargo/bin/orx' '/home/u/.cargo/bin'")
        );
        let error = remote_orx_rejection_error("mybox", &rejection);
        assert_eq!(
            repair_command_for(&error).as_deref(),
            Some("chmod go-w '/home/u/.cargo/bin/orx' '/home/u/.cargo/bin'")
        );

        // Injected writable lines beyond the binary and its directory are
        // dropped: they must never become chmod targets.
        let injected = format!(
            "{marker}{path}\n{writable}{path}\n{writable}{dir}\n{writable}/elsewhere/planted\n{writable}relative/path\n",
            marker = REMOTE_REJECTED_MARKER,
            writable = REMOTE_REJECTED_WRITABLE_MARKER,
            path = "/home/u/.cargo/bin/orx",
            dir = "/home/u/.cargo/bin",
        );
        assert_eq!(
            parse_remote_orx_rejection(&injected)
                .and_then(|r| r.repair_command())
                .as_deref(),
            Some("chmod go-w '/home/u/.cargo/bin/orx' '/home/u/.cargo/bin'")
        );

        // Ownership-only rejections offer no chmod: it cannot fix ownership.
        let error = remote_orx_rejection_error(
            "mybox",
            &RemoteOrxRejection {
                path: "/x/orx".into(),
                not_owned: true,
                writable: vec![],
            },
        );
        assert_eq!(repair_command_for(&error), None);
    }

    #[test]
    fn newline_split_rejection_paths_offer_no_repair() {
        let rejection = parse_remote_orx_rejection(
            "ORX_REMOTE_REJECTED=/srv/shared/prefix\n\
             ORX_REMOTE_REJECTED=/home/user/project/orx\n\
             ORX_REMOTE_REJECTED_WRITABLE=/srv/shared/prefix\n\
             ORX_REMOTE_REJECTED_WRITABLE=/home/user/project/orx\n\
             ORX_REMOTE_REJECTED_WRITABLE=/srv/shared/prefix\n\
             ORX_REMOTE_REJECTED_WRITABLE=/home/user/project\n",
        )
        .unwrap();
        assert!(rejection.writable.is_empty());
        assert_eq!(rejection.repair_command(), None);
        assert!(matches!(
            classify_probe_output(
                "ORX_REMOTE_REJECTED=/srv/shared/prefix\n\
                 ORX_REMOTE_REJECTED=/home/user/project/orx\n\
                 ORX_REMOTE_PATH=/trusted/orx\n\
                 ORX_REMOTE_VERSION=orx 9.9.9\n"
            ),
            RemoteOrxProbe::Rejected(_)
        ));
    }

    #[test]
    fn remote_status_wire_model_has_nine_states() {
        let statuses = [
            RemoteSessionStatus::Connecting,
            RemoteSessionStatus::NeedsInstall,
            RemoteSessionStatus::NeedsUpdate,
            RemoteSessionStatus::Applying,
            RemoteSessionStatus::Connected,
            RemoteSessionStatus::Updating,
            RemoteSessionStatus::Reconnecting,
            RemoteSessionStatus::Restarting,
            RemoteSessionStatus::Disconnected,
        ];
        let names = statuses
            .into_iter()
            .map(|status| serde_json::to_value(status).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "connecting",
                "needsInstall",
                "needsUpdate",
                "applying",
                "connected",
                "updating",
                "reconnecting",
                "restarting",
                "disconnected",
            ]
        );
    }

    #[test]
    fn tunnel_uses_the_platform_control_master_and_exits_on_forward_failure() {
        let opts = crate::jobs::ssh::forward_args(
            &SshTarget::alias("mybox"),
            "127.0.0.1:7:localhost:7",
            "orx up",
        )
        .unwrap();
        let joined = opts.join(" ");
        assert!(joined.contains("-o ExitOnForwardFailure=yes"));
        assert!(joined.contains("-o BatchMode=yes"));
        let master = if cfg!(unix) { "auto" } else { "no" };
        assert!(joined.contains(&format!("-o ControlMaster={master}")));
        assert!(opts.contains(&"-T".to_string()));
    }

    #[test]
    fn ssh_args_are_ordered_opts_then_forward_then_dest_then_cmd() {
        let target = SshTarget::alias("mybox");
        let args =
            crate::jobs::ssh::forward_args(&target, "127.0.0.1:7:localhost:7", "orx up").unwrap();
        // -L and its value are adjacent and precede the `--` separator.
        let l = args.iter().position(|a| a == "-L").unwrap();
        assert_eq!(args[l + 1], "127.0.0.1:7:localhost:7");
        let sep = args.iter().position(|a| a == "--").unwrap();
        assert!(l < sep, "-L must come before --");
        // dest then the remote command follow the separator, in that order.
        assert_eq!(args[sep + 1], "mybox");
        assert_eq!(args[sep + 2], "orx up");
    }

    #[test]
    fn remote_storage_roots_allow_dot_but_not_dot_dot() {
        assert_eq!(
            storage_root("/home/u/./orx/orx.db", "orx.db", "Database").unwrap(),
            "/home/u/./orx"
        );
        assert!(storage_root("/home/u/../orx/orx.db", "orx.db", "Database").is_err());
    }

    #[test]
    fn extra_opts_land_before_the_separator() {
        let target = SshTarget {
            dest: "mybox".into(),
            managed_generation: None,
            auth_agent: None,
            run_id: None,
            transport: None,
            extra_opts: vec!["-p".into(), "2222".into()],
        };
        let args =
            crate::jobs::ssh::forward_args(&target, "127.0.0.1:7:localhost:7", "orx up").unwrap();
        let sep = args.iter().position(|a| a == "--").unwrap();
        let p = args.iter().position(|a| a == "-p").unwrap();
        assert!(p < sep, "extra_opts must precede the -- separator");
        assert_eq!(args[p + 1], "2222");
    }

    #[test]
    fn bare_alias_and_userhost_stay_plain_aliases() {
        // No port, no imposed opts — `~/.ssh/config` keeps full control.
        for h in ["mybox", "root@example.com"] {
            let t = parse_remote_target(h);
            assert_eq!(t.dest, h);
            assert!(t.extra_opts.is_empty(), "{h} should get no extra opts");
        }
    }

    #[test]
    fn ip_with_port_gets_accept_new_tofu_not_devnull() {
        // The RunPod / openresearch case: root@<ip>:38455 → -p 38455 plus genuine
        // trust-on-first-use (accept-new against real known_hosts). It must NOT
        // use UserKnownHostsFile=/dev/null (that's accept-every-time, reserved
        // for provider-managed boxes).
        let t = parse_remote_target("root@38.128.232.245:38455");
        assert_eq!(t.dest, "root@38.128.232.245");
        let joined = t.extra_opts.join(" ");
        assert!(joined.contains("-p 38455"));
        assert!(joined.contains("StrictHostKeyChecking=accept-new"));
        assert!(
            !joined.contains("/dev/null"),
            "user-typed host must keep its real known_hosts"
        );
        // And it flows all the way into the ssh argv, before the `--`.
        let args = crate::jobs::ssh::forward_args(&t, "127.0.0.1:7:localhost:7", "orx up").unwrap();
        let sep = args.iter().position(|a| a == "--").unwrap();
        let p = args.iter().position(|a| a == "-p").unwrap();
        assert!(p < sep && args[p + 1] == "38455");
        assert_eq!(args[sep + 1], "root@38.128.232.245");
    }

    #[test]
    fn hostname_with_port_gets_dash_p_only_no_hostkey_override() {
        // A *name* the user typed may be one they've pinned — appending :PORT
        // must not silently downgrade host-key verification. Only `-p` is added.
        let t = parse_remote_target("root@example.com:2222");
        assert_eq!(t.dest, "root@example.com");
        assert_eq!(t.extra_opts, vec!["-p".to_string(), "2222".to_string()]);
    }

    #[test]
    fn ipv6_and_odd_trailing_colons_are_not_treated_as_ports() {
        // Bracketed IPv6 without a port: colon is inside the literal.
        assert_eq!(parse_remote_target("[::1]").dest, "[::1]");
        assert!(parse_remote_target("[::1]").extra_opts.is_empty());
        // RAW (unbracketed) IPv6 must NOT be mis-split into host + port.
        assert_eq!(parse_remote_target("2001:db8::5").dest, "2001:db8::5");
        assert!(parse_remote_target("2001:db8::5").extra_opts.is_empty());
        // A trailing colon with no digits, non-numeric, or :0 isn't a port.
        assert!(parse_remote_target("host:").extra_opts.is_empty());
        assert!(parse_remote_target("host:abc").extra_opts.is_empty());
        assert!(parse_remote_target("host:0").extra_opts.is_empty());
        assert_eq!(parse_remote_target("host:0").dest, "host:0");
        // >u16 falls through to a bare alias (ssh will surface the bad host).
        assert!(parse_remote_target("host:99999").extra_opts.is_empty());
        // Bracketed IPv6 *with* a port is honored (and an IP literal → accept-new).
        let t = parse_remote_target("[2001:db8::1]:2222");
        assert_eq!(t.dest, "[2001:db8::1]");
        let joined = t.extra_opts.join(" ");
        assert!(joined.contains("-p 2222"));
        assert!(joined.contains("StrictHostKeyChecking=accept-new"));
    }

    #[test]
    fn user_prefixed_bracketed_ipv6_keeps_its_port() {
        // Regression: `user@[::1]:2222` must NOT drop the port (the bracket check
        // has to look past the `user@` prefix, or it silently connects on :22).
        let t = parse_remote_target("root@[::1]:2222");
        assert_eq!(t.dest, "root@[::1]");
        let joined = t.extra_opts.join(" ");
        assert!(joined.contains("-p 2222"), "port must survive: {joined}");
        // `[::1]` is a loopback IP literal → accept-new TOFU.
        assert!(joined.contains("StrictHostKeyChecking=accept-new"));
    }

    #[test]
    fn host_is_ip_literal_classifies_forms() {
        // IPs in every shape we can be handed → true.
        for d in [
            "1.2.3.4",
            "root@1.2.3.4",
            "[2001:db8::1]",
            "root@[::1]",
            "::ffff:1.2.3.4",
        ] {
            assert!(host_is_ip_literal(d), "{d} should be an IP literal");
        }
        // Hostnames (incl. a numeric-looking one) → false.
        for d in ["example.com", "root@example.com", "1.2.3.4.example.com"] {
            assert!(!host_is_ip_literal(d), "{d} should be a hostname");
        }
        // A malformed one-sided bracket must NOT parse as an IP.
        assert!(!host_is_ip_literal("[1.2.3.4"));
    }
}
