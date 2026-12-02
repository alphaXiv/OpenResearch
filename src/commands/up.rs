use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::io::IsTerminal as _;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use tokio::sync::{broadcast, mpsc};

use crate::commands::paper;
use crate::commands::remote_host::{DashboardLock, HostDescriptor, RemoteAuth};
use crate::commands::up_remote::{self, RemoteSessionStatus};
use crate::error::{anyhow, Result};
use crate::local;
use crate::local::chat::ChatHost;
use crate::local::is_terminal;
use crate::local::opencode::AgentHost;
use crate::store::{
    now_ms, SshHostTest, Store, StoredAgentSelection, StoredChatSession, StoredRun,
};
use crate::updates;
use crate::workspace_state::{GlobalWorkspaceState, WorkspaceState};
use crate::{browser, UpArgs};

mod accounts;
pub(crate) mod agent_tools;
pub(crate) mod announcement;
pub(crate) mod api_v2;
mod artifacts;
mod basic;
mod chat;
pub(crate) mod compute_settings;
mod data_dir;
mod diffs;
mod events;
mod files;
mod github;
mod harness_setup;
mod harnesses;
mod latex;
pub(crate) mod model_feed;
mod network;
mod opencode;
mod operations;
mod papers;
mod project_settings;
mod projects;
mod pty;
mod public_feed;
mod remote;
mod runs;
mod search;
mod settings;
mod sharing;
mod skills;
mod terminals;
mod update;
mod usage;
pub(crate) use accounts::{alphaxiv_folders, alphaxiv_login, alphaxiv_papers, openresearch_login};
use chat::publish_sidebar_rows;
use compute_settings::*;
use events::UPDATE_SAMPLE_INTERVAL;
use files::FILE_WRITE_LIMIT;
use harnesses::{
    detected_harnesses, harnesses_payload, payload_is_provisional, publish_harness,
    recheck_opencode, selected_chat_model, spawn_agent_preflight, spawn_agent_updates,
    spawn_claude_auth_monitor, ClaudeCatalogQueue, HarnessQuery,
};
use operations::Operations;
use pty::{
    apply_resize, close_socket, continue_in_shell, project_terminal_root, reject_cross_origin,
    relay_pty, send_terminal_error, start_pty_with_env, terminal_env, DEFAULT_PTY_SIZE,
};
pub(crate) use pty::{ssh_connect_to_target, ssh_run_to_target, SshConnectReq};
use runs::require_caller_settings;
pub(crate) use runs::{absolute_config_dir, launch_settings, LaunchSettings};
use settings::{env_key_error, stored_agent_selection, StoredAgentSelectionReq};

pub async fn run(args: UpArgs) -> Result<()> {
    if args.app_window {
        if let Err(error) = relay_stderr() {
            eprintln!("orx up: could not relay stderr to the app window: {error}");
        }
    }
    let reach = match args.host {
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) => up_remote::Reach::Loopback,
        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED) => up_remote::Reach::Lan,
        _ => {
            return Err(anyhow!(
                "orx up: --host takes 127.0.0.1, or 0.0.0.0 to serve your private network"
            ))
        }
    };
    if !args.app_window && !args.remote_host && !args.headless {
        let data_dir = crate::commands::remote_host::canonical_data_dir()?;
        if let Some(server) =
            crate::commands::remote_host::ServerDescriptor::live(&data_dir).await?
        {
            if let up_remote::Reach::Lan = reach {
                return Err(anyhow!(
                    "orx up: already running on port {}; stop it to restart with --host",
                    server.port
                ));
            }
            let url = format!("http://127.0.0.1:{}", server.port);
            eprintln!("orx up: dashboard on {url}");
            if !args.no_browser {
                browser::open_dashboard(&url, crate::telemetry::UpLaunchMode::of(&args));
            }
            return Ok(());
        }
    }
    updates::note_startup_image();
    let port = args.port;
    let persistent_host = args.remote_host;
    let data_dir = crate::commands::remote_host::canonical_data_dir()?;
    let dashboard_lock = DashboardLock::acquire(&data_dir)?;
    if persistent_host {
        if let Err(error) = crate::alphaxiv::forget_forwarded() {
            eprintln!("orx up: could not forget the alphaXiv sign-in forwarded to the previous host: {error}");
        }
    }
    updates::await_replaced_parent();
    let backend_lock_path = updates::backend_lock_path();
    let backend_lock = tokio::task::spawn_blocking({
        let path = backend_lock_path.clone();
        move || updates::BackendLock::acquire(path)
    })
    .await
    .ok()
    .flatten();
    if backend_lock.is_some() && updates::updated_exe_on_disk().await {
        drop(backend_lock);
        let err = updates::relaunch();
        return Err(anyhow!("orx up: could not restart: {err}"));
    }
    let inherited = Lineage::inherited()?;
    let recorded = inherited
        .as_ref()
        .map(|lineage| lineage.port)
        .filter(|recorded| *recorded != port && !args.app_window);
    let taken_back = match recorded {
        Some(recorded) => {
            match tokio::net::TcpListener::bind((args.host, recorded)).await {
                Ok(listener) => Some(listener),
                Err(error) => {
                    eprintln!("orx up: could not take back port {recorded}, which kept agents call: {error}");
                    None
                }
            }
        }
        None => None,
    };
    let listener = match taken_back {
        Some(listener) => listener,
        None => tokio::net::TcpListener::bind((args.host, port))
            .await
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::AddrInUse => {
                    anyhow!("Another program is using port {port}. Quit it and try again.")
                }
                _ => anyhow!(
                    "Could not bind {}: {}",
                    SocketAddr::new(args.host, port),
                    error
                ),
            })?,
    };
    let actual_port = listener.local_addr()?.port();
    let inherited = inherited.filter(|lineage| lineage.port == actual_port);
    let reachable = inherited.is_some();
    let lineage = inherited.unwrap_or_else(|| Lineage::fresh(actual_port));
    if let Err(error) = lineage.record() {
        eprintln!("orx up: agents started now will not survive a restart: {error:#}");
    }
    let token = lineage.token.clone();
    local::chat::set_up_auth_token(token.clone());
    local::chat::delegation::set_agent_key(lineage.agent_key);
    let remote_auth = persistent_host.then(|| RemoteAuth::new(&token));
    {
        let store = Store::open()?;
        store.migrate_run_wakeups()?;
    }
    let clock: Arc<dyn crate::engine::clock::Clock> =
        Arc::new(crate::engine::clock::SystemClock::new());
    let engine = Arc::new(crate::engine::Engine::new(Store::open()?, clock.clone()));
    let runtime = crate::engine::runtime::Runtime::new(
        engine.clone(),
        clock.clone(),
        crate::store::data_dir(),
        Some(crate::config::ssh_config()),
    );
    let instance = uuid::Uuid::new_v4().to_string();
    let project_lifecycle = Arc::new(ProjectLifecycle::default());
    let data_dir_move_in_progress = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));

    let agent = Arc::new(AgentHost::new(args.model.clone()));
    agent.start_reaper();
    let codex = Arc::new(local::codex::CodexHost::new());
    let claude = Arc::new(local::claude::ClaudeHost::new());
    claude.start_reaper();
    codex.start_reaper();
    let chat = Arc::new(ChatHost::new(agent.clone(), codex.clone(), claude.clone()));

    let api = Arc::new(api_v2::Api::new(
        instance.clone(),
        token.clone(),
        engine.clone(),
        runtime.clone(),
        launch_admission(
            project_lifecycle.clone(),
            data_dir_move_in_progress.clone(),
            stopping.clone(),
        ),
        chat.clone(),
        crate::store::data_dir(),
    )?);
    api_v2::install(api.clone())?;

    let remote_instance_id = persistent_host.then(crate::commands::remote_host::instance_id);
    let state = AppState {
        agent: agent.clone(),
        chat: chat.clone(),
        claude: claude.clone(),
        harnesses: chat.harnesses.clone(),
        project_lifecycle,
        project_creation_lock: Arc::new(tokio::sync::Mutex::new(())),
        operations: Default::default(),
        publication_locks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        harness_fill_in_flight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        claude_catalog_queue: Arc::new(std::sync::Mutex::new(ClaudeCatalogQueue::default())),
        data_dir_move_in_progress,
        data_dir_gate: Arc::new(tokio::sync::Mutex::new(())),
        remote_sessions: crate::commands::up_remote::RemoteSessionManager::new(),
        remote_instance_id: remote_instance_id.clone(),
        stopping: stopping.clone(),
        dashboard_locks: Arc::new(std::sync::Mutex::new(vec![dashboard_lock])),
        restart: Arc::new(tokio::sync::Notify::new()),
        app_window: args.app_window,
        reopen: Arc::default(),
        trackio: Arc::default(),
        opencode_signins: Arc::default(),
        terminals: Arc::default(),
    };
    state.terminals.adopt(crate::keep::entries()?).await;
    if let Err(error) = state.remote_sessions.restore().await {
        eprintln!("orx up: {error:#}");
    }
    state.chat.set_up_port(actual_port);
    end_terminals_with_their_chats(&state);
    {
        let lifecycle = state.project_lifecycle.clone();
        let moving = state.data_dir_move_in_progress.clone();
        state
            .chat
            .set_project_change_guard(Box::new(move |project| {
                let change = lifecycle.begin_delete(project)?;
                let moving = moving.load(Ordering::SeqCst);
                (!moving).then(|| Box::new(change) as Box<dyn Send>)
            }));
    }
    let recovered = tokio::task::spawn_blocking(|| match Store::open() {
        Ok(store) => local::projects::recover_project_moves(&store),
        Err(error) => {
            eprintln!("orx up: could not open the store to recover project moves: {error}")
        }
    });
    if let Err(error) = recovered.await {
        eprintln!("orx up: recovering interrupted project moves stopped: {error}");
    }
    local::chat::adopt_kept_work(&state.chat, reachable).await?;
    state.chat.resume_quit_turns().await;
    {
        let chat = state.chat.clone();
        let moving = state.data_dir_move_in_progress.clone();
        let gate = state.data_dir_gate.clone();
        tokio::spawn(async move {
            let interval =
                crate::config::paced(crate::store::CHAT_TURN_LEASE_TTL + Duration::from_secs(1));
            loop {
                tokio::time::sleep(interval).await;
                if moving.load(std::sync::atomic::Ordering::SeqCst) {
                    continue;
                }
                let _gate = gate.lock().await;
                if moving.load(std::sync::atomic::Ordering::SeqCst) {
                    continue;
                }
                if let Err(err) = chat.reconcile_expired_turn_leases().await {
                    eprintln!("orx up: could not reconcile expired chat turns: {err}");
                }
                chat.apply_project_moves().await;
            }
        });
    }

    spawn_agent_preflight(state.clone());
    spawn_agent_updates(state.clone());
    model_feed::spawn_refresh(state.clone());
    announcement::spawn_refresh();
    search::spawn_backfill(state.clone());
    let skip_demo_prewarm = cfg!(debug_assertions)
        && std::env::var_os("ORX_SKIP_DEMO_PREWARM")
            .is_some_and(|value| !value.is_empty() && value != "0");
    if !persistent_host && !skip_demo_prewarm {
        let move_in_progress = state.data_dir_move_in_progress.clone();
        let gate = state.data_dir_gate.clone();
        tokio::task::spawn_blocking(move || local::demo::prewarm(move_in_progress, gate));
    }
    tokio::spawn(publish_sidebar_rows(
        state.clone(),
        state.chat.subscribe(),
        engine.bus.subscribe(),
    ));
    tokio::spawn(local::chat::keep_turn_leases(
        state.chat.clone(),
        state.data_dir_move_in_progress.clone(),
        state.data_dir_gate.clone(),
    ));
    tokio::spawn(local::chat::watch_run_notices(
        state.chat.clone(),
        engine.bus.subscribe(),
        state.data_dir_move_in_progress.clone(),
        state.data_dir_gate.clone(),
    ));
    runtime.start();
    tokio::spawn(reclaim_orphaned_run_artifacts(
        state.data_dir_move_in_progress.clone(),
        state.data_dir_gate.clone(),
    ));
    tokio::spawn(reclaim_remote_run_dirs(
        state.data_dir_move_in_progress.clone(),
        state.data_dir_gate.clone(),
    ));
    spawn_claude_auth_monitor(
        state.chat.clone(),
        claude.clone(),
        state.harness_fill_in_flight.clone(),
    );
    spawn_background_tasks(remote_auth.is_none());
    if !persistent_host && !args.app_window {
        spawn_restart_when_idle(state.clone());
    }
    let live_events = state.chat.clone();
    local::overleaf_live::set_event_sink(Box::new(move |name, data| {
        live_events.emit_event(name, data)
    }));

    let app = router(state.clone(), remote_auth.clone(), reach)
        .into_make_service_with_connect_info::<SocketAddr>();
    let url = format!("http://127.0.0.1:{actual_port}");
    crate::commands::remote_host::ServerDescriptor {
        instance,
        pid: std::process::id(),
        starttime: crate::engine::process::identity(std::process::id())
            .map_or(0, |identity| identity.starttime),
        port: actual_port,
        version: env!("CARGO_PKG_VERSION").into(),
        proto: 2,
        token,
    }
    .publish(&data_dir)?;
    if args.headless {
        tokio::spawn(async move {
            let mut idle = api_v2::Idle::default();
            let started = tokio::time::Instant::now();
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if idle.check(&api, started.elapsed()).await.unwrap_or(false)
                    && stop_admitting_if_idle(&api).await.unwrap_or(false)
                {
                    eprintln!("orx up: idle for ten minutes; stopping");
                    SHUTDOWN_REQUESTED.notify_one();
                    return;
                }
            }
        });
    }
    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
    let control_server = if persistent_host {
        Some(
            crate::commands::remote_host::start_control_server(
                HostDescriptor {
                    instance_id: remote_instance_id.clone().expect("persistent instance id"),
                    restarting_until: None,
                    hostname: crate::commands::remote_host::hostname(),
                    port: actual_port,
                    version: env!("CARGO_PKG_VERSION").into(),
                    build_id: Some(crate::updates::current_build_id().into()),
                    dashboard_protocol: crate::commands::up_remote::DASHBOARD_PROTOCOL,
                    control_protocol: crate::commands::remote_host::CONTROL_PROTOCOL,
                },
                remote_auth.clone().expect("persistent remote auth"),
                state.chat.clone(),
                stopping.clone(),
                stop_tx,
            )
            .await?,
        )
    } else {
        None
    };
    if let up_remote::Reach::Lan = reach {
        eprintln!(
            "orx up: serving your private network on port {actual_port}; it has no login, so anyone there can use it"
        );
    }
    if let Some(session) = crate::remote::detect_ssh_session() {
        eprint!("{}", session.instructions(actual_port));
    } else {
        eprintln!("orx up: dashboard on {url}");
        if let Some(warning) = crate::local::bash::missing_toolchain() {
            eprintln!("orx up: warning: {warning}");
        }
        if !args.app_window && !persistent_host && std::io::stderr().is_terminal() {
            eprintln!(
                "orx up: the OpenResearch desktop app opens these same projects: {}",
                crate::updates::desktop_app_download_url()
            );
        }
        if !args.no_browser && !args.app_window {
            browser::open_dashboard(&url, crate::telemetry::UpLaunchMode::of(&args));
        }
    }

    // select! instead of graceful shutdown: open SSE streams never complete,
    // so waiting on connections would hang Ctrl-C forever.
    //
    // We wait on SIGTERM/SIGHUP as well as SIGINT: when this server is started
    // over SSH by `orx up --remote`, closing that tunnel (the launcher's Ctrl-C)
    // delivers SIGHUP here as the channel tears down — without handling it the
    // remote server would leak, staying bound to its port after the tunnel dies.
    if persistent_host {
        let state = state.clone();
        tokio::spawn(async move {
            crate::commands::remote_host::RESTART.notified().await;
            loop {
                if begin_restart(&state, 0, true).await.is_ok() {
                    state.restart.notify_one();
                    return;
                }
                tokio::time::sleep(crate::config::paced(Duration::from_millis(100))).await;
            }
        });
    }
    let restart = state.restart.clone();
    let (stop_monitoring, stop) = tokio::sync::watch::channel(());
    let monitor = tokio::spawn(crate::engine::monitor::keep_current(engine, stop.clone()));
    let reporter = tokio::spawn(crate::engine::watch::report::keep_reporting(
        state.chat.clone(),
        stop.clone(),
    ));
    let watcher = tokio::spawn(crate::engine::watch::keep_watching(
        {
            let state = state.clone();
            move || {
                let state = state.clone();
                async move {
                    let cached = state
                        .harnesses
                        .lock()
                        .await
                        .as_ref()
                        .map(|(_, payload)| payload.clone());
                    match cached {
                        Some(payload) => payload,
                        None => detected_harnesses(&state, &HarnessQuery::default()).await,
                    }
                }
            }
        },
        stop,
    ));
    let mut restarting = false;
    let mut handing_off = false;
    let mut explicit_stop = false;
    let served = tokio::select! {
        result = axum::serve(listener, app) => result,
        changed = stop_rx.changed(), if persistent_host => {
            explicit_stop = changed.is_ok() && *stop_rx.borrow();
            Ok(())
        }
        _ = restart.notified() => { restarting = true; Ok(()) }
        _ = hand_off_signal(), if !persistent_host => { handing_off = true; Ok(()) }
        _ = window_closed(), if args.app_window => { handing_off = true; Ok(()) }
        _ = async {
            if persistent_host {
                persistent_shutdown_signal().await;
            } else {
                shutdown_signal().await;
                eprintln!("orx up: shutting down");
            }
        } => Ok(()),
    };
    let hand_off = handing_off || restarting && !state.reopen.load(Ordering::SeqCst);
    if persistent_host {
        stopping.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    state.chat.stop_admitting();
    drop(stop_monitoring);
    for (name, task) in [
        ("run monitor", monitor),
        ("watcher", watcher),
        ("report writer", reporter),
    ] {
        if let Err(error) = task.await {
            eprintln!("orx up: shutting down the {name}: {error}");
        }
    }
    if hand_off {
        local::harness::ONE_SHOTS.finish().await;
        state.chat.hand_off().await;
    } else if explicit_stop {
        state.chat.interrupt_all().await;
    } else {
        state.chat.stop_for_shutdown().await;
    }
    state.opencode_signins.shutdown().await;
    state.remote_sessions.shutdown().await;
    state.terminals.shutdown().await;
    if !hand_off {
        agent.shutdown().await;
        tokio::join!(codex.shutdown(), claude.shutdown());
        state.chat.acp.shutdown().await;
        local::chat::stop_kept(|_| true, "orx up stopped").await;
    }
    state.chat.release_turn_leases();
    if let Some(server) = control_server {
        server.shutdown().await;
    }
    state.dashboard_locks.lock().unwrap().clear();
    served.map_err(|error| anyhow!("orx up: server error: {error}"))?;
    if hand_off {
        if let Err(error) =
            crate::commands::remote_host::ServerDescriptor::announce_relaunch(&data_dir, None)
        {
            eprintln!("orx up: the CLI will not wait out this restart: {error:#}");
        }
    }
    if restarting {
        drop(backend_lock);
        if let Err(error) = crate::commands::remote_host::ServerDescriptor::withdraw(&data_dir) {
            eprintln!(
                "orx up: could not withdraw the server descriptor before restarting: {error:#}"
            );
        }
        #[cfg(unix)]
        if let Some(instance) = remote_instance_id.as_deref() {
            let error = crate::commands::remote_host::relaunch(instance, actual_port);
            return Err(anyhow!("Could not restart the remote host: {error}"));
        }
        if !state.reopen.load(Ordering::SeqCst) && !updates::updated_exe_on_disk().await {
            eprintln!("orx up: installing the update before restarting");
            let failures = updates::failure_count();
            if let Err(err) = updates::apply_now(false).await {
                eprintln!("orx up: {err} Restarting on this version.");
            }
            if !updates::updated_exe_on_disk().await
                && updates::failure_count() == failures
                && !updates::updater_running()
            {
                updates::record_attempt(false);
            }
        }
        let swap_settled =
            tokio::task::spawn_blocking(move || updates::BackendLock::acquire(backend_lock_path))
                .await
                .ok()
                .flatten();
        if swap_settled.is_none() {
            eprintln!(
                "orx up: could not lock the install to wait out an update in progress; \
                 restarting anyway"
            );
        }
        eprintln!("orx up: restarting");
        let err = updates::relaunch();
        return Err(anyhow!("orx up: could not restart: {err}"));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lineage {
    token: String,
    agent_key: String,
    port: u16,
}

impl Lineage {
    fn path() -> std::path::PathBuf {
        crate::keep::root().join("lineage.json")
    }

    fn fresh(port: u16) -> Self {
        let secret = || format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        Self {
            token: secret(),
            agent_key: secret(),
            port,
        }
    }

    fn inherited() -> Result<Option<Self>> {
        use crate::keep::{Liveness, Owner, Record};
        let survives = crate::keep::entries()?.into_iter().any(|entry| {
            entry.liveness != Liveness::Dead
                && matches!(
                    entry.owner,
                    Record::Known(Owner::Agent { .. } | Owner::AgentCommand { .. })
                        | Record::Unreadable
                )
        });
        if !survives {
            return Ok(None);
        }
        let path = Self::path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!(
                    "orx up: {} is missing, so the agents kept running cannot call this server",
                    path.display()
                );
                return Ok(None);
            }
            Err(error) => {
                return Err(anyhow!(
                    "Could not read {}, which agents still running need to reach OpenResearch: {error}. Fix its permissions and start again.",
                    path.display()
                ))
            }
        };
        serde_json::from_slice(&bytes).map(Some).map_err(|error| {
            anyhow!(
                "{} is damaged ({error}), so agents still running cannot reach OpenResearch. Delete it to stop them, then start again.",
                path.display()
            )
        })
    }

    fn record(&self) -> Result<()> {
        let path = Self::path();
        let dir = crate::keep::root();
        std::fs::create_dir_all(&dir)
            .map_err(|error| anyhow!("Could not create {}: {error}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| anyhow!("Could not restrict {}: {error}", dir.display()))?;
        }
        crate::local::git::atomic_write_with_mode(&path, &serde_json::to_vec(self)?, Some(0o600))
            .map_err(|error| anyhow!("Could not write {}: {error:#}", path.display()))
    }
}

fn end_terminals_with_their_chats(state: &AppState) {
    let terminals = state.terminals.clone();
    state.chat.set_session_teardown(Box::new(move |session_id| {
        let terminals = terminals.clone();
        let session_id = session_id.to_string();
        Box::pin(async move {
            terminals
                .close_where(|_, session| session == Some(session_id.as_str()))
                .await;
        })
    }));
}

#[cfg(desktop_app)]
pub(crate) fn kept_agents_port() -> Option<u16> {
    Lineage::inherited()
        .unwrap_or_else(|error| {
            eprintln!("orx up: {error:#}");
            None
        })
        .map(|lineage| lineage.port)
}

static SHUTDOWN_REQUESTED: tokio::sync::Notify = tokio::sync::Notify::const_new();

async fn shutdown_signal() {
    tokio::select! {
        _ = SHUTDOWN_REQUESTED.notified() => {}
        _ = os_shutdown_signal() => {}
    }
}

async fn os_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, Signal, SignalKind};
        async fn wait(s: &mut Option<Signal>) {
            match s {
                Some(s) => {
                    s.recv().await;
                }
                None => std::future::pending().await,
            }
        }
        let mut term = signal(SignalKind::terminate()).ok();
        let mut hup = signal(SignalKind::hangup()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = wait(&mut term) => {}
            _ = wait(&mut hup) => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn window_closed() {
    let (closed, gone) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        use std::io::Read as _;
        let mut stdin = std::io::stdin();
        let mut buffer = [0; 256];
        while matches!(stdin.read(&mut buffer), Ok(read) if read > 0) {}
        let _ = closed.send(());
    });
    let _ = gone.await;
}

struct StderrRelay {
    window: std::fs::File,
    #[cfg(unix)]
    writer: std::io::PipeWriter,
    flushed: std::sync::Arc<(std::sync::Mutex<u64>, std::sync::Condvar)>,
}

static STDERR_RELAY: std::sync::OnceLock<StderrRelay> = std::sync::OnceLock::new();

const FLUSH: &[u8] = b"\0orx: stderr flushed\n";

/// Points stderr at a pipe of this process's own and relays it to the window's until a write
/// there fails, then drains it: `eprintln!` panics on a write to a closed pipe.
fn relay_stderr() -> std::io::Result<()> {
    use std::io::{BufRead as _, Write as _};

    if STDERR_RELAY.get().is_some() {
        return Err(std::io::Error::other("stderr is relayed already"));
    }
    let (reader, writer) = std::io::pipe()?;
    #[cfg(unix)]
    let window = std::os::fd::AsFd::as_fd(&std::io::stderr()).try_clone_to_owned()?;
    #[cfg(windows)]
    let window =
        std::os::windows::io::AsHandle::as_handle(&std::io::stderr()).try_clone_to_owned()?;
    let window = std::fs::File::from(window);
    let flushed = std::sync::Arc::<(std::sync::Mutex<u64>, std::sync::Condvar)>::default();

    let mut to = Some(window.try_clone()?);
    let passed = flushed.clone();
    std::thread::Builder::new().spawn(move || {
        let mut reader = std::io::BufReader::new(reader);
        let mut line = Vec::new();
        while reader
            .read_until(b'\n', &mut line)
            .is_ok_and(|read| read > 0)
        {
            let flush = line.ends_with(FLUSH);
            if flush {
                line.truncate(line.len() - FLUSH.len());
            }
            if to.as_mut().is_some_and(|to| to.write_all(&line).is_err()) {
                to = None;
            }
            if flush {
                let (count, passed) = &*passed;
                *count
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
                passed.notify_all();
            }
            line.clear();
        }
    })?;

    // SAFETY: a plain syscall on descriptors this process owns.
    #[cfg(unix)]
    if unsafe {
        libc::dup2(
            std::os::fd::AsRawFd::as_raw_fd(&writer),
            libc::STDERR_FILENO,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsRawHandle as _, IntoRawHandle as _};
        use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};
        // SAFETY: a plain syscall; on success the handle is released to stay open as stderr.
        if unsafe { SetStdHandle(STD_ERROR_HANDLE, writer.as_raw_handle()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let _ = writer.into_raw_handle();
    }

    let relay = StderrRelay {
        window,
        #[cfg(unix)]
        writer,
        flushed,
    };
    if STDERR_RELAY.set(relay).is_err() {
        return Err(std::io::Error::other("stderr is relayed already"));
    }
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        flush_stderr();
    }));
    Ok(())
}

pub(crate) fn flush_stderr() {
    use std::io::Write as _;

    let Some(relay) = STDERR_RELAY.get() else {
        return;
    };
    let (count, passed) = &*relay.flushed;
    let lock = || {
        count
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let before = *lock();
    if std::io::stderr().write_all(FLUSH).is_ok() {
        let _ = passed.wait_timeout_while(lock(), Duration::from_secs(1), |count| *count == before);
    }
}

#[cfg(unix)]
pub(crate) fn exec(command: &mut std::process::Command) -> std::io::Error {
    use std::os::unix::process::CommandExt as _;

    flush_stderr();
    let error = command.stderr(successor_stderr()).exec();
    if let Some(relay) = STDERR_RELAY.get() {
        // SAFETY: a plain syscall on descriptors this process owns.
        unsafe {
            libc::dup2(
                std::os::fd::AsRawFd::as_raw_fd(&relay.writer),
                libc::STDERR_FILENO,
            )
        };
    }
    error
}

pub(crate) fn successor_stderr() -> std::process::Stdio {
    STDERR_RELAY
        .get()
        .and_then(|relay| relay.window.try_clone().ok())
        .map_or_else(std::process::Stdio::inherit, std::process::Stdio::from)
}

async fn hand_off_signal() {
    #[cfg(unix)]
    if let Ok(mut signal) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined2())
    {
        signal.recv().await;
        eprintln!("orx up: handing off to the next build");
        return;
    }
    std::future::pending::<()>().await
}

async fn persistent_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, Signal, SignalKind};
        async fn wait(signal: &mut Option<Signal>) {
            match signal {
                Some(signal) => {
                    signal.recv().await;
                }
                None => std::future::pending().await,
            }
        }
        let mut term = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = wait(&mut term) => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[derive(Clone)]
struct AppState {
    agent: Arc<AgentHost>,
    chat: Arc<ChatHost>,
    claude: Arc<local::claude::ClaudeHost>,
    harnesses: Arc<tokio::sync::Mutex<Option<(std::time::Instant, Value)>>>,
    project_lifecycle: Arc<ProjectLifecycle>,
    project_creation_lock: Arc<tokio::sync::Mutex<()>>,
    operations: Operations,
    publication_locks: Arc<tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    harness_fill_in_flight: Arc<std::sync::atomic::AtomicBool>,
    claude_catalog_queue: Arc<std::sync::Mutex<ClaudeCatalogQueue>>,
    data_dir_move_in_progress: Arc<std::sync::atomic::AtomicBool>,
    data_dir_gate: Arc<tokio::sync::Mutex<()>>,
    remote_sessions: crate::commands::up_remote::RemoteSessionManager,
    remote_instance_id: Option<String>,
    stopping: Arc<AtomicBool>,
    dashboard_locks: Arc<std::sync::Mutex<Vec<DashboardLock>>>,
    restart: Arc<tokio::sync::Notify>,
    app_window: bool,
    reopen: Arc<AtomicBool>,
    trackio: Arc<crate::local::trackio::LocalServer>,
    opencode_signins: Arc<local::opencode_signin::SignIns>,
    terminals: Arc<terminals::Terminals>,
}

#[derive(Default)]
struct ProjectLifecycle {
    inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
}

#[derive(Default)]
struct ProjectLifecycleState {
    deleting: HashSet<String>,
    admissions: HashMap<String, usize>,
}

struct ProjectAdmissionLease {
    inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
    project_id: String,
}

impl Drop for ProjectAdmissionLease {
    fn drop(&mut self) {
        let mut state = self.inner.lock().unwrap();
        if let Some(count) = state.admissions.get_mut(&self.project_id) {
            *count -= 1;
            if *count == 0 {
                state.admissions.remove(&self.project_id);
            }
        }
    }
}

struct ProjectDeletionLease {
    inner: Arc<std::sync::Mutex<ProjectLifecycleState>>,
    project_id: String,
}

impl Drop for ProjectDeletionLease {
    fn drop(&mut self) {
        self.inner.lock().unwrap().deleting.remove(&self.project_id);
    }
}

impl ProjectLifecycle {
    fn admit(&self, project_id: &str) -> Option<ProjectAdmissionLease> {
        let mut state = self.inner.lock().unwrap();
        if state.deleting.contains(project_id)
            || (project_id == "__project_create__" && !state.deleting.is_empty())
        {
            return None;
        }
        *state.admissions.entry(project_id.to_string()).or_default() += 1;
        Some(ProjectAdmissionLease {
            inner: self.inner.clone(),
            project_id: project_id.to_string(),
        })
    }

    fn begin_delete(&self, project_id: &str) -> Option<ProjectDeletionLease> {
        let mut state = self.inner.lock().unwrap();
        if state.deleting.contains(project_id)
            || state
                .admissions
                .get("__project_create__")
                .copied()
                .unwrap_or_default()
                > 0
            || state
                .admissions
                .get(project_id)
                .copied()
                .unwrap_or_default()
                > 0
        {
            return None;
        }
        state.deleting.insert(project_id.to_string());
        Some(ProjectDeletionLease {
            inner: self.inner.clone(),
            project_id: project_id.to_string(),
        })
    }

    fn operation_count(&self) -> usize {
        let state = self.inner.lock().unwrap();
        state.admissions.values().copied().sum::<usize>() + state.deleting.len()
    }
}

fn launch_admission(
    lifecycle: Arc<ProjectLifecycle>,
    moving: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
) -> api_v2::Admit {
    Box::new(move |project| {
        if stopping.load(Ordering::SeqCst) {
            return Err(anyhow!("The persistent OpenResearch host is stopping."));
        }
        let admission = lifecycle
            .admit(project)
            .ok_or_else(|| anyhow!("project deletion is in progress"))?;
        if moving.load(Ordering::SeqCst) {
            return Err(anyhow!(
                "A data-directory move is in progress. Try again once it finishes."
            ));
        }
        Ok(Box::new(admission))
    })
}

fn router(state: AppState, remote_auth: Option<RemoteAuth>, reach: up_remote::Reach) -> Router {
    let app = Router::new()
        .merge(basic::routes())
        .merge(projects::routes())
        .merge(github::routes())
        .merge(sharing::routes())
        .merge(operations::routes())
        .merge(runs::routes())
        .merge(papers::routes())
        .merge(diffs::routes())
        .merge(files::routes())
        .merge(latex::routes())
        .merge(compute_settings::routes())
        .merge(artifacts::routes())
        .merge(pty::routes())
        .merge(events::routes())
        .merge(settings::routes())
        .merge(data_dir::routes())
        .merge(update::routes())
        .merge(remote::routes())
        .merge(accounts::routes())
        .merge(harnesses::routes())
        .merge(opencode::routes())
        .merge(skills::routes())
        .merge(chat::routes());
    let app = if state.app_window {
        app.route("/api/app-window", get(app_window_state))
            .route("/api/app-window/quit", post(quit_app_window))
    } else {
        app
    };
    let app = app
        .fallback(spa)
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state);
    server_router(app.merge(api_v2::router()), remote_auth, reach)
}

fn server_router(app: Router, remote_auth: Option<RemoteAuth>, reach: up_remote::Reach) -> Router {
    let forwarded_alphaxiv = axum::routing::put(keep_forwarded_alphaxiv)
        .delete(forget_forwarded_alphaxiv)
        .layer(DefaultBodyLimit::max(16 * 1024));
    let app = match remote_auth {
        Some(_) => app.route("/_orx/alphaxiv", forwarded_alphaxiv),
        None => app,
    };
    let app = app
        .layer(middleware::from_fn(track_active))
        .layer(middleware::from_fn_with_state(
            reach,
            up_remote::dashboard_guard,
        ));
    match remote_auth {
        Some(auth) => app.layer(middleware::from_fn_with_state(auth, require_remote_auth)),
        None => app,
    }
}

async fn require_remote_auth(
    State(auth): State<RemoteAuth>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if remote_route_forbidden(path) {
        return ApiError(
            StatusCode::FORBIDDEN,
            "This action is unavailable in an SSH workspace.".into(),
        )
        .into_response();
    }
    if path.starts_with("/api/v2/")
        || path == "/api/internal/permissions"
        || path == "/api/internal/mcp"
    {
        return next.run(request).await;
    }
    let provided = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|value| Sha256::digest(value.as_bytes()));
    let session = provided
        .as_ref()
        .is_some_and(|digest| auth.matches_attachment(digest));
    let callback = is_remote_callback_route(request.method(), path)
        && provided
            .as_ref()
            .is_some_and(|digest| auth.matches_callback(digest));
    if session || callback {
        next.run(request).await
    } else {
        ApiError(
            StatusCode::UNAUTHORIZED,
            "Remote session authentication required.".into(),
        )
        .into_response()
    }
}

async fn keep_forwarded_alphaxiv(body: axum::body::Bytes) -> Result<StatusCode, ApiError> {
    crate::alphaxiv::keep_forwarded(&body).map_err(|error| {
        match error.downcast_ref::<crate::alphaxiv::HttpFailure>() {
            Some(failure) => ApiError(failure.status, failure.message.clone()),
            None => error.into(),
        }
    })?;
    Ok(StatusCode::NO_CONTENT)
}

async fn forget_forwarded_alphaxiv() -> Result<StatusCode, ApiError> {
    crate::alphaxiv::forget_forwarded()?;
    Ok(StatusCode::NO_CONTENT)
}

fn remote_route_forbidden(path: &str) -> bool {
    matches!(
        path,
        "/api/project-path/pick"
            | "/api/git/install"
            | "/api/update"
            | "/api/update/apply"
            | "/api/update/restart"
            | "/api/app-window"
            | "/api/app-window/quit"
            | "/api/update/auto"
            | "/api/update/channel"
            | "/api/update/install-cli"
            | "/api/settings/data-dir"
            | "/api/settings/data-dir/move"
            | "/api/settings/openresearch/ssh-key"
            | "/api/settings/openresearch/login"
            | "/api/settings/openresearch/logout"
            | "/api/settings/alphaxiv/login"
            | "/api/alphaxiv/me"
            | "/api/alphaxiv/folders"
            | "/api/alphaxiv/papers"
            | "/api/settings/commands/run"
    ) || path.starts_with("/api/remote/")
        || (path.starts_with("/api/projects/")
            && (path.ends_with("/file/open")
                || path.ends_with("/file/reveal")
                || path.ends_with("/files/reveal")))
}

fn is_remote_callback_route(method: &Method, path: &str) -> bool {
    if method == Method::GET {
        return path
            .strip_prefix("/api/harnesses/")
            .and_then(|path| path.strip_suffix("/snapshot"))
            .is_some_and(|id| !id.is_empty() && !id.contains('/'));
    }
    if method != Method::POST {
        return false;
    }
    path == "/api/runs"
        || path
            .strip_prefix("/api/runs/")
            .and_then(|path| path.strip_suffix("/cancel"))
            .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

#[derive(Debug)]
pub(crate) struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

const DB_BUSY: &str = "OpenResearch's database is busy. Try again in a moment.";

impl From<crate::error::Error> for ApiError {
    fn from(err: crate::error::Error) -> Self {
        if crate::store::is_db_locked(&err) {
            return Self(StatusCode::SERVICE_UNAVAILABLE, DB_BUSY.into());
        }
        Self(StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
    }
}

fn bad_request(err: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, err.to_string())
}

fn not_found(what: &str) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, format!("{what} not found"))
}

type ApiResult = std::result::Result<Json<Value>, ApiError>;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiRun {
    id: String,
    experiment_id: String,
    project_id: String,
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    backend: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result_markdown: Option<String>,
    created_at: i64,
    updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i64>,
    contact: Option<crate::store::Contact>,
    cancelling: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    cancel_error: Option<String>,
    cancel_unconfirmed: Option<Vec<u32>>,
    waiting_reason: Option<String>,
    lost_reason: Option<String>,
    host: Option<String>,
    notice_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    log_collection: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    log_collection_error: Option<String>,
    monitor: Option<Value>,
    outcome: Option<Value>,
}

pub(crate) fn run_host(store: &Store, run: &StoredRun) -> Result<Option<String>> {
    use crate::engine::handle::Handle;
    Ok(match crate::engine::handle_of(run) {
        Some(Handle::Ssh { host, .. } | Handle::Slurm { host, .. }) => Some(host),
        Some(Handle::Legacy { descriptor })
            if matches!(descriptor.kind.as_str(), "ssh_job" | "slurm_job") =>
        {
            descriptor.namespace
        }
        _ => store
            .engine_run_state(&run.id)?
            .and_then(|state| state.launch)
            .filter(|launch| matches!(launch.kind.as_str(), "ssh_job" | "slurm_job"))
            .and_then(|launch| launch.target),
    })
}

impl ApiRun {
    fn new(store: &Store, run: &StoredRun) -> Result<Self> {
        let state = store.engine_run_state(&run.id)?;
        let state = state.filter(|_| crate::engine::is_engine_row(run));
        let accepted = state
            .as_ref()
            .is_some_and(|state| state.cancel_accepted_at.is_some());
        let launch = state.as_ref().and_then(|state| state.launch.as_ref());
        let collection = store.log_collection(&run.id)?;
        Ok(Self {
            id: run.id.clone(),
            experiment_id: run.experiment_id.clone(),
            project_id: run.project_id.clone(),
            status: run.status.clone(),
            backend: crate::store::public_backend(&run.backend_json, launch),
            command: Some(run.command.clone()).filter(|c| !c.is_empty()),
            commit_sha: run.commit_sha.clone(),
            result_markdown: if run.status == "failed" {
                run.result_markdown
                    .as_deref()
                    .map(crate::plane::reason_words)
            } else {
                run.result_markdown.clone()
            },
            created_at: run.created_at,
            updated_at: run.updated_at,
            started_at: state.as_ref().and_then(|state| state.started_at),
            ended_at: run.ended_at,
            exit_code: run.exit_code,
            cancel_unconfirmed: state
                .as_ref()
                .and_then(|state| state.cancel_unconfirmed.clone()),
            waiting_reason: state
                .as_ref()
                .and_then(|state| state.waiting_reason.clone()),
            contact: state
                .map(|state| state.contact)
                .filter(|contact| *contact != crate::store::Contact::Live),
            cancelling: !is_terminal(&run.status) && (run.cancel_requested || accepted),
            cancel_error: api_v2::cancel_error(&run.id),
            lost_reason: run
                .result_markdown
                .as_ref()
                .filter(|_| run.status == "lost")
                .map(|reason| {
                    if reason == crate::engine::reconcile::ABANDONED {
                        "abandoned".into()
                    } else {
                        reason.clone()
                    }
                }),
            host: run_host(store, run)?,
            notice_error: store.run_notice_error(&run.id)?,
            chat_session_id: run.chat_session_id.clone(),
            log_collection: collection
                .as_ref()
                .map(|(failed, _)| if *failed { "failed" } else { "pending" }),
            log_collection_error: collection.and_then(|(_, error)| error),
            monitor: run_monitor_summary(store, run),
            outcome: run_outcome(store, run),
        })
    }
}

pub(crate) fn run_outcome(store: &Store, run: &StoredRun) -> Option<Value> {
    if run.status != "cancelled" {
        return None;
    }
    let stop = match store.run_stop(&run.id) {
        Ok(stop) => stop?,
        Err(error) => {
            eprintln!("orx up: run {}: {error:#}", run.id);
            return None;
        }
    };
    let mut outcome = json!({"by": stop.by, "at": stop.at, "reason": stop.reason});
    if let Some(rule) = stop.rule {
        outcome["rule"] = match crate::engine::rules::parse_rule(&rule) {
            Ok(rule) => rule.shown(),
            Err(_) => rule,
        };
    }
    Some(outcome)
}

pub(crate) fn run_monitor_summary(store: &Store, run: &StoredRun) -> Option<Value> {
    match crate::engine::monitor::current(store, run) {
        Ok(projection) => projection.map(|projection| projection.summary().clone()),
        Err(error) => {
            eprintln!("orx up: run {} monitor: {error:#}", run.id);
            None
        }
    }
}

fn double_option<'de, T, D>(d: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

async fn blocking_api<F>(f: F) -> ApiResult
where
    F: FnOnce() -> std::result::Result<Json<Value>, ApiError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::from(anyhow!("Request worker failed: {e}")))?
}

fn spawn_background_tasks(check_updates: bool) {
    if check_updates {
        tokio::spawn(async {
            loop {
                updates::periodic_update_pass().await;
                let checked = tokio::time::Instant::now();
                while checked.elapsed() < updates::periodic_check_interval() {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            }
        });
    }
    tokio::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            crate::telemetry::retry_outbox();
        }
    });
}

static ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DRAINING: AtomicBool = AtomicBool::new(false);
static IDLE_EXIT: AtomicBool = AtomicBool::new(false);

async fn stop_admitting_if_idle(api: &api_v2::Api) -> Result<bool> {
    IDLE_EXIT.store(true, Ordering::SeqCst);
    let idle = api
        .busy()
        .await
        .map(|busy| !busy && ACTIVE.load(Ordering::SeqCst) == 0);
    if !matches!(idle, Ok(true)) {
        IDLE_EXIT.store(false, Ordering::SeqCst);
    }
    idle
}

struct Active;

impl Active {
    fn new() -> Self {
        ACTIVE.fetch_add(1, Ordering::SeqCst);
        Active
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) async fn track_active(request: axum::extract::Request, next: Next) -> Response {
    if IDLE_EXIT.load(Ordering::SeqCst) {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if matches!(
        request.uri().path(),
        "/api/events" | "/api/v2/events" | "/api/v2/hello" | "/api/internal/permissions"
    ) {
        return next.run(request).await;
    }
    let request = if request.uri().path() == "/api/internal/mcp" {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, 2 * 1024 * 1024).await else {
            return ApiError(
                axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                "The agent's tool call is too large or was cut off.".into(),
            )
            .into_response();
        };
        let waits = serde_json::from_slice::<Value>(&bytes)
            .is_ok_and(|call| call["method"] == "tools/call" && call["params"]["name"] == "wait");
        let request = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
        if waits {
            return next.run(request).await;
        }
        request
    } else {
        request
    };
    // Count first, then check: paired with the drain's set-then-count, one side always sees the other.
    let active = loop {
        let active = Active::new();
        if IDLE_EXIT.load(Ordering::SeqCst) {
            return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        if !DRAINING.load(Ordering::SeqCst) {
            break active;
        }
        drop(active);
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    next.run(request).await.map(|body| {
        axum::body::Body::new(ActiveBody {
            body,
            _active: active,
        })
    })
}

struct ActiveBody {
    body: axum::body::Body,
    _active: Active,
}

impl axum::body::HttpBody for ActiveBody {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<std::result::Result<hyper::body::Frame<Self::Data>, Self::Error>>>
    {
        std::pin::Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.size_hint()
    }
}

const ORPHANED_RUN_SCAN_INTERVAL: Duration = Duration::from_secs(60);
const REMOTE_CLEANUP_INTERVAL: Duration = Duration::from_secs(60);

async fn reclaim_orphaned_run_artifacts(
    moving: Arc<AtomicBool>,
    gate: Arc<tokio::sync::Mutex<()>>,
) {
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut reported = HashSet::new();
    loop {
        let mut more = false;
        if !moving.load(Ordering::SeqCst) {
            let _gate = gate.lock().await;
            if !moving.load(Ordering::SeqCst) {
                match tokio::task::spawn_blocking(|| {
                    Store::open()?.cleanup_orphaned_run_artifacts()
                })
                .await
                {
                    Ok(Ok(pass)) => {
                        more = pass.more;
                        for (run_id, error) in pass.kept {
                            if reported.insert(run_id.clone()) {
                                eprintln!("orx up: keeping run artifacts for {run_id}: {error}");
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        eprintln!("orx up: could not clean orphaned run artifacts: {error}")
                    }
                    Err(error) => {
                        eprintln!("orx up: orphaned run artifact cleanup failed: {error}")
                    }
                }
                let sweeps = [
                    (
                        "chat attachments",
                        Store::cleanup_orphaned_chat_attachments as fn(&Store) -> Result<bool>,
                    ),
                    (
                        "native chat history",
                        Store::cleanup_orphaned_native_sessions,
                    ),
                ];
                for (label, sweep) in sweeps {
                    match tokio::task::spawn_blocking(move || sweep(&Store::open()?)).await {
                        Ok(Ok(left)) => more |= left,
                        Ok(Err(error)) => {
                            if reported.insert(format!("{label}: {error}")) {
                                eprintln!("orx up: could not clean orphaned {label}: {error}");
                            }
                        }
                        Err(error) => eprintln!("orx up: orphaned {label} cleanup failed: {error}"),
                    }
                }
            }
        }
        let pause = if more {
            Duration::from_secs(1)
        } else {
            ORPHANED_RUN_SCAN_INTERVAL
        };
        tokio::time::sleep(pause).await;
    }
}

pub(crate) async fn with_gated_store<T: Send + 'static>(
    moving: &AtomicBool,
    gate: &tokio::sync::Mutex<()>,
    f: impl FnOnce(&Store) -> Result<T> + Send + 'static,
) -> Option<Result<T>> {
    if moving.load(Ordering::SeqCst) {
        return None;
    }
    let _gate = gate.lock().await;
    if moving.load(Ordering::SeqCst) {
        return None;
    }
    Some(
        tokio::task::spawn_blocking(move || f(&Store::open()?))
            .await
            .unwrap_or_else(|error| Err(anyhow!("store task failed: {error}"))),
    )
}

async fn reclaim_remote_run_dirs(moving: Arc<AtomicBool>, gate: Arc<tokio::sync::Mutex<()>>) {
    tokio::time::sleep(Duration::from_secs(30)).await;
    let mut reported = HashSet::new();
    let mut plan_error = None;
    let mut report = |failures: Vec<(String, String)>| {
        for (run_id, error) in failures {
            if reported.insert(run_id.clone()) {
                eprintln!("orx up: remote cleanup for run {run_id}: {error}");
            }
        }
    };
    loop {
        match with_gated_store(&moving, &gate, local::remote_cleanup::plan).await {
            Some(Ok((batches, rejected))) => {
                plan_error = None;
                report(rejected);
                if !batches.is_empty() {
                    let results = local::remote_cleanup::clean(batches, &moving, &gate).await;
                    match with_gated_store(&moving, &gate, move |store| {
                        local::remote_cleanup::record(store, results)
                    })
                    .await
                    {
                        Some(Ok(failures)) => report(failures),
                        Some(Err(error)) => {
                            eprintln!("orx up: could not record remote cleanup: {error}")
                        }
                        None => {}
                    }
                }
            }
            Some(Err(error)) => {
                let error = error.to_string();
                if plan_error.as_ref() != Some(&error) {
                    eprintln!("orx up: could not plan remote cleanup: {error}");
                    plan_error = Some(error);
                }
            }
            None => {}
        }
        tokio::time::sleep(REMOTE_CLEANUP_INTERVAL).await;
    }
}

fn spawn_restart_when_idle(state: AppState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(UPDATE_SAMPLE_INTERVAL).await;
            let status = updates::status();
            if !(status.auto_update
                && status.restart_required
                && (updates::deferred_update_due() || updates::updated_exe_on_disk().await))
            {
                continue;
            }
            if begin_restart(&state, 0, false).await.is_ok() {
                state.restart.notify_one();
                return;
            }
        }
    });
}

static RESTART_COMMITTED: tokio::sync::Mutex<bool> = tokio::sync::Mutex::const_new(false);

async fn begin_restart(
    state: &AppState,
    own_requests: usize,
    stop_agents: bool,
) -> std::result::Result<(), &'static str> {
    let mut committed = RESTART_COMMITTED.lock().await;
    if *committed {
        return Ok(());
    }
    DRAINING.store(true, Ordering::SeqCst);
    let blocked = if ACTIVE.load(Ordering::SeqCst) > own_requests {
        Some("a request, a sign-in, a terminal or an import is still in progress.")
    } else if state.data_dir_move_in_progress.load(Ordering::SeqCst) {
        Some("the data directory is moving.")
    } else if state.opencode_signins.in_progress() {
        Some("an OpenCode sign-in is still open.")
    } else if state.remote_sessions.list().await.iter().any(|session| {
        matches!(
            session.status,
            RemoteSessionStatus::Applying | RemoteSessionStatus::Updating
        )
    }) {
        Some("OpenResearch is installing on a remote machine.")
    } else if !stop_agents && !state.chat.stop_admitting_unless_restart_stops().await {
        Some("an agent is working that a restart would stop.")
    } else {
        None
    };
    if let Some(blocked) = blocked {
        DRAINING.store(false, Ordering::SeqCst);
        return Err(blocked);
    }
    state.chat.stop_admitting();
    *committed = true;
    Ok(())
}

fn reject_if_moving(state: &AppState) -> std::result::Result<(), ApiError> {
    if state
        .data_dir_move_in_progress
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "A data-directory move is in progress. Try again once it finishes.".into(),
        ));
    }
    Ok(())
}

fn reject_if_stopping(state: &AppState) -> std::result::Result<(), ApiError> {
    if state.stopping.load(Ordering::SeqCst) {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "The persistent OpenResearch host is stopping.".into(),
        ));
    }
    Ok(())
}

async fn app_window_state() -> ApiResult {
    Ok(Json(json!({ "busy": api_v2::busy().await? })))
}

async fn quit_app_window() -> StatusCode {
    tokio::spawn(async {
        api_v2::force_stop_runs().await;
        SHUTDOWN_REQUESTED.notify_one();
    });
    StatusCode::NO_CONTENT
}

fn default_true() -> bool {
    true
}

#[derive(rust_embed::RustEmbed)]
#[folder = "ui/dist"]
#[cfg_attr(debug_assertions, allow_missing = true)]
struct UiDist;

#[cfg(not(debug_assertions))]
const _: () = assert!(
    !include_str!("../../ui/dist/index.html").is_empty(),
    "Run pnpm build in ui/ before a release build"
);

const NOT_BUILT_PAGE: &str = "<!doctype html><html><head><title>orx up</title></head>\
<body style=\"font-family:system-ui;background:#111;color:#ddd;display:grid;place-items:center;height:100vh;margin:0\">\
<div><h1>UI not built</h1><p>Run <code>pnpm build</code> in <code>ui/</code>, then rebuild orx.</p>\
<p>The API is live at <code>/api/health</code>.</p></div></body></html>";

fn mime_for(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        Some("json") | Some("map") => "application/json",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn asset_response(path: &str, file: rust_embed::EmbeddedFile) -> Response {
    // index.html must revalidate every load or browsers heuristically cache it
    // and keep loading a stale (hashed) bundle; the hashed assets themselves
    // are immutable by name. favicon.svg is likewise served under a fixed name.
    let cache = if path == "index.html" || path == "favicon.svg" {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };
    (
        [
            (header::CONTENT_TYPE, mime_for(path)),
            (header::CACHE_CONTROL, cache),
        ],
        file.data.into_owned(),
    )
        .into_response()
}

pub(crate) async fn spa(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") || path == "api" {
        return not_found("route").into_response();
    }
    let candidate = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = UiDist::get(candidate) {
        return asset_response(candidate, file);
    }
    match UiDist::get("index.html") {
        Some(file) => asset_response("index.html", file),
        None => Html(NOT_BUILT_PAGE).into_response(),
    }
}
