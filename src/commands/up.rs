use std::collections::{BTreeMap, HashMap, HashSet};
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

use crate::commands::remote_host::{DashboardLock, RemoteAuth};
use crate::commands::up_remote;
use crate::local;
use crate::local::chat::ChatHost;
use crate::local::opencode::AgentHost;
use crate::local::overleaf::LinkedProject;
use crate::ui_event::UiEvent;
use crate::updates;
use crate::workspace_state::{GlobalWorkspaceState, ProjectWorkspace, WorkspaceState};
use crate::{browser, UpArgs};
use remote::gateway::RemoteSessionStatus;
use remote::host::HostDescriptor;
use store::{
    is_terminal_status, SshHostTest, Store, StoredAgentSelection, StoredChatSession, StoredRun,
    UiStateChanges,
};
use system::error::{anyhow, Context as _, Result};
use system::now_ms;

pub(crate) mod agent_tools;
pub(crate) mod announcement;
pub(crate) mod api_v2;
pub(crate) mod caller;
pub(crate) mod command;
pub(crate) mod compute_settings;
mod gpus;
mod harness_setup;
pub(crate) mod model_feed;
mod network;
mod project_settings;
mod public_feed;
mod search;
mod swarm;
mod system_metrics;
mod terminals;
mod usage;
use command::ErrorBody as _;
use compute_settings::*;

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
                browser::open_dashboard(&url, crate::telemetry::launch_mode(&args));
            }
            return Ok(());
        }
    }
    updates::note_startup_image();
    let port = args.port;
    let persistent_host = args.remote_host;
    let data_dir = crate::commands::remote_host::canonical_data_dir()?;
    let dashboard_lock = DashboardLock::acquire(&data_dir)?;
    let _store_owner = store::claim_owner();
    if persistent_host {
        if let Err(error) = account::alphaxiv::forget_forwarded() {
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
    let clock: Arc<dyn system::clock::Clock> = Arc::new(system::clock::SystemClock::new());
    let engine = Arc::new(crate::engine::Engine::new(Store::open()?, clock.clone()));
    let runtime = crate::engine::runtime::Runtime::new(
        engine.clone(),
        clock.clone(),
        system::data_dir::data_dir(),
        Some(remote::ssh::hosts::ssh_config()),
    );
    let instance = uuid::Uuid::new_v4().to_string();
    let project_lifecycle = Arc::new(ProjectLifecycle::default());
    let data_dir_move_in_progress = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));

    let agent = Arc::new(AgentHost::new(args.model.clone()));
    agent.start_reaper();
    let claude = Arc::new(local::claude::ClaudeHost::new());
    claude.start_reaper();
    local::codex::host().start_reaper();
    let chat = Arc::new(ChatHost::new(agent.clone(), claude.clone()));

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
        system::data_dir::data_dir(),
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
        remote_sessions: remote::gateway::RemoteSessionManager::new(),
        remote_instance_id: remote_instance_id.clone(),
        stopping: stopping.clone(),
        dashboard_locks: Arc::new(std::sync::Mutex::new(vec![dashboard_lock])),
        restart: Arc::new(tokio::sync::Notify::new()),
        app_window: args.app_window,
        headless: args.headless,
        reopen: Arc::default(),
        trackio: Arc::default(),
        opencode_signins: Arc::default(),
        terminals: Arc::default(),
        swarm_coordinator: local::swarm::SwarmCoordinatorHandle::new(),
    };
    state.terminals.adopt(crate::keep::entries()?).await;
    if let Err(error) = state.remote_sessions.restore().await {
        eprintln!("orx up: {error:#}");
    }
    if !persistent_host {
        let remote_sessions = state.remote_sessions.clone();
        tokio::spawn(async move { remote_sessions.update_saved_remotes().await });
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
                system::config::paced(store::CHAT_TURN_LEASE_TTL + Duration::from_secs(1));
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
    tokio::spawn(local::swarm::run_coordinator(
        state.chat.clone(),
        state.swarm_coordinator.clone(),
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
    local::overleaf_live::set_event_sink(Box::new(move |event| live_events.emit(event)));

    let app = router(state.clone(), api.clone(), remote_auth.clone(), reach)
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
                    build_id: Some(account::updates::current_build_id().into()),
                    dashboard_protocol: remote::gateway::DASHBOARD_PROTOCOL,
                    control_protocol: remote::host::CONTROL_PROTOCOL,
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
    if let Some(session) = system::ssh_session::detect_ssh_session() {
        eprint!("{}", session.instructions(actual_port));
    } else {
        eprintln!("orx up: dashboard on {url}");
        if let Some(warning) = system::bash::missing_toolchain() {
            eprintln!("orx up: warning: {warning}");
        }
        if !args.app_window && !persistent_host && std::io::stderr().is_terminal() {
            eprintln!(
                "orx up: the OpenResearch desktop app opens these same projects: {}",
                account::updates::desktop_app_download_url()
            );
        }
        if !args.no_browser && !args.app_window {
            browser::open_dashboard(&url, crate::telemetry::launch_mode(&args));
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
                tokio::time::sleep(system::config::paced(Duration::from_millis(100))).await;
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
        tokio::join!(
            crate::local::harness::api::Agent::shutdown(&crate::local::harness::codex::Codex),
            claude.shutdown()
        );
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
        system::atomic_write_with_mode(&path, &serde_json::to_vec(self)?, Some(0o600))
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
    remote_sessions: remote::gateway::RemoteSessionManager,
    remote_instance_id: Option<String>,
    stopping: Arc<AtomicBool>,
    dashboard_locks: Arc<std::sync::Mutex<Vec<DashboardLock>>>,
    restart: Arc<tokio::sync::Notify>,
    app_window: bool,
    headless: bool,
    reopen: Arc<AtomicBool>,
    trackio: Arc<crate::local::trackio::LocalServer>,
    opencode_signins: Arc<local::opencode_signin::SignIns>,
    terminals: Arc<terminals::Terminals>,
    swarm_coordinator: local::swarm::SwarmCoordinatorHandle,
}

async fn project_publication_lock(
    state: &AppState,
    project_id: &str,
) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = {
        let mut locks = state.publication_locks.lock().await;
        locks
            .entry(project_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    lock.lock_owned().await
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
    fn admit(&self, project_id: &str) -> std::result::Result<ProjectAdmissionLease, ApiError> {
        let mut state = self.inner.lock().unwrap();
        if project_id == "__project_create__" && !state.deleting.is_empty() {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A project is being deleted. Try again once it is gone.".into(),
            ));
        }
        if state.deleting.contains(project_id) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "This project is being deleted, so it can't start anything new.".into(),
            ));
        }
        *state.admissions.entry(project_id.to_string()).or_default() += 1;
        Ok(ProjectAdmissionLease {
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
        let admission = lifecycle.admit(project)?;
        if moving.load(Ordering::SeqCst) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A data-directory move is in progress. Try again once it finishes.".into(),
            )
            .into());
        }
        Ok(Box::new(admission))
    })
}

fn router(
    state: AppState,
    api: Arc<api_v2::Api>,
    remote_auth: Option<RemoteAuth>,
    reach: up_remote::Reach,
) -> Router {
    let app = Router::new()
        .route("/api/projects/{id}/share", post(share_project))
        .route("/api/projects/{id}/publish", post(publish_project_link))
        .route("/api/projects/import", post(import_shared_project))
        .route(
            "/api/projects/{id}/experiments",
            get(list_experiments).post(create_experiment),
        )
        .route("/api/projects/{id}/runs", get(list_project_runs))
        .route("/api/compute/backends", get(compute_backends))
        .route("/api/runs/{id}", get(get_run))
        .route("/api/runs/{id}/tensorboard", get(run_tensorboard))
        .route("/api/instances", get(list_instances))
        .route("/api/runs/{id}/cancel", post(cancel_run))
        .route("/api/runs/{id}/logs", get(run_logs))
        .route("/api/runs/{id}/diff", get(run_diff))
        .route("/api/experiments/{id}/diff", get(experiment_diff))
        .route(
            "/api/experiments/{id}",
            get(get_experiment)
                .patch(update_experiment)
                .delete(delete_experiment),
        )
        .route(
            "/api/experiments/{id}/archive",
            axum::routing::patch(set_experiment_archive),
        )
        .route("/api/experiments/{id}/commits", get(experiment_commits))
        .route(
            "/api/experiments/{id}/commits/{sha}/diff",
            get(experiment_commit_diff),
        )
        .route("/api/projects/{id}/file/raw", get(project_raw_file))
        .route(
            "/api/projects/{id}/file/overleaf/upload",
            get(overleaf_upload),
        )
        .route("/api/files/abs/raw", get(absolute_raw_file))
        .route(
            "/api/settings/ssh/config",
            get(ssh_config).put(save_ssh_config),
        )
        .route("/api/projects/{id}/files/file", get(serve_artifact))
        .route("/api/projects/{id}/terminal", get(project_terminal))
        .route(
            "/api/projects/{id}/terminals/{terminal_id}",
            axum::routing::delete(close_project_terminal),
        )
        .route("/api/events", get(events))
        .route(
            "/api/settings/run-engine",
            get(run_engine_settings).post(set_run_engine),
        )
        .route("/api/settings/hf", get(hf_settings).post(set_hf_token))
        .route("/api/settings/hf/namespace", post(set_hf_namespace))
        .route(
            "/api/settings/tinker",
            get(tinker_settings).post(set_tinker_key),
        )
        .route(
            "/api/settings/k8s",
            get(k8s_settings).post(set_k8s_settings),
        )
        .route(
            "/api/settings/modal",
            get(modal_settings).post(set_modal_token),
        )
        .route(
            "/api/settings/vercel",
            get(vercel_settings).post(set_vercel),
        )
        .route("/api/settings/vercel/scopes", post(vercel_scopes_route))
        .route("/api/settings/data-dir/move", post(move_data_dir))
        .route(
            "/api/settings/ssh",
            get(ssh_settings).post(save_ssh_settings),
        )
        .route("/api/settings/ssh/default", post(save_ssh_default))
        .route(
            "/api/compute/configure/{backend}",
            post(compute_settings::configure),
        )
        .route("/api/ssh-service/active-runs", get(ssh_service_active_runs))
        .route("/api/settings/ssh/master", get(ssh_master_status))
        .route("/api/settings/ssh/preflight", post(ssh_preflight))
        .route("/api/settings/ssh/connect", get(ssh_connect))
        .route("/api/settings/ssh/hosts", post(add_compute_host))
        .route(
            "/api/settings/ssh/hosts/{host}",
            axum::routing::delete(remove_compute_host),
        )
        .route("/api/remote/hosts", get(remote_hosts).post(add_remote_host))
        .route(
            "/api/remote/hosts/{host}",
            axum::routing::put(update_remote_host).delete(remove_remote_host),
        )
        .route(
            "/api/remote/sessions",
            get(remote_sessions).post(create_remote_session),
        )
        .route("/api/remote/sessions/{id}", get(remote_session))
        .route(
            "/api/remote/sessions/{id}/reconnect",
            post(reconnect_remote_session),
        )
        .route(
            "/api/remote/sessions/{id}/update",
            post(update_remote_session),
        )
        .route(
            "/api/remote/sessions/{id}/disconnect",
            post(disconnect_remote_session),
        )
        .route("/_orx/runtime", get(local_runtime))
        .route(
            "/_orx/workspaces/{id}/{*path}",
            axum::routing::any(remote_workspace),
        )
        .route(
            "/api/settings/slurm",
            get(slurm_settings).post(set_slurm_settings),
        )
        .route("/api/settings/slurm/preflight", post(slurm_preflight))
        .route(
            "/api/settings/ray",
            get(ray_settings).post(set_ray_settings),
        )
        .route("/api/settings/ray/preflight", post(ray_preflight))
        .route("/api/settings/compute", get(compute_settings))
        .route("/api/settings/compute/default", post(set_compute_default))
        .route("/api/settings/local", get(local_machine_settings))
        .route("/api/settings/openresearch", get(openresearch_settings))
        .route("/api/settings/openresearch/login", get(openresearch_login))
        .route("/api/settings/alphaxiv/login", get(alphaxiv_login))
        .route("/api/settings/commands/run", get(run_settings_command))
        .route(
            "/api/settings/openresearch/ssh-key",
            post(add_openresearch_ssh_key),
        )
        .route(
            "/api/settings/lit-sources/effective",
            get(effective_lit_sources),
        )
        .route(
            "/api/harnesses/{id}/install",
            axum::routing::delete(remove_harness_install),
        )
        .route("/api/harnesses/setup", get(harness_setup::connect))
        .route(
            "/api/settings/instructions",
            get(get_instructions).put(save_instructions),
        )
        .route(
            "/api/system/metrics",
            get(system_metrics::get_system_metrics),
        )
        .route("/api/compute/gpus", get(gpus::get_compute_gpus))
        .route("/api/internal/permissions", post(bridge_permission))
        .route("/api/internal/mcp", post(agent_tools::agent_tools))
        .route("/api/chat/attachments/{*name}", get(chat_attachment));
    let app = if state.app_window {
        app.route("/api/app-window", get(app_window_state))
            .route("/api/app-window/quit", post(quit_app_window))
    } else {
        app
    };
    let app = if state.headless {
        let api = api.clone();
        app.route(
            "/api/headless/stop-if-idle",
            post(move || stop_headless_if_idle(api)),
        )
    } else {
        app
    };
    let app = command::mount(app)
        .fallback(spa)
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state);
    server_router(app.merge(api_v2::routes(api)), remote_auth, reach)
}

fn server_router(app: Router, remote_auth: Option<RemoteAuth>, reach: up_remote::Reach) -> Router {
    let forwarded_alphaxiv = axum::routing::put(keep_forwarded_alphaxiv)
        .delete(forget_forwarded_alphaxiv)
        .layer(DefaultBodyLimit::max(16 * 1024));
    let app = match remote_auth {
        Some(_) => app.route("/_orx/alphaxiv", forwarded_alphaxiv),
        None => app,
    };
    let app = Router::new().fallback_service(tower::Layer::layer(
        &middleware::from_fn(caller::resolve_current_project),
        app,
    ));
    let app = app
        .layer(middleware::from_fn(caller::refuse_other_versions))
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
    let attachment = provided
        .as_ref()
        .is_some_and(|digest| auth.matches_attachment(digest));
    if attachment && path.starts_with("/api/") && path != "/api/health" {
        let laptop = request
            .headers()
            .get(remote::gateway::BUILD_HEADER)
            .map(|value| value.to_str().unwrap_or_default());
        if let Some(refusal) = laptop_build_mismatch(laptop) {
            return ApiError(StatusCode::CONFLICT, refusal).into_response();
        }
    }
    let session = attachment
        || provided
            .as_ref()
            .is_some_and(|digest| auth.matches_callback(digest));
    if session {
        next.run(request).await
    } else {
        ApiError(
            StatusCode::UNAUTHORIZED,
            "Remote session authentication required.".into(),
        )
        .into_response()
    }
}

fn laptop_build_mismatch(laptop: Option<&str>) -> Option<String> {
    let ours = account::updates::current_build_id();
    match laptop {
        Some(laptop) if laptop == ours => None,
        Some(laptop) => Some(format!(
            "This machine runs OpenResearch {ours}, but the computer opening it runs {laptop}, and they must match. Reconnect to it from that computer to bring them to the same version."
        )),
        None => Some(format!(
            "This machine runs OpenResearch {ours}, newer than the computer opening it. Update OpenResearch on that computer, then reconnect."
        )),
    }
}

async fn keep_forwarded_alphaxiv(body: axum::body::Bytes) -> Result<StatusCode, ApiError> {
    account::alphaxiv::keep_forwarded(&body).map_err(|error| match error
        .downcast_ref::<account::alphaxiv::HttpFailure>(
    ) {
        Some(failure) => ApiError(failure.status, failure.message.clone()),
        None => error.into(),
    })?;
    Ok(StatusCode::NO_CONTENT)
}

async fn forget_forwarded_alphaxiv() -> Result<StatusCode, ApiError> {
    account::alphaxiv::forget_forwarded()?;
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

#[derive(Debug)]
pub(crate) struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        command::error_response(self.status(), self.detail())
    }
}

impl command::ErrorBody for ApiError {
    fn status(&self) -> StatusCode {
        self.0
    }

    fn detail(self) -> command::ErrorDetail {
        command::ErrorDetail::Message { error: self.1 }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for ApiError {}

impl schemars::JsonSchema for ApiError {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ApiError".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": { "error": { "type": "string" } },
            "required": ["error"],
        })
    }
}

const DB_BUSY: &str = "OpenResearch's database is busy. Try again in a moment.";

impl From<system::error::Error> for ApiError {
    fn from(err: system::error::Error) -> Self {
        let err = match err.downcast::<ApiError>() {
            Ok(error) => return error,
            Err(err) => err,
        };
        if store::is_db_locked(&err) {
            return Self(StatusCode::SERVICE_UNAVAILABLE, DB_BUSY.into());
        }
        if err.is::<local::resolve::NotFound>() {
            return Self(StatusCode::NOT_FOUND, format!("{err:#}"));
        }
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}"))
    }
}

fn bad_request(err: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, err.to_string())
}

fn refused(err: system::error::Error) -> ApiError {
    match ApiError::from(err) {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, message) => bad_request(message),
        error => error,
    }
}

fn not_found(what: &str) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, format!("{what} not found"))
}

type ApiResult = std::result::Result<Json<Value>, ApiError>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiRun {
    #[serde(flatten)]
    run: crate::plane::Run,
    project_id: String,
    backend: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    lost_reason: Option<String>,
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
        let launch = store
            .engine_run_state(&run.id)?
            .filter(|_| crate::engine::is_engine_row(run))
            .and_then(|state| state.launch);
        let collection = store.log_collection(&run.id)?;
        Ok(Self {
            run: crate::plane::Run::new(store, run)?,
            project_id: run.project_id.clone(),
            backend: store::public_backend(&run.backend_json, launch.as_ref()),
            command: Some(run.command.clone()).filter(|c| !c.is_empty()),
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

fn run_outcome(store: &Store, run: &StoredRun) -> Option<Value> {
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

fn run_monitor_summary(store: &Store, run: &StoredRun) -> Option<Value> {
    match crate::engine::monitor::current(store, run) {
        Ok(projection) => projection.map(|projection| projection.summary().clone()),
        Err(error) => {
            eprintln!("orx up: run {} monitor: {error:#}", run.id);
            None
        }
    }
}

struct Health;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct HealthOutput {
    ok: bool,
    version: &'static str,
    dashboard_protocol: u32,
    instance_id: Option<String>,
}

impl command::Command for Health {
    const NAME: &'static str = "health";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/health";
    type Path = ();
    type Input = ();
    type Output = HealthOutput;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<HealthOutput, ApiError> {
        Ok(HealthOutput {
            ok: true,
            version: env!("CARGO_PKG_VERSION"),
            dashboard_protocol: remote::gateway::DASHBOARD_PROTOCOL,
            instance_id: cx.state.remote_instance_id,
        })
    }
}

struct FileManager;

#[derive(Deserialize, schemars::JsonSchema)]
struct FileManagerInput {
    locale: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct FileManagerOutput {
    os: &'static str,
    name: Option<String>,
}

impl command::Command for FileManager {
    const NAME: &'static str = "fileManager";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/file-manager";
    type Path = ();
    type Input = FileManagerInput;
    type Output = FileManagerOutput;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        input: FileManagerInput,
    ) -> std::result::Result<FileManagerOutput, ApiError> {
        let locale = input.locale.unwrap_or_default();
        let name = tokio::task::spawn_blocking(move || crate::editors::file_manager_name(&locale))
            .await
            .ok()
            .flatten();
        Ok(FileManagerOutput {
            os: std::env::consts::OS,
            name,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CompleteOnboardingReq {
    profile: Option<String>,
    harness: String,
    model: Option<String>,
    permission_mode: Option<String>,
    reasoning_level: Option<String>,
    #[serde(default)]
    research_areas: Vec<String>,
    #[serde(default)]
    other_area: Option<String>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    papers: Vec<system::settings::ProfilePaper>,
}

const RESEARCH_AREAS: [&str; 4] = ["AI/ML", "Biology", "Physics", "Other"];

fn preferred_permission_mode(harness: &str, mode: Option<String>) -> Option<String> {
    match mode.as_deref() {
        Some("plan") => local::harness::effective_permission_id(harness, None),
        _ => mode,
    }
}

fn normalize_research_profile(
    research_areas: Vec<String>,
    other_area: Option<String>,
    background: Option<String>,
    papers: Vec<system::settings::ProfilePaper>,
) -> std::result::Result<system::settings::ResearchProfile, ApiError> {
    let mut normalized_areas = Vec::with_capacity(research_areas.len());
    for area in research_areas {
        let area = area.trim().to_string();
        if !RESEARCH_AREAS.contains(&area.as_str()) {
            return Err(bad_request(format!("unknown research area: {area}")));
        }
        if normalized_areas.contains(&area) {
            return Err(bad_request(format!("duplicate research area: {area}")));
        }
        normalized_areas.push(area);
    }
    let other_area = other_area.filter(|value| !value.trim().is_empty());
    let includes_other = normalized_areas.iter().any(|area| area == "Other");
    if includes_other && other_area.is_none() {
        return Err(bad_request(
            "describe your research area when choosing Other",
        ));
    }
    if !includes_other && other_area.is_some() {
        return Err(bad_request(
            "choose Other before describing another research area",
        ));
    }
    Ok(system::settings::ResearchProfile {
        research_areas: normalized_areas,
        other_area,
        background: background.filter(|value| !value.trim().is_empty()),
        papers,
    })
}

struct CompleteOnboarding;

#[derive(Serialize, schemars::JsonSchema)]
struct OnboardingCompletion {
    project: Value,
    selection: local::demo::DemoSelection,
}

impl command::Command for CompleteOnboarding {
    const NAME: &'static str = "onboarding.complete";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/onboarding/complete";
    type Path = ();
    type Input = CompleteOnboardingReq;
    type Output = OnboardingCompletion;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: CompleteOnboardingReq,
    ) -> std::result::Result<OnboardingCompletion, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        if !local::harness::is_chat_harness(&req.harness) {
            return Err(bad_request(format!("unknown agent: {}", req.harness)));
        }
        let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
        let permission_mode = nonempty(req.permission_mode);
        if permission_mode
            .as_deref()
            .is_some_and(|mode| local::harness::permission_mode_for(&req.harness, mode).is_none())
        {
            return Err(bad_request(
                "invalid permission mode for the selected agent",
            ));
        }
        if let Some(profile) = &req.profile {
            local::agent_profiles::home(profile, &req.harness).map_err(bad_request)?;
        }
        let model = selected_chat_model(
            &state,
            &req.harness,
            req.profile.as_deref(),
            req.model.as_deref(),
        )
        .await
        .map_err(bad_request)?;
        let selection = local::demo::DemoSelection {
            profile: req.profile,
            harness: req.harness,
            model,
            permission_mode,
            reasoning_level: nonempty(req.reasoning_level),
        };
        let profile = (!req.research_areas.is_empty())
            .then(|| {
                normalize_research_profile(
                    req.research_areas,
                    req.other_area,
                    req.background,
                    req.papers,
                )
            })
            .transpose()?;
        let profile_for_event = profile.clone();
        let completion = tokio::task::spawn_blocking(move || -> Result<_> {
            if let Some(profile) = profile {
                let _ = system::settings::set_profile(profile);
            }
            let completion = local::demo::complete_onboarding(selection)?;
            let store = Store::open()?;
            store.update_ui_state(&UiStateChanges {
                preferred_agent: Some(serde_json::to_value(StoredAgentSelection {
                    profile: completion.selection.profile.clone(),
                    harness: completion.selection.harness.clone(),
                    model: completion.selection.model.clone(),
                    service_tier: None,
                    permission_mode: preferred_permission_mode(
                        &completion.selection.harness,
                        completion.selection.permission_mode.clone(),
                    ),
                    reasoning_level: completion.selection.reasoning_level.clone(),
                })?),
                onboarding_completed: Some(true),
                ..Default::default()
            })?;
            Ok(completion)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("demo seed task failed: {e}")))??;
        if completion.newly_created {
            account::telemetry::capture_onboarding_completed();
            if let Some(profile) = &profile_for_event {
                account::telemetry::capture_onboarding_research_profile(profile);
            }
        }
        Ok(OnboardingCompletion {
            project: project_json(&completion.project),
            selection: completion.selection,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SkillsQ {
    harness: Option<String>,
    project: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum SkillSource {
    Builtin,
    User,
    Project,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SkillEntry {
    name: String,
    description: String,
    source: SkillSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    harness: Option<Option<String>>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SkillList {
    skills: Vec<SkillEntry>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SkillContent {
    name: String,
    content: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SkillNamePath {
    name: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct Done {
    ok: bool,
}

struct ListSkills;
struct GetSkill;
struct ListUserSkills;
struct UploadUserSkill;
struct DeleteUserSkill;
struct GetUserSkill;
struct UpdateUserSkill;

impl command::Command for ListSkills {
    const NAME: &'static str = "skills.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/skills";
    type Path = ();
    type Input = SkillsQ;
    type Output = SkillList;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: SkillsQ,
    ) -> std::result::Result<SkillList, ApiError> {
        tokio::task::spawn_blocking(move || {
            let project = q
                .project
                .as_deref()
                .and_then(|id| Store::open().ok()?.get_local_project(id).ok().flatten());
            let project_skills = project
                .as_ref()
                .map(|project| {
                    crate::local::user_skills::list_project_skills(
                        std::path::Path::new(&project.repo_path),
                        q.harness.as_deref(),
                    )
                })
                .unwrap_or_default();
            let project_names: HashSet<_> =
                project_skills.iter().map(|skill| &skill.name).collect();
            let builtin = |name: &str, description: String| SkillEntry {
                name: name.to_string(),
                description,
                source: SkillSource::Builtin,
                plugin: None,
                harness: None,
            };
            let mut skills: Vec<SkillEntry> = crate::local::skills::CATALOG
                .iter()
                .map(|s| builtin(s.name, s.description.to_string()))
                .collect();
            for s in crate::local::agent_skills::skills(crate::local::agent_skills::SkillSet::Local)
            {
                skills.push(builtin(s.name, s.description()));
            }
            for s in crate::local::user_skills::list_for_harness(q.harness.as_deref()) {
                skills.push(SkillEntry {
                    name: if project_names.contains(&s.name) {
                        format!("{}@u", s.name)
                    } else {
                        s.name
                    },
                    description: s.description,
                    source: SkillSource::User,
                    plugin: Some(s.plugin),
                    harness: Some(q.harness.clone()),
                });
            }
            for s in project_skills {
                skills.push(SkillEntry {
                    name: format!("{}@p", s.name),
                    description: s.description,
                    source: SkillSource::Project,
                    plugin: None,
                    harness: Some(q.harness.clone()),
                });
            }
            SkillList { skills }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))
    }
}

impl command::Command for GetSkill {
    const NAME: &'static str = "skills.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/skills/{name}";
    type Path = SkillNamePath;
    type Input = SkillsQ;
    type Output = SkillContent;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SkillNamePath { name }: SkillNamePath,
        q: SkillsQ,
    ) -> std::result::Result<SkillContent, ApiError> {
        if crate::local::user_skills::parse_selection(&name).is_none() {
            return Err(bad_request("invalid skill name"));
        }
        let github_enabled = if let Some(project_id) = q.project.as_deref() {
            Store::open()
                .ok()
                .and_then(|store| store.get_local_project(project_id).ok().flatten())
                .is_some_and(|project| project.github_enabled())
        } else {
            false
        };
        if let Some(content) = crate::local::skills::instructions(&name, false, github_enabled) {
            return Ok(SkillContent { name, content });
        }
        let bundled =
            crate::local::agent_skills::skills(crate::local::agent_skills::SkillSet::Local)
                .into_iter()
                .find(|skill| skill.name == name);
        if let Some(content) =
            bundled.and_then(|skill| crate::local::user_skills::strip_frontmatter(skill.content))
        {
            return Ok(SkillContent {
                name,
                content: content.to_string(),
            });
        }
        let skill_name = name.clone();
        let project_repo = q
            .project
            .as_deref()
            .and_then(|id| Store::open().ok()?.get_local_project(id).ok().flatten())
            .map(|project| project.repo_path);
        let content = tokio::task::spawn_blocking(move || {
            crate::local::user_skills::content(
                &skill_name,
                q.harness.as_deref(),
                project_repo.as_deref().map(std::path::Path::new),
            )
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .ok_or_else(|| not_found("skill"))?;
        Ok(SkillContent { name, content })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct UserSkillView {
    name: String,
    origin: Option<String>,
    bytes: u64,
    updated_at: i64,
}

impl UserSkillView {
    fn of(s: crate::local::user_skills::UserSkill) -> Self {
        Self {
            name: s.name,
            origin: s.origin,
            bytes: s.bytes,
            updated_at: s.updated_at,
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct UserSkillList {
    skills: Vec<UserSkillView>,
    discovery: Vec<crate::local::user_skills::SkillDiscovery>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SavedUserSkill {
    skill: UserSkillView,
}

impl command::Command for ListUserSkills {
    const NAME: &'static str = "userSkills.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/user-skills";
    type Path = ();
    type Input = ();
    type Output = UserSkillList;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<UserSkillList, ApiError> {
        tokio::task::spawn_blocking(|| {
            let (skills, discovery) = crate::local::user_skills::list();
            UserSkillList {
                skills: skills.into_iter().map(UserSkillView::of).collect(),
                discovery,
            }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct UploadSkillReq {
    filename: String,
    content_base64: String,
}

impl command::Command for UploadUserSkill {
    const NAME: &'static str = "userSkills.upload";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/user-skills";
    type Path = ();
    type Input = UploadSkillReq;
    type Output = SavedUserSkill;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: UploadSkillReq,
    ) -> std::result::Result<SavedUserSkill, ApiError> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(req.content_base64.trim())
            .map_err(|e| bad_request(format!("invalid file data: {e}")))?;

        let saved =
            crate::local::user_skills::save_upload(&req.filename, &bytes).map_err(bad_request)?;

        Ok(SavedUserSkill {
            skill: UserSkillView::of(saved),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct DeleteByNameQ {
    name: String,
}

impl command::Command for DeleteUserSkill {
    const NAME: &'static str = "userSkills.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/user-skills";
    type Path = ();
    type Input = DeleteByNameQ;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: DeleteByNameQ,
    ) -> std::result::Result<Done, ApiError> {
        tokio::task::spawn_blocking(move || crate::local::user_skills::delete(&q.name))
            .await
            .map_err(|e| ApiError::from(anyhow!(e)))?
            .map_err(bad_request)?;
        Ok(Done { ok: true })
    }
}

impl command::Command for GetUserSkill {
    const NAME: &'static str = "userSkills.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/user-skills/{name}";
    type Path = SkillNamePath;
    type Input = ();
    type Output = SkillContent;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SkillNamePath { name }: SkillNamePath,
        (): (),
    ) -> std::result::Result<SkillContent, ApiError> {
        let lookup = name.clone();
        let content =
            tokio::task::spawn_blocking(move || crate::local::user_skills::read_markdown(&lookup))
                .await
                .map_err(|e| ApiError::from(anyhow!(e)))?
                .map_err(bad_request)?
                .ok_or_else(|| not_found("skill"))?;
        Ok(SkillContent { name, content })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct UpdateSkillReq {
    content: String,
}

impl command::Command for UpdateUserSkill {
    const NAME: &'static str = "userSkills.update";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/user-skills/{name}";
    type Path = SkillNamePath;
    type Input = UpdateSkillReq;
    type Output = SavedUserSkill;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SkillNamePath { name }: SkillNamePath,
        req: UpdateSkillReq,
    ) -> std::result::Result<SavedUserSkill, ApiError> {
        let saved = tokio::task::spawn_blocking(move || {
            crate::local::user_skills::update_markdown(&name, &req.content)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(bad_request)?;
        Ok(SavedUserSkill {
            skill: UserSkillView::of(saved),
        })
    }
}

fn instructions_json(
    path: &std::path::Path,
    snapshot: &crate::local::chat::instructions::Snapshot,
) -> Value {
    json!({ "content": snapshot.content, "version": snapshot.version, "path": path })
}

async fn get_instructions() -> ApiResult {
    use crate::local::chat::instructions;
    let path = instructions::path();
    let snapshot = tokio::task::spawn_blocking({
        let path = path.clone();
        move || instructions::read(&path)
    })
    .await
    .map_err(|e| ApiError::from(anyhow!(e)))?
    .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    Ok(Json(instructions_json(&path, &snapshot)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveInstructionsReq {
    content: String,
    base_version: String,
}

async fn save_instructions(
    Json(req): Json<SaveInstructionsReq>,
) -> std::result::Result<Response, ApiError> {
    use crate::local::chat::instructions;
    let path = instructions::path();
    let written = tokio::task::spawn_blocking({
        let path = path.clone();
        move || instructions::write(&path, &req.content, &req.base_version)
    })
    .await
    .map_err(|e| ApiError::from(anyhow!(e)))?
    .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
    Ok(match written {
        Ok(saved) => Json(instructions_json(&path, &saved)).into_response(),
        Err(current) => command::error_response(
            StatusCode::CONFLICT,
            command::ErrorDetail::FileChanged {
                error: "Your OpenResearch instructions changed since you opened them. Your edits are kept; review the saved version before saving again.".into(),
                code: command::FileChangedCode::FileChanged,
                current_version: Some(current.version),
                exists: current.exists,
            },
        ),
    })
}

struct ListLatexTemplates;
struct UploadLatexTemplate;
struct DeleteLatexTemplate;

#[derive(Serialize, schemars::JsonSchema)]
struct LatexTemplateList {
    templates: Vec<crate::local::latex_templates::LatexTemplate>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SavedLatexTemplate {
    template: crate::local::latex_templates::LatexTemplate,
}

impl command::Command for ListLatexTemplates {
    const NAME: &'static str = "latexTemplates.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/latex-templates";
    type Path = ();
    type Input = ();
    type Output = LatexTemplateList;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<LatexTemplateList, ApiError> {
        Ok(LatexTemplateList {
            templates: crate::local::latex_templates::list(),
        })
    }
}

impl command::Command for UploadLatexTemplate {
    const NAME: &'static str = "latexTemplates.upload";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/latex-templates";
    type Path = ();
    type Input = UploadSkillReq;
    type Output = SavedLatexTemplate;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: UploadSkillReq,
    ) -> std::result::Result<SavedLatexTemplate, ApiError> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(req.content_base64.trim())
            .map_err(|e| bad_request(format!("invalid file data: {e}")))?;
        let template = crate::local::latex_templates::save_upload(&req.filename, &bytes)
            .map_err(bad_request)?;
        Ok(SavedLatexTemplate { template })
    }
}

impl command::Command for DeleteLatexTemplate {
    const NAME: &'static str = "latexTemplates.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/latex-templates";
    type Path = ();
    type Input = DeleteByNameQ;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: DeleteByNameQ,
    ) -> std::result::Result<Done, ApiError> {
        crate::local::latex_templates::delete(&q.name).map_err(bad_request)?;
        Ok(Done { ok: true })
    }
}

fn project_json(p: &store::LocalProject) -> Value {
    serde_json::to_value(ProjectView::of(p.clone())).expect("ProjectView serializes")
}

struct ListProjects;

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectView {
    #[serde(flatten)]
    project: store::LocalProject,
    artifacts_dir: String,
    files_dir: String,
    path: String,
    github_enabled: bool,
    scratch: bool,
    unnamed: bool,
    github_url: Option<String>,
}

impl ProjectView {
    fn of(project: store::LocalProject) -> Self {
        let dir = local::files::files_dir_display(&project);
        Self {
            artifacts_dir: dir.clone(),
            files_dir: dir,
            path: project.repo_path.clone(),
            github_enabled: project.github_enabled(),
            scratch: project.is_scratch(),
            unnamed: project.is_unnamed_scratch(),
            github_url: project.github_url(),
            project,
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct ProjectList {
    projects: Vec<ProjectView>,
}

impl command::Command for ListProjects {
    const NAME: &'static str = "projects.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = ProjectList;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<ProjectList, ApiError> {
        let projects = Store::open()?
            .list_local_projects()?
            .into_iter()
            .map(ProjectView::of)
            .collect();
        Ok(ProjectList { projects })
    }
}

struct ListProjectActivity;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProjectActivity {
    project_id: String,
    active_agents: usize,
    total_agents: i64,
    running_experiments: i64,
    total_experiments: i64,
    last_message_at: Option<i64>,
    last_activity_at: i64,
}

#[derive(Serialize, schemars::JsonSchema)]
struct ProjectActivityList {
    activity: Vec<ProjectActivity>,
}

impl command::Command for ListProjectActivity {
    const NAME: &'static str = "projects.activity";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/activity";
    type Path = ();
    type Input = ();
    type Output = ProjectActivityList;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<ProjectActivityList, ApiError> {
        let busy: HashSet<String> = cx.state.chat.busy_sessions().await.into_iter().collect();
        tokio::task::spawn_blocking(move || -> Result<ProjectActivityList> {
            let store = Store::open()?;
            let mut active_agents = HashMap::<String, usize>::new();
            for (session_id, project_id) in store.list_chat_session_project_ids()? {
                if busy.contains(&session_id)
                    && store
                        .get_chat_session(&session_id)?
                        .is_some_and(|session| session.side_parent_session_id.is_none())
                    && store.delegation(&session_id)?.parent.is_none()
                {
                    *active_agents.entry(project_id).or_default() += 1;
                }
            }
            let activity = store
                .list_project_activity_summaries()?
                .into_iter()
                .map(|summary| ProjectActivity {
                    active_agents: active_agents.get(&summary.project_id).copied().unwrap_or(0),
                    project_id: summary.project_id,
                    total_agents: summary.total_agents,
                    running_experiments: summary.running_experiments,
                    total_experiments: summary.total_experiments,
                    last_message_at: summary.last_message_at,
                    last_activity_at: summary.last_activity_at,
                })
                .collect();
            Ok(ProjectActivityList { activity })
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("project activity task failed: {error}")))?
        .map_err(ApiError::from)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ProjectPathStatusQ {
    path: Option<String>,
}

struct InstallGit;

impl command::Command for InstallGit {
    const NAME: &'static str = "git.install";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/git/install";
    type Path = ();
    type Input = ();
    type Output = Empty;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Empty, ApiError> {
        tokio::spawn(local::portable_git::install())
            .await
            .map_err(|error| ApiError::from(anyhow!("Git install task failed: {error}")))?
            .map_err(|error| {
                eprintln!("orx up: Git install failed: {error:#}");
                ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}"))
            })?;
        Ok(Empty {})
    }
}

struct ProjectPathStatus;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct PathStatus {
    git_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    git_installable: Option<bool>,
    resolved_path: Option<String>,
    exists: Option<bool>,
    directory: Option<bool>,
    empty: Option<bool>,
    initialized: Option<bool>,
    git_state: Option<local::git::RepositoryState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_owner: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_repo: Option<Option<String>>,
}

impl command::Command for ProjectPathStatus {
    const NAME: &'static str = "projectPath.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/project-path/status";
    type Path = ();
    type Input = ProjectPathStatusQ;
    type Output = PathStatus;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: ProjectPathStatusQ,
    ) -> std::result::Result<PathStatus, ApiError> {
        tokio::task::spawn_blocking(move || -> Result<PathStatus> {
            let git_version = local::git::version();
            let Some(path) = q.path.filter(|path| !path.trim().is_empty()) else {
                return Ok(PathStatus {
                    git_installable: Some(cfg!(windows) && git_version.is_none()),
                    git_version,
                    resolved_path: None,
                    exists: None,
                    directory: None,
                    empty: None,
                    initialized: None,
                    git_state: None,
                    github_owner: None,
                    github_repo: None,
                });
            };
            let resolved = local::projects::expand_path(&path)?;
            let exists = resolved.exists();
            let directory = resolved.is_dir();
            let empty = if directory {
                Some(std::fs::read_dir(&resolved)?.next().is_none())
            } else {
                None
            };
            let git_state = (git_version.is_some() && directory)
                .then(|| local::git::repository_state(&resolved));
            let initialized = git_state.is_some_and(local::git::RepositoryState::is_initialized);
            let (github_owner, github_repo) = initialized
                .then(|| local::git::github_publication(&resolved))
                .flatten()
                .unzip();
            Ok(PathStatus {
                git_version,
                git_installable: None,
                resolved_path: Some(resolved.to_string_lossy().into_owned()),
                exists: Some(exists),
                directory: Some(directory),
                empty,
                initialized: Some(initialized),
                git_state,
                github_owner: Some(github_owner),
                github_repo: Some(github_repo),
            })
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("project path task failed: {error}")))?
        .map_err(bad_request)
    }
}

struct PickProjectFolder;

#[derive(Serialize, schemars::JsonSchema)]
struct PickedFolder {
    path: Option<String>,
}

impl command::Command for PickProjectFolder {
    const NAME: &'static str = "projectPath.pick";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/project-path/pick";
    type Path = ();
    type Input = ();
    type Output = PickedFolder;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<PickedFolder, ApiError> {
        let path = tokio::task::spawn_blocking(crate::folder_picker::pick_folder)
            .await
            .map_err(|error| ApiError::from(anyhow!("folder picker task failed: {error}")))?
            .map_err(bad_request)?;
        Ok(PickedFolder {
            path: path.map(|path| path.to_string_lossy().into_owned()),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PaperSearchQ {
    q: String,
}

struct SearchPapers;

#[derive(Serialize, schemars::JsonSchema)]
struct PaperHits {
    papers: Vec<account::papers::FastPaperHit>,
}

impl command::Command for SearchPapers {
    const NAME: &'static str = "papers.search";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/papers/search";
    type Path = ();
    type Input = PaperSearchQ;
    type Output = PaperHits;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: PaperSearchQ,
    ) -> std::result::Result<PaperHits, ApiError> {
        let query = q.q.trim();
        if query.is_empty() {
            return Ok(PaperHits { papers: Vec::new() });
        }
        let papers = account::papers::search_papers_fast(query)
            .await
            .map_err(bad_request)?;
        Ok(PaperHits { papers })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PaperResolveQ {
    id: String,
}

struct ResolvePaper;

#[derive(Serialize, schemars::JsonSchema)]
struct ResolvedPaperOutput {
    paper: account::papers::ResolvedPaper,
}

impl command::Command for ResolvePaper {
    const NAME: &'static str = "papers.resolve";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/papers/resolve";
    type Path = ();
    type Input = PaperResolveQ;
    type Output = ResolvedPaperOutput;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: PaperResolveQ,
    ) -> std::result::Result<ResolvedPaperOutput, ApiError> {
        let id = super::paper::parse_paper_id(&q.id);
        if id.is_empty() {
            return Err(bad_request("paper id is required"));
        }
        let paper = account::papers::resolve_paper(&id)
            .await
            .map_err(bad_request)?;
        Ok(ResolvedPaperOutput { paper })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CreateProjectReq {
    creation_mode: Option<account::telemetry::ProjectCreationMode>,
    name: String,
    path: String,
    run_command: Option<String>,
    paper_id: Option<String>,
    clone_url: Option<String>,
    #[serde(default)]
    create_folder: bool,
    #[serde(default)]
    require_new_folder: bool,
    #[serde(default)]
    initialize_git: bool,
    github_sync_enabled: Option<bool>,
    locale: Option<String>,
    starter_agent: Option<local::starter::Agent>,
}

struct CreateProject;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CreatedProject {
    project: ProjectView,
    github_publication_error: Option<String>,
}

impl command::Command for CreateProject {
    const NAME: &'static str = "projects.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects";
    type Path = ();
    type Input = CreateProjectReq;
    type Output = CreatedProject;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: CreateProjectReq,
    ) -> std::result::Result<CreatedProject, ApiError> {
        let state = cx.state;
        let create_admission = state.admit_project("__project_create__")?;
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(bad_request("name is required"));
        }
        let locale = req.locale.unwrap_or_else(|| "en".to_string());
        let path = req.path;
        let create_folder = req.create_folder;
        let require_new_folder = req.require_new_folder;
        let initialize_git = req.initialize_git;
        let clone_url = req.clone_url.filter(|url| !url.trim().is_empty());
        let paper_id = req
            .paper_id
            .map(|paper_id| paper_id.trim().to_string())
            .filter(|paper_id| !paper_id.is_empty());
        let paper_pdf = match (paper_id.as_deref(), clone_url.as_deref()) {
            (Some(id), None) => Some(
                account::papers::fetch_paper_pdf(id)
                    .await
                    .map_err(bad_request)?,
            ),
            _ => None,
        };
        let github_sync_enabled = req
            .github_sync_enabled
            .unwrap_or_else(crate::config::github_for_new_projects);
        let repo_size_kb = match clone_url.as_deref() {
            Some(url) => local::github::public_repo_size_kb(url).await,
            None => None,
        };
        let shallow_clone = local::github::should_shallow_clone(repo_size_kb);
        let run_command = req.run_command;
        let creation_guard = state.project_creation_lock.clone().lock_owned().await;
        let result = tokio::task::spawn_blocking(move || -> Result<_> {
            let _creation_guard = creation_guard;
            let store = Store::open()?;
            let project = local::projects::create_project(
                &store,
                &name,
                &path,
                local::projects::CreateProjectOptions {
                    create_folder,
                    require_new_folder,
                    initialize_git,
                    clone_url,
                    shallow_clone,
                    run_command,
                    paper_id,
                    paper_pdf,
                },
            )?;
            Ok((project, create_admission))
        })
        .await
        .map_err(|e| anyhow!("project task failed: {e}"))?;
        let (project, create_admission) = result.map_err(bad_request)?;
        local::starter::warm(project.clone(), locale, req.starter_agent);
        let _project_admission = state.project_lifecycle.admit(&project.id)?;
        drop(create_admission);
        let (project, github_publication_error) = if github_sync_enabled {
            match push_project_for_sync(project.clone(), &state.chat, None).await {
                Ok((project, _)) => (project, None),
                Err(error) => {
                    let project = Store::open()?
                        .get_local_project(&project.id)?
                        .unwrap_or(project);
                    (project, Some(error.to_string()))
                }
            }
        } else {
            (project, None)
        };
        account::telemetry::capture_project_created(true, req.creation_mode);
        Ok(CreatedProject {
            project: ProjectView::of(project),
            github_publication_error,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ProjectIdPath {
    id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct ProjectOutput {
    project: ProjectView,
}

struct GetProject;

impl command::Command for GetProject {
    const NAME: &'static str = "projects.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectOutput;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectOutput, ApiError> {
        let project = local::resolve::resolve_project(&Store::open()?, &id)?;
        Ok(ProjectOutput {
            project: ProjectView::of(project),
        })
    }
}

struct CreateScratchProject;

impl command::Command for CreateScratchProject {
    const NAME: &'static str = "projects.createScratch";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/scratch";
    type Path = ();
    type Input = ();
    type Output = ProjectOutput;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<ProjectOutput, ApiError> {
        let state = cx.state;
        let _admission = state.admit_project("__project_create__")?;
        let creation_guard = state.project_creation_lock.clone().lock_owned().await;
        let project = tokio::task::spawn_blocking(move || {
            let _creation_guard = creation_guard;
            local::projects::scratch_project(&Store::open()?)
        })
        .await
        .map_err(|error| anyhow!("project task failed: {error}"))??;
        Ok(ProjectOutput {
            project: ProjectView::of(project),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ChatProjectReq {
    name: String,
    path: String,
    project: Option<String>,
    scratch: Option<bool>,
    proposal: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
enum ChatProjectMove {
    Moved { project: Value, pending: bool },
    Pending { pending: bool },
}

struct MoveChatToProject;

impl command::Command for MoveChatToProject {
    const NAME: &'static str = "chats.moveToProject";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/project";
    type Path = SessionPath;
    type Input = ChatProjectReq;
    type Output = ChatProjectMove;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: ChatProjectReq,
    ) -> std::result::Result<ChatProjectMove, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let moved = state
            .chat
            .move_to_new_project(
                &id,
                &req.name,
                &req.path,
                req.project.as_deref().zip(req.scratch),
                req.proposal.as_deref(),
            )
            .await
            .map_err(bad_request)?;
        Ok(match moved {
            Some(project) => ChatProjectMove::Moved {
                project: project_json(&project),
                pending: false,
            },
            None => ChatProjectMove::Pending { pending: true },
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CancelChatProjectMoveQ {
    requested_at: Option<i64>,
}

struct CancelChatProjectMove;

impl command::Command for CancelChatProjectMove {
    const NAME: &'static str = "chats.cancelProjectMove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/chat/sessions/{id}/project";
    type Path = SessionPath;
    type Input = CancelChatProjectMoveQ;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        q: CancelChatProjectMoveQ,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        if !state.chat.cancel_project_move(&id, q.requested_at).await? {
            return Err(bad_request(
                "No move is waiting for this chat; it may have started or been replaced.",
            ));
        }
        Ok(OK)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct GitRemote {
    name: String,
    url: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct GitIdentity {
    name: Option<String>,
    email: Option<String>,
    name_source: Option<String>,
    email_source: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProjectGithub {
    gh_installed: bool,
    authenticated: bool,
    enabled: bool,
    owner: String,
    repo: String,
    url: Option<String>,
    sync_status: Option<&'static str>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProjectGit {
    path: String,
    git_version: Option<String>,
    initialized: bool,
    baseline_branch: String,
    current_branch: Option<String>,
    clean: Option<bool>,
    remotes: Vec<GitRemote>,
    identity: GitIdentity,
    github: ProjectGithub,
}

fn project_git(project: &store::LocalProject, github_status: local::github::Status) -> ProjectGit {
    let path = std::path::Path::new(&project.repo_path);
    let initialized = local::git::is_repository(path);
    let branch = initialized
        .then(|| local::git::require_current_branch(path).ok())
        .flatten();
    let clean = initialized
        .then(|| local::git::is_clean(path).ok())
        .flatten();
    let remotes = if initialized {
        local::git::remotes(path)
            .unwrap_or_default()
            .into_iter()
            .map(|(name, url)| GitRemote { name, url })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let (name, email, name_source, email_source) = if initialized {
        local::git::identity(path)
    } else {
        (None, None, None, None)
    };
    let sync_status = project.github_enabled().then(|| {
        local::git::publication_sync_status(
            path,
            &project.baseline_branch,
            &project.github_owner,
            &project.github_repo,
        )
    });
    ProjectGit {
        path: project.repo_path.clone(),
        git_version: local::git::version(),
        initialized,
        baseline_branch: project.baseline_branch.clone(),
        current_branch: branch,
        clean,
        remotes,
        identity: GitIdentity {
            name,
            email,
            name_source,
            email_source,
        },
        github: ProjectGithub {
            gh_installed: github_status.installed,
            authenticated: github_status.authenticated,
            enabled: project.github_enabled(),
            owner: project.github_owner.clone(),
            repo: project.github_repo.clone(),
            url: project.github_url(),
            sync_status,
        },
    }
}

struct ProjectGitStatus;

impl command::Command for ProjectGitStatus {
    const NAME: &'static str = "projects.git";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/git";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectGit;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectGit, ApiError> {
        let github_status = local::github::status().await;
        tokio::task::spawn_blocking(move || {
            let project = local::resolve::resolve_project(&Store::open()?, &id)?;
            Ok(project_git(&project, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
    }
}

struct InitializeProjectGit;

impl command::Command for InitializeProjectGit {
    const NAME: &'static str = "projects.initGit";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/git/init";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectGit;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectGit, ApiError> {
        let state = cx.state;
        let _admission = state.admit_project(&id)?;
        let _lock = project_publication_lock(&state, &id).await;
        let _creation_guard = state.project_creation_lock.lock().await;
        let github_status = local::github::status().await;
        tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let mut project = local::resolve::resolve_project(&store, &id)?;
            let path = std::path::Path::new(&project.repo_path);
            local::git::initialize_repository(path)?;
            local::git::validate_project_repository(path)?;
            project.baseline_branch = local::git::require_current_branch(path)?;
            store.set_project_baseline_branch(&project.id, &project.baseline_branch)?;
            Ok(project_git(&project, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
    }
}

fn push_project(project: &store::LocalProject) -> Result<()> {
    if !project.github_enabled() {
        return Err(anyhow!(
            "Enable GitHub syncing for this project before pushing."
        ));
    }
    let path = std::path::Path::new(&project.repo_path);
    local::git::add_github_remote(path, &project.github_owner, &project.github_repo)?;
    local::git::push_all(
        path,
        &project.baseline_branch,
        &project.github_owner,
        &project.github_repo,
    )
}

fn github_push_was_rejected(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("403")
        || error.contains("permission denied")
        || error.contains("write access")
        || error.contains("archived")
        || error.contains("read-only")
        || error.contains("repository not found")
        || error.contains("authentication failed")
        || error.contains("could not read username")
}

async fn create_independent_project_repository(
    mut project: store::LocalProject,
    chat: &ChatHost,
    organization: Option<&str>,
) -> Result<store::LocalProject> {
    let store = Store::open()?;
    let mut legacy = Vec::new();
    for session in store.list_chat_sessions_by_project(&project.id)? {
        let worktree = local::git::existing_session_worktree_path(&store, &project, &session.id)?;
        if worktree != local::git::session_worktree_path(&project.id, &session.id) {
            legacy.push(session.id);
        }
    }
    chat.while_idle(&legacy, || {
        local::git::migrate_legacy_project_worktrees(&project, &legacy)
    })
    .await?;
    let source_repository = project
        .has_github_repository()
        .then(|| (project.github_owner.clone(), project.github_repo.clone()));
    let reroot_shallow = local::git::prepare_shallow_repository_for_publication(
        std::path::Path::new(&project.repo_path),
    )?;
    let name = local::slugify(&project.name);
    let (owner, repo) = local::github::create_project_repo(&name, organization).await?;
    if reroot_shallow {
        local::git::reroot_shallow_repository(
            std::path::Path::new(&project.repo_path),
            &project.baseline_branch,
            source_repository.as_ref(),
        )?;
    }
    store.set_project_github_repository(&project.id, &owner, &repo)?;
    project.github_owner = owner;
    project.github_repo = repo;
    project.github_sync_enabled = false;
    Ok(project)
}

async fn push_project_for_sync(
    mut project: store::LocalProject,
    chat: &ChatHost,
    organization: Option<&str>,
) -> Result<(store::LocalProject, local::github::Status)> {
    let github_status = local::github::status().await;
    if !github_status.installed {
        return Err(anyhow!(
            "GitHub CLI (`gh`) is required — install it from https://cli.github.com."
        ));
    }
    if !github_status.authenticated {
        return Err(anyhow!("Authenticate GitHub first with `gh auth login`."));
    }

    let mut using_existing_repository = project.has_github_repository();
    if using_existing_repository {
        let can_push = local::github::repo_meta(&project.github_owner, &project.github_repo)
            .await?
            .is_some_and(|meta| meta.can_push && !meta.archived);
        if !can_push {
            project = create_independent_project_repository(project, chat, organization).await?;
            using_existing_repository = false;
        }
    } else {
        project = create_independent_project_repository(project, chat, organization).await?;
        using_existing_repository = false;
    }

    let push_once = |project: &store::LocalProject| {
        let mut project = project.clone();
        project.github_sync_enabled = true;
        tokio::task::spawn_blocking(move || push_project(&project))
    };
    let first_push = push_once(&project)
        .await
        .map_err(|error| anyhow!("Git push task failed: {error}"))?;
    if let Err(error) = first_push {
        if !using_existing_repository || !github_push_was_rejected(&error.to_string()) {
            return Err(error);
        }
        project = create_independent_project_repository(project, chat, organization).await?;
        push_once(&project)
            .await
            .map_err(|error| anyhow!("Git push task failed: {error}"))??;
    }

    Store::open()?.set_project_github_sync(&project.id, true)?;
    project.github_sync_enabled = true;
    Ok((project, github_status))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct EnableProjectGithubReq {
    organization: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct ProjectWithGit {
    project: ProjectView,
    git: ProjectGit,
}

struct EnableProjectGithub;
struct DisableProjectGithub;
struct PushProjectGithub;

impl command::Command for EnableProjectGithub {
    const NAME: &'static str = "projects.github.enable";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/github";
    type Path = ProjectIdPath;
    type Input = EnableProjectGithubReq;
    type Output = ProjectWithGit;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: EnableProjectGithubReq,
    ) -> std::result::Result<ProjectWithGit, ApiError> {
        let state = cx.state;
        let _admission = state.admit_project(&id)?;
        let _lock = project_publication_lock(&state, &id).await;
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &id)?;
        let organization = req
            .organization
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (project, github_status) = push_project_for_sync(project, &state.chat, organization)
            .await
            .map_err(bad_request)?;
        let git = project_git(&project, github_status);
        Ok(ProjectWithGit {
            project: ProjectView::of(project),
            git,
        })
    }
}

impl command::Command for DisableProjectGithub {
    const NAME: &'static str = "projects.github.disable";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/github/disable";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectWithGit;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectWithGit, ApiError> {
        let state = cx.state;
        let _admission = state.admit_project(&id)?;
        let _lock = project_publication_lock(&state, &id).await;
        let store = Store::open()?;
        let mut project = local::resolve::resolve_project(&store, &id)?;
        store.set_project_github_sync(&project.id, false)?;
        project.github_sync_enabled = false;
        let github_status = local::github::status().await;
        let git = project_git(&project, github_status);
        Ok(ProjectWithGit {
            project: ProjectView::of(project),
            git,
        })
    }
}

impl command::Command for PushProjectGithub {
    const NAME: &'static str = "projects.github.push";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/github/push";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectWithGit;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectWithGit, ApiError> {
        let state = cx.state;
        let _admission = state.admit_project(&id)?;
        let _lock = project_publication_lock(&state, &id).await;
        let project = local::resolve::resolve_project(&Store::open()?, &id)?;
        let project_for_push = project.clone();
        let github_status = local::github::status().await;
        let git = tokio::task::spawn_blocking(move || -> Result<ProjectGit> {
            push_project(&project_for_push)?;
            Ok(project_git(&project_for_push, github_status))
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("git task failed: {error}")))?
        .map_err(bad_request)?;
        Ok(ProjectWithGit {
            project: ProjectView::of(project),
            git,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareProjectReq {
    #[serde(default)]
    chats: Vec<String>,
    #[serde(default = "default_true")]
    logs: bool,
    #[serde(default = "default_true")]
    artifacts: bool,
    #[serde(default)]
    all_chats: bool,
    #[serde(default)]
    save: bool,
    out: Option<String>,
}

fn share_counts(manifest: &local::share::Manifest) -> Value {
    json!({
        "experiments": manifest.experiments.len(),
        "runs": manifest.runs.len(),
        "chats": manifest.chats.len(),
    })
}

async fn share_project(
    State(state): State<AppState>,
    caller: caller::Caller,
    Path(id): Path<String>,
    Json(mut req): Json<ShareProjectReq>,
) -> std::result::Result<axum::response::Response, ApiError> {
    let project = local::resolve::resolve_project(&Store::open()?, &id)?;
    let admission = state.admit_project(&project.id)?;
    if req.save {
        let out = req
            .out
            .take()
            .unwrap_or_else(|| local::share::file_name(&project));
        let out = caller.path(&out).map_err(bad_request)?;
        return blocking_api(move || {
            let _admission = admission;
            let manifest = export_shared_project(&project, req, &out)
                .with_context(|| format!("Could not save the project to {}", out.display()))
                .map_err(refused)?;
            Ok(Json(json!({
                "project": project_json(&project),
                "path": out,
                "counts": share_counts(&manifest),
                "skipped": manifest.skipped,
            }))
            .into_response())
        })
        .await;
    }
    let (name, scratch, out, skipped) = blocking_api(move || {
        let _admission = admission;
        let scratch = local::git::TemporaryDirectory::new("orx-share")?;
        let out = scratch.path().join("project.orx");
        let manifest = export_shared_project(&project, req, &out).map_err(refused)?;
        Ok((
            local::share::file_name(&project),
            scratch,
            out,
            manifest.skipped,
        ))
    })
    .await?;
    let file = tokio::fs::File::open(out)
        .await
        .map_err(|error| ApiError::from(anyhow!("Could not read the shared project: {error}")))?;
    let body = futures::StreamExt::map(tokio_util::io::ReaderStream::new(file), move |chunk| {
        let _keep = &scratch;
        chunk
    });
    axum::response::Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", urlencoding::encode(&name)),
        )
        .header(
            "x-orx-share",
            urlencoding::encode(&json!({ "skipped": skipped }).to_string()).into_owned(),
        )
        .body(axum::body::Body::from_stream(body))
        .map_err(|error| ApiError::from(anyhow!("share response failed: {error}")))
}

fn export_shared_project(
    project: &store::LocalProject,
    req: ShareProjectReq,
    out: &std::path::Path,
) -> Result<local::share::Manifest> {
    use local::share::{ChatSelection, ShareOptions};
    let options = ShareOptions {
        chats: if req.all_chats {
            ChatSelection::All
        } else if req.chats.is_empty() {
            ChatSelection::None
        } else {
            ChatSelection::Only(req.chats)
        },
        logs: req.logs,
        artifacts: req.artifacts,
    };
    local::share::export(&Store::open()?, project, &options, out)
}

async fn openresearch_credentials(
) -> std::result::Result<account::credentials::Credentials, ApiError> {
    account::credentials::load_credentials()
        .await?
        .ok_or_else(|| {
            ApiError(
                StatusCode::UNAUTHORIZED,
                "Sign in to OpenResearch to publish a link.".into(),
            )
        })
}

async fn publish_project_link(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<BackgroundQuery>,
    Json(req): Json<ShareProjectReq>,
) -> std::result::Result<Response, ApiError> {
    let creds = openresearch_credentials().await?;
    let project = local::resolve::resolve_project(&Store::open()?, &id)?;
    let id = project.id.clone();
    let admission = state.admit_project(&id)?;
    run_operation(
        &state.operations,
        query.background,
        "preparing",
        move |progress| async move {
            let shared = project_json(&project);
            let (_scratch, out, manifest) = tokio::task::spawn_blocking(move || -> Result<_> {
                let _admission = admission;
                let scratch = local::git::TemporaryDirectory::new("orx-share")?;
                let out = scratch.path().join("project.orx");
                let manifest = export_shared_project(&project, req, &out)?;
                Ok((scratch, out, manifest))
            })
            .await
            .map_err(|error| anyhow!("Preparing the project stopped unexpectedly: {error}"))??;
            progress.phase("uploading");
            let reporter = progress.clone();
            let link = account::openresearch::publish_project(
                &creds,
                &id,
                &manifest,
                &out,
                move |sent, total| reporter.bytes(sent, Some(total)),
            )
            .await?;
            Ok(json!({
                "sharedProject": link,
                "skipped": manifest.skipped,
                "project": shared,
                "counts": share_counts(&manifest),
            }))
        },
    )
    .await
}

struct GetProjectLink;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProjectLink {
    signed_in: bool,
    shared_project: Option<account::openresearch::PublishedProject>,
}

impl command::Command for GetProjectLink {
    const NAME: &'static str = "projects.link";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/publish";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectLink;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectLink, ApiError> {
        let signed_out = ProjectLink {
            signed_in: false,
            shared_project: None,
        };
        let Some(creds) = account::credentials::load_credentials().await? else {
            return Ok(signed_out);
        };
        match account::openresearch::find_published_project(&creds, &id).await {
            Err(error)
                if error
                    .downcast_ref::<account::openresearch::Unauthorized>()
                    .is_some() =>
            {
                Ok(signed_out)
            }
            link => Ok(ProjectLink {
                signed_in: true,
                shared_project: link.unwrap_or(None),
            }),
        }
    }
}

struct GetPublishedProject;

#[derive(Deserialize, schemars::JsonSchema)]
struct SlugPath {
    slug: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct PublishedProjectOutput {
    shared_project: account::openresearch::PublicProject,
}

impl command::Command for GetPublishedProject {
    const NAME: &'static str = "sharedProjects.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/shared-projects/{slug}";
    type Path = SlugPath;
    type Input = ();
    type Output = PublishedProjectOutput;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SlugPath { slug }: SlugPath,
        (): (),
    ) -> std::result::Result<PublishedProjectOutput, ApiError> {
        let slug = account::openresearch::published_project_slug(&slug)
            .ok_or_else(|| not_found("project link"))?;
        let shared_project = account::openresearch::get_public_project(
            &account::credentials::openresearch_api_url().await,
            slug,
        )
        .await
        .map_err(bad_request)?;
        Ok(PublishedProjectOutput { shared_project })
    }
}

const SHARED_PROJECT_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Deserialize)]
struct ImportSharedProjectQuery {
    path: String,
    file: Option<String>,
    shared: Option<String>,
}

#[derive(Deserialize)]
struct BackgroundQuery {
    #[serde(default)]
    background: bool,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Operation {
    phase: &'static str,
    bytes: u64,
    total_bytes: Option<u64>,
    result: Option<Value>,
    error: Option<String>,
    #[serde(skip)]
    finished: Option<std::time::Instant>,
}

const FINISHED_OPERATION_KEPT: Duration = Duration::from_secs(5 * 60);

type Operations = Arc<std::sync::Mutex<HashMap<String, Operation>>>;

#[derive(Clone)]
struct Progress(Option<(Operations, String)>);

impl Progress {
    fn phase(&self, phase: &'static str) {
        self.update(|operation| {
            operation.phase = phase;
            operation.bytes = 0;
            operation.total_bytes = None;
        });
    }

    fn bytes(&self, bytes: u64, total: Option<u64>) {
        self.update(|operation| {
            operation.bytes = bytes;
            operation.total_bytes = total;
        });
    }

    fn update(&self, change: impl FnOnce(&mut Operation)) {
        if let Some((operations, id)) = &self.0 {
            if let Some(operation) = operations.lock().unwrap().get_mut(id) {
                change(operation);
            }
        }
    }
}

async fn run_operation<F>(
    operations: &Operations,
    background: bool,
    phase: &'static str,
    work: impl FnOnce(Progress) -> F,
) -> std::result::Result<Response, ApiError>
where
    F: std::future::Future<Output = Result<Value>> + Send + 'static,
{
    let id = uuid::Uuid::new_v4().to_string();
    let progress = Progress(background.then(|| {
        let mut running = operations.lock().unwrap();
        running.retain(|_, operation| {
            operation
                .finished
                .is_none_or(|finished| finished.elapsed() < FINISHED_OPERATION_KEPT)
        });
        let operation = Operation {
            phase,
            bytes: 0,
            total_bytes: None,
            result: None,
            error: None,
            finished: None,
        };
        running.insert(id.clone(), operation);
        (operations.clone(), id.clone())
    }));
    let work = tokio::spawn(work(progress.clone()));
    let active = Active::new();
    let task = tokio::spawn(async move {
        let _active = active;
        let result = work
            .await
            .map_err(|error| anyhow!("The work stopped unexpectedly: {error}"))
            .and_then(|result| result);
        progress.update(|operation| {
            match &result {
                Ok(value) => operation.result = Some(value.clone()),
                Err(error) => operation.error = Some(format!("{error:#}")),
            }
            operation.finished = Some(std::time::Instant::now());
        });
        result
    });
    if background {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "operationId": id }))).into_response());
    }
    let result = task
        .await
        .map_err(|error| ApiError::from(anyhow!("The work stopped unexpectedly: {error}")))?
        .map_err(bad_request)?;
    Ok(Json(result).into_response())
}

struct GetOperation;

impl command::Command for GetOperation {
    const NAME: &'static str = "operations.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/operations/{id}";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = Operation;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<Operation, ApiError> {
        let operation = cx.state.operations.lock().unwrap().get(&id).cloned();
        operation.ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                "This is no longer running; OpenResearch may have restarted. Try again.".into(),
            )
        })
    }
}

async fn import_shared_project(
    State(state): State<AppState>,
    Query(query): Query<ImportSharedProjectQuery>,
    Query(BackgroundQuery { background }): Query<BackgroundQuery>,
    body: axum::body::Body,
) -> std::result::Result<Response, ApiError> {
    use futures::StreamExt;
    let admission = state.admit_project("__project_create__")?;
    let (file, slug, staged) = match (query.file, query.shared) {
        (Some(file), _) => (
            local::projects::expand_path(&file).map_err(bad_request)?,
            None,
            None,
        ),
        (None, Some(shared)) => {
            let slug = account::openresearch::published_project_slug(&shared)
                .ok_or_else(|| bad_request("That is not an OpenResearch project link."))?
                .to_owned();
            let download = local::git::TemporaryDirectory::new("orx-import")?;
            (
                download.path().join("download.orx"),
                Some(slug),
                Some(download),
            )
        }
        (None, None) => {
            let upload = local::git::TemporaryDirectory::new("orx-import")?;
            let path = upload.path().join("upload.orx");
            let mut out = tokio::fs::File::create(&path)
                .await
                .map_err(|error| ApiError::from(anyhow!("Could not stage the upload: {error}")))?;
            let mut stream = body.into_data_stream();
            let mut received: u64 = 0;
            while let Some(chunk) = stream.next().await {
                let chunk =
                    chunk.map_err(|error| bad_request(format!("Upload failed: {error}")))?;
                received += chunk.len() as u64;
                if received > SHARED_PROJECT_UPLOAD_BYTES {
                    return Err(bad_request("This project file is too large to open."));
                }
                tokio::io::AsyncWriteExt::write_all(&mut out, &chunk)
                    .await
                    .map_err(|error| {
                        ApiError::from(anyhow!("Could not stage the upload: {error}"))
                    })?;
            }
            // tokio writes in the background; the import must read the whole file.
            tokio::io::AsyncWriteExt::flush(&mut out)
                .await
                .map_err(|error| ApiError::from(anyhow!("Could not stage the upload: {error}")))?;
            drop(out);
            (path, None, Some(upload))
        }
    };
    let creation_lock = state.project_creation_lock.clone();
    let target = query.path;
    let phase = if slug.is_some() {
        "downloading"
    } else {
        "unpacking"
    };
    run_operation(
        &state.operations,
        background,
        phase,
        move |progress| async move {
            if let Some(slug) = &slug {
                account::openresearch::download_public_project(
                    &account::credentials::openresearch_api_url().await,
                    slug,
                    &file,
                    |received, total| progress.bytes(received, total),
                )
                .await?;
                progress.phase("unpacking");
            }
            let creation_guard = creation_lock.lock_owned().await;
            tokio::task::spawn_blocking(move || -> Result<Value> {
                let (_creation_guard, _admission, _staged) = (creation_guard, admission, staged);
                let target = local::projects::expand_path(&target)?;
                let mut on_progress = |step| match step {
                    local::share::ImportProgress::Unpacking { done, total } => {
                        progress.bytes(done, Some(total))
                    }
                    local::share::ImportProgress::Opening => progress.phase("opening"),
                };
                let imported =
                    local::share::import(&Store::open()?, &file, &target, &mut on_progress)?;
                Ok(json!({
                    "project": project_json(&imported.project),
                    "missingBranches": imported.missing_branches,
                    "counts": share_counts(&imported.manifest),
                }))
            })
            .await
            .map_err(|error| anyhow!("Opening the project stopped unexpectedly: {error}"))?
        },
    )
    .await
}

struct GithubAccount;
struct GithubOrganizations;
struct GithubProjectRepoPreview;
struct GithubRepoAccess;

#[derive(Serialize, schemars::JsonSchema)]
struct GithubLogin {
    login: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct GithubOrganizationList {
    organizations: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct GithubRepoName {
    repo: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct GithubAccess {
    can_push: bool,
}

impl command::Command for GithubAccount {
    const NAME: &'static str = "github.account";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/github/account";
    type Path = ();
    type Input = ();
    type Output = GithubLogin;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<GithubLogin, ApiError> {
        Ok(GithubLogin {
            login: local::github::viewer_login().await.ok(),
        })
    }
}

impl command::Command for GithubOrganizations {
    const NAME: &'static str = "github.organizations";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/github/organizations";
    type Path = ();
    type Input = ();
    type Output = GithubOrganizationList;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<GithubOrganizationList, ApiError> {
        let organizations = local::github::viewer_organizations()
            .await
            .map_err(bad_request)?;
        Ok(GithubOrganizationList { organizations })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ProjectRepoPreviewQuery {
    name: String,
}

impl command::Command for GithubProjectRepoPreview {
    const NAME: &'static str = "github.projectRepoPreview";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/github/project-repo-preview";
    type Path = ();
    type Input = ProjectRepoPreviewQuery;
    type Output = GithubRepoName;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: ProjectRepoPreviewQuery,
    ) -> std::result::Result<GithubRepoName, ApiError> {
        let candidate = local::projects::project_slug_preview(&Store::open()?, q.name.trim())?;
        let repo = local::github::available_project_repo_name(&candidate)
            .await
            .map_err(bad_request)?;
        Ok(GithubRepoName { repo })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct RepoAccessQuery {
    owner: String,
    repo: String,
}

impl command::Command for GithubRepoAccess {
    const NAME: &'static str = "github.repoAccess";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/github/repo-access";
    type Path = ();
    type Input = RepoAccessQuery;
    type Output = GithubAccess;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: RepoAccessQuery,
    ) -> std::result::Result<GithubAccess, ApiError> {
        let owner = q.owner.trim();
        let repo = q.repo.trim();
        if owner.is_empty() || repo.is_empty() {
            return Err(bad_request("owner and repo are required"));
        }
        let meta = local::github::repo_meta(owner, repo)
            .await
            .map_err(bad_request)?;
        Ok(GithubAccess {
            can_push: meta.is_some_and(|meta| meta.can_push && !meta.archived),
        })
    }
}

struct OpenProject;

impl command::Command for OpenProject {
    const NAME: &'static str = "projects.open";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/open";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = ProjectOutput;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<ProjectOutput, ApiError> {
        let store = Store::open()?;
        store.touch_local_project(&id)?;
        let project = local::resolve::resolve_project(&store, &id)?;
        Ok(ProjectOutput {
            project: ProjectView::of(project),
        })
    }
}

fn double_option<'de, T, D>(d: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct UpdateProjectReq {
    name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    #[schemars(with = "Option<String>")]
    run_command: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    #[schemars(with = "Option<Value>")]
    icon: Option<Option<Value>>,
}

fn validate_project_icon(icon: &Value) -> std::result::Result<(), ApiError> {
    let Some(file) = icon.get("file") else {
        return local::agent_profiles::validate_icon(icon).map_err(bad_request);
    };
    let path = file
        .as_str()
        .ok_or_else(|| bad_request("Choose an image in the project"))?;
    let (_, rel_path) = validated_project_file_path(path)?;
    let image = rel_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "gif", "webp", "svg", "ico"]
                .contains(&ext.to_ascii_lowercase().as_str())
        });
    let fields = icon.as_object().map_or(0, serde_json::Map::len);
    if !image || fields != 1 + usize::from(icon.get("color").is_some()) {
        return Err(bad_request(
            "Choose a PNG, JPEG, GIF, WebP, SVG or ICO image in the project",
        ));
    }
    Ok(())
}

struct UpdateProject;

impl command::Command for UpdateProject {
    const NAME: &'static str = "projects.update";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/projects/{id}";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ProjectIdPath;
    type Input = UpdateProjectReq;
    type Output = ProjectOutput;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: UpdateProjectReq,
    ) -> std::result::Result<ProjectOutput, ApiError> {
        let store = Store::open()?;
        let id = local::resolve::resolve_project(&store, &id)?.id;
        let _admission = cx.state.admit_project(&id)?;
        if req.name.is_none() && req.run_command.is_none() && req.icon.is_none() {
            return Err(bad_request(
                "nothing to update: pass name, runCommand or icon",
            ));
        }
        if let Some(Some(icon)) = &req.icon {
            validate_project_icon(icon)?;
        }
        let name = req.name.as_deref().map(str::trim);
        if name.is_some_and(str::is_empty) {
            return Err(bad_request("name cannot be empty"));
        }
        let run_command = req
            .run_command
            .as_ref()
            .map(|cmd| cmd.as_deref().filter(|c| !c.trim().is_empty()));
        store.edit_local_project(
            &id,
            name,
            run_command,
            req.icon.as_ref().map(Option::as_ref),
        )?;
        let project = local::resolve::resolve_project(&store, &id)?;
        Ok(ProjectOutput {
            project: ProjectView::of(project),
        })
    }
}

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct DeleteProjectQuery {
    #[serde(default)]
    delete_artifacts: bool,
    #[serde(skip)]
    only_unused_scratch: bool,
}

struct DeleteProject;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProjectDeleted {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifacts_error: Option<Option<String>>,
}

impl command::Command for DeleteProject {
    const NAME: &'static str = "projects.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}";
    type Path = ProjectIdPath;
    type Input = DeleteProjectQuery;
    type Output = ProjectDeleted;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        query: DeleteProjectQuery,
    ) -> std::result::Result<ProjectDeleted, ApiError> {
        tokio::spawn(delete_project_inner(cx.state, id, query))
            .await
            .map_err(|error| ApiError::from(anyhow!("project deletion task failed: {error}")))?
    }
}

async fn delete_project_inner(
    state: AppState,
    id: String,
    query: DeleteProjectQuery,
) -> std::result::Result<ProjectDeleted, ApiError> {
    reject_if_moving(&state)?;
    let _deleting_project = state
        .project_lifecycle
        .begin_delete(&id)
        .ok_or_else(|| bad_request("project has an operation or deletion in progress"))?;
    reject_if_moving(&state)?;
    let store = Store::open()?;
    let project = local::resolve::resolve_project(&store, &id)?;
    if query.only_unused_scratch
        && (!project.is_unnamed_scratch() || !store.list_chat_sessions_by_project(&id)?.is_empty())
    {
        return Ok(ProjectDeleted {
            ok: false,
            artifacts_error: None,
        });
    }
    let in_flight: Vec<_> = store
        .list_runs_by_project(&id)?
        .into_iter()
        .filter(|r| !is_terminal_status(&r.status))
        .collect();
    if !in_flight.is_empty() {
        let mut failures = Vec::new();
        for run in &in_flight {
            if let Err(err) = api_v2::cancel_run(
                run,
                "Cancel requested because the project is being deleted.",
                None,
            )
            .await
            {
                failures.push(format!("{}: {err}", run.id));
            }
        }
        if !failures.is_empty() {
            let requested = in_flight.len() - failures.len();
            return Err(bad_request(format!(
                "{requested} run(s) cancellation requested; cancellation failed for {}",
                failures.join(", ")
            )));
        }
        return Err(bad_request(format!(
            "{} run(s) still in flight — cancellation requested; retry once they stop",
            in_flight.len()
        )));
    }
    let sessions = store.list_chat_sessions_by_project(&id)?;
    let mut _session_deletions = Vec::with_capacity(sessions.len());
    for session in &sessions {
        _session_deletions.push(
            state
                .chat
                .begin_session_delete(&session.id)
                .ok_or_else(|| bad_request("a chat session deletion is already in progress"))?,
        );
    }
    state
        .terminals
        .close_where(|project, _| project == id)
        .await;
    for session in &sessions {
        state.chat.clear_queue(&session.id)?;
        let _ = state.chat.interrupt(&session.id).await;
        state.chat.opencode.kill_session(&session.id).await;
        crate::local::harness::api::Agent::end_session(
            &crate::local::harness::codex::Codex,
            &session.id,
            crate::local::harness::api::EndReason::Deleted,
        )
        .await;
        state.chat.claude.kill_session(&session.id).await;
        state.chat.acp.stop(&session.id).await;
    }
    let projects = store.list_local_projects()?;
    let artifacts =
        local::files::plan_project_artifact_cleanup(&project, query.delete_artifacts, &projects)?;
    let session_ids = sessions
        .iter()
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    let swarm_dispatch = local::swarm::lock_swarm_dispatch().await;
    let mut ending_swarms = Vec::new();
    for swarm in store.list_project_swarms(&id)? {
        if matches!(swarm.status.as_str(), "running" | "paused") {
            let members = store.list_swarm_members(&swarm.id)?.len();
            ending_swarms.push((swarm.started_at, members));
        }
    }
    let project_id = id.clone();
    tokio::task::spawn_blocking(move || {
        let native_purge = (!session_ids.is_empty()).then_some(|| {
            local::chat::ChatHost::purge_native_history_blocking(&store, &session_ids)
        });
        store.delete_local_project_with(&project_id, native_purge)
    })
    .await
    .map_err(|error| anyhow!("project row deletion task failed: {error}"))??;
    drop(swarm_dispatch);
    for (started_at, members) in ending_swarms {
        account::telemetry::capture_swarm_ended(
            "deleted",
            system::now_ms().saturating_sub(started_at),
            members,
        );
    }
    for session in &sessions {
        state.chat.claude.forget_session(&session.id).await;
        local::chat::cleanup_session_transcript_artifacts(&session.id);
        local::chat::cleanup_session_worktree(&project, &session.id);
    }
    let _ = std::fs::remove_dir(local::git::worktrees_root(&id));
    let artifacts_error = match tokio::task::spawn_blocking(move || artifacts.apply()).await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!("The project was deleted. {error}")),
        Err(error) => Some(format!(
            "The project was deleted. Artifact cleanup failed: {error}"
        )),
    };
    Ok(ProjectDeleted {
        ok: true,
        artifacts_error: Some(artifacts_error),
    })
}

async fn list_experiments(Path(id): Path<String>) -> ApiResult {
    let store = Store::open()?;
    let project = local::resolve::resolve_project(&store, &id)?;
    let experiments = store.list_experiments_by_project(&project.id)?;
    Ok(Json(
        json!({ "experiments": experiments, "project": project_json(&project) }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveExperimentRequest {
    direction: String,
    archived: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateExperimentReq {
    title: String,
    description: Option<String>,
    parent: Option<String>,
    #[serde(default)]
    baseline: bool,
    run_command: Option<String>,
}

async fn create_experiment(
    State(state): State<AppState>,
    Path(id): Path<String>,
    caller: caller::Caller,
    Json(req): Json<CreateExperimentReq>,
) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &id)?;
        let _admission = state.admit_project(&project.id)?;
        let parent = match &req.parent {
            Some(parent_id) => Some(store.get_local_experiment(parent_id)?.ok_or_else(|| {
                local::resolve::not_found(format!(
                    "Parent experiment {parent_id} was not found. Choose an existing experiment from `orx project view {}`, or omit --parent to branch off the project root.",
                    project.id
                ))
            })?),
            None if req.baseline => None,
            None => local::experiments::project_root(&store, &project.id)?,
        };
        let experiment = local::experiments::create_experiment(
            &store,
            &project,
            parent.as_ref(),
            Some(req.title),
            req.description,
            req.run_command,
            caller.chat_session_id.clone(),
        )
        .map_err(refused)?;
        let mut warnings = Vec::new();
        if project.github_enabled() {
            if let Err(error) = local::git::spawn_branch_publication(
                std::path::Path::new(&project.repo_path),
                &experiment.branch_name,
                &project.github_owner,
                &project.github_repo,
            ) {
                warnings.push(format!(
                    "warning: experiment created locally, but GitHub sync could not start: {error}"
                ));
            }
        }
        warnings.extend(
            parent
                .as_ref()
                .and_then(|p| local::experiments::legacy_root_warning(&project, p)),
        );
        Ok(Json(json!({
            "experiment": experiment,
            "defaultedParent": req.parent.is_none() && parent.is_some(),
            "warnings": warnings,
            "repo": project.repo_path,
        })))
    })
    .await
}

async fn get_experiment(Path(id): Path<String>) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        Ok(Json(
            json!({ "experiment": local::resolve::resolve_experiment(&store, &id)? }),
        ))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateExperimentReq {
    description: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    parent: Option<Option<String>>,
}

async fn update_experiment(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateExperimentReq>,
) -> ApiResult {
    if req.description.is_none() && req.parent.is_none() {
        return Err(bad_request("nothing to update: pass description or parent"));
    }
    blocking_api(move || {
        let store = Store::open()?;
        let mut experiment = local::resolve::resolve_experiment(&store, &id)?;
        let _admission = state.admit_project(&experiment.project_id)?;
        let previous_parent = match &req.parent {
            Some(parent) => {
                local::experiments::move_experiment(&store, &experiment.id, parent.as_deref())
                    .map_err(refused)?
                    .parent_experiment_id
            }
            None => None,
        };
        if let Some(description) = req.description {
            experiment.description = Some(description);
            store.update_local_experiment(&experiment)?;
        }
        Ok(Json(json!({
            "experiment": local::resolve::resolve_experiment(&store, &experiment.id)?,
            "previousParentId": previous_parent,
        })))
    })
    .await
}

async fn set_experiment_archive(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<ArchiveExperimentRequest>,
) -> ApiResult {
    let direction = match request.direction.as_str() {
        "ancestors" => local::experiments::ArchiveDirection::Ancestors,
        "descendants" => local::experiments::ArchiveDirection::Descendants,
        "only" => local::experiments::ArchiveDirection::Only,
        "region" => local::experiments::ArchiveDirection::Region,
        "taskRegion" => local::experiments::ArchiveDirection::TaskRegion,
        _ => {
            return Err(bad_request(
                "direction must be ancestors, descendants, only, region, or taskRegion",
            ))
        }
    };
    let mut store = Store::open()?;
    let project_id = local::resolve::resolve_experiment(&store, &id)?.project_id;
    let _admission = state.admit_project(&project_id)?;
    let ids = local::experiments::set_archived(&mut store, &id, direction, request.archived)?;
    Ok(Json(json!({ "ids": ids })))
}

async fn delete_experiment(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let chat = state.chat.clone();
    let (response, chats) = blocking_api(move || {
        let store = Store::open()?;
        let experiment = local::resolve::resolve_experiment(&store, &id)?;
        let _admission = state.admit_project(&experiment.project_id)?;
        let mut chats = HashSet::new();
        for run in store.list_runs_by_experiment(&experiment.id)? {
            chats.extend(store.run_followers(&run.id)?);
        }
        let deleted =
            local::experiments::delete_experiment(&store, &experiment.id).map_err(refused)?;
        Ok((
            Json(json!({
                "ok": true,
                "branchCommit": deleted.branch_commit,
                "experiment": deleted.experiment,
                "runs": deleted.runs,
            })),
            chats,
        ))
    })
    .await?;
    for id in chats {
        match Store::open().and_then(|store| store.get_chat_session(&id)) {
            Ok(session) => {
                chat.emit_session(session).await;
            }
            Err(error) => eprintln!(
                "orx up: could not refresh chat {id}'s sidebar card after deleting its runs: {error:#}"
            ),
        }
    }
    Ok(response)
}

#[derive(Deserialize)]
struct ProjectRunsQuery {
    experiment: Option<String>,
    #[serde(default)]
    stages: bool,
}

async fn list_project_runs(
    Path(id): Path<String>,
    Query(query): Query<ProjectRunsQuery>,
) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &id)?;
        let titles: serde_json::Map<String, Value> = store
            .list_experiments_by_project(&project.id)?
            .into_iter()
            .map(|exp| (exp.id.clone(), json!(exp.display_name())))
            .collect();
        let mut runs = Vec::new();
        let mut stages = serde_json::Map::new();
        for run in store.list_runs_by_project(&project.id)? {
            if query
                .experiment
                .as_deref()
                .is_some_and(|experiment| run.experiment_id != experiment)
            {
                continue;
            }
            if query.stages {
                if let Some(snapshot) = crate::engine::monitor::checkpoint(&store, &run.id)? {
                    stages.insert(run.id.clone(), json!(snapshot.phases));
                }
            }
            runs.push(ApiRun::new(&store, &run)?);
        }
        let mut body = json!({ "runs": runs, "experimentTitles": titles });
        if query.stages {
            body["stages"] = Value::Object(stages);
        }
        Ok(Json(body))
    })
    .await
}

async fn run_tensorboard(Path(id): Path<String>) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let run = local::resolve::resolve_run(&store, &id)?;
        let launch = store
            .engine_run_state(&run.id)?
            .and_then(|state| state.launch);
        let dir =
            crate::commands::tensorboard::run_dir(&run, launch.as_ref())?.ok_or_else(|| {
                bad_request(
                    "TensorBoard logs are kept only for local, Slurm, and SSH runs outside a container",
                )
            })?;
        Ok(Json(json!(dir)))
    })
    .await
}

async fn compute_backends() -> Json<Value> {
    Json(json!({ "backends": crate::compute::capabilities() }))
}

pub(crate) fn absolute_config_dir() -> std::path::PathBuf {
    let dir = system::config::config_dir();
    std::path::absolute(&dir).unwrap_or(dir)
}

pub(crate) type LaunchSettings = std::collections::BTreeMap<String, Option<String>>;

pub(crate) async fn launch_settings(
    args: &crate::ExpRunArgs,
) -> Result<Option<(LaunchSettings, bool)>> {
    use crate::jobs::{kubernetes, ray, slurm};

    Ok(Some(match args.backend.as_deref().unwrap_or("local") {
        "k8s" => {
            let file = kubernetes::load_settings()?;
            let set = file.is_some();
            let file = file.unwrap_or_default();
            let settings = LaunchSettings::from([
                ("context".into(), file.context),
                ("namespace".into(), Some(file.namespace)),
            ]);
            (settings, set)
        }
        "slurm" => {
            let file = slurm::load_settings()?;
            let set = file.is_some();
            let file = file.unwrap_or_default();
            let sbatch_args: Vec<_> = file.sbatch_args.iter().chain(&args.sbatch_args).collect();
            let sbatch_args = serde_json::to_string(&sbatch_args)?;
            let settings = LaunchSettings::from([
                ("host".into(), args.host.clone().or(file.host)),
                (
                    "partition".into(),
                    args.partition.clone().or(file.partition),
                ),
                ("account".into(), file.account),
                ("remoteRoot".into(), file.remote_root),
                ("timeLimit".into(), args.timeout.clone().or(file.time_limit)),
                (
                    "cpusPerTask".into(),
                    args.cpus.or(file.cpus_per_task).map(|n| n.to_string()),
                ),
                ("mem".into(), args.mem.clone().or(file.mem)),
                ("qos".into(), args.qos.clone().or(file.qos)),
                ("sbatchArgs".into(), Some(sbatch_args)),
                (
                    "requestOneTask".into(),
                    Some((file.request_one_task != Some(false)).to_string()),
                ),
            ]);
            (settings, set)
        }
        "ray" => {
            let set = ray::load_settings()?
                .and_then(|file| file.address)
                .is_some_and(|address| !address.trim().is_empty());
            let address = Some(ray::resolve_address(None));
            (LaunchSettings::from([("address".into(), address)]), set)
        }
        "openresearch" => {
            let credentials = account::credentials::load_credentials().await?;
            let set = credentials.is_some();
            let (url, token) = credentials
                .map(|credentials| {
                    let digest = format!("{:x}", Sha256::digest(credentials.token.as_bytes()));
                    (credentials.api_url, format!("sha256:{}", &digest[..12]))
                })
                .unzip();
            let settings = LaunchSettings::from([("apiUrl".into(), url), ("token".into(), token)]);
            (settings, set)
        }
        _ => return Ok(None),
    }))
}

pub(crate) async fn require_caller_settings(
    args: &crate::ExpRunArgs,
    own_dir: &std::path::Path,
) -> Result<()> {
    let Some(caller_dir) = args.caller_config_dir.as_deref() else {
        return Ok(());
    };
    let same_dir = caller_dir == own_dir
        || system::paths::canonicalize(caller_dir)
            .ok()
            .zip(system::paths::canonicalize(own_dir).ok())
            .is_some_and(|(a, b)| a == b);
    if same_dir {
        return Ok(());
    }
    let Some((own, _)) = launch_settings(args).await? else {
        return Ok(());
    };

    let base = own_dir.parent().unwrap_or(own_dir);
    let fix = format!(
        "Set XDG_CONFIG_HOME to {} and re-run, or restart orx up from this environment.",
        base.display()
    );
    let Some(caller) = &args.caller_compute_settings else {
        return Err(anyhow!(
            "This command uses the compute settings in {}, but orx up launches runs with \
             the settings in {}. {fix}",
            caller_dir.display(),
            own_dir.display(),
        ));
    };
    let shown = |value: &Option<String>| value.as_deref().unwrap_or("unset").to_string();
    let differences: Vec<String> = caller
        .iter()
        .filter_map(|(name, value)| {
            let theirs = own.get(name).filter(|theirs| *theirs != value)?;
            Some(format!("{name} {} vs {}", shown(value), shown(theirs)))
        })
        .collect();
    if differences.is_empty() {
        return Ok(());
    }
    Err(anyhow!(
        "This command's {} settings in {} differ from those orx up launches runs with, in {}: \
         {}. {fix}",
        args.backend.as_deref().unwrap_or("local"),
        caller_dir.display(),
        own_dir.display(),
        differences.join("; "),
    ))
}

async fn get_run(Path(id): Path<String>) -> ApiResult {
    let store = Store::open()?;
    let run = local::resolve::resolve_run(&store, &id)?;
    if is_terminal_status(&run.status) {
        if let Err(error) = crate::compute::remove_hf_staging(&run) {
            eprintln!("orx up: could not remove run {id}'s Hugging Face staging folder: {error:#}");
        }
    }
    Ok(Json(json!({ "run": ApiRun::new(&store, &run)? })))
}

const INSTANCES_LIMIT: usize = 500;

async fn list_instances() -> ApiResult {
    let store = Store::open()?;
    let names: HashMap<String, String> = store
        .list_local_projects()?
        .into_iter()
        .map(|p| (p.id, p.name))
        .collect();
    let mut instances: Vec<Value> = Vec::new();
    for run in store.list_runs(INSTANCES_LIMIT)? {
        let mut value = serde_json::to_value(ApiRun::new(&store, &run)?)
            .map_err(|e| anyhow!("serialize run {}: {e}", run.id))?;
        if let (Some(obj), Some(name)) = (value.as_object_mut(), names.get(&run.project_id)) {
            obj.insert("projectName".into(), json!(name));
        }
        instances.push(value);
    }
    Ok(Json(json!({ "instances": instances })))
}

async fn ssh_service_active_runs() -> ApiResult {
    blocking_api(|| {
        let active = remote::ssh::service::active_runs(&Store::open()?)?;
        Ok(Json(
            serde_json::to_value(active).map_err(system::error::Error::from)?,
        ))
    })
    .await
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelRunReq {
    reason: Option<String>,
}

async fn cancel_run(
    State(state): State<AppState>,
    caller: caller::Caller,
    Path(id): Path<String>,
    req: Option<Json<CancelRunReq>>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let store = Store::open()?;
    let run = local::resolve::resolve_run(&store, &id)?;
    if is_terminal_status(&run.status) {
        return Ok(Json(json!({ "ok": true, "alreadyTerminal": true })));
    }
    let (reason, stop) = match req {
        Some(Json(req)) => crate::commands::exp::exp_cancel_stop(
            caller.chat_session_id.as_deref(),
            req.reason.as_deref(),
        )
        .map_err(bad_request)?,
        None => (
            "Cancel requested through orx up (dashboard or an older orx CLI).".into(),
            store::StopContext::by(store::StopBy::User),
        ),
    };
    api_v2::cancel_run(&run, &reason, Some(&stop)).await?;
    let run = local::resolve::resolve_run(&store, &id)?;
    Ok(Json(
        json!({ "ok": true, "run": ApiRun::new(&store, &run)? }),
    ))
}

#[derive(Deserialize)]
struct LogsQuery {
    cursor: Option<u64>,
    generation: Option<String>,
}

async fn run_logs(Path(id): Path<String>, Query(q): Query<LogsQuery>) -> ApiResult {
    let store = Store::open()?;
    let run = store.get_run(&id)?.ok_or_else(|| not_found("run"))?;
    let complete = is_terminal_status(&run.status)
        && !store.collection_pending(&id, store::CollectionKind::Log)?;
    let snapshot = remote::ssh::service::logs::read(
        &run.id,
        q.cursor.unwrap_or(0),
        256 * 1024,
        q.generation.as_deref(),
    )?;
    let next = snapshot.offset + snapshot.bytes.len() as u64;
    Ok(Json(json!({
        "generation": snapshot.generation,
        "offset": snapshot.offset,
        "dataBase64": base64::engine::general_purpose::STANDARD.encode(&snapshot.bytes),
        "nextCursor": next,
        "eof": complete && next >= snapshot.size,
    })))
}

fn diff_json(d: local::git::DiffPayload) -> Value {
    json!({
        "diff": d.diff,
        "truncated": d.truncated,
        "bytesRead": d.bytes_read,
        "byteLimit": local::git::MAX_DIFF_BYTES,
    })
}

async fn blocking_api<T: Send + 'static>(
    f: impl FnOnce() -> std::result::Result<T, ApiError> + Send + 'static,
) -> std::result::Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::from(anyhow!("Request worker failed: {e}")))?
}

async fn run_diff(Path(id): Path<String>) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let run = local::resolve::resolve_run(&store, &id)?;
        let sha = run
            .commit_sha
            .clone()
            .ok_or_else(|| bad_request("run has no commit to diff"))?;
        let exp = local::resolve::resolve_experiment(&store, &run.experiment_id)?;
        let project = local::resolve::resolve_project(&store, &exp.project_id)?;
        let base = match exp.parent_experiment_id {
            Some(parent_id) => local::resolve::resolve_experiment(&store, &parent_id)?.branch_name,
            None => project.baseline_branch.clone(),
        };
        let repo = std::path::Path::new(&project.repo_path);
        let payload = local::git::diff_range(repo, &base, &sha)?;
        Ok(Json(diff_json(payload)))
    })
    .await
}

async fn experiment_diff(Path(id): Path<String>) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let exp = local::resolve::resolve_experiment(&store, &id)?;
        let project = local::resolve::resolve_project(&store, &exp.project_id)?;
        let base = match &exp.parent_experiment_id {
            Some(parent_id) => local::resolve::resolve_experiment(&store, parent_id)?.branch_name,
            None => project.baseline_branch.clone(),
        };
        let repo = std::path::Path::new(&project.repo_path);
        Ok(Json(diff_json(local::git::diff_range(
            repo,
            &base,
            &exp.branch_name,
        )?)))
    })
    .await
}

async fn experiment_commits(Path(id): Path<String>) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let exp = local::resolve::resolve_experiment(&store, &id)?;
        let project = local::resolve::resolve_project(&store, &exp.project_id)?;
        let repo = std::path::Path::new(&project.repo_path);
        let commits = match &exp.parent_experiment_id {
            Some(pid) => {
                let parent = local::resolve::resolve_experiment(&store, pid)?;
                local::git::list_commits_between(repo, &parent.branch_name, &exp.branch_name, 100)?
            }
            None if exp.branch_name != project.baseline_branch => local::git::list_commits_between(
                repo,
                &project.baseline_branch,
                &exp.branch_name,
                100,
            )?,
            None => local::git::list_commits(repo, &exp.branch_name, 25)?,
        };
        let commits: Vec<Value> = commits
            .iter()
            .map(|c| json!({ "sha": c.sha, "subject": c.subject, "committedAt": c.committed_at }))
            .collect();
        Ok(Json(json!({ "commits": commits })))
    })
    .await
}

async fn experiment_commit_diff(Path((id, sha)): Path<(String, String)>) -> ApiResult {
    if !sha.chars().all(|c| c.is_ascii_hexdigit()) || sha.len() < 7 || sha.len() > 64 {
        return Err(bad_request("invalid commit sha"));
    }
    blocking_api(move || {
        let store = Store::open()?;
        let exp = local::resolve::resolve_experiment(&store, &id)?;
        let project = local::resolve::resolve_project(&store, &exp.project_id)?;
        let repo = std::path::Path::new(&project.repo_path);
        let payload = local::git::commit_diff(repo, &sha)?;
        Ok(Json(diff_json(payload)))
    })
    .await
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct PrewarmStarterPromptsReq {
    name: String,
    paper_id: Option<String>,
    path: Option<String>,
    locale: Option<String>,
    starter_agent: Option<local::starter::Agent>,
}

struct PrewarmStarterPrompts;

impl command::Command for PrewarmStarterPrompts {
    const NAME: &'static str = "projects.prewarmStarterPrompts";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/starter-prompts/prewarm";
    type Path = ();
    type Input = PrewarmStarterPromptsReq;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: PrewarmStarterPromptsReq,
    ) -> std::result::Result<Done, ApiError> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(bad_request("name is required"));
        }
        let paper_id = req
            .paper_id
            .as_deref()
            .map(super::paper::parse_paper_id)
            .filter(|id| !id.is_empty());
        let path = req
            .path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        local::starter::prewarm(
            name,
            paper_id,
            path,
            req.locale.unwrap_or_else(|| "en".to_string()),
            req.starter_agent,
        );
        Ok(Done { ok: true })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct StarterPromptsQuery {
    profile: Option<String>,
    harness: Option<String>,
    model: Option<String>,
    locale: Option<String>,
}

struct ProjectStarterPrompts;

#[derive(Serialize, schemars::JsonSchema)]
struct StarterPrompts {
    prompts: Option<Vec<local::starter::StarterPrompt>>,
    blank: bool,
}

impl command::Command for ProjectStarterPrompts {
    const NAME: &'static str = "projects.starterPrompts";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/starter-prompts";
    type Path = ProjectIdPath;
    type Input = StarterPromptsQuery;
    type Output = StarterPrompts;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: StarterPromptsQuery,
    ) -> std::result::Result<StarterPrompts, ApiError> {
        let state = cx.state;
        let (project, experiment_count) = tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let experiment_count = store.list_experiments_by_project(&project.id)?.len();
            Ok::<_, ApiError>((project, experiment_count))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("starter task failed: {e}")))??;
        let harness = q
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|h| local::harness::is_chat_harness(h));
        let Some(harness) = harness.filter(|_| experiment_count == 0) else {
            return Ok(StarterPrompts {
                prompts: Some(Vec::new()),
                blank: false,
            });
        };
        let locale = q.locale.as_deref().unwrap_or("en");
        let model = selected_chat_model(&state, harness, q.profile.as_deref(), q.model.as_deref())
            .await
            .map_err(bad_request)?;
        let agent = local::starter::Agent {
            profile: q.profile,
            harness: harness.to_string(),
            model,
        };
        let (prompts, blank) = match local::starter::prompts(&project, &agent, locale).await {
            local::starter::Starter::Blank => (Some(Vec::new()), true),
            local::starter::Starter::Generated(prompts) => (prompts, false),
        };
        Ok(StarterPrompts { prompts, blank })
    }
}

struct ProjectWorkingTree;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct WorkingTree {
    branch: Option<String>,
    experiment_id: Option<String>,
    diff: String,
    truncated: bool,
}

impl command::Command for ProjectWorkingTree {
    const NAME: &'static str = "projects.workingTree";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/working-tree";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = WorkingTree;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<WorkingTree, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let repo = std::path::Path::new(&project.repo_path);
            let (branch, payload) = local::git::working_tree_diff(repo)?;
            let experiment_id = match &branch {
                Some(b) => store
                    .list_experiments_by_project(&project.id)?
                    .into_iter()
                    .find(|e| &e.branch_name == b)
                    .map(|e| e.id),
                None => None,
            };
            Ok(WorkingTree {
                branch,
                experiment_id,
                diff: payload.diff,
                truncated: payload.truncated,
            })
        })
        .await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct WorktreeChanges {
    exists: bool,
    branch: Option<String>,
    baseline_branch: String,
    base_sha: String,
    files: Value,
    diff: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
enum SessionWorktree {
    Found(Box<WorktreeChanges>),
    Missing { exists: bool },
}

struct ChatWorktree;

impl command::Command for ChatWorktree {
    const NAME: &'static str = "chats.worktree";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/worktree";
    type Path = SessionPath;
    type Input = ();
    type Output = SessionWorktree;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<SessionWorktree, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let project = local::resolve::resolve_project(&store, &session.project_id)?;
            let (root, root_kind) = resolve_checkout_root(&store, &project, Some(&id))?;
            if root_kind != "worktree" {
                return Ok(SessionWorktree::Missing { exists: false });
            }
            let branch = local::git::current_branch(&root);
            let baseline = &project.baseline_branch;
            let base = local::git::merge_base(&root, baseline, "HEAD")?
                .unwrap_or_else(|| "HEAD".to_string());
            let files = local::git::changed_files(&root, &base)?;
            let payload = local::git::working_tree_diff_against(&root, Some(&base))?;
            Ok(SessionWorktree::Found(Box::new(WorktreeChanges {
                exists: true,
                branch,
                baseline_branch: baseline.clone(),
                base_sha: base,
                files: json!(files),
                diff: diff_json(payload),
            })))
        })
        .await
    }
}

const FILE_READ_LIMIT: u64 = 512 * 1024;

fn resolve_checkout_root(
    store: &Store,
    project: &store::LocalProject,
    session_id: Option<&str>,
) -> std::result::Result<(std::path::PathBuf, &'static str), ApiError> {
    let session_id = session_id.map(str::trim).filter(|s| !s.is_empty());
    let worktree = match session_id {
        Some(s) => {
            let session = store
                .get_chat_session(s)?
                .filter(|sess| sess.project_id == project.id)
                .ok_or_else(|| not_found("chat session"))?;
            let dir = local::git::existing_session_worktree_path(store, project, &session.id)?;
            match system::paths::canonicalize(&dir) {
                Ok(p) => Some(p),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(ApiError::from(anyhow!("session worktree unavailable: {e}"))),
            }
        }
        None => None,
    };
    match worktree {
        Some(r) => Ok((r, "worktree")),
        None => Ok((
            system::paths::canonicalize(&project.repo_path)
                .map_err(|e| ApiError::from(anyhow!("repo clone unavailable: {e}")))?,
            "clone",
        )),
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CodeTreeQuery {
    r#ref: Option<String>,
    session_id: Option<String>,
}

const CODE_TREE_LIMIT: usize = 20_000;

struct ProjectCodeTree;

#[derive(Serialize, schemars::JsonSchema)]
struct CodeTree {
    root: &'static str,
    path: Option<String>,
    branch: Option<String>,
    entries: Vec<String>,
    truncated: bool,
}

impl command::Command for ProjectCodeTree {
    const NAME: &'static str = "projects.codeTree";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/code-tree";
    type Path = ProjectIdPath;
    type Input = CodeTreeQuery;
    type Output = CodeTree;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: CodeTreeQuery,
    ) -> std::result::Result<CodeTree, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let session_id = q
                .session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if ref_name.is_some() && session_id.is_some() {
                return Err(bad_request("ref and sessionId are mutually exclusive"));
            }
            let (root, root_kind) = resolve_checkout_root(&store, &project, session_id)?;
            let path = ref_name
                .is_none()
                .then(|| root.to_string_lossy().into_owned());
            let (root_kind, branch, mut entries) = match ref_name {
                Some(name) => {
                    let sha = local::git::resolve_branch_commit(&root, name)?
                        .ok_or_else(|| not_found("branch"))?;
                    let entries = local::git::list_tree_files(&root, &sha)?;
                    ("branch", Some(name.to_string()), entries)
                }
                None => {
                    let branch = local::git::current_branch(&root);
                    let entries = local::git::list_worktree_files(&root)?;
                    (root_kind, branch, entries)
                }
            };
            entries.sort();
            // During a merge conflict `ls-files --cached` emits an unmerged path
            // once per stage — collapse to one entry (they'd be duplicate keys).
            entries.dedup();
            let truncated = entries.len() > CODE_TREE_LIMIT;
            entries.truncate(CODE_TREE_LIMIT);
            Ok(CodeTree {
                root: root_kind,
                path,
                branch,
                entries,
                truncated,
            })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProjectFileQuery {
    path: String,
    session_id: Option<String>,
    r#ref: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProjectFileResponse {
    path: String,
    content: String,
    truncated: bool,
    binary: bool,
    not_found: bool,
    root: &'static str,
    presentation: local::files::FilePresentation,
    version: Option<String>,
}

impl ProjectFileResponse {
    fn missing(
        path: String,
        root: &'static str,
        presentation: local::files::FilePresentation,
    ) -> Self {
        Self {
            path,
            content: String::new(),
            truncated: false,
            binary: false,
            not_found: true,
            root,
            presentation,
            version: None,
        }
    }

    fn non_text(
        path: String,
        root: &'static str,
        presentation: local::files::FilePresentation,
    ) -> Self {
        Self {
            path,
            content: String::new(),
            truncated: false,
            binary: true,
            not_found: false,
            root,
            presentation,
            version: None,
        }
    }

    fn text(
        path: String,
        root: &'static str,
        content: String,
        truncated: bool,
        binary: bool,
        presentation: local::files::FilePresentation,
        version: Option<String>,
    ) -> Self {
        Self {
            path,
            content,
            truncated,
            binary,
            not_found: false,
            root,
            presentation,
            version,
        }
    }
}

fn file_version(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn file_version_on_disk(path: &std::path::Path) -> std::result::Result<String, ApiError> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| ApiError::from(anyhow!("save failed: {error}")))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)
        .map_err(|error| ApiError::from(anyhow!("save failed: {error}")))?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn validated_project_file_path(
    path: &str,
) -> std::result::Result<(String, std::path::PathBuf), ApiError> {
    let rel = path.trim().trim_start_matches("./").to_string();
    if rel.is_empty() || rel.len() > 1024 {
        return Err(bad_request("invalid path"));
    }
    let rel_path = std::path::PathBuf::from(&rel);
    let traversal = rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)));
    if traversal {
        return Err(bad_request("path must be repo-relative"));
    }
    Ok((rel, rel_path))
}

fn decode_project_file_text(bytes: Vec<u8>, truncated: bool) -> (String, bool) {
    if bytes.contains(&0) {
        return (String::new(), true);
    }
    match String::from_utf8(bytes) {
        Ok(content) => (content, false),
        Err(error) if truncated && error.utf8_error().error_len().is_none() => {
            let valid_up_to = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(valid_up_to);
            (String::from_utf8(bytes).unwrap_or_default(), false)
        }
        Err(_) => (String::new(), true),
    }
}

struct GetProjectFile;

impl command::Command for GetProjectFile {
    const NAME: &'static str = "files.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/file";
    type Path = ProjectIdPath;
    type Input = ProjectFileQuery;
    type Output = ProjectFileResponse;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: ProjectFileQuery,
    ) -> std::result::Result<ProjectFileResponse, ApiError> {
        tokio::task::spawn_blocking(move || {
            use std::io::Read as _;
            let (rel, rel_path) = validated_project_file_path(&q.path)?;

            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let presentation = local::files::presentation_for_path(&rel);
            let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
            if let Some(name) = ref_name {
                let (root, _) = resolve_checkout_root(&store, &project, None)?;
                let sha = local::git::resolve_branch_commit(&root, name)?
                    .ok_or_else(|| not_found("branch"))?;
                if !matches!(
                    presentation,
                    local::files::FilePresentation::Text | local::files::FilePresentation::Unknown
                ) {
                    return if local::git::file_size_at(&root, &sha, &rel)?.is_some() {
                        Ok(ProjectFileResponse::non_text(rel, "branch", presentation))
                    } else {
                        Ok(ProjectFileResponse::missing(rel, "branch", presentation))
                    };
                }
                return match local::git::file_bytes_at_capped(&root, &sha, &rel, FILE_READ_LIMIT)? {
                    Some((bytes, truncated)) => {
                        let (content, binary) = decode_project_file_text(bytes, truncated);
                        let presentation = if binary {
                            local::files::FilePresentation::Download
                        } else {
                            local::files::FilePresentation::Text
                        };
                        Ok(ProjectFileResponse::text(
                            rel,
                            "branch",
                            content,
                            truncated,
                            binary,
                            presentation,
                            None,
                        ))
                    }
                    None => Ok(ProjectFileResponse::missing(rel, "branch", presentation)),
                };
            }
            let (root, root_kind) =
                resolve_checkout_root(&store, &project, q.session_id.as_deref())?;
            let full = match system::paths::canonicalize(root.join(&rel_path)) {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(rel, root_kind, presentation))
                }
                Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
            };
            if !full.starts_with(&root) {
                return Err(bad_request("path escapes repository"));
            }
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            if !matches!(
                presentation,
                local::files::FilePresentation::Text | local::files::FilePresentation::Unknown
            ) {
                return Ok(ProjectFileResponse::non_text(rel, root_kind, presentation));
            }
            let file = match std::fs::File::open(&full) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(rel, root_kind, presentation))
                }
                Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
            };
            let mut buf = Vec::new();
            std::io::Read::take(file, FILE_READ_LIMIT + 1)
                .read_to_end(&mut buf)
                .map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
            let truncated = buf.len() as u64 > FILE_READ_LIMIT;
            buf.truncate(FILE_READ_LIMIT as usize);
            let (content, binary) = decode_project_file_text(buf, truncated);
            let version = (!truncated && !binary).then(|| file_version(content.as_bytes()));
            let presentation = if binary {
                local::files::FilePresentation::Download
            } else {
                local::files::FilePresentation::Text
            };
            Ok(ProjectFileResponse::text(
                rel,
                root_kind,
                content,
                truncated,
                binary,
                presentation,
                version,
            ))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
    }
}

const FILE_WRITE_LIMIT: u64 = 8 * 1024 * 1024;

/// True when a repo-relative path steps into the `.git` metadata dir — writing
/// there (`config`, `hooks/*`) is an arbitrary-command vector. Case-insensitive
/// so `.GIT` can't slip past on macOS/Windows.
fn touches_git_dir(rel_path: &std::path::Path) -> bool {
    rel_path.components().any(
        |c| matches!(c, std::path::Component::Normal(name) if name.eq_ignore_ascii_case(".git")),
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct WriteProjectFileReq {
    path: String,
    content: String,
    session_id: Option<String>,
    expected_version: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SavedProjectFile {
    ok: bool,
    root: &'static str,
    bytes_written: usize,
    version: String,
}

enum SaveFileError {
    Api(ApiError),
    Changed {
        current_version: Option<String>,
        exists: bool,
    },
}

impl From<ApiError> for SaveFileError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl command::ErrorBody for SaveFileError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Api(error) => error.status(),
            Self::Changed { .. } => StatusCode::CONFLICT,
        }
    }

    fn detail(self) -> command::ErrorDetail {
        match self {
            Self::Api(error) => error.detail(),
            Self::Changed {
                current_version,
                exists,
            } => command::ErrorDetail::FileChanged {
                error: "file changed on disk".into(),
                code: command::FileChangedCode::FileChanged,
                current_version,
                exists,
            },
        }
    }
}

impl schemars::JsonSchema for SaveFileError {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SaveFileError".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        generator.subschema_for::<command::ErrorDetail>()
    }
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum FileAction {
    Rename,
    Duplicate,
    Delete,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ManageFileReq {
    path: String,
    action: FileAction,
    new_name: Option<String>,
    session_id: Option<String>,
}

fn validated_file_name(name: Option<&str>) -> std::result::Result<&str, ApiError> {
    let name = name.map(str::trim).filter(|name| !name.is_empty());
    match name {
        Some(name)
            if name != "." && name != ".." && name.len() <= 255 && !name.contains(['/', '\\']) =>
        {
            Ok(name)
        }
        _ => Err(bad_request("invalid file name")),
    }
}

fn duplicate_file_name(name: &str, number: usize) -> String {
    let suffix = if number == 1 {
        " copy".to_string()
    } else {
        format!(" copy {number}")
    };
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem}{suffix}.{extension}"),
        _ => format!("{name}{suffix}"),
    }
}

#[cfg(windows)]
fn api_rel_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(not(windows))]
fn api_rel_path(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn manage_local_file(
    root: &std::path::Path,
    rel: &str,
    action: FileAction,
    new_name: Option<&str>,
    protect_git_dir: bool,
) -> std::result::Result<String, ApiError> {
    let (rel, rel_path) = validated_project_file_path(rel)?;
    if protect_git_dir && touches_git_dir(&rel_path) {
        return Err(bad_request("cannot manage files under .git"));
    }
    let root = system::paths::canonicalize(root)
        .map_err(|e| ApiError::from(anyhow!("file root unavailable: {e}")))?;
    let source = root.join(&rel_path);
    let resolved = system::paths::canonicalize(&source).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => not_found("file"),
        _ => ApiError::from(anyhow!("file unavailable: {e}")),
    })?;
    if !resolved.starts_with(&root) {
        return Err(bad_request("path escapes file root"));
    }
    if protect_git_dir && resolved.strip_prefix(&root).is_ok_and(touches_git_dir) {
        return Err(bad_request("cannot manage files under .git"));
    }
    if resolved.is_dir() {
        return Err(bad_request("path is a directory"));
    }

    let parent = source.parent().ok_or_else(|| bad_request("invalid path"))?;
    let parent = system::paths::canonicalize(parent)
        .map_err(|e| ApiError::from(anyhow!("parent directory unavailable: {e}")))?;
    if !parent.starts_with(&root) {
        return Err(bad_request("path escapes file root"));
    }
    if matches!(action, FileAction::Delete) {
        std::fs::remove_file(&source).map_err(|e| ApiError::from(anyhow!("delete failed: {e}")))?;
        return Ok(rel);
    }

    if matches!(action, FileAction::Duplicate)
        && std::fs::symlink_metadata(&source)
            .map_err(|e| ApiError::from(anyhow!("file unavailable: {e}")))?
            .file_type()
            .is_symlink()
    {
        return Err(bad_request("cannot duplicate a symbolic link"));
    }
    let old_name = rel_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| bad_request("invalid file name"))?;
    let destination_name = match action {
        FileAction::Rename => validated_file_name(new_name)?.to_string(),
        FileAction::Duplicate => {
            let mut number = 1;
            loop {
                let candidate = duplicate_file_name(old_name, number);
                match std::fs::symlink_metadata(parent.join(&candidate)) {
                    Ok(_) => number += 1,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break candidate,
                    Err(error) => {
                        return Err(ApiError::from(anyhow!(
                            "could not choose a copy name: {error}"
                        )))
                    }
                }
            }
        }
        FileAction::Delete => unreachable!(),
    };
    let destination_rel = rel_path.with_file_name(&destination_name);
    if protect_git_dir && touches_git_dir(&destination_rel) {
        return Err(bad_request("cannot manage files under .git"));
    }
    if destination_rel == rel_path {
        return Ok(rel);
    }
    let destination = parent.join(&destination_name);
    match std::fs::symlink_metadata(&destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(bad_request("a file with that name already exists"));
        }
        Ok(_) => match system::paths::canonicalize(&destination) {
            Ok(path) if path == resolved => {}
            Ok(_) | Err(_) => return Err(bad_request("a file with that name already exists")),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ApiError::from(anyhow!("destination unavailable: {error}"))),
    }
    match action {
        FileAction::Rename => std::fs::rename(&source, &destination)
            .map_err(|e| ApiError::from(anyhow!("rename failed: {e}")))?,
        FileAction::Duplicate => {
            std::fs::copy(&source, &destination)
                .map_err(|e| ApiError::from(anyhow!("copy failed: {e}")))?;
        }
        FileAction::Delete => unreachable!(),
    }
    Ok(api_rel_path(&destination_rel))
}

struct ManageProjectFile;

#[derive(Serialize, schemars::JsonSchema)]
struct ManagedFile {
    ok: bool,
    path: String,
}

impl command::Command for ManageProjectFile {
    const NAME: &'static str = "files.manage";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/projects/{id}/file";
    type Path = ProjectIdPath;
    type Input = ManageFileReq;
    type Output = ManagedFile;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: ManageFileReq,
    ) -> std::result::Result<ManagedFile, ApiError> {
        reject_if_moving(&cx.state)?;
        blocking_api(move || {
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let (root, root_kind) =
                resolve_checkout_root(&store, &project, req.session_id.as_deref())?;
            if req.session_id.is_some() && root_kind == "clone" {
                return Err(bad_request(
                    "this session's worktree is no longer available — reload the files",
                ));
            }
            let path =
                manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), true)?;
            Ok(ManagedFile { ok: true, path })
        })
        .await
    }
}

struct WriteProjectFile;

impl command::Command for WriteProjectFile {
    const NAME: &'static str = "files.write";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/projects/{id}/file";
    type Path = ProjectIdPath;
    type Input = WriteProjectFileReq;
    type Output = SavedProjectFile;
    type Error = SaveFileError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: WriteProjectFileReq,
    ) -> std::result::Result<SavedProjectFile, SaveFileError> {
        reject_if_moving(&cx.state)?;
        tokio::task::spawn_blocking(move || {
            let (rel, rel_path) = validated_project_file_path(&req.path)?;
            if touches_git_dir(&rel_path) {
                return Err(bad_request("cannot edit files under .git").into());
            }
            if req.content.len() as u64 > FILE_WRITE_LIMIT {
                return Err(bad_request("file too large to save").into());
            }
            if !matches!(
                local::files::presentation_for_path(&rel),
                local::files::FilePresentation::Text | local::files::FilePresentation::Unknown
            ) {
                return Err(bad_request("not an editable text file").into());
            }
            let store = Store::open().map_err(ApiError::from)?;
            let project = local::resolve::resolve_project(&store, &id).map_err(ApiError::from)?;
            let (root, root_kind) =
                resolve_checkout_root(&store, &project, req.session_id.as_deref())?;
            if req.session_id.is_some() && root_kind == "clone" {
                return Err(bad_request(
                    "this session's worktree is no longer available — reload the file",
                )
                .into());
            }
            let full = match system::paths::canonicalize(root.join(&rel_path)) {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if req.expected_version.is_some() {
                        return Err(SaveFileError::Changed {
                            current_version: None,
                            exists: false,
                        });
                    }
                    return Err(not_found("file").into());
                }
                Err(e) => return Err(ApiError::from(anyhow!("save failed: {e}")).into()),
            };
            if !full.starts_with(&root) {
                return Err(bad_request("path escapes repository").into());
            }
            if full.is_dir() {
                return Err(bad_request("path is a directory").into());
            }
            if let Some(expected) = req.expected_version.as_deref() {
                let current = file_version_on_disk(&full)?;
                if current != expected {
                    return Err(SaveFileError::Changed {
                        current_version: Some(current),
                        exists: true,
                    });
                }
            }
            std::fs::write(&full, req.content.as_bytes())
                .map_err(|e| ApiError::from(anyhow!("save failed: {e}")))?;
            local::overleaf_live::nudge(&full);
            Ok(SavedProjectFile {
                ok: true,
                root: root_kind,
                bytes_written: req.content.len(),
                version: file_version(req.content.as_bytes()),
            })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OpenProjectFileReq {
    path: String,
    session_id: Option<String>,
}

fn confined_checkout_file(
    id: &str,
    req: &OpenProjectFileReq,
    verb: &str,
) -> Result<std::path::PathBuf, ApiError> {
    let (_, rel_path) = validated_project_file_path(&req.path)?;
    if touches_git_dir(&rel_path) {
        return Err(bad_request(format!("cannot {verb} files under .git")));
    }
    let store = Store::open()?;
    let project = local::resolve::resolve_project(&store, id)?;
    let (root, _) = resolve_checkout_root(&store, &project, req.session_id.as_deref())?;
    let full = match system::paths::canonicalize(root.join(&rel_path)) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found("file")),
        Err(e) => return Err(ApiError::from(anyhow!("{verb} failed: {e}"))),
    };
    if !full.starts_with(&root) {
        return Err(bad_request("path escapes repository"));
    }
    Ok(full)
}

struct OpenProjectFile;
struct RevealProjectFile;

impl command::Command for OpenProjectFile {
    const NAME: &'static str = "files.open";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/open";
    type Path = ProjectIdPath;
    type Input = OpenProjectFileReq;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OpenProjectFileReq,
    ) -> std::result::Result<Done, ApiError> {
        blocking_api(move || {
            let full = confined_checkout_file(&id, &req, "open")?;
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            crate::editors::open_in_default_app(&full)
                .map_err(|e| ApiError::from(anyhow!("could not open file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

impl command::Command for RevealProjectFile {
    const NAME: &'static str = "files.reveal";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/reveal";
    type Path = ProjectIdPath;
    type Input = OpenProjectFileReq;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OpenProjectFileReq,
    ) -> std::result::Result<Done, ApiError> {
        blocking_api(move || {
            let full = if req.path == "." {
                let store = Store::open()?;
                let project = local::resolve::resolve_project(&store, &id)?;
                resolve_checkout_root(&store, &project, req.session_id.as_deref())?.0
            } else {
                confined_checkout_file(&id, &req, "reveal")?
            };
            crate::editors::reveal_in_file_manager(&full)
                .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

struct LatexEngine;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct LatexEngineOutput {
    engine: Option<&'static str>,
    hint: Option<String>,
    install_command: Option<&'static str>,
}

impl command::Command for LatexEngine {
    const NAME: &'static str = "latex.engine";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/latex/engine";
    type Path = ();
    type Input = ();
    type Output = LatexEngineOutput;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<LatexEngineOutput, ApiError> {
        blocking_api(move || {
            let engine = local::latex::find_engine();
            Ok(LatexEngineOutput {
                engine,
                hint: engine.is_none().then(local::latex::install_hint),
                install_command: engine
                    .is_none()
                    .then(local::latex::install_command)
                    .flatten(),
            })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OverleafFileQ {
    path: String,
    session_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OverleafFileReq {
    path: String,
    session_id: Option<String>,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    resolve: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    retry: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OverleafLinkView {
    project_id: String,
    host: String,
    url: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OverleafState {
    has_token: bool,
    has_session: bool,
    link: Option<OverleafLinkView>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OverleafSettings {
    has_token: bool,
    has_session: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OverleafToken {
    has_token: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OverleafSession {
    has_session: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ImportedOverleafSession {
    has_session: bool,
    source: String,
}

fn overleaf_state(link: Option<&store::OverleafLink>) -> OverleafState {
    OverleafState {
        has_token: local::overleaf::token().is_some(),
        has_session: local::overleaf_live::session().is_some(),
        link: link.map(|link| {
            let project = link.project();
            OverleafLinkView {
                host: project.live_host(),
                url: project.web_url(),
                project_id: project.id,
            }
        }),
    }
}

struct GetOverleafSettings;
struct SetOverleafToken;
struct DeleteOverleafToken;
struct SetOverleafSession;
struct DeleteOverleafSession;
struct ImportOverleafSession;
struct StartOverleafLive;
struct StopOverleafLive;
struct GetOverleafLink;
struct LinkOverleaf;
struct UnlinkOverleaf;
struct SyncOverleaf;

#[derive(Serialize, schemars::JsonSchema)]
struct OverleafSynced {
    ok: bool,
    pulled: Vec<String>,
    pushed: Vec<String>,
    conflicts: Vec<String>,
    note: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OverleafRemote {
    remote_changed: bool,
}
struct OverleafRemoteStatus;

impl command::Command for GetOverleafSettings {
    const NAME: &'static str = "overleaf.settings";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/overleaf/settings";
    type Path = ();
    type Input = ();
    type Output = OverleafSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<OverleafSettings, ApiError> {
        blocking_api(move || {
            Ok(OverleafSettings {
                has_token: local::overleaf::token().is_some(),
                has_session: local::overleaf_live::session().is_some(),
            })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SetOverleafTokenReq {
    token: String,
}

impl command::Command for SetOverleafToken {
    const NAME: &'static str = "overleaf.setToken";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/overleaf/token";
    type Path = ();
    type Input = SetOverleafTokenReq;
    type Output = OverleafToken;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetOverleafTokenReq,
    ) -> std::result::Result<OverleafToken, ApiError> {
        blocking_api(move || {
        let token = req.token.trim().to_string();
        if token.is_empty() {
            return Err(bad_request("token is required"));
        }
        // A newline would add a second field to the credential line the helper
        // feeds git.
        if token
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii())
        {
            return Err(bad_request(
                "That does not look like an Overleaf token — it has spaces, line breaks, or characters a token does not contain. Copy it again from Overleaf's Account Settings.",
            ));
        }
        local::overleaf::set_token(&token)?;
        Ok(OverleafToken { has_token: true })
    })
    .await
    }
}

impl command::Command for DeleteOverleafToken {
    const NAME: &'static str = "overleaf.deleteToken";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/overleaf/token";
    type Path = ();
    type Input = ();
    type Output = OverleafToken;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<OverleafToken, ApiError> {
        blocking_api(move || {
            local::overleaf::clear_token()?;
            Ok(OverleafToken { has_token: false })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SetOverleafSessionReq {
    session: String,
    #[serde(default)]
    host: Option<String>,
}

impl command::Command for SetOverleafSession {
    const NAME: &'static str = "overleaf.setSession";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/overleaf/session";
    type Path = ();
    type Input = SetOverleafSessionReq;
    type Output = OverleafSession;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetOverleafSessionReq,
    ) -> std::result::Result<OverleafSession, ApiError> {
        blocking_api(move || {
            let host = req.host.as_deref().unwrap_or(local::overleaf::CLOUD_HOST);
            local::overleaf_live::set_session(host, &req.session).map_err(bad_request)?;
            Ok(OverleafSession { has_session: true })
        })
        .await
    }
}

impl command::Command for DeleteOverleafSession {
    const NAME: &'static str = "overleaf.deleteSession";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/overleaf/session";
    type Path = ();
    type Input = ();
    type Output = OverleafSession;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<OverleafSession, ApiError> {
        blocking_api(move || {
            local::overleaf_live::clear_session()?;
            Ok(OverleafSession { has_session: false })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ImportOverleafSessionReq {
    #[serde(default)]
    host: Option<String>,
}

impl command::Command for ImportOverleafSession {
    const NAME: &'static str = "overleaf.importSession";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/overleaf/session/import";
    type Path = ();
    type Input = ImportOverleafSessionReq;
    type Output = ImportedOverleafSession;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: ImportOverleafSessionReq,
    ) -> std::result::Result<ImportedOverleafSession, ApiError> {
        blocking_api(move || {
        let host = req
            .host
            .as_deref()
            .unwrap_or(local::overleaf::CLOUD_HOST)
            .to_string();
        if !local::browser_cookies::SUPPORTED {
            return Err(bad_request(
                "Importing from a browser works on macOS only. Paste the cookie instead.",
            ));
        }
        let imported = local::browser_cookies::import_session(&host)
            .map_err(bad_request)?
            .ok_or_else(|| {
                bad_request(
                    "No Overleaf session was found in a browser on this machine. Sign in to Overleaf in your browser, or paste the cookie.",
                )
            })?;
        local::overleaf_live::set_session(&host, &imported.cookie).map_err(bad_request)?;
        Ok(ImportedOverleafSession {
            has_session: true,
            source: imported.source,
        })
    })
    .await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct OverleafLive {
    key: String,
    status: Option<local::overleaf_live::Status>,
}

struct LiveTarget {
    project: local::overleaf::Project,
    dir: std::path::PathBuf,
    scope: local::overleaf_live::Scope,
}

impl LiveTarget {
    fn key(&self) -> String {
        local::overleaf_live::key_for(&self.project, &self.dir, &self.scope)
    }
}

fn paper_dir(full: &std::path::Path) -> std::result::Result<&std::path::Path, ApiError> {
    full.parent()
        .ok_or_else(|| ApiError::from(anyhow!("{} has no parent directory", full.display())))
}

fn overleaf_live_target(
    id: &str,
    path: &str,
    session_id: Option<&str>,
) -> std::result::Result<LiveTarget, ApiError> {
    let (rel, _, full) = resolve_project_tex(id, path, session_id)?;
    let link = Store::open()?
        .overleaf_link(id, &rel)?
        .ok_or_else(|| bad_request("This paper is not linked to an Overleaf project yet."))?;
    let dir = paper_dir(&full)?.to_path_buf();
    Ok(LiveTarget {
        project: link.project(),
        dir,
        scope: local::overleaf_live::Scope {
            project_id: id.to_string(),
            session_id: session_id.map(str::to_string),
            folder: local::overleaf::folder_of(&rel),
        },
    })
}

impl command::Command for StartOverleafLive {
    const NAME: &'static str = "overleaf.startLive";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/live";
    type Path = ProjectIdPath;
    type Input = OverleafFileReq;
    type Output = OverleafLive;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OverleafFileReq,
    ) -> std::result::Result<OverleafLive, ApiError> {
        blocking_api(move || {
        let target = overleaf_live_target(&id, &req.path, req.session_id.as_deref())?;
        let (host, cookie) = local::overleaf_live::session()
            .ok_or_else(|| bad_request("Add an Overleaf session cookie in Settings first."))?;
        if host != target.project.live_host() {
            return Err(bad_request(format!(
                "The saved session cookie is for {host}, but this paper is linked to a project on {}. Add one for that site.",
                target.project.live_host()
            )));
        }
        let config = local::overleaf_live::Config {
            project: target.project,
            dir: target.dir,
            cookie,
            scope: target.scope,
        };
        let (key, status) = local::overleaf_live::start(config, req.retry);
        Ok(OverleafLive {
            key,
            status: Some(status),
        })
    })
    .await
    }
}

impl command::Command for StopOverleafLive {
    const NAME: &'static str = "overleaf.stopLive";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/live";
    type Path = ProjectIdPath;
    type Input = OverleafFileQ;
    type Output = OverleafLive;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: OverleafFileQ,
    ) -> std::result::Result<OverleafLive, ApiError> {
        blocking_api(move || {
            let key = overleaf_live_target(&id, &q.path, q.session_id.as_deref())?.key();
            local::overleaf_live::stop(&key);
            Ok(OverleafLive { key, status: None })
        })
        .await
    }
}

impl command::Command for GetOverleafLink {
    const NAME: &'static str = "overleaf.link";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Path = ProjectIdPath;
    type Input = OverleafFileQ;
    type Output = OverleafState;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: OverleafFileQ,
    ) -> std::result::Result<OverleafState, ApiError> {
        blocking_api(move || {
            let (rel, ..) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())?;
            let store = Store::open()?;
            let link = store.overleaf_link(&id, &rel)?;
            Ok(overleaf_state(link.as_ref()))
        })
        .await
    }
}

impl command::Command for LinkOverleaf {
    const NAME: &'static str = "overleaf.linkProject";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Path = ProjectIdPath;
    type Input = OverleafFileReq;
    type Output = OverleafState;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OverleafFileReq,
    ) -> std::result::Result<OverleafState, ApiError> {
        blocking_api(move || {
            let (rel, _, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
            let token = local::overleaf::token()
                .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
            let raw = req.project.unwrap_or_default();
            let project = local::overleaf::parse_project(&raw).map_err(bad_request)?;
            local::overleaf::probe(&project, &token).map_err(|e| bad_request(e.to_string()))?;
            let store = Store::open()?;
            let link = store::OverleafLink {
                overleaf_project_id: project.id,
                host: project.host,
                head: String::new(),
                baseline: Default::default(),
                root: String::new(),
            };
            store.set_overleaf_link(&id, &rel, &link)?;
            local::overleaf_live::stop_dir(paper_dir(&full)?);
            Ok(overleaf_state(Some(&link)))
        })
        .await
    }
}

impl command::Command for UnlinkOverleaf {
    const NAME: &'static str = "overleaf.unlink";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Path = ProjectIdPath;
    type Input = OverleafFileQ;
    type Output = OverleafState;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: OverleafFileQ,
    ) -> std::result::Result<OverleafState, ApiError> {
        blocking_api(move || {
            let (rel, _) = validated_project_file_path(&q.path)?;
            if let Ok(target) = overleaf_live_target(&id, &rel, q.session_id.as_deref()) {
                local::overleaf_live::stop_dir(&target.dir);
            }
            let store = Store::open()?;
            store.clear_overleaf_link(&id, &rel)?;
            Ok(overleaf_state(None))
        })
        .await
    }
}

impl command::Command for SyncOverleaf {
    const NAME: &'static str = "overleaf.sync";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/sync";
    type Path = ProjectIdPath;
    type Input = OverleafFileReq;
    type Output = OverleafSynced;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OverleafFileReq,
    ) -> std::result::Result<OverleafSynced, ApiError> {
        blocking_api(move || {
            let (rel, root, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
            let (token, link) = linked(&id, &rel)?;
            let root = root.to_string_lossy().to_string();
            let baseline = if link.root == root {
                link.baseline.clone()
            } else {
                Default::default()
            };
            let project = link.project();
            let folder = local::overleaf::folder_of(&rel);
            let mut resolutions = std::collections::BTreeMap::new();
            for (path, how) in &req.resolve {
                let how = match how.as_str() {
                    "take-overleaf" => local::overleaf::Resolution::TakeOverleaf,
                    "keep-local" => local::overleaf::Resolution::KeepLocal,
                    other => return Err(bad_request(format!("unknown resolution {other:?}"))),
                };
                if let Some(path) = local::overleaf::from_checkout(folder.as_deref(), path) {
                    resolutions.insert(path, how);
                }
            }
            let paused = local::overleaf_live::pause(paper_dir(&full)?);
            let outcome = local::overleaf::collect(&full).and_then(|payload| {
                local::overleaf::sync(&payload, &project, &token, &baseline, &resolutions)
            });
            if let Ok(outcome) = &outcome {
                paused.synced(&outcome.baseline);
            }
            drop(paused);
            let outcome = outcome.map_err(|e| bad_request(e.to_string()))?;
            let store = Store::open()?;
            store.set_overleaf_link(
                &id,
                &rel,
                &store::OverleafLink {
                    head: outcome.head.clone(),
                    baseline: outcome.baseline.clone(),
                    root,
                    ..link
                },
            )?;
            Ok(OverleafSynced {
                ok: true,
                pulled: local::overleaf::to_checkout(folder.as_deref(), &outcome.pulled),
                pushed: local::overleaf::to_checkout(folder.as_deref(), &outcome.pushed),
                conflicts: local::overleaf::to_checkout(folder.as_deref(), &outcome.conflicts),
                note: outcome.note,
            })
        })
        .await
    }
}

impl command::Command for OverleafRemoteStatus {
    const NAME: &'static str = "overleaf.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/status";
    type Path = ProjectIdPath;
    type Input = OverleafFileQ;
    type Output = OverleafRemote;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: OverleafFileQ,
    ) -> std::result::Result<OverleafRemote, ApiError> {
        blocking_api(move || {
            let (rel, ..) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())?;
            let (token, link) = linked(&id, &rel)?;
            let head = local::overleaf::remote_head(&link.project(), &token)
                .map_err(|e| bad_request(e.to_string()))?;
            Ok(OverleafRemote {
                remote_changed: head != link.head,
            })
        })
        .await
    }
}

fn linked(id: &str, path: &str) -> std::result::Result<(String, store::OverleafLink), ApiError> {
    let token = local::overleaf::token()
        .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
    let link = Store::open()?
        .overleaf_link(id, path)?
        .ok_or_else(|| bad_request("This paper is not linked to an Overleaf project yet."))?;
    Ok((token, link))
}

async fn overleaf_upload(Path(id): Path<String>, Query(q): Query<OverleafFileQ>) -> Response {
    let built = tokio::task::spawn_blocking(move || {
        let (_, _, full) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())
            .map_err(|e| anyhow!("{}", e.1))?;
        let payload = local::overleaf::collect(&full)?;
        local::overleaf::upload_form_html(&payload)
    })
    .await;
    match built {
        Ok(Ok(html)) => Html(html).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Html(format!(
                "<!doctype html><meta charset=\"utf-8\"><p>{}</p>",
                local::overleaf::escape(&e.to_string())
            )),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Html(format!("<!doctype html><meta charset=\"utf-8\"><p>{e}</p>")),
        )
            .into_response(),
    }
}

fn resolve_project_tex(
    id: &str,
    path: &str,
    session_id: Option<&str>,
) -> std::result::Result<(String, std::path::PathBuf, std::path::PathBuf), ApiError> {
    let (rel, rel_path) = validated_project_file_path(path)?;
    if touches_git_dir(&rel_path) {
        return Err(bad_request("cannot read files under .git"));
    }
    if !rel.to_ascii_lowercase().ends_with(".tex") {
        return Err(bad_request("not a .tex file"));
    }
    let store = Store::open()?;
    let project = local::resolve::resolve_project(&store, id)?;
    let (root, root_kind) = resolve_checkout_root(&store, &project, session_id)?;
    if session_id.is_some() && root_kind == "clone" {
        return Err(bad_request(
            "this session's worktree is no longer available — reload the file",
        ));
    }
    let full = match system::paths::canonicalize(root.join(&rel_path)) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found("file")),
        Err(e) => return Err(ApiError::from(anyhow!("could not read the file: {e}"))),
    };
    if !full.starts_with(&root) {
        return Err(bad_request("path escapes repository"));
    }
    if full.is_dir() {
        return Err(bad_request("path is a directory"));
    }
    Ok((rel, root, full))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CompileLatexReq {
    path: String,
    session_id: Option<String>,
}

struct CompileProjectLatex;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct LatexCompiled {
    ok: bool,
    pdf_path: Option<String>,
    engine: String,
    note: Option<String>,
    had_errors: bool,
    log: String,
}

impl command::Command for CompileProjectLatex {
    const NAME: &'static str = "latex.compile";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/latex";
    type Path = ProjectIdPath;
    type Input = CompileLatexReq;
    type Output = LatexCompiled;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: CompileLatexReq,
    ) -> std::result::Result<LatexCompiled, ApiError> {
        blocking_api(move || {
            let (_, root, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
            if let Some(hint) = local::latex::missing_toolchain(&full) {
                return Err(bad_request(hint));
            }
            let result = local::latex::compile(&full)?;
            let pdf_path = match result.pdf.as_deref() {
                Some(pdf) => {
                    Some(api_rel_path(pdf.strip_prefix(&root).map_err(|_| {
                        anyhow!("compiled PDF landed outside the checkout")
                    })?))
                }
                None => None,
            };
            Ok(LatexCompiled {
                ok: pdf_path.is_some(),
                pdf_path,
                engine: result.engine,
                note: result.note,
                had_errors: result.had_errors,
                log: result.log,
            })
        })
        .await
    }
}

enum RawProjectFileSource {
    Disk(std::fs::File),
    Git {
        repo: std::path::PathBuf,
        spec: String,
        size: u64,
    },
}

async fn project_raw_file(
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let source = tokio::task::spawn_blocking(move || {
        let (rel, rel_path) = validated_project_file_path(&q.path)?;
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &id)?;
        let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(name) = ref_name {
            let (root, _) = resolve_checkout_root(&store, &project, None)?;
            let sha = local::git::resolve_branch_commit(&root, name)?
                .ok_or_else(|| not_found("branch"))?;
            let size =
                local::git::file_size_at(&root, &sha, &rel)?.ok_or_else(|| not_found("file"))?;
            return Ok((
                rel.clone(),
                RawProjectFileSource::Git {
                    repo: root,
                    spec: format!("{sha}:{rel}"),
                    size,
                },
            ));
        }

        let (root, _) = resolve_checkout_root(&store, &project, q.session_id.as_deref())?;
        let full = system::paths::canonicalize(root.join(rel_path)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                not_found("file")
            } else {
                ApiError::from(anyhow!("read failed: {e}"))
            }
        })?;
        if !full.starts_with(&root) {
            return Err(bad_request("path escapes repository"));
        }
        if full.is_dir() {
            return Err(bad_request("path is a directory"));
        }
        let file =
            std::fs::File::open(&full).map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
        // The resolved path, not `rel`: an in-repo symlink named `logo.png` must
        // not make `.env`'s bytes an image.
        Ok((
            full.to_string_lossy().into_owned(),
            RawProjectFileSource::Disk(file),
        ))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))??;

    let (type_path, source) = source;
    let presentation = local::files::presentation_for_path(&type_path);
    match source {
        RawProjectFileSource::Disk(file) => crate::commands::file_serve::disk_response(
            &type_path,
            file,
            presentation,
            &method,
            &headers,
            "no-cache",
        )
        .await
        .map_err(ApiError::from),
        RawProjectFileSource::Git { repo, spec, size } => {
            crate::commands::file_serve::git_response(
                &type_path,
                repo,
                spec,
                size,
                presentation,
                &method,
                &headers,
            )
            .await
            .map_err(ApiError::from)
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct AbsoluteFileQuery {
    path: String,
}

fn validated_absolute_file_path(
    path: &str,
) -> std::result::Result<(String, std::path::PathBuf), ApiError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Err(bad_request("invalid path"));
    }
    let resolved = match trimmed.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => system::config::home_dir()
            .ok_or_else(|| bad_request("no home directory"))?
            .join(rest.trim_start_matches('/')),
        _ => std::path::PathBuf::from(trimmed),
    };
    if !resolved.is_absolute() {
        return Err(bad_request("path must be absolute"));
    }
    Ok((trimmed.to_string(), resolved))
}

struct GetAbsoluteFile;

impl command::Command for GetAbsoluteFile {
    const NAME: &'static str = "files.absolute";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/files/abs";
    type Path = ();
    type Input = AbsoluteFileQuery;
    type Output = ProjectFileResponse;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        q: AbsoluteFileQuery,
    ) -> std::result::Result<ProjectFileResponse, ApiError> {
        tokio::task::spawn_blocking(move || {
            use std::io::Read as _;
            let (display, abs) = validated_absolute_file_path(&q.path)?;
            let presentation = local::files::presentation_for_path(&display);
            let full = match system::paths::canonicalize(&abs) {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(display, "abs", presentation))
                }
                Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
            };
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            if !matches!(
                presentation,
                local::files::FilePresentation::Text | local::files::FilePresentation::Unknown
            ) {
                return Ok(ProjectFileResponse::non_text(display, "abs", presentation));
            }
            let file = match std::fs::File::open(&full) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(display, "abs", presentation))
                }
                Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
            };
            let mut buf = Vec::new();
            std::io::Read::take(file, FILE_READ_LIMIT + 1)
                .read_to_end(&mut buf)
                .map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
            let truncated = buf.len() as u64 > FILE_READ_LIMIT;
            buf.truncate(FILE_READ_LIMIT as usize);
            let (content, binary) = decode_project_file_text(buf, truncated);
            let presentation = if binary {
                local::files::FilePresentation::Download
            } else {
                local::files::FilePresentation::Text
            };
            Ok(ProjectFileResponse::text(
                display,
                "abs",
                content,
                truncated,
                binary,
                presentation,
                None,
            ))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
    }
}

async fn absolute_raw_file(
    Query(q): Query<AbsoluteFileQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let (type_path, file) = tokio::task::spawn_blocking(
        move || -> std::result::Result<(String, std::fs::File), ApiError> {
            let (_, abs) = validated_absolute_file_path(&q.path)?;
            let full = system::paths::canonicalize(&abs).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    not_found("file")
                } else {
                    ApiError::from(anyhow!("read failed: {e}"))
                }
            })?;
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            let file = std::fs::File::open(&full)
                .map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
            Ok((full.to_string_lossy().into_owned(), file))
        },
    )
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))??;
    let presentation = local::files::presentation_for_path(&type_path);
    crate::commands::file_serve::disk_response(
        &type_path,
        file,
        presentation,
        &method,
        &headers,
        "no-cache",
    )
    .await
    .map_err(ApiError::from)
}

struct ListArtifacts;
struct ManageArtifactFile;
struct RevealArtifactFile;
struct DeleteArtifact;

impl command::Command for ListArtifacts {
    const NAME: &'static str = "artifacts.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/files";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = local::files::ArtifactsListing;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<local::files::ArtifactsListing, ApiError> {
        blocking_api(move || {
            let _admission = cx.state.admit_project(&id)?;
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            local::files::list(&project).map_err(ApiError::from)
        })
        .await
    }
}

impl command::Command for ManageArtifactFile {
    const NAME: &'static str = "artifacts.manage";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/projects/{id}/files";
    type Path = ProjectIdPath;
    type Input = ManageFileReq;
    type Output = ManagedFile;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: ManageFileReq,
    ) -> std::result::Result<ManagedFile, ApiError> {
        blocking_api(move || {
            let _admission = cx.state.admit_project(&id)?;
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let root = local::files::ensure_dir(&project)?;
            let path =
                manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), false)?;
            Ok(ManagedFile { ok: true, path })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ArtifactPathQuery {
    path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ArtifactRevealReq {
    path: String,
}

impl command::Command for RevealArtifactFile {
    const NAME: &'static str = "artifacts.reveal";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/files/reveal";
    type Path = ProjectIdPath;
    type Input = ArtifactRevealReq;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: ArtifactRevealReq,
    ) -> std::result::Result<Done, ApiError> {
        blocking_api(move || {
            let _admission = cx.state.admit_project(&id)?;
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let full = local::files::file_path(&project, &req.path)
                .map_err(|e| ApiError::from(anyhow!("could not resolve artifact: {e}")))?;
            crate::editors::reveal_in_file_manager(&full)
                .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

impl command::Command for DeleteArtifact {
    const NAME: &'static str = "artifacts.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}/files";
    type Path = ProjectIdPath;
    type Input = ArtifactPathQuery;
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: ArtifactPathQuery,
    ) -> std::result::Result<Done, ApiError> {
        blocking_api(move || {
            let _admission = cx.state.admit_project(&id)?;
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            local::files::delete_entry(&project, &q.path)?;
            Ok(Done { ok: true })
        })
        .await
    }
}

async fn serve_artifact(
    Path(id): Path<String>,
    Query(q): Query<ArtifactPathQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let (type_path, file) = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &id)?;
        let path = local::files::file_path(&project, &q.path).map_err(|_| not_found("file"))?;
        let file = std::fs::File::open(&path).map_err(|_| not_found("file"))?;
        let metadata = file
            .metadata()
            .map_err(|e| ApiError::from(anyhow!("stat failed: {e}")))?;
        if !metadata.is_file() {
            return Err(not_found("file"));
        }
        Ok((path.to_string_lossy().into_owned(), file))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))??;
    let presentation = local::files::presentation_for_path(&type_path);
    crate::commands::file_serve::disk_response(
        &type_path,
        file,
        presentation,
        &method,
        &headers,
        "no-cache",
    )
    .await
    .map_err(ApiError::from)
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
            account::telemetry::retry_outbox();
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
    let path = request.uri().path();
    let path = path
        .strip_prefix("/_orx/workspaces/")
        .and_then(|rest| rest.find('/').map(|slash| &rest[slash..]))
        .unwrap_or(path);
    if matches!(
        path,
        "/api/events"
            | "/api/run-events"
            | "/api/v2/hello"
            | "/api/internal/permissions"
            | "/api/headless/stop-if-idle"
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
            RemoteSessionStatus::Applying | RemoteSessionStatus::Restarting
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

fn spawn_agent_updates(state: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            update_agents(&state, |harness| {
                harness_setup::keep_current(harness, &state.agent)
            })
            .await;
            tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
        }
    });
}

async fn update_agents<F>(state: &AppState, keep_current: impl Fn(&'static str) -> F)
where
    F: std::future::Future<Output = system::error::Result<bool>>,
{
    let fresh = state
        .harnesses
        .lock()
        .await
        .as_ref()
        .is_some_and(|(at, _)| at.elapsed() < HARNESS_CACHE_TTL);
    let query = HarnessQuery {
        refresh: (!fresh).then_some(1),
        ..Default::default()
    };
    let payload = harnesses_payload(state, &query).await;
    let entries = payload["harnesses"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();

    for harness in local::harness::managed::harnesses() {
        let auth_states: Vec<&Value> = entries
            .iter()
            .filter(|entry| {
                entry["id"].as_str().is_some_and(|id| {
                    let agent = local::harness::managed::key(id);
                    agent == harness || local::harness::managed::runtime(&agent) == Some(harness)
                })
            })
            .map(|entry| &entry["authState"])
            .collect();
        let signed_out = harness != "opencode"
            && !auth_states.is_empty()
            && auth_states.iter().all(|state| *state == "needsLogin");
        if signed_out {
            continue;
        }

        match keep_current(harness).await {
            Ok(false) => {}
            Ok(true) => {
                if let Some(info) = local::harness::detect_harness(harness).await {
                    publish_harness(state, &info).await;
                }
            }
            Err(error) => eprintln!("orx up: could not update {harness}: {error:#}"),
        }
    }
}

fn spawn_agent_preflight(state: AppState) {
    tokio::spawn(async move {
        let payload = harnesses_payload(&state, &HarnessQuery::default()).await;
        let line: Vec<String> = payload["harnesses"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| {
                let name = h["name"].as_str().unwrap_or("agent");
                if h["agentReady"].as_bool() == Some(true) {
                    match h["account"].as_str() {
                        Some(acct) => format!("{name} ✓ ({acct})"),
                        None => format!("{name} ✓"),
                    }
                } else if h["installBroken"].as_bool() == Some(true) {
                    format!("{name} — installed but failed to run")
                } else if h["catalogPending"].as_bool() == Some(true) {
                    format!("{name} — checking…")
                } else if h["installed"].as_bool() == Some(true) {
                    format!(
                        "{name} — {}",
                        h["agentNote"].as_str().unwrap_or("not ready")
                    )
                } else {
                    format!("{name} — not installed")
                }
            })
            .collect();
        eprintln!("orx up: agents: {}", line.join(" · "));
        let mut settled = payload;
        for _ in 0..45 {
            if !payload_is_provisional(&settled) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            settled = harnesses_payload(&state, &HarnessQuery::default()).await;
        }
        let any_ready = settled["harnesses"]
            .as_array()
            .is_some_and(|all| all.iter().any(|h| h["agentReady"].as_bool() == Some(true)));
        if !payload_is_provisional(&settled) && !any_ready {
            eprintln!(
                "orx up: warning: no coding agent ready — install Claude Code, Codex, OpenCode, Cursor or Antigravity, then connect a local model or sign in."
            );
        }
    });
}

fn spawn_claude_auth_monitor(
    chat: Arc<ChatHost>,
    claude: Arc<local::claude::ClaudeHost>,
    fill_in_flight: Arc<std::sync::atomic::AtomicBool>,
) {
    tokio::spawn(async move {
        let mut delay = Duration::from_secs(5);
        let mut observed_generation = claude.auth_snapshot().generation;
        loop {
            tokio::time::sleep(delay).await;
            let before = claude.auth_snapshot();
            if before.generation != observed_generation {
                observed_generation = before.generation;
                if claude.claim_auth_announcement(before.generation) {
                    chat.emit(UiEvent::HarnessAuth {
                        harness: "claude-code".to_string(),
                        auth_state: before.state,
                    });
                }
            }
            if fill_in_flight.load(std::sync::atomic::Ordering::Acquire)
                || before.runtime_rejected
                || matches!(
                    before.state,
                    local::harness::HarnessAuthState::Ready
                        | local::harness::HarnessAuthState::Unsupported
                ) && !before.auth_check_failed
            {
                delay = Duration::from_secs(5);
                continue;
            }
            let probe = local::harness::claude::current_auth_state().await;
            let changed = claude.observe_auth_probe(&probe);
            let after = claude.auth_snapshot();
            if after.generation != observed_generation {
                observed_generation = after.generation;
                if claude.claim_auth_announcement(after.generation) {
                    chat.emit(UiEvent::HarnessAuth {
                        harness: "claude-code".to_string(),
                        auth_state: after.state,
                    });
                }
            } else if changed {
                chat.emit(UiEvent::HarnessCatalog {});
            }
            delay = if after.auth_check_failed {
                (delay * 2).min(Duration::from_secs(60))
            } else {
                Duration::from_secs(5)
            };
        }
    });
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct EnvQuery {
    project_id: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct EnvVarView {
    key: String,
    masked_value: String,
    value: Option<String>,
    description: Option<String>,
    in_process_env: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct EnvSettings {
    vars: Vec<EnvVarView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_vars: Option<Vec<EnvVarView>>,
}

fn env_settings_json(project_id: Option<&str>) -> Result<EnvSettings> {
    let store = Store::open()?;
    let descriptions = store.env_descriptions()?;
    let row = |key: &str, value: &str, description: Option<&String>| {
        let plain = crate::local::trackio::plain_value(key, value);
        EnvVarView {
            key: key.to_owned(),
            masked_value: mask_token(plain.as_deref().unwrap_or(value)),
            value: plain,
            description: description.cloned(),
            in_process_env: std::env::var_os(key).is_some(),
        }
    };
    let vars = crate::config::list_synced_env()
        .iter()
        .map(|(key, value)| row(key, value, descriptions.get(key)))
        .collect();
    let project_vars = match project_id {
        Some(project_id) => Some(
            store
                .project_env(project_id)?
                .iter()
                .map(|var| row(&var.key, &var.value, var.description.as_ref()))
                .collect(),
        ),
        None => None,
    };
    Ok(EnvSettings { vars, project_vars })
}

struct GetEnvSettings;

impl command::Command for GetEnvSettings {
    const NAME: &'static str = "settings.env.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/env";
    type Path = ();
    type Input = EnvQuery;
    type Output = EnvSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        scope: EnvQuery,
    ) -> std::result::Result<EnvSettings, ApiError> {
        tokio::task::spawn_blocking(move || Ok(env_settings_json(scope.project_id.as_deref())?))
            .await
            .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SetEnvVarReq {
    key: String,
    value: Option<String>,
    description: Option<String>,
    project_id: Option<String>,
}

fn valid_env_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with(|c: char| c.is_ascii_digit())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(super) fn env_key_error(key: &str) -> Option<String> {
    if !valid_env_key(key) {
        return Some(format!(
            "{key} is not a variable name: use letters, digits or _, not starting with a digit."
        ));
    }
    system::shell_env::IMPORTED.contains(&key).then(|| {
        format!("{key} is reserved by OpenResearch. To change it, set {key} in your shell and restart OpenResearch.")
    })
}

struct SetEnvVar;

impl command::Command for SetEnvVar {
    const NAME: &'static str = "settings.env.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/env";
    type Path = ();
    type Input = SetEnvVarReq;
    type Output = EnvSettings;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: SetEnvVarReq,
    ) -> std::result::Result<EnvSettings, ApiError> {
        let state = cx.state;
        let key = req.key.trim().to_string();
        if let Some(error) = env_key_error(&key) {
            return Err(bad_request(error));
        }
        let value = req.value.map(|value| value.trim().to_string());
        if value.as_deref() == Some("") {
            return Err(bad_request("value is required"));
        }
        if value.is_none() && req.description.is_none() {
            return Err(bad_request("give a value, a description, or both"));
        }

        let rechecks = req.project_id.is_none() && value.is_some();
        let response =
            tokio::task::spawn_blocking(move || -> std::result::Result<EnvSettings, ApiError> {
                let store = Store::open()?;
                let project = req.project_id.as_deref();
                if let Some(project) = project {
                    local::resolve::resolve_project(&store, project)?;
                }
                let saved = match project {
                    Some(project) => store.project_env(project)?.iter().any(|var| var.key == key),
                    None => crate::config::synced_env_var(&key).is_some(),
                };
                if value.is_none() && !saved {
                    return Err(bad_request(format!("{key} has no value to describe yet")));
                }
                if let Some(value) = &value {
                    match project {
                        Some(project) => store.set_project_env(project, &key, value)?,
                        None => crate::config::write_synced_env_var(&key, value)?,
                    }
                }
                if let Some(description) = &req.description {
                    store.describe_env(project, &key, description, false)?;
                }
                Ok(env_settings_json(project)?)
            })
            .await
            .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))??;
        if rechecks {
            recheck_opencode(&state).await;
        }
        Ok(response)
    }
}

struct DeleteEnvVar;

#[derive(Deserialize, schemars::JsonSchema)]
struct EnvVarKey {
    key: String,
}

impl command::Command for DeleteEnvVar {
    const NAME: &'static str = "settings.env.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/settings/env/{key}";
    type Path = EnvVarKey;
    type Input = EnvQuery;
    type Output = EnvSettings;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        EnvVarKey { key }: EnvVarKey,
        scope: EnvQuery,
    ) -> std::result::Result<EnvSettings, ApiError> {
        let state = cx.state;
        if !valid_env_key(&key) {
            return Err(bad_request("invalid key"));
        }

        let rechecks = scope.project_id.is_none();
        let response =
            tokio::task::spawn_blocking(move || -> std::result::Result<EnvSettings, ApiError> {
                let store = Store::open()?;
                let project = scope.project_id.as_deref();
                match project {
                    Some(project) => store.delete_project_env(project, &key)?,
                    None => {
                        crate::config::remove_synced_env_var(&key)?;
                        store.describe_env(None, &key, "", false)?;
                    }
                }
                Ok(env_settings_json(project)?)
            })
            .await
            .map_err(|e| ApiError::from(anyhow!("env task failed: {e}")))??;
        if rechecks {
            recheck_opencode(&state).await;
        }
        Ok(response)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct DataDirSettings {
    current: String,
    default_path: String,
    is_default: bool,
    source: system::data_dir::DataDirSource,
}

fn data_dir_json() -> DataDirSettings {
    use system::data_dir::DataDirSource;
    let current = system::data_dir::data_dir();
    let default = system::data_dir::default_data_dir();
    let source = system::data_dir::data_dir_source();
    DataDirSettings {
        current: current.to_string_lossy().into_owned(),
        default_path: default.to_string_lossy().into_owned(),
        is_default: matches!(source, DataDirSource::Xdg | DataDirSource::Default),
        source,
    }
}

struct GetDataDir;

impl command::Command for GetDataDir {
    const NAME: &'static str = "settings.dataDir.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/data-dir";
    type Path = ();
    type Input = ();
    type Output = DataDirSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<DataDirSettings, ApiError> {
        tokio::task::spawn_blocking(data_dir_json)
            .await
            .map_err(|e| ApiError::from(anyhow!("data-dir task failed: {e}")))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct DataDirReq {
    path: String,
}

fn ensure_not_env_forced() -> std::result::Result<(), ApiError> {
    if system::data_dir::data_dir_source() == system::data_dir::DataDirSource::Env {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "The data directory is pinned by the ORX_DATA_DIR environment \
             variable, which overrides this setting. Unset it to choose a path here."
                .into(),
        ));
    }
    Ok(())
}

struct ValidateDataDir;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum DataDirValidation {
    Ready {
        ok: bool,
        tree_bytes: u64,
        free_bytes: Option<u64>,
        same_filesystem: bool,
    },
    Refused {
        ok: bool,
        error: String,
    },
}

impl command::Command for ValidateDataDir {
    const NAME: &'static str = "settings.dataDir.validate";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/data-dir/validate";
    type Path = ();
    type Input = DataDirReq;
    type Output = DataDirValidation;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: DataDirReq,
    ) -> std::result::Result<DataDirValidation, ApiError> {
        use crate::local::datadir::TargetIntent;
        let path = req.path.trim().to_string();
        if path.is_empty() {
            return Err(bad_request("path is required"));
        }
        tokio::task::spawn_blocking(move || {
            match crate::local::datadir::validate_target(
                std::path::Path::new(&path),
                TargetIntent::Move,
            ) {
                Ok(report) => DataDirValidation::Ready {
                    ok: true,
                    tree_bytes: report.tree_bytes,
                    free_bytes: report.free_bytes,
                    same_filesystem: report.same_filesystem,
                },
                Err(e) => DataDirValidation::Refused {
                    ok: false,
                    error: e.to_string(),
                },
            }
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("validate task failed: {e}")))
    }
}

struct SetDataDir;

impl command::Command for SetDataDir {
    const NAME: &'static str = "settings.dataDir.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/data-dir";
    type Path = ();
    type Input = DataDirReq;
    type Output = DataDirSettings;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: DataDirReq,
    ) -> std::result::Result<DataDirSettings, ApiError> {
        let state = cx.state;
        use crate::local::datadir::TargetIntent;
        reject_if_moving(&state)?;
        ensure_not_env_forced()?;
        let path = req.path.trim().to_string();
        if path.is_empty() {
            return Err(bad_request("path is required"));
        }
        let validate_path = path.clone();
        tokio::task::spawn_blocking(move || {
            crate::local::datadir::validate_target(
                std::path::Path::new(&validate_path),
                TargetIntent::Set,
            )
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("validate task failed: {e}")))?
        .map_err(bad_request)?;

        let lock_path = std::path::PathBuf::from(&path);
        let next_lock = tokio::task::spawn_blocking(move || DashboardLock::acquire(&lock_path))
            .await
            .map_err(|e| ApiError::from(anyhow!("dashboard lock task failed: {e}")))?
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;

        state.chat.shutdown_harnesses().await;
        tokio::task::spawn_blocking(move || crate::config::set_settings_data_dir(Some(path)))
            .await
            .map_err(|e| ApiError::from(anyhow!("settings task failed: {e}")))??;
        state.dashboard_locks.lock().unwrap().push(next_lock);
        state.chat.shutdown_harnesses().await;
        state.reopen.store(true, Ordering::SeqCst);
        state.restart.notify_one();
        Ok(data_dir_json())
    }
}

async fn move_data_dir(State(state): State<AppState>, Json(req): Json<DataDirReq>) -> Response {
    use crate::local::datadir::TargetIntent;
    use std::sync::atomic::Ordering;

    if let Err(e) = ensure_not_env_forced() {
        return e.into_response();
    }
    let path = req.path.trim().to_string();
    if path.is_empty() {
        return bad_request("path is required").into_response();
    }

    if state
        .data_dir_move_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return ApiError(
            StatusCode::CONFLICT,
            "A data-directory move is already in progress.".into(),
        )
        .into_response();
    }

    let release = |state: &AppState| {
        state
            .data_dir_move_in_progress
            .store(false, Ordering::SeqCst);
    };

    let data_dir_guard = state.data_dir_gate.clone().lock_owned().await;
    let source_data_dir = system::data_dir::data_dir();
    let move_token = uuid::Uuid::new_v4().to_string();
    if let Err(error) = remote::ssh::service::shutdown_idle().await {
        release(&state);
        return ApiError(StatusCode::CONFLICT, error.to_string()).into_response();
    }
    let (move_store, move_lock) = match Store::open().and_then(|store| {
        let lock = system::data_dir::acquire_data_dir_move_lock()?;
        Ok((store, lock))
    }) {
        Ok(claim) => claim,
        Err(_) => {
            release(&state);
            return ApiError(
                StatusCode::CONFLICT,
                "Another dashboard is moving or cleaning up the data directory; retry shortly."
                    .into(),
            )
            .into_response();
        }
    };
    let move_claimed = move_store
        .claim_data_dir_move(&move_token, &state.chat.held_turn_leases())
        .unwrap_or(false);
    if !move_claimed {
        release(&state);
        return ApiError(
            StatusCode::CONFLICT,
            "Can't move while another dashboard has an active chat turn or storage move.".into(),
        )
        .into_response();
    }

    let release_move_claim = |token: &str| {
        if let Ok(store) = Store::open() {
            let _ = store.release_data_dir_move(token);
        }
    };

    let busy = state.chat.busy_sessions().await;
    let active_runs = tokio::task::spawn_blocking(active_run_count)
        .await
        .unwrap_or(0);
    let active_operations = state.project_lifecycle.operation_count();
    if !busy.is_empty() || active_runs > 0 || active_operations > 0 {
        release_move_claim(&move_token);
        release(&state);
        return ApiError(
            StatusCode::CONFLICT,
            format!(
                "Can't move while work is in progress ({} active chat turn(s), \
                 {active_runs} active run(s), {active_operations} project operation(s)). \
                 Finish or stop them, then retry.",
                busy.len()
            ),
        )
        .into_response();
    }

    let entries = match crate::keep::entries() {
        Ok(entries) => entries,
        Err(error) => {
            release_move_claim(&move_token);
            release(&state);
            return ApiError::from(error).into_response();
        }
    };
    let terminals = entries
        .into_iter()
        .filter(|entry| {
            use crate::keep::{Liveness, Owner, Record};
            entry.liveness != Liveness::Dead
                && matches!(
                    entry.owner,
                    Record::Known(Owner::Terminal { .. }) | Record::Unreadable
                )
        })
        .count();
    if terminals > 0 {
        release_move_claim(&move_token);
        release(&state);
        return ApiError(
            StatusCode::CONFLICT,
            format!(
                "Can't move while project terminals are open ({terminals} open). \
                 Close them, then retry."
            ),
        )
        .into_response();
    }

    let vpath = path.clone();
    let validated = tokio::task::spawn_blocking(move || {
        crate::local::datadir::validate_target(std::path::Path::new(&vpath), TargetIntent::Move)
    })
    .await;
    match validated {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            release_move_claim(&move_token);
            release(&state);
            return bad_request(e).into_response();
        }
        Err(e) => {
            release_move_claim(&move_token);
            release(&state);
            return ApiError::from(anyhow!("validate task failed: {e}")).into_response();
        }
    }

    let lock_target = std::path::PathBuf::from(&path);
    let next_lock = match tokio::task::spawn_blocking(move || DashboardLock::acquire(&lock_target))
        .await
    {
        Ok(Ok(lock)) => lock,
        Ok(Err(error)) => {
            release_move_claim(&move_token);
            release(&state);
            return ApiError(StatusCode::CONFLICT, error.to_string()).into_response();
        }
        Err(error) => {
            release_move_claim(&move_token);
            release(&state);
            return ApiError::from(anyhow!("dashboard lock task failed: {error}")).into_response();
        }
    };

    let chat = state.chat.clone();
    chat.shutdown_harnesses().await;
    local::chat::stop_kept(
        |owner| !matches!(owner, Some(crate::keep::Owner::Terminal { .. })),
        "the data directory moved",
    )
    .await;

    let flag = state.data_dir_move_in_progress.clone();
    let dashboard_locks = state.dashboard_locks.clone();
    let (restart, reopen) = (state.restart.clone(), state.reopen.clone());
    let target = std::path::PathBuf::from(path);
    tokio::spawn(async move {
        let _data_dir_guard = data_dir_guard;
        let _move_lock = move_lock;
        use crate::local::datadir::MoveProgress;
        let chat_for_progress = chat.clone();
        let last = std::sync::Mutex::new(0i64);
        let on_progress = move |p: MoveProgress| {
            let now = system::now_ms();
            let mut guard = last.lock().unwrap();
            let is_edge = p.copied_bytes == 0 || p.copied_bytes >= p.total_bytes;
            if is_edge || now - *guard >= 120 {
                *guard = now;
                chat_for_progress.emit(UiEvent::DataDirMoveProgress(p));
            }
        };
        let target_for_move = target.clone();
        let result = tokio::task::spawn_blocking(move || {
            crate::local::datadir::move_data_dir(target_for_move, on_progress)
        })
        .await;

        match result {
            Ok(Ok(outcome)) => {
                dashboard_locks.lock().unwrap().push(next_lock);
                chat.shutdown_harnesses().await;
                chat.emit(UiEvent::DataDirMoveDone(outcome));
                reopen.store(true, Ordering::SeqCst);
            }
            Ok(Err(e)) => chat.emit(UiEvent::DataDirMoveError {
                error: e.to_string(),
            }),
            Err(e) => chat.emit(UiEvent::DataDirMoveError {
                error: format!("move task panicked: {e}"),
            }),
        }
        if source_data_dir.exists() {
            if let Ok(store) = Store::open_at(source_data_dir) {
                let _ = store.release_data_dir_move(&move_token);
            }
        }
        if let Ok(store) = Store::open() {
            let _ = store.release_data_dir_move(&move_token);
        }
        flag.store(false, Ordering::SeqCst);
        if reopen.load(Ordering::SeqCst) {
            restart.notify_one();
        }
    });

    (StatusCode::ACCEPTED, Json(json!({ "started": true }))).into_response()
}

fn active_run_count() -> usize {
    Store::open()
        .and_then(|s| s.count_active_runs())
        .unwrap_or(0)
}

impl AppState {
    fn admit_project(
        &self,
        project_id: &str,
    ) -> std::result::Result<ProjectAdmissionLease, ApiError> {
        let admission = self.project_lifecycle.admit(project_id)?;
        reject_if_moving(self)?;
        Ok(admission)
    }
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

async fn run_engine_settings() -> ApiResult {
    Ok(Json(json!({"enabled": true, "forcedBy": null})))
}

async fn set_run_engine() -> ApiResult {
    Err(bad_request(
        "Every build now uses the new experiment engine; update this app to remove the switch.",
    ))
}

fn git_out(args: &[&str]) -> Option<String> {
    let out = local::git::git_command().args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct GitSettings {
    git_version: Option<String>,
    user_name: Option<String>,
    user_email: Option<String>,
    gh_installed: bool,
    github_authenticated: bool,
}

fn git_settings_json(github_status: local::github::Status) -> GitSettings {
    GitSettings {
        git_version: git_out(&["--version"]),
        user_name: git_out(&["config", "--global", "user.name"]),
        user_email: git_out(&["config", "--global", "user.email"]),
        gh_installed: github_status.installed,
        github_authenticated: github_status.authenticated,
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ProjectDefaultsSettings {
    github_for_new_projects: bool,
    github_default_prompt_seen: bool,
    gh_installed: bool,
    github_authenticated: bool,
}

fn project_defaults_json(github_status: local::github::Status) -> ProjectDefaultsSettings {
    ProjectDefaultsSettings {
        github_for_new_projects: crate::config::github_for_new_projects(),
        github_default_prompt_seen: crate::config::github_default_prompt_seen(),
        gh_installed: github_status.installed,
        github_authenticated: github_status.authenticated,
    }
}

struct GetProjectDefaults;

impl command::Command for GetProjectDefaults {
    const NAME: &'static str = "settings.projects.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/projects";
    type Path = ();
    type Input = ();
    type Output = ProjectDefaultsSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<ProjectDefaultsSettings, ApiError> {
        Ok(project_defaults_json(local::github::status().await))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SetProjectDefaultsReq {
    github_for_new_projects: bool,
    #[serde(default)]
    github_default_prompt_seen: Option<bool>,
}

struct SetProjectDefaults;

impl command::Command for SetProjectDefaults {
    const NAME: &'static str = "settings.projects.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/projects";
    type Path = ();
    type Input = SetProjectDefaultsReq;
    type Output = ProjectDefaultsSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetProjectDefaultsReq,
    ) -> std::result::Result<ProjectDefaultsSettings, ApiError> {
        let github_status = local::github::status().await;
        if req.github_for_new_projects && !github_status.authenticated {
            return Err(bad_request(
                "Connect GitHub before enabling it by default for new projects.",
            ));
        }
        crate::config::set_github_for_new_projects(req.github_for_new_projects)?;
        if let Some(seen) = req.github_default_prompt_seen {
            crate::config::set_github_default_prompt_seen(seen)?;
        }
        Ok(project_defaults_json(github_status))
    }
}

struct GetGitSettings;

impl command::Command for GetGitSettings {
    const NAME: &'static str = "settings.git.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/git";
    type Path = ();
    type Input = ();
    type Output = GitSettings;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<GitSettings, ApiError> {
        let github_status = local::github::status().await;
        tokio::task::spawn_blocking(move || git_settings_json(github_status))
            .await
            .map_err(|e| ApiError::from(anyhow!("git task failed: {e}")))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SetGitSettingsReq {
    user_name: Option<String>,
    user_email: Option<String>,
}

struct SetGitSettings;

impl command::Command for SetGitSettings {
    const NAME: &'static str = "settings.git.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/git";
    type Path = ();
    type Input = SetGitSettingsReq;
    type Output = GitSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetGitSettingsReq,
    ) -> std::result::Result<GitSettings, ApiError> {
        let name = req.user_name.map(|s| s.trim().to_string());
        let email = req.user_email.map(|s| s.trim().to_string());
        if name.as_deref().is_none_or(str::is_empty) && email.as_deref().is_none_or(str::is_empty) {
            return Err(bad_request(
                "nothing to update: pass userName and/or userEmail",
            ));
        }
        let github_status = local::github::status().await;
        tokio::task::spawn_blocking(move || {
            for (key, value) in [("user.name", name), ("user.email", email)] {
                if let Some(v) = value.filter(|v| !v.is_empty()) {
                    let ok = local::git::git_command()
                        .args(["config", "--global", key, &v])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if !ok {
                        return Err(bad_request(format!("git config --global {key} failed")));
                    }
                }
            }
            Ok(git_settings_json(github_status))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("git task failed: {e}")))?
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct Acknowledged {
    pub(super) ok: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct TelemetrySettings {
    enabled: bool,
    preference_enabled: bool,
    locked: bool,
    reason: Option<&'static str>,
}

fn telemetry_settings_json() -> TelemetrySettings {
    let preference_enabled = account::telemetry::preference_enabled();
    match account::telemetry::effective_disabled_reason() {
        None => TelemetrySettings {
            enabled: true,
            preference_enabled,
            locked: false,
            reason: None,
        },
        Some(r) => TelemetrySettings {
            enabled: false,
            preference_enabled,
            locked: !matches!(r, account::telemetry::DisabledReason::Persisted),
            reason: Some(r.as_str()),
        },
    }
}

struct GetTelemetrySettings;

impl command::Command for GetTelemetrySettings {
    const NAME: &'static str = "settings.telemetry.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/telemetry";
    type Path = ();
    type Input = ();
    type Output = TelemetrySettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<TelemetrySettings, ApiError> {
        tokio::task::spawn_blocking(telemetry_settings_json)
            .await
            .map_err(|e| ApiError::from(anyhow!("telemetry task failed: {e}")))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct UiEventReq {
    name: String,
    #[serde(default)]
    choice: Option<String>,
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    experiment: Option<String>,
    #[serde(default)]
    slot: Option<u8>,
    #[serde(default)]
    surface: Option<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    harness: Option<String>,
    #[serde(default)]
    section: Option<String>,
    #[serde(default)]
    new: Option<bool>,
    #[serde(default)]
    free: Option<bool>,
    #[serde(default)]
    pane: Option<String>,
    #[serde(default)]
    announcement: Option<String>,
}

struct RecordUiEvent;

impl command::Command for RecordUiEvent {
    const NAME: &'static str = "telemetry.event";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/telemetry/event";
    type Path = ();
    type Input = UiEventReq;
    type Output = Acknowledged;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: UiEventReq,
    ) -> std::result::Result<Acknowledged, ApiError> {
        match req.name.as_str() {
            "demo_welcome_choice" => {
                if let Some(choice) = req.choice.as_deref() {
                    account::telemetry::capture_demo_welcome_choice(choice);
                }
            }
            "onboarding_step_viewed" => {
                if let Some(step) = req.step.as_deref() {
                    account::telemetry::capture_onboarding_step_viewed(step);
                }
            }
            "demo_experiment_started" => {
                if let (Some(kind), Some(experiment)) =
                    (req.kind.as_deref(), req.experiment.as_deref())
                {
                    account::telemetry::capture_demo_experiment_started(kind, experiment);
                }
            }
            "project_starter_clicked" => {
                if let Some(slot) = req.slot {
                    account::telemetry::capture_project_starter_clicked(slot);
                }
            }
            "first_action" => {
                if let (Some(surface), Some(action)) =
                    (req.surface.as_deref(), req.action.as_deref())
                {
                    account::telemetry::capture_first_action(surface, action);
                }
            }
            "model_callout" => {
                if let (Some(kind), Some(action), Some(model), Some(harness)) =
                    (&req.kind, &req.action, &req.model, &req.harness)
                {
                    account::telemetry::capture_model_callout(kind, action, model, harness);
                }
            }
            "model_picked" => {
                if let (Some(section), Some(model), Some(harness), Some(new), Some(free)) =
                    (&req.section, &req.model, &req.harness, req.new, req.free)
                {
                    account::telemetry::capture_model_picked(section, model, harness, new, free);
                }
            }
            "announcement" => {
                if let (Some(id), Some(action)) = (&req.announcement, &req.action) {
                    account::telemetry::capture_announcement(id, action);
                }
            }
            "pane_opened" => {
                if let Some(pane) = req.pane.as_deref() {
                    account::telemetry::capture_pane_opened(pane);
                }
            }
            _ => return Ok(Acknowledged { ok: false }),
        }
        Ok(Acknowledged { ok: true })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SetTelemetryReq {
    enabled: bool,
}

struct SetTelemetrySettings;

impl command::Command for SetTelemetrySettings {
    const NAME: &'static str = "settings.telemetry.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/telemetry";
    type Path = ();
    type Input = SetTelemetryReq;
    type Output = TelemetrySettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetTelemetryReq,
    ) -> std::result::Result<TelemetrySettings, ApiError> {
        let enabled = req.enabled;
        account::telemetry::record_consent(enabled).await;
        tokio::task::spawn_blocking(move || {
            account::telemetry::set_persisted_disabled(!enabled)
                .map_err(|e| ApiError::from(anyhow!("could not save telemetry setting: {e}")))?;
            Ok(telemetry_settings_json())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("telemetry task failed: {e}")))?
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct BugReportSettings {
    linear: bool,
}

struct GetBugReportSettings;

impl command::Command for GetBugReportSettings {
    const NAME: &'static str = "settings.bugReports.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/bug-reports";
    type Path = ();
    type Input = ();
    type Output = BugReportSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<BugReportSettings, ApiError> {
        tokio::task::spawn_blocking(|| {
            let linear = crate::config::linear_bug_reports().map_err(ApiError::from)?;
            Ok(BugReportSettings { linear })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("bug report settings task failed: {e}")))?
    }
}

struct SetBugReportSettings;

impl command::Command for SetBugReportSettings {
    const NAME: &'static str = "settings.bugReports.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/bug-reports";
    type Path = ();
    type Input = BugReportSettings;
    type Output = BugReportSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: BugReportSettings,
    ) -> std::result::Result<BugReportSettings, ApiError> {
        tokio::task::spawn_blocking(move || {
            crate::config::set_linear_bug_reports(req.linear).map_err(ApiError::from)?;
            Ok(req)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("bug report settings task failed: {e}")))?
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct DashboardLocale {
    locale: String,
}

struct SetDashboardLocale;

impl command::Command for SetDashboardLocale {
    const NAME: &'static str = "telemetry.locale";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/telemetry/locale";
    type Path = ();
    type Input = DashboardLocale;
    type Output = DashboardLocale;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        DashboardLocale { locale }: DashboardLocale,
    ) -> std::result::Result<DashboardLocale, ApiError> {
        // Attached to every later batch, so a value the server rejects would drop them all.
        let valid = (2..=16).contains(&locale.len())
            && locale
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid {
            return Err(bad_request(format!("invalid locale: {locale:?}")));
        }
        tokio::task::spawn_blocking(move || {
            system::settings::set_dashboard_locale(&locale)
                .map_err(|e| ApiError::from(anyhow!("could not save the dashboard locale: {e}")))?;
            account::telemetry::capture("dashboard_locale", json!({}));
            Ok(DashboardLocale { locale })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("locale task failed: {e}")))?
    }
}

struct GetUpdateStatus;

impl command::Command for GetUpdateStatus {
    const NAME: &'static str = "update.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/update";
    type Path = ();
    type Input = ();
    type Output = updates::UpdateStatus;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        tokio::task::spawn_blocking(updates::status)
            .await
            .map_err(|e| ApiError::from(anyhow!("update status task failed: {e}")))
    }
}

struct GetBuildNotes;

impl command::Command for GetBuildNotes {
    const NAME: &'static str = "update.notes";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/update/notes";
    type Path = ();
    type Input = ();
    type Output = Option<account::updates::BuildNotes>;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Option<account::updates::BuildNotes>, ApiError> {
        Ok(account::updates::fetch_build_notes().await?)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SetAutoUpdateReq {
    enabled: bool,
}

struct SetAutoUpdate;

impl command::Command for SetAutoUpdate {
    const NAME: &'static str = "update.auto";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/auto";
    type Path = ();
    type Input = SetAutoUpdateReq;
    type Output = updates::UpdateStatus;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetAutoUpdateReq,
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        let enabled = req.enabled;
        tokio::task::spawn_blocking(move || {
            crate::config::set_auto_update_enabled(enabled).map_err(|e| {
                ApiError::from(anyhow!("could not save the auto-update setting: {e}"))
            })?;
            Ok(updates::status())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("auto-update task failed: {e}")))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SetUpdateChannelReq {
    channel: system::settings::ReleaseChannel,
}

struct SetUpdateChannel;

impl command::Command for SetUpdateChannel {
    const NAME: &'static str = "update.channel";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/channel";
    type Path = ();
    type Input = SetUpdateChannelReq;
    type Output = updates::UpdateStatus;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetUpdateChannelReq,
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        if !updates::current_channel()
            .is_ok_and(super::super::updates::InstallChannel::has_release_channels)
        {
            return Err(bad_request(
                "Update channels are available for desktop apps.",
            ));
        }
        tokio::task::spawn_blocking(move || {
            let path = updates::updater_lock_path();
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| ApiError::from(anyhow!(e)))?;
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path)
                .map_err(|e| ApiError::from(anyhow!(e)))?;
            let mut lock = fd_lock::RwLock::new(file);
            let _guard = lock.try_write().map_err(|_| {
                ApiError(
                    StatusCode::CONFLICT,
                    "An update is in progress. Try again when it finishes.".into(),
                )
            })?;
            if req.channel != account::updates::update_channel() {
                if updates::channel_change_blocked_by_installed() {
                    return Err(ApiError(
                    StatusCode::CONFLICT,
                    "An update is already installed. Restart OpenResearch before changing channels."
                        .into(),
                ));
                }
                updates::clear_deferred_update();
            }
            system::settings::set_update_channel(req.channel)
                .map_err(|e| ApiError::from(anyhow!("could not save update channel: {e}")))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("update channel task failed: {e}")))??;
        updates::periodic_update_pass().await;
        Ok(updates::status())
    }
}

struct ApplyUpdate;

impl command::Command for ApplyUpdate {
    const NAME: &'static str = "update.apply";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/apply";
    type Path = ();
    type Input = ();
    type Output = updates::UpdateStatus;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        updates::apply_now(true).await?;
        Ok(updates::status())
    }
}

async fn app_window_state() -> ApiResult {
    Ok(Json(json!({ "busy": api_v2::busy().await? })))
}

async fn stop_headless_if_idle(api: Arc<api_v2::Api>) -> ApiResult {
    let stopping = stop_admitting_if_idle(&api).await?;
    if stopping {
        eprintln!("orx up: stopping for `orx delete`");
        SHUTDOWN_REQUESTED.notify_one();
    }
    Ok(Json(json!({ "stopping": stopping })))
}

async fn quit_app_window() -> StatusCode {
    tokio::spawn(async {
        api_v2::force_stop_runs().await;
        SHUTDOWN_REQUESTED.notify_one();
    });
    StatusCode::NO_CONTENT
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct RestartReq {
    stop_agents: bool,
}

struct RestartAfterUpdate;

#[derive(Serialize, schemars::JsonSchema)]
struct Restarting {
    restarting: bool,
    version: String,
}

impl command::Command for RestartAfterUpdate {
    const NAME: &'static str = "update.restart";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/restart";
    type Path = ();
    type Input = Option<RestartReq>;
    type Output = Restarting;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: Option<RestartReq>,
    ) -> std::result::Result<Restarting, ApiError> {
        let state = cx.state;
        let stop_agents = req.is_some_and(|req| req.stop_agents);
        let status = tokio::task::spawn_blocking(updates::status)
            .await
            .map_err(|e| ApiError::from(anyhow!("update status task failed: {e}")))?;
        let Some(version) = status.installed_version else {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "no newer orx is installed to restart into".into(),
            ));
        };
        let mut began = Err("");
        for _ in 0..10 {
            began = begin_restart(&state, 1, stop_agents).await;
            if began.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if let Err(blocked) = began {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!("OpenResearch can't restart yet: {blocked} Try again once it finishes."),
            ));
        }
        let restart = state.restart.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            restart.notify_one();
        });
        Ok(Restarting {
            restarting: true,
            version,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct InstallCliReq {
    #[serde(default)]
    force: bool,
}

struct InstallCli;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct InstalledCli {
    link: String,
    dir: String,
    target: String,
    on_path: bool,
    already_current: bool,
}

impl command::Command for InstallCli {
    const NAME: &'static str = "update.installCli";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/update/install-cli";
    type Path = ();
    type Input = InstallCliReq;
    type Output = InstalledCli;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: InstallCliReq,
    ) -> std::result::Result<InstalledCli, ApiError> {
        let installed =
            tokio::task::spawn_blocking(move || crate::commands::install_cli::install(req.force))
                .await
                .map_err(|e| ApiError::from(anyhow!("install-cli task failed: {e}")))??;
        Ok(InstalledCli {
            link: installed.link.to_string_lossy().into_owned(),
            dir: installed
                .link
                .parent()
                .unwrap_or(&installed.link)
                .to_string_lossy()
                .into_owned(),
            target: installed.target.to_string_lossy().into_owned(),
            on_path: installed.on_path,
            already_current: installed.already_current,
        })
    }
}

struct GetProfile;

impl command::Command for GetProfile {
    const NAME: &'static str = "settings.profile.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/profile";
    type Path = ();
    type Input = ();
    type Output = system::settings::ResearchProfile;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<system::settings::ResearchProfile, ApiError> {
        tokio::task::spawn_blocking(system::settings::load_profile)
            .await
            .map_err(|e| ApiError::from(anyhow!("profile task failed: {e}")))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SetProfileReq {
    #[serde(default)]
    research_areas: Vec<String>,
    #[serde(default)]
    other_area: Option<String>,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    papers: Vec<system::settings::ProfilePaper>,
}

fn profile_settings_update(
    req: SetProfileReq,
    current: system::settings::ResearchProfile,
) -> std::result::Result<system::settings::ResearchProfile, ApiError> {
    if req.research_areas.is_empty() {
        Ok(system::settings::ResearchProfile {
            research_areas: current.research_areas,
            other_area: current.other_area,
            background: req.background.filter(|value| !value.trim().is_empty()),
            papers: req.papers,
        })
    } else {
        normalize_research_profile(
            req.research_areas,
            req.other_area,
            req.background,
            req.papers,
        )
    }
}

struct SetProfile;

impl command::Command for SetProfile {
    const NAME: &'static str = "settings.profile.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/profile";
    type Path = ();
    type Input = SetProfileReq;
    type Output = system::settings::ResearchProfile;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetProfileReq,
    ) -> std::result::Result<system::settings::ResearchProfile, ApiError> {
        let profile = profile_settings_update(req, system::settings::load_profile())?;
        tokio::task::spawn_blocking(move || {
            system::settings::set_profile(profile)
                .map_err(|e| ApiError::from(anyhow!("could not save profile: {e}")))?;
            Ok(system::settings::load_profile())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("profile task failed: {e}")))?
    }
}

struct GetUiState;

impl command::Command for GetUiState {
    const NAME: &'static str = "settings.uiState.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/ui-state";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = store::StoredUiState;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<store::StoredUiState, ApiError> {
        let state = cx.state;
        let mut preferences = Store::open()?.ui_state()?;
        if let Some(selection) = preferences.preferred_agent.as_mut() {
            if selection
                .model
                .as_deref()
                .is_none_or(|model| !local::harness::concrete_model(model))
            {
                if let Some((_, catalog)) = state.harnesses.lock().await.as_ref() {
                    selection.model = local::harness::catalog_default(
                        catalog,
                        &selection.harness,
                        selection.profile.as_deref(),
                    );
                }
            }
        }
        Ok(preferences)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct UiStateProject {
    id: String,
}

struct GetProjectUiState;

impl command::Command for GetProjectUiState {
    const NAME: &'static str = "projects.uiState.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/ui-state";
    type Path = UiStateProject;
    type Input = ();
    type Output = Option<WorkspaceState>;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        UiStateProject { id }: UiStateProject,
        (): (),
    ) -> std::result::Result<Option<WorkspaceState>, ApiError> {
        tokio::task::spawn_blocking(
            move || -> std::result::Result<Option<WorkspaceState>, ApiError> {
                let store = Store::open()?;
                local::resolve::resolve_project(&store, &id)?;
                Ok(store.project_workspace_state(&id)?)
            },
        )
        .await
        .map_err(|error| ApiError::from(anyhow!("workspace task failed: {error}")))?
    }
}

struct SetProjectUiState;

impl command::Command for SetProjectUiState {
    const NAME: &'static str = "projects.uiState.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/ui-state";
    type Path = UiStateProject;
    type Input = WorkspaceState;
    type Output = WorkspaceState;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        UiStateProject { id }: UiStateProject,
        workspace: WorkspaceState,
    ) -> std::result::Result<WorkspaceState, ApiError> {
        workspace.validate().map_err(bad_request)?;
        tokio::task::spawn_blocking(move || -> std::result::Result<WorkspaceState, ApiError> {
            let store = Store::open()?;
            if !store.set_project_workspace_state(&id, &workspace)? {
                local::resolve::resolve_project(&store, &id)?;
                return Err(not_found("project"));
            }
            Ok(workspace)
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("workspace task failed: {error}")))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SetUiStateReq {
    #[serde(default)]
    tour_completed: Option<bool>,
    #[serde(default)]
    preferred_agent: Option<StoredAgentSelectionReq>,
    workspace: Option<GlobalWorkspaceState>,
    nested_delegation: Option<bool>,
    opencode_free_models: Option<bool>,
    opencode_review_model: Option<String>,
    favorite_models: Option<Vec<String>>,
    hidden_models: Option<Vec<String>>,
    hidden_agents: Option<Vec<String>>,
    model_section_order: Option<Vec<String>>,
    collapsed_model_sections: Option<Vec<String>>,
    model_sightings: Option<Value>,
    run_banner: Option<String>,
    run_watching: Option<bool>,
    status_for_new_chats: Option<bool>,
    seen_nudges: Option<Vec<String>>,
    #[serde(default, deserialize_with = "double_option")]
    machine_icon: Option<Option<Value>>,
    machine_names: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct StoredAgentSelectionReq {
    profile: Option<String>,
    harness: String,
    model: Option<String>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    reasoning_level: Option<String>,
}

fn stored_agent_selection(selection: StoredAgentSelectionReq) -> Result<StoredAgentSelection> {
    if !local::harness::is_chat_harness(&selection.harness) {
        return Err(anyhow!("unknown agent: {}", selection.harness));
    }
    let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
    let permission_mode = nonempty(selection.permission_mode);
    let service_tier = nonempty(selection.service_tier);
    if permission_mode
        .as_deref()
        .is_some_and(|mode| local::harness::permission_mode_for(&selection.harness, mode).is_none())
    {
        return Err(anyhow!("invalid permission mode for the selected agent"));
    }
    if service_tier
        .as_deref()
        .is_some_and(|tier| local::harness::service_tier_for(&selection.harness, tier).is_none())
    {
        return Err(anyhow!("invalid speed for the selected agent"));
    }
    if let Some(id) = &selection.profile {
        local::agent_profiles::home(id, &selection.harness)?;
    }
    Ok(StoredAgentSelection {
        profile: selection.profile,
        harness: selection.harness.clone(),
        model: nonempty(selection.model),
        service_tier,
        permission_mode: preferred_permission_mode(&selection.harness, permission_mode),
        reasoning_level: nonempty(selection.reasoning_level),
    })
}

struct SetUiState;

impl command::Command for SetUiState {
    const NAME: &'static str = "settings.uiState.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/ui-state";
    type Path = ();
    type Input = SetUiStateReq;
    type Output = store::StoredUiState;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        mut req: SetUiStateReq,
    ) -> std::result::Result<store::StoredUiState, ApiError> {
        let state = cx.state;
        let run_banner = req
            .run_banner
            .as_deref()
            .map(|level| {
                store::RunBannerLevel::parse(level)
                    .ok_or_else(|| bad_request("Choose line or strip for the run banner."))
            })
            .transpose()?;
        if let Some(selection) = req.preferred_agent.as_mut() {
            selection.model = selected_chat_model(
                &state,
                &selection.harness,
                selection.profile.as_deref(),
                selection.model.as_deref(),
            )
            .await
            .map_err(bad_request)?;
        }
        if let Some(workspace) = &req.workspace {
            workspace.validate().map_err(bad_request)?;
        }
        if let Some(Some(icon)) = &req.machine_icon {
            local::agent_profiles::validate_icon(icon).map_err(bad_request)?;
        }
        if req.machine_names.as_ref().is_some_and(|names| {
            names.len() > 500
                || names.iter().any(|(machine, name)| {
                    machine.trim().is_empty()
                        || machine.len() > 300
                        || name.trim().is_empty()
                        || name.trim() != name
                        || name.chars().count() > 80
                })
        }) {
            return Err(bad_request(
                "Machine names must be up to 80 characters, without spaces at either end",
            ));
        }
        let review_model = req
            .opencode_review_model
            .take()
            .map(|model| model.trim().to_owned());
        if review_model.as_deref().is_some_and(|model| {
            !model.is_empty()
                && (model.len() > 200
                    || model
                        .split_once('/')
                        .is_none_or(|(provider, id)| provider.is_empty() || id.is_empty()))
        }) {
            return Err(bad_request(
                "The Auto reviewer must be a model in provider/model form",
            ));
        }
        let switched = req.hidden_agents.is_some();
        for (list, entries, chars, name) in [
            (&req.favorite_models, 500, 200, "Favorite models"),
            (&req.hidden_models, 2000, 200, "Hidden models"),
            (&req.hidden_agents, 2000, 200, "Hidden agents"),
            (&req.model_section_order, 200, 80, "Model sections"),
            (&req.collapsed_model_sections, 200, 80, "Collapsed sections"),
            (&req.seen_nudges, 200, 64, "Seen nudges"),
        ] {
            if list.as_ref().is_some_and(|list| {
                list.len() > entries
                    || list
                        .iter()
                        .any(|item| item.trim().is_empty() || item.len() > chars)
            }) {
                return Err(bad_request(format!(
                    "{name} must be up to {entries} names of up to {chars} characters"
                )));
            }
        }
        if req.model_sightings.as_ref().is_some_and(|sightings| {
            !sightings.is_object() || sightings.to_string().len() > 512 * 1024
        }) {
            return Err(bad_request(
                "Model sightings must be a JSON object of up to 512 KiB",
            ));
        }
        let saved = tokio::task::spawn_blocking(move || -> Result<store::StoredUiState> {
            let store = Store::open()?;
            let selection = req
                .preferred_agent
                .map(stored_agent_selection)
                .transpose()?;
            let list = |list: Option<Vec<String>>| list.map(serde_json::to_value).transpose();
            store.update_ui_state(&UiStateChanges {
                onboarding_completed: None,
                tour_completed: req.tour_completed,
                preferred_agent: selection.map(serde_json::to_value).transpose()?,
                workspace: req.workspace.map(serde_json::to_value).transpose()?,
                nested_delegation: req.nested_delegation,
                opencode_free_models: req.opencode_free_models,
                opencode_review_model: review_model
                    .map(|model| Some(model).filter(|model| !model.is_empty())),
                favorite_models: list(req.favorite_models)?,
                hidden_models: list(req.hidden_models)?,
                hidden_agents: list(req.hidden_agents)?,
                model_section_order: list(req.model_section_order)?,
                collapsed_model_sections: list(req.collapsed_model_sections)?,
                model_sightings: req.model_sightings,
                run_banner: run_banner.map(store::RunBannerLevel::as_str),
                run_watching: req.run_watching,
                seen_nudges: list(req.seen_nudges)?,
                status_for_new_chats: req.status_for_new_chats,
                machine_icon: req.machine_icon,
                machine_names: req.machine_names.map(serde_json::to_value).transpose()?,
            })?;
            store.ui_state()
        })
        .await
        .map_err(|error| ApiError::from(anyhow!("UI state task failed: {error}")))?
        .map_err(bad_request)?;
        if switched {
            state.chat.emit(UiEvent::HarnessCatalog {});
        }
        Ok(saved)
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct LitSourcesSettings {
    alphaxiv: bool,
    openalex: bool,
    biorxiv: bool,
    pubmed: bool,
}

fn lit_sources_json() -> LitSourcesSettings {
    let disabled = crate::config::disabled_lit_sources();
    let enabled = |name: &str| !disabled.iter().any(|d| d == name);
    LitSourcesSettings {
        alphaxiv: enabled(crate::LitSource::Alphaxiv.as_str()),
        openalex: enabled(crate::LitSource::Openalex.as_str()),
        biorxiv: enabled(crate::LitSource::Biorxiv.as_str()),
        pubmed: enabled(crate::LitSource::Pubmed.as_str()),
    }
}

struct GetLitSources;

impl command::Command for GetLitSources {
    const NAME: &'static str = "settings.litSources.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/lit-sources";
    type Path = ();
    type Input = ();
    type Output = LitSourcesSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<LitSourcesSettings, ApiError> {
        tokio::task::spawn_blocking(lit_sources_json)
            .await
            .map_err(|e| ApiError::from(anyhow!("lit-sources task failed: {e}")))
    }
}

async fn effective_lit_sources(caller: caller::Caller) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let project = local::resolve::current_project(&store, &caller)?;
        let disabled = local::disabled_lit_sources(
            &store,
            caller.chat_session_id.as_deref(),
            project.as_ref().map(|project| project.id.as_str()),
        )?;
        Ok(Json(json!({ "disabledLitSources": disabled })))
    })
    .await
}

struct SetLitSources;

impl command::Command for SetLitSources {
    const NAME: &'static str = "settings.litSources.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/lit-sources";
    type Path = ();
    type Input = LitSourcesSettings;
    type Output = LitSourcesSettings;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: LitSourcesSettings,
    ) -> std::result::Result<LitSourcesSettings, ApiError> {
        tokio::task::spawn_blocking(move || {
            let mut disabled = Vec::new();
            for (enabled, source) in [
                (req.alphaxiv, crate::LitSource::Alphaxiv),
                (req.openalex, crate::LitSource::Openalex),
                (req.biorxiv, crate::LitSource::Biorxiv),
                (req.pubmed, crate::LitSource::Pubmed),
            ] {
                if !enabled {
                    disabled.push(source.as_str().to_string());
                }
            }
            system::settings::set_disabled_lit_sources(disabled)
                .map_err(|e| ApiError::from(anyhow!("could not save literature sources: {e}")))?;
            Ok(lit_sources_json())
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("lit-sources task failed: {e}")))?
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SshConnectBackend {
    Ssh,
    Slurm,
}

#[derive(Deserialize)]
pub(crate) struct SshConnectReq {
    pub(crate) host: String,
    pub(crate) backend: SshConnectBackend,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum SshTerminalInput {
    Resize { cols: u16, rows: u16 },
}

enum PtyEvent {
    Output(Vec<u8>),
    Eof,
    Exit(std::result::Result<portable_pty::ExitStatus, String>),
}

struct PtySession {
    master: Box<dyn MasterPty + Send>,
    input: std::sync::mpsc::Sender<Vec<u8>>,
    events: mpsc::Receiver<PtyEvent>,
    kill: std::sync::mpsc::Sender<()>,
}

struct PtyChildGuard {
    kill: std::sync::mpsc::Sender<()>,
    running: bool,
}

impl Drop for PtyChildGuard {
    fn drop(&mut self) {
        if self.running {
            let _ = self.kill.send(());
        }
    }
}

fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    origin == format!("http://{host}") || origin == format!("https://{host}")
}

fn ssh_connect_failure(host: &str, error: String) -> SshHostTest {
    SshHostTest {
        host: host.to_string(),
        reachable: false,
        tools_found: false,
        missing_tools: Vec::new(),
        error: Some(error),
        tested_at: now_ms(),
    }
}

async fn send_ssh_connect_error(
    socket: &mut WebSocket,
    host: &str,
    backend: SshConnectBackend,
    error: String,
) {
    if matches!(backend, SshConnectBackend::Ssh) {
        record_ssh_host_test(&ssh_connect_failure(host, error.clone())).await;
    }
    let _ = socket
        .send(Message::Text(
            json!({ "type": "error", "error": error })
                .to_string()
                .into(),
        ))
        .await;
    close_socket(socket).await;
}

pub(crate) async fn ssh_connect(
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    Query(req): Query<SshConnectReq>,
) -> Response {
    let target = remote::ssh::SshTarget::alias(req.host.trim());
    ssh_connect_to_target(headers, ws, req, target).await
}

pub(crate) async fn ssh_connect_to_target(
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    req: SshConnectReq,
    target: remote::ssh::SshTarget,
) -> Response {
    if !same_origin(&headers) {
        return ApiError(StatusCode::FORBIDDEN, "SSH terminal origin rejected".into())
            .into_response();
    }
    let host = req.host.trim().to_string();
    if host.is_empty() {
        return bad_request("host is required").into_response();
    }
    let active = Active::new();
    ws.on_upgrade(move |socket| async move {
        let _active = active;
        ssh_connect_socket(socket, host, req.backend, target).await
    })
}

pub(crate) async fn ssh_run_to_target(
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    host: String,
    target: remote::ssh::SshTarget,
    command: String,
) -> Response {
    if !same_origin(&headers) {
        return ApiError(StatusCode::FORBIDDEN, "SSH terminal origin rejected".into())
            .into_response();
    }
    let active = Active::new();
    ws.on_upgrade(move |socket| async move {
        let _active = active;
        ssh_run_socket(socket, host, target, command).await
    })
}

const DEFAULT_PTY_SIZE: PtySize = PtySize {
    rows: 24,
    cols: 80,
    pixel_width: 0,
    pixel_height: 0,
};

fn start_pty(program: &str, args: Vec<String>) -> Result<PtySession> {
    start_pty_with_env(program, args, &[], DEFAULT_PTY_SIZE, None)
}

fn start_pty_with_env(
    program: &str,
    args: Vec<String>,
    env: &[(&str, std::ffi::OsString)],
    size: PtySize,
    cwd: Option<&std::path::Path>,
) -> Result<PtySession> {
    use std::io::{Read as _, Write as _};

    let pair = native_pty_system().openpty(size)?;
    let mut command = CommandBuilder::new(program);
    command.args(args);
    if let Some(path) = system::shell_env::search_path() {
        command.env("PATH", path);
    }
    system::shell_env::export_to(|key, value| command.env(key, value));
    for (key, value) in terminal_env() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        }
    }
    if let Some(cwd) = cwd {
        command.cwd(cwd);
    }
    for (key, value) in env {
        command.env(key, value);
    }
    if program == "ssh" {
        command.env("ORX_SSH_PROBE", "1");
    }
    let mut child = pair.slave.spawn_command(command)?;
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let (input_tx, input_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let (kill_tx, kill_rx) = std::sync::mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel(64);

    let cursor_query_pending = Arc::new(AtomicBool::new(false));
    let query_seen = cursor_query_pending.clone();
    let output_tx = event_tx.clone();
    std::thread::spawn(move || {
        let mut buf = [0; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if buf[..n].windows(4).any(|bytes| bytes == b"\x1b[6n") {
                        query_seen.store(true, Ordering::SeqCst);
                    }
                    if output_tx
                        .blocking_send(PtyEvent::Output(buf[..n].to_vec()))
                        .is_err()
                    {
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = output_tx.blocking_send(PtyEvent::Eof);
    });
    std::thread::spawn(move || {
        while let Ok(bytes) = input_rx.recv() {
            cursor_query_pending.store(false, Ordering::SeqCst);
            if writer
                .write_all(&bytes)
                .and_then(|_| writer.flush())
                .is_err()
            {
                return;
            }
        }
        if cursor_query_pending.load(Ordering::SeqCst) {
            let _ = writer.write_all(b"\x1b[1;1R").and_then(|_| writer.flush());
        }
    });
    std::thread::spawn(move || loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = event_tx.blocking_send(PtyEvent::Exit(Ok(status)));
                return;
            }
            Err(error) => {
                let _ = event_tx.blocking_send(PtyEvent::Exit(Err(error.to_string())));
                return;
            }
            Ok(None) => {}
        }
        match kill_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                let status = child
                    .kill()
                    .and_then(|_| child.wait())
                    .map_err(|error| error.to_string());
                let _ = event_tx.blocking_send(PtyEvent::Exit(status));
                return;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    });

    Ok(PtySession {
        master: pair.master,
        input: input_tx,
        events: event_rx,
        kill: kill_tx,
    })
}

fn terminal_env() -> Vec<(&'static str, Option<std::ffi::OsString>)> {
    let mut env = system::shell_env::host_gui_env();
    env.extend([
        ("TERM", Some("xterm-256color".into())),
        ("NO_COLOR", None),
        ("FORCE_COLOR", None),
    ]);
    env
}

async fn ssh_connect_socket(
    mut socket: WebSocket,
    host: String,
    backend: SshConnectBackend,
    _target: remote::ssh::SshTarget,
) {
    type Question = (String, tokio::sync::oneshot::Sender<String>);
    let (questions_tx, mut questions) = mpsc::channel::<Question>(1);
    let prompt: remote::transport::Prompt = Arc::new(move |question| {
        let questions = questions_tx.clone();
        Box::pin(async move {
            let (reply, answer) = tokio::sync::oneshot::channel();
            questions
                .send((question, reply))
                .await
                .map_err(|_| anyhow!("The terminal closed"))?;
            Ok(answer.await.ok())
        })
    });
    let backend_name = match backend {
        SshConnectBackend::Ssh => "ssh",
        SshConnectBackend::Slurm => "slurm",
    };
    let connect = api_v2::check_compute(
        "connect",
        json!({"backend": backend_name, "host": host}),
        Some(prompt),
    );
    tokio::pin!(connect);
    let mut pending: Option<tokio::sync::oneshot::Sender<String>> = None;
    let mut answer = String::new();
    let result = loop {
        tokio::select! {
            result = &mut connect => break result,
            Some((question, reply)) = questions.recv() => {
                let clean: String = question.chars().filter(|c| !c.is_control()).collect();
                if socket
                    .send(Message::Binary(format!("\r\n{clean} ").into_bytes().into()))
                    .await
                    .is_err()
                {
                    return;
                }
                answer.clear();
                pending = Some(reply);
            }
            message = socket.recv() => match message {
                Some(Ok(Message::Binary(bytes))) if pending.is_some() => {
                    for character in String::from_utf8_lossy(&bytes).chars() {
                        match character {
                            '\r' | '\n' => {
                                if let Some(reply) = pending.take() {
                                    let _ = reply.send(std::mem::take(&mut answer));
                                }
                                let _ = socket.send(Message::Binary(b"\r\n".to_vec().into())).await;
                                break;
                            }
                            '\u{8}' | '\u{7f}' => {
                                answer.pop();
                            }
                            character if !character.is_control() && answer.len() < 16384 => {
                                answer.push(character)
                            }
                            _ => {}
                        }
                    }
                }
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                _ => {}
            },
        }
    };
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            send_ssh_connect_error(&mut socket, &host, backend, error.to_string()).await;
            return;
        }
    };
    if socket
        .send(Message::Text(
            json!({ "type": "complete", "backend": backend_name, "result": result })
                .to_string()
                .into(),
        ))
        .await
        .is_ok()
    {
        close_socket(&mut socket).await;
    }
}

async fn send_ws_error(socket: &mut WebSocket, error: String) {
    let _ = socket
        .send(Message::Text(
            json!({ "type": "error", "error": error })
                .to_string()
                .into(),
        ))
        .await;
    close_socket(socket).await;
}

async fn ssh_run_socket(
    mut socket: WebSocket,
    host: String,
    target: remote::ssh::SshTarget,
    command: String,
) {
    let connection =
        match remote::ssh::prepare_interactive_connection(&target, None, Some(command)).await {
            Ok(connection) => connection,
            Err(error) => {
                send_ws_error(&mut socket, error.to_string()).await;
                return;
            }
        };
    let args = connection.args.clone();
    let session = match tokio::task::spawn_blocking(move || start_pty("ssh", args)).await {
        Ok(Ok(session)) => session,
        Ok(Err(error)) => {
            send_ws_error(&mut socket, error.to_string()).await;
            return;
        }
        Err(error) => {
            send_ws_error(&mut socket, format!("SSH terminal task failed: {error}")).await;
            return;
        }
    };
    let mut size = DEFAULT_PTY_SIZE;
    let Some(status) = relay_pty(&mut socket, session, None, &mut size, None).await else {
        return;
    };

    match status {
        Ok(status) if status.success() => {
            if let Some(warning) = remote::ssh::setup_connection_sharing(&target).await {
                let _ = socket
                    .send(Message::Binary(
                        format!("\r\norx: warning: {warning}\r\n")
                            .into_bytes()
                            .into(),
                    ))
                    .await;
            }
            if socket
                .send(Message::Text(
                    json!({ "type": "complete" }).to_string().into(),
                ))
                .await
                .is_ok()
            {
                close_socket(&mut socket).await;
            }
        }
        Ok(status) => {
            send_ws_error(
                &mut socket,
                format!("ssh {host} exited with code {}", status.exit_code()),
            )
            .await;
        }
        Err(error) => {
            send_ws_error(&mut socket, error).await;
        }
    }
}

fn apply_resize(size: &mut PtySize, text: &str) -> bool {
    match serde_json::from_str(text) {
        Ok(SshTerminalInput::Resize { cols, rows }) if cols > 0 && rows > 0 => {
            size.rows = rows;
            size.cols = cols;
            true
        }
        _ => false,
    }
}

async fn relay_pty(
    socket: &mut WebSocket,
    session: PtySession,
    mut output: Option<&mut String>,
    size: &mut PtySize,
    mut screen: Option<&mut harness_setup::TerminalScreen>,
) -> Option<std::result::Result<portable_pty::ExitStatus, String>> {
    let PtySession {
        master,
        input,
        mut events,
        kill,
    } = session;
    let mut child = PtyChildGuard {
        kill,
        running: true,
    };
    // A pasted code's Enter waits for the CLI to echo it, at most a second:
    // Claude Code reads a long chunk as a paste, where Enter does not submit.
    let mut enter_at: Option<tokio::time::Instant> = None;

    let status = loop {
        let enter = async move {
            match enter_at {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            event = events.recv() => match event {
                Some(PtyEvent::Output(bytes)) => {
                    if let Some(output) = output.as_deref_mut() { harness_setup::append_output(output, &bytes); }
                    if enter_at.take().is_some() && input.send(b"\r".to_vec()).is_err() {
                        break Err("Terminal input closed".into());
                    }
                    let page = screen.as_deref_mut().and_then(|screen| screen.sign_in.as_mut());
                    let update = page.map(|page| page.observe(&bytes, size.cols)).unwrap_or_default();
                    if socket.send(Message::Binary(bytes.into())).await.is_err() {
                        return None;
                    }
                    if let Some(url) = update.url {
                        let frame = json!({ "type": "signin", "url": url }).to_string();
                        if socket.send(Message::Text(frame.into())).await.is_err() {
                            return None;
                        }
                    }
                    if let Some(code) = update.user_code {
                        let frame = json!({ "type": "signin", "userCode": code }).to_string();
                        if socket.send(Message::Text(frame.into())).await.is_err() {
                            return None;
                        }
                    }
                    if update.failure.is_some() {
                        return Some(Ok(portable_pty::ExitStatus::with_exit_code(1)));
                    }
                    let completed = screen.as_deref().and_then(|screen| screen.completed);
                    if let (Some(completed), Some(output)) = (completed, output.as_deref()) {
                        if completed(output) {
                            return Some(Ok(portable_pty::ExitStatus::with_exit_code(0)));
                        }
                    }
                }
                Some(PtyEvent::Eof) => {}
                Some(PtyEvent::Exit(status)) => {
                    child.running = false;
                    break status;
                }
                None => break Err("Terminal ended without an exit status".into()),
            },
            message = socket.recv() => match message {
                Some(Ok(Message::Binary(bytes))) => {
                    if input.send(bytes.to_vec()).is_err() {
                        break Err("Terminal input closed".into());
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    if apply_resize(size, &text) {
                        let _ = master.resize(*size);
                    } else if let Some(code) = screen
                        .as_deref_mut()
                        .and_then(|screen| screen.sign_in.as_mut())
                        .and_then(|page| page.code(&text))
                    {
                        if input.send(code.into_bytes()).is_err() {
                            break Err("Terminal input closed".into());
                        }
                        enter_at = Some(tokio::time::Instant::now() + Duration::from_secs(1));
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return None,
                Some(Ok(_)) => {}
            },
            () = enter => {
                enter_at = None;
                if input.send(b"\r".to_vec()).is_err() {
                    break Err("Terminal input closed".into());
                }
            }
        }
    };
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_millis(100), events.recv()).await
    {
        match event {
            PtyEvent::Output(bytes) => {
                if let Some(output) = output.as_deref_mut() {
                    harness_setup::append_output(output, &bytes);
                }
                if socket.send(Message::Binary(bytes.into())).await.is_err() {
                    return None;
                }
            }
            PtyEvent::Eof | PtyEvent::Exit(_) => break,
        }
    }

    Some(status)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectTerminalReq {
    session_id: Option<String>,
    terminal_id: Option<String>,
}

async fn project_terminal(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    Path(id): Path<String>,
    Query(req): Query<ProjectTerminalReq>,
) -> Response {
    if let Some(rejected) = reject_cross_origin(&headers) {
        return rejected;
    }
    if let Some(terminal_id) = req.terminal_id {
        if !crate::workspace_state::valid_terminal_id(&terminal_id) {
            return bad_request(format!("{terminal_id:?} is not a terminal id")).into_response();
        }
        let session_id = req
            .session_id
            .map(|session| session.trim().to_string())
            .filter(|session| !session.is_empty());
        return ws.on_upgrade(move |socket| async move {
            let shell = interactive_shell();
            state
                .terminals
                .serve(&state, socket, id, session_id, terminal_id, shell)
                .await
        });
    }
    let active = Active::new();
    ws.on_upgrade(move |mut socket| async move {
        let _active = active;
        let mut size = DEFAULT_PTY_SIZE;
        let started = tokio::task::spawn_blocking(move || {
            let root = project_terminal_root(&id, req.session_id.as_deref())?;
            let (shell, args) = interactive_shell();
            start_pty_with_env(&shell, args, &[], size, Some(&root))
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|result| result);
        let session = match started {
            Ok(session) => session,
            Err(error) => {
                send_terminal_error(&mut socket, error).await;
                return;
            }
        };
        let Some(status) = relay_pty(&mut socket, session, None, &mut size, None).await else {
            return;
        };
        match status {
            Ok(status) => {
                let message = json!({ "type": "exit", "code": status.exit_code() });
                let _ = socket.send(Message::Text(message.to_string().into())).await;
                close_socket(&mut socket).await;
            }
            Err(error) => send_terminal_error(&mut socket, anyhow!(error)).await,
        }
    })
}

async fn close_project_terminal(
    State(state): State<AppState>,
    Path((project_id, terminal_id)): Path<(String, String)>,
) -> ApiResult {
    if !state.terminals.close(&project_id, &terminal_id).await {
        return Err(not_found("terminal"));
    }
    Ok(Json(json!({ "ok": true })))
}

fn project_terminal_root(project_id: &str, session_id: Option<&str>) -> Result<std::path::PathBuf> {
    let store = Store::open()?;
    let project = local::resolve::resolve_project(&store, project_id)?;
    let session_id = session_id.map(str::trim).filter(|s| !s.is_empty());
    let root = match session_id {
        Some(session_id) => {
            let session = store
                .get_chat_session(session_id)?
                .filter(|session| session.project_id == project.id)
                .ok_or_else(|| anyhow!("chat session not found"))?;
            session_checkout_root(&store, &project, &session.id)
        }
        None => resolve_checkout_root(&store, &project, None).map(|(root, _)| root),
    };
    root.map_err(|ApiError(_, message)| anyhow!(message))
}

fn session_checkout_root(
    store: &Store,
    project: &store::LocalProject,
    session_id: &str,
) -> std::result::Result<std::path::PathBuf, ApiError> {
    match local::git::ensure_session_worktree(store, project, session_id) {
        Ok(dir) => Ok(system::paths::canonicalize(&dir).unwrap_or(dir)),
        Err(error) => {
            eprintln!("orx up: session worktree unavailable, using the clone: {error}");
            resolve_checkout_root(store, project, Some(session_id)).map(|(root, _)| root)
        }
    }
}

pub(crate) async fn openresearch_login(headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    let program = system::paths::spawnable_exe()
        .map(|exe| exe.to_string_lossy().into_owned())
        .map_err(anyhow::Error::from);
    let mut args = vec!["login".into(), "--non-interactive".into()];
    if signs_in_with_code(&headers) {
        args.push("--device".into());
    }
    command_terminal(&headers, ws, program, args, Vec::new(), false).await
}

fn signs_in_with_code(headers: &HeaderMap) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    !up_remote::host_allowed(host, up_remote::Reach::Loopback)
        || system::ssh_session::detect_ssh_session().is_some()
}

pub(crate) async fn alphaxiv_login(headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    if let Some(rejected) = reject_cross_origin(&headers) {
        return rejected;
    }
    let device = signs_in_with_code(&headers);
    let active = Active::new();
    ws.on_upgrade(move |mut socket| async move {
        let _active = active;
        let (prompts, mut prompted) = tokio::sync::mpsc::unbounded_channel();
        let login = crate::commands::login::connect_alphaxiv(device, move |prompt| {
            let (url, code) = match prompt {
                crate::commands::login::Prompt::Browser(url) => (url, None),
                crate::commands::login::Prompt::Device { url, code } => (url, Some(code)),
            };
            let _ = prompts.send(json!({ "type": "authUrl", "url": url, "code": code }));
        });
        tokio::pin!(login);

        let finished = loop {
            tokio::select! {
                biased;
                Some(prompt) = prompted.recv() => {
                    if socket.send(Message::Text(prompt.to_string().into())).await.is_err() {
                        return;
                    }
                }
                finished = &mut login => break finished,
                incoming = socket.recv() => {
                    if matches!(incoming, None | Some(Err(_)) | Some(Ok(Message::Close(_)))) {
                        return;
                    }
                }
            }
        };

        let message = match finished {
            Ok(_) => json!({ "type": "complete" }),
            Err(error) => json!({ "type": "error", "error": error.to_string() }),
        };
        if socket
            .send(Message::Text(message.to_string().into()))
            .await
            .is_ok()
        {
            close_socket(&mut socket).await;
        }
    })
}

fn alphaxiv_error(error: system::error::Error) -> ApiError {
    let status = if error.is::<account::alphaxiv::NotConnected>() {
        StatusCode::UNAUTHORIZED
    } else if let Some(failure) = error.downcast_ref::<account::alphaxiv::HttpFailure>() {
        failure.status
    } else {
        StatusCode::BAD_GATEWAY
    };
    ApiError(status, error.to_string())
}

struct AlphaXivMe;

impl command::Command for AlphaXivMe {
    const NAME: &'static str = "alphaxiv.me";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/alphaxiv/me";
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Value, ApiError> {
        account::alphaxiv::me().await.map_err(alphaxiv_error)
    }
}

pub(crate) async fn alphaxiv_folders() -> std::result::Result<Value, ApiError> {
    account::alphaxiv::folders().await.map_err(alphaxiv_error)
}

struct AlphaXivFolders;

impl command::Command for AlphaXivFolders {
    const NAME: &'static str = "alphaxiv.folders";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/alphaxiv/folders";
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Value, ApiError> {
        alphaxiv_folders().await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct AlphaXivPapersQuery {
    folder: Option<String>,
    cursor: Option<String>,
    search: Option<String>,
}

pub(crate) async fn alphaxiv_papers(
    query: AlphaXivPapersQuery,
) -> std::result::Result<Value, ApiError> {
    account::alphaxiv::papers(
        query.folder.as_deref(),
        query.cursor.as_deref(),
        query.search.as_deref(),
    )
    .await
    .map_err(alphaxiv_error)
}

struct AlphaXivPapers;

impl command::Command for AlphaXivPapers {
    const NAME: &'static str = "alphaxiv.papers";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/alphaxiv/papers";
    type Path = ();
    type Input = AlphaXivPapersQuery;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        query: AlphaXivPapersQuery,
    ) -> std::result::Result<Value, ApiError> {
        alphaxiv_papers(query).await
    }
}

const SETTINGS_COMMANDS: &[(&str, &[&str])] = &[
    ("gh auth login", &["gh", "auth", "login"]),
    ("hf auth login", &["hf", "auth", "login"]),
    ("claude auth status", &["claude", "auth", "status"]),
    ("kimi login", &["kimi", "login"]),
    (
        "mcode login --region global",
        &["mcode", "login", "--region", "global"],
    ),
    ("devin auth login", &["devin", "auth", "login"]),
    ("grok login", &["grok", "login"]),
    ("fx login", &["fx", "login"]),
    ("pi-acp --terminal-login", &["pi-acp", "--terminal-login"]),
    ("zcode login zai", &["zcode", "login", "zai"]),
    ("zcode login bigmodel", &["zcode", "login", "bigmodel"]),
];

fn settings_command(command: &str) -> Option<&'static [&'static str]> {
    SETTINGS_COMMANDS
        .iter()
        .find(|(text, _)| *text == command)
        .map(|(_, argv)| *argv)
}

#[derive(Deserialize)]
struct RunSettingsCommandReq {
    command: String,
}

async fn run_settings_command(
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    Query(req): Query<RunSettingsCommandReq>,
) -> Response {
    if let Some(rejected) = reject_cross_origin(&headers) {
        return rejected;
    }
    let Some(argv) = settings_command(req.command.trim()) else {
        return bad_request("command is not runnable from settings").into_response();
    };
    let mut args: Vec<String> = argv[1..]
        .iter()
        .map(std::string::ToString::to_string)
        .collect();
    let mut env = Vec::new();
    let program = if argv[0] == "zcode" && local::acp::executable_path("zcode").is_none() {
        let mut candidates = Vec::new();
        if let Some(home) = system::config::home_dir() {
            candidates.push(home.join("Applications/ZCode.app/Contents/Resources/glm/zcode.cjs"));
        }
        candidates.push(std::path::PathBuf::from(
            "/Applications/ZCode.app/Contents/Resources/glm/zcode.cjs",
        ));
        if let Some(data) = system::config::data_local_dir() {
            candidates.push(data.join("Programs/ZCode/resources/glm/zcode.cjs"));
        }
        match (
            local::acp::executable_path("node"),
            candidates.into_iter().find(|path| path.is_file()),
        ) {
            (Some(node), Some(cli)) => {
                let home = system::shell_env::var("ZCODE_HOME")
                    .or_else(|| {
                        crate::config::synced_env_var("ZCODE_HOME").map(std::ffi::OsString::from)
                    })
                    .filter(|home| !home.is_empty())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| {
                        system::config::home_dir()
                            .unwrap_or_default()
                            .join(".zcode")
                    });
                env = zcode_provider_env(&cli, &home);
                env.push(("ZCODE_HOME", home.into_os_string()));
                args.insert(0, cli.to_string_lossy().into_owned());
                Ok(node.to_string_lossy().into_owned())
            }
            _ => Err(anyhow!(
                "ZCode CLI not found. Install ZCode and Node.js, then retry."
            )),
        }
    } else {
        local::acp::executable_path(argv[0])
            .map(|path| path.to_string_lossy().into_owned())
            .ok_or_else(|| anyhow!("{} is not installed", argv[0]))
    };
    command_terminal(&headers, ws, program, args, env, true).await
}

fn zcode_provider_env(
    cli: &std::path::Path,
    home: &std::path::Path,
) -> Vec<(&'static str, std::ffi::OsString)> {
    let Some(directory) = cli.parent() else {
        return Vec::new();
    };
    let provider = [
        directory.join("provider/zcode-builtin.json"),
        directory.join("../config/provider/zcode-builtin.json"),
    ]
    .into_iter()
    .find(|path| path.is_file());
    let Some(provider) = provider else {
        return Vec::new();
    };
    vec![
        (
            "ZCODE_BUILTIN_PROVIDER_CONFIG_FILE",
            provider.into_os_string(),
        ),
        (
            "ZCODE_PERSONAL_PROVIDER_CONFIG_FILE",
            home.join("v2/provider_config.json").into_os_string(),
        ),
    ]
}

fn interactive_shell() -> (String, Vec<String>) {
    if cfg!(windows) {
        let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
        (shell, Vec::new())
    } else {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        (shell, vec!["-i".to_string(), "-l".to_string()])
    }
}

fn reject_cross_origin(headers: &HeaderMap) -> Option<Response> {
    (!same_origin(headers))
        .then(|| ApiError(StatusCode::FORBIDDEN, "Terminal origin rejected".into()).into_response())
}

async fn command_terminal(
    headers: &HeaderMap,
    ws: WebSocketUpgrade,
    program: Result<String>,
    args: Vec<String>,
    env: Vec<(&'static str, std::ffi::OsString)>,
    shell_after: bool,
) -> Response {
    if let Some(rejected) = reject_cross_origin(headers) {
        return rejected;
    }
    let active = Active::new();
    ws.on_upgrade(move |mut socket| async move {
        let _active = active;
        let mut size = DEFAULT_PTY_SIZE;
        let started = match program {
            Ok(program) => spawn_pty(program, args, env, size).await,
            Err(error) => Err(error),
        };
        let session = match started {
            Ok(session) => session,
            Err(error) => {
                send_terminal_error(&mut socket, error).await;
                return;
            }
        };
        let Some(status) = relay_pty(&mut socket, session, None, &mut size, None).await else {
            return;
        };
        let message = match status {
            Ok(status) if status.success() => json!({ "type": "complete" }),
            Ok(status) => json!({
                "type": "error",
                "error": format!("Command exited with code {}", status.exit_code()),
                "exitCode": status.exit_code(),
            }),
            Err(error) => json!({ "type": "error", "error": error }),
        };
        if socket
            .send(Message::Text(message.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
        if shell_after {
            continue_in_shell(&mut socket, &mut size, Vec::new()).await;
        } else {
            close_socket(&mut socket).await;
        }
    })
}

/// WebKit drops the final frame of a socket closed without a close handshake,
/// so send Close and wait for the client's before dropping it.
async fn close_socket(socket: &mut WebSocket) {
    if socket.send(Message::Close(None)).await.is_err() {
        return;
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(message)) = socket.recv().await {
            if matches!(message, Message::Close(_)) {
                break;
            }
        }
    })
    .await;
}

async fn continue_in_shell(
    socket: &mut WebSocket,
    size: &mut PtySize,
    env: Vec<(&'static str, std::ffi::OsString)>,
) {
    let (shell, args) = interactive_shell();
    match spawn_pty(shell, args, env, *size).await {
        Ok(session) => {
            if relay_pty(socket, session, None, size, None).await.is_some() {
                close_socket(socket).await;
            }
        }
        Err(error) => send_terminal_error(socket, error).await,
    }
}

async fn spawn_pty(
    program: String,
    args: Vec<String>,
    env: Vec<(&'static str, std::ffi::OsString)>,
    size: PtySize,
) -> Result<PtySession> {
    tokio::task::spawn_blocking(move || start_pty_with_env(&program, args, &env, size, None))
        .await?
}

async fn send_terminal_error(socket: &mut WebSocket, error: anyhow::Error) {
    let _ = socket
        .send(Message::Text(
            json!({ "type": "error", "error": error.to_string() })
                .to_string()
                .into(),
        ))
        .await;
    close_socket(socket).await;
}

async fn remote_sessions(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "sessions": state.remote_sessions.list().await }))
}

async fn remote_workspace(
    State(state): State<AppState>,
    Path((id, _)): Path<(String, String)>,
    request: axum::extract::Request,
) -> axum::response::Response {
    state.remote_sessions.serve_workspace(&id, request).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateRemoteSessionReq {
    host: String,
    #[serde(default)]
    ui_preferences: remote::gateway::RemoteUiPreferences,
}

async fn create_remote_session(
    State(state): State<AppState>,
    Json(req): Json<CreateRemoteSessionReq>,
) -> std::result::Result<Response, ApiError> {
    let host = req.host.trim().to_string();
    if host.is_empty() {
        return Err(bad_request("host is required"));
    }
    require_saved_remote(&host).await?;
    let (created, session) = state
        .remote_sessions
        .create(host, req.ui_preferences, None)
        .await?;
    Ok((
        if created {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(json!(session)),
    )
        .into_response())
}

async fn remote_session(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let session = state
        .remote_sessions
        .get(&id)
        .await
        .ok_or_else(|| not_found("remote session"))?;
    Ok(Json(json!(session)))
}

async fn reconnect_remote_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult {
    Ok(Json(json!(state.remote_sessions.reconnect(&id).await?)))
}

async fn update_remote_session(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let session = state
        .remote_sessions
        .update(&id)
        .await
        .map_err(bad_request)?;
    Ok(Json(json!(session)))
}

async fn disconnect_remote_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult {
    Ok(Json(json!(state.remote_sessions.disconnect(&id).await?)))
}

async fn local_runtime() -> Json<Value> {
    Json(json!({
        "kind": "local",
        "version": env!("CARGO_PKG_VERSION"),
        "buildChannel": account::telemetry::build_channel(),
    }))
}

enum OpenCodeError {
    Unlisted(command::UnlistedCode, String),
    Api(ApiError),
}

impl IntoResponse for OpenCodeError {
    fn into_response(self) -> Response {
        command::error_response(self.status(), self.detail())
    }
}

impl command::ErrorBody for OpenCodeError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Unlisted(..) => StatusCode::BAD_REQUEST,
            Self::Api(error) => error.status(),
        }
    }

    fn detail(self) -> command::ErrorDetail {
        match self {
            Self::Unlisted(code, error) => command::ErrorDetail::Unlisted { error, code },
            Self::Api(error) => error.detail(),
        }
    }
}

impl From<system::error::Error> for OpenCodeError {
    fn from(error: system::error::Error) -> Self {
        Self::Api(error.into())
    }
}

impl From<ApiError> for OpenCodeError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl schemars::JsonSchema for OpenCodeError {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "OpenCodeError".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "anyOf": [
                {
                    "type": "object",
                    "properties": {
                        "error": { "type": "string" },
                        "code": generator.subschema_for::<command::UnlistedCode>(),
                    },
                    "required": ["error", "code"],
                },
                generator.subschema_for::<ApiError>(),
            ],
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct OkReply {
    ok: bool,
}

const OK: OkReply = OkReply { ok: true };

#[derive(Deserialize, schemars::JsonSchema)]
struct EntryPath {
    id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct CreatedId {
    id: String,
}

async fn require_opencode() -> std::result::Result<local::opencode::ResolvedBinary, OpenCodeError> {
    Ok(local::opencode::resolve_binary().await?)
}

struct ListLocalModels;

impl command::Command for ListLocalModels {
    const NAME: &'static str = "localModels.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/local-models";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = OpenCodeError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Value, OpenCodeError> {
        Ok(local::local_models::list()?)
    }
}

struct DiscoverLocalModels;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct DiscoveredModels {
    models: Vec<String>,
    owned_by: Option<String>,
}

impl command::Command for DiscoverLocalModels {
    const NAME: &'static str = "localModels.discover";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/local-models/discover";
    type Path = ();
    type Input = local::local_models::Probe;
    type Output = DiscoveredModels;
    type Error = OpenCodeError;

    async fn handle(
        _: command::Cx,
        (): (),
        req: local::local_models::Probe,
    ) -> std::result::Result<DiscoveredModels, OpenCodeError> {
        let listing = local::local_models::listing(&req).await.map_err(|e| {
            match e.downcast_ref::<local::local_models::Unlisted>() {
                Some(unlisted) => OpenCodeError::Unlisted(
                    match unlisted {
                        local::local_models::Unlisted::Unreachable { .. } => {
                            command::UnlistedCode::Unreachable
                        }
                        local::local_models::Unlisted::NeedsKey => command::UnlistedCode::NeedsKey,
                        local::local_models::Unlisted::NoModels => command::UnlistedCode::NoModels,
                    },
                    unlisted.to_string(),
                ),
                None => bad_request(e.to_string()).into(),
            }
        })?;
        Ok(DiscoveredModels {
            models: listing.models,
            owned_by: listing.owned_by,
        })
    }
}

struct CheckLocalModel;

#[derive(Serialize, schemars::JsonSchema)]
struct CheckedModels {
    models: Vec<String>,
}

impl command::Command for CheckLocalModel {
    const NAME: &'static str = "localModels.check";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/local-models/{id}/check";
    type Path = EntryPath;
    type Input = ();
    type Output = CheckedModels;
    type Error = OpenCodeError;

    async fn handle(
        _: command::Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<CheckedModels, OpenCodeError> {
        let connection = local::local_models::read()?
            .remove(&id)
            .ok_or_else(|| not_found("model connection"))?;
        let models = local::local_models::discover(&local::local_models::Probe {
            base_url: connection.base_url,
            api_key: connection.api_key,
        })
        .await
        .map_err(|e| bad_request(e.to_string()))?;
        Ok(CheckedModels { models })
    }
}

struct ConnectLocalModel;

#[derive(Serialize, schemars::JsonSchema)]
struct ConnectedModel {
    model: String,
    created: bool,
}

impl command::Command for ConnectLocalModel {
    const NAME: &'static str = "localModels.connect";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/local-models";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = local::local_models::Connect;
    type Output = ConnectedModel;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: local::local_models::Connect,
    ) -> std::result::Result<ConnectedModel, OpenCodeError> {
        let (model, created) = local::local_models::connect(req)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.state).await;
        Ok(ConnectedModel { model, created })
    }
}

struct RemoveLocalModel;

#[derive(Deserialize, schemars::JsonSchema)]
struct RemoveLocalModelQuery {
    model: Option<String>,
}

impl command::Command for RemoveLocalModel {
    const NAME: &'static str = "localModels.remove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/local-models/{id}";
    type Path = EntryPath;
    type Input = RemoveLocalModelQuery;
    type Output = OkReply;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        EntryPath { id }: EntryPath,
        query: RemoveLocalModelQuery,
    ) -> std::result::Result<OkReply, OpenCodeError> {
        local::local_models::remove(&id, query.model.as_deref())?;
        recheck_opencode(&cx.state).await;
        Ok(OK)
    }
}

async fn recheck_opencode(state: &AppState) {
    if let Some(opencode) = state
        .harnesses
        .lock()
        .await
        .as_mut()
        .and_then(|(_, payload)| payload["harnesses"].as_array_mut())
        .and_then(|all| all.iter_mut().find(|h| h["id"] == "opencode"))
    {
        opencode["catalogPending"] = json!(true);
    }
    let state = state.clone();
    tokio::spawn(async move {
        if let Some(info) = local::harness::detect_harness("opencode").await {
            publish_harness(&state, &info).await;
        }
        state.chat.emit(UiEvent::HarnessCatalog {});
    });
}

struct ListOpenCodeProviders;

impl command::Command for ListOpenCodeProviders {
    const NAME: &'static str = "opencode.providers.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/opencode/providers";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = OpenCodeError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Value, OpenCodeError> {
        Ok(local::local_models::provider_list()?)
    }
}

struct AddOpenCodeProvider;

impl command::Command for AddOpenCodeProvider {
    const NAME: &'static str = "opencode.providers.add";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/opencode/providers";
    type Path = ();
    type Input = local::local_models::AddProvider;
    type Output = CreatedId;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: local::local_models::AddProvider,
    ) -> std::result::Result<CreatedId, OpenCodeError> {
        let binary = local::opencode::resolve_binary().await.ok();
        let id = local::local_models::add_provider(binary.as_ref(), req)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.state).await;
        Ok(CreatedId { id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SaveOpenCodeKeyReq {
    api_key: String,
}

struct ReplaceOpenCodeKey;

impl command::Command for ReplaceOpenCodeKey {
    const NAME: &'static str = "opencode.providers.replaceKey";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/opencode/providers/{id}/key";
    type Path = EntryPath;
    type Input = SaveOpenCodeKeyReq;
    type Output = OkReply;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        EntryPath { id }: EntryPath,
        req: SaveOpenCodeKeyReq,
    ) -> std::result::Result<OkReply, OpenCodeError> {
        if !local::local_models::providers()?.contains_key(&id) {
            return Err(not_found("provider").into());
        }
        local::local_models::replace_key(&id, &req.api_key)
            .map_err(|e| bad_request(e.to_string()))?;
        recheck_opencode(&cx.state).await;
        Ok(OK)
    }
}

struct RemoveFoundProvider;

impl command::Command for RemoveFoundProvider {
    const NAME: &'static str = "opencode.foundProviders.remove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/opencode/found-providers/{id}";
    type Path = EntryPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        if !local::harness::opencode::is_found_provider_id(&id) {
            return Err(bad_request("Choose a provider your OpenCode has."));
        }
        if local::local_models::providers()?.contains_key(&id)
            || local::local_models::read()?.contains_key(&id)
        {
            return Err(bad_request(
                "OpenResearch added this provider. Remove it from its own row in Settings → Agents.",
            ));
        }

        let env_key = state
            .harnesses
            .lock()
            .await
            .as_ref()
            .and_then(|(_, payload)| {
                let opencode = payload["harnesses"]
                    .as_array()?
                    .iter()
                    .find(|h| h["id"] == "opencode")?;
                let found = opencode["foundProviders"]
                    .as_array()?
                    .iter()
                    .find(|found| found["id"] == id.as_str())?;
                let from_env = found["sources"]
                    .as_array()?
                    .iter()
                    .any(|source| source == "env");
                from_env.then(|| found["env"][0].as_str().map(str::to_owned))?
            });
        if let Some(var) = env_key {
            return Err(bad_request(format!(
                "`{var}` in your environment provides {id}. Remove it there, or turn this provider off."
            )));
        }

        let key = format!("opencode:{id}");
        tokio::task::spawn_blocking(move || {
            local::harness::opencode::delete_found_provider(&id)?;
            local::agent_profiles::forget(&key)
        })
        .await
        .map_err(|e| anyhow!("Provider removal failed: {e}"))?
        .map_err(|error| {
            let status = if error
                .downcast_ref::<local::harness::opencode::FoundProviderGone>()
                .is_some()
            {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            };
            ApiError(status, error.to_string())
        })?;
        recheck_opencode(&state).await;
        Ok(OK)
    }
}

struct RemoveOpenCodeProvider;

impl command::Command for RemoveOpenCodeProvider {
    const NAME: &'static str = "opencode.providers.remove";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/opencode/providers/{id}";
    type Path = EntryPath;
    type Input = ();
    type Output = OkReply;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<OkReply, OpenCodeError> {
        cx.state.opencode_signins.cancel_integration(&id).await;
        if let Some(record) = local::local_models::providers()?.get(&id) {
            if matches!(
                record.credential,
                local::local_models::ProviderCredential::Oauth
            ) {
                local::opencode_signin::sign_out(&require_opencode().await?, &id).await?;
            }
        }
        local::local_models::remove_provider(&id)?;
        recheck_opencode(&cx.state).await;
        Ok(OK)
    }
}

struct ListOpenCodeIntegrations;

impl command::Command for ListOpenCodeIntegrations {
    const NAME: &'static str = "opencode.integrations";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/opencode/integrations";
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = OpenCodeError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Value, OpenCodeError> {
        let binary = require_opencode().await?;
        Ok(local::opencode_signin::integrations(&binary).await?)
    }
}

struct StartOpenCodeSignIn;

impl command::Command for StartOpenCodeSignIn {
    const NAME: &'static str = "opencode.signIn.start";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/opencode/sign-in";
    type Path = ();
    type Input = local::opencode_signin::SignIn;
    type Output = Value;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: local::opencode_signin::SignIn,
    ) -> std::result::Result<Value, OpenCodeError> {
        let binary = require_opencode().await?;
        Ok(cx
            .state
            .opencode_signins
            .start(&binary, req)
            .await
            .map_err(|e| bad_request(e.to_string()))?)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SignInPath {
    attempt: String,
}

struct OpenCodeSignInStatus;

impl command::Command for OpenCodeSignInStatus {
    const NAME: &'static str = "opencode.signIn.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}";
    type Path = SignInPath;
    type Input = ();
    type Output = Value;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        SignInPath { attempt }: SignInPath,
        (): (),
    ) -> std::result::Result<Value, OpenCodeError> {
        let status = cx
            .state
            .opencode_signins
            .status(&attempt)
            .ok_or_else(|| not_found("sign-in"))?;
        if status["status"] == "complete" {
            recheck_opencode(&cx.state).await;
        }
        Ok(status)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct OpenCodeSignInCode {
    code: String,
}

struct SendOpenCodeSignInCode;

impl command::Command for SendOpenCodeSignInCode {
    const NAME: &'static str = "opencode.signIn.code";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}/code";
    type Path = SignInPath;
    type Input = OpenCodeSignInCode;
    type Output = OkReply;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        SignInPath { attempt }: SignInPath,
        req: OpenCodeSignInCode,
    ) -> std::result::Result<OkReply, OpenCodeError> {
        if cx.state.opencode_signins.status(&attempt).is_none() {
            return Err(not_found("sign-in").into());
        }
        cx.state
            .opencode_signins
            .code(&attempt, req.code)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
        Ok(OK)
    }
}

struct CancelOpenCodeSignIn;

impl command::Command for CancelOpenCodeSignIn {
    const NAME: &'static str = "opencode.signIn.cancel";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/opencode/sign-in/{attempt}";
    type Path = SignInPath;
    type Input = ();
    type Output = OkReply;
    type Error = OpenCodeError;

    async fn handle(
        cx: command::Cx,
        SignInPath { attempt }: SignInPath,
        (): (),
    ) -> std::result::Result<OkReply, OpenCodeError> {
        cx.state.opencode_signins.cancel(&attempt).await;
        Ok(OK)
    }
}

const HARNESS_CACHE_TTL: Duration = Duration::from_secs(60);

const FILL_RETRY_FLOOR: Duration = Duration::from_secs(5);

#[derive(Deserialize, Default, schemars::JsonSchema)]
struct HarnessQuery {
    refresh: Option<u8>,
    retry: Option<u8>,
    harness: Option<String>,
}

fn overlay_claude_auth(payload: &mut Value, snapshot: &local::claude::AuthSnapshot) {
    const FAILED_RECHECK_NOTE: &str = "Could not re-check Claude Code. The last verified configuration is still in use; re-check this agent.";
    let Some(harnesses) = payload.get_mut("harnesses").and_then(Value::as_array_mut) else {
        return;
    };
    let Some(claude) = harnesses.iter_mut().find(|h| {
        h.get("id").and_then(Value::as_str) == Some("claude-code") && h.get("profile").is_none()
    }) else {
        return;
    };
    if claude.get("installed").and_then(Value::as_bool) == Some(false)
        || entry_install_broken(claude)
    {
        return;
    }
    if claude.get("catalogPending").and_then(Value::as_bool) == Some(true) {
        return;
    }
    let entry_was_ready = claude.get("authState").and_then(Value::as_str) == Some("ready");
    claude["authState"] = json!(snapshot.state);
    claude["needsConfigRepair"] = json!(snapshot.credential_conflict);
    claude["authCheckFailed"] = json!(snapshot.auth_check_failed);
    claude["loginEligible"] = json!(
        !snapshot.auth_check_failed
            && !snapshot.runtime_rejected
            && local::harness::claude::login_eligible_state(
                snapshot.state,
                snapshot.method,
                snapshot.provider.as_deref(),
                snapshot.credential_conflict,
            )
    );
    if let Some(object) = claude.as_object_mut() {
        match snapshot.method {
            Some(method) => {
                object.insert("authMethod".into(), json!(method));
            }
            None => {
                object.remove("authMethod");
            }
        }
        match &snapshot.provider {
            Some(provider) => {
                object.insert("authProvider".into(), json!(provider));
            }
            None => {
                object.remove("authProvider");
            }
        }
        if snapshot.state != local::harness::HarnessAuthState::Ready
            || snapshot.method != Some("oauth")
            || snapshot
                .provider
                .as_deref()
                .is_some_and(|provider| provider != "firstParty")
            || !entry_was_ready
        {
            object.remove("account");
            object.remove("accountName");
            object.remove("org");
            object.remove("plan");
        }
    }
    if snapshot.state == local::harness::HarnessAuthState::Ready {
        claude["authenticated"] = json!(true);
        claude["agentReady"] = json!(true);
        if snapshot.auth_check_failed {
            claude["agentNote"] = json!(FAILED_RECHECK_NOTE);
        } else if !entry_was_ready
            || claude.get("agentNote").and_then(Value::as_str) == Some(FAILED_RECHECK_NOTE)
        {
            if let Some(object) = claude.as_object_mut() {
                object.remove("agentNote");
            }
        }
        return;
    }
    claude["authenticated"] = json!(false);
    claude["agentReady"] = json!(false);
    claude["models"] = json!([]);
    claude.as_object_mut().unwrap().remove("defaultModel");
    if snapshot.credential_conflict {
        claude["agentNote"] = json!("Claude Code reports a subscription login while an Anthropic environment credential is set. Fix or unset that credential, then re-check this agent.");
        return;
    }
    claude["agentNote"] = json!(if snapshot.runtime_rejected {
        local::harness::claude::auth_recovery_note(snapshot.method, snapshot.provider.as_deref())
    } else {
        match snapshot.state {
            local::harness::HarnessAuthState::NeedsLogin => {
                if local::harness::claude::login_eligible_state(
                    snapshot.state,
                    snapshot.method,
                    snapshot.provider.as_deref(),
                    false,
                ) {
                    "Sign in with `claude auth login`, then re-check this agent."
                } else {
                    "Check the configured Claude Code provider with `claude auth status`, then re-check this agent."
                }
            }
            local::harness::HarnessAuthState::Unknown => {
                "Open a terminal and run `claude auth status`, then re-check this agent."
            }
            local::harness::HarnessAuthState::Unsupported => {
                "Update Claude Code to 2.1.211 or newer, then re-check this agent."
            }
            local::harness::HarnessAuthState::Ready => unreachable!(),
        }
    });
}

struct ClaudeCatalogRequest {
    bin: std::path::PathBuf,
    ultracode: bool,
    method: Option<&'static str>,
    provider: Option<String>,
}

#[derive(Default)]
struct ClaudeCatalogQueue {
    running: bool,
    latest: Option<(std::time::Instant, ClaudeCatalogRequest)>,
}

fn claude_catalog_request(
    harnesses: &[local::harness::HarnessInfo],
) -> Option<ClaudeCatalogRequest> {
    let claude = harnesses
        .iter()
        .find(|h| h.id == "claude-code" && h.agent_ready)?;
    if !local::harness::claude::external_provider(
        claude.auth_method,
        claude.auth_provider.as_deref(),
    ) {
        return None;
    }
    Some(ClaudeCatalogRequest {
        bin: claude.bin_path.as_ref()?.into(),
        ultracode: claude.claude_ultracode,
        method: claude.auth_method,
        provider: claude.auth_provider.clone(),
    })
}

fn enqueue_claude_catalog(
    state: AppState,
    cached_at: std::time::Instant,
    request: ClaudeCatalogRequest,
) {
    let mut queue = state.claude_catalog_queue.lock().unwrap();
    queue.latest = Some((cached_at, request));
    if queue.running {
        return;
    }
    queue.running = true;
    drop(queue);
    tokio::spawn(async move {
        loop {
            let next = {
                let mut queue = state.claude_catalog_queue.lock().unwrap();
                match queue.latest.take() {
                    Some(next) => next,
                    None => {
                        queue.running = false;
                        return;
                    }
                }
            };
            let (cached_at, request) = next;
            let (models, default_model) =
                local::harness::claude::external_model_catalog(request.bin, request.ultracode)
                    .await;
            let empty = models.is_empty();
            let mut cache = state.harnesses.lock().await;
            let Some((at, payload)) = cache.as_mut() else {
                continue;
            };
            if *at != cached_at {
                continue;
            }
            let auth = state.claude.auth_snapshot();
            if auth.state != local::harness::HarnessAuthState::Ready
                || auth.runtime_rejected
                || auth.method != request.method
                || auth.provider != request.provider
            {
                continue;
            }
            let Some(claude) = payload["harnesses"].as_array_mut().and_then(|all| {
                all.iter_mut()
                    .find(|h| h["id"] == "claude-code" && h["agentReady"] == true)
            }) else {
                continue;
            };
            claude["models"] = json!(models);
            local::harness::resolve_entry(claude, default_model.as_deref())
                .expect("harness models");
            if empty {
                claude["agentNote"] = json!(
                    "Could not load Claude Code models. Re-check this agent or update Claude Code."
                );
            } else if let Some(object) = claude.as_object_mut() {
                object.remove("agentNote");
            }
            drop(cache);
            state.chat.emit(UiEvent::HarnessCatalog {});
        }
    });
}

fn claude_entry(payload: &Value) -> Option<&Value> {
    payload.get("harnesses")?.as_array()?.iter().find(|h| {
        h.get("id").and_then(Value::as_str) == Some("claude-code") && h.get("profile").is_none()
    })
}

fn entry_install_broken(entry: &Value) -> bool {
    entry.get("installBroken").and_then(Value::as_bool) == Some(true)
}

fn claude_unspawnable(payload: &Value) -> bool {
    claude_entry(payload).is_none_or(|claude| {
        entry_install_broken(claude)
            || claude.get("installed").and_then(Value::as_bool) != Some(true)
    })
}

fn payload_has_ready_claude(payload: &Value) -> bool {
    claude_entry(payload)
        .and_then(|claude| claude.get("agentReady"))
        .and_then(Value::as_bool)
        == Some(true)
}

struct HarnessSnapshot;

impl command::Command for HarnessSnapshot {
    const NAME: &'static str = "harnesses.snapshot";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses/{id}/snapshot";
    type Path = EntryPath;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<Value, ApiError> {
        let info = local::harness::detect_harness_snapshot(&id)
            .await
            .ok_or_else(|| not_found("harness"))?;
        Ok(json!(info))
    }
}

struct ListHarnesses;

impl command::Command for ListHarnesses {
    const NAME: &'static str = "harnesses.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = HarnessQuery;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        q: HarnessQuery,
    ) -> std::result::Result<Value, ApiError> {
        let mut payload = harnesses_payload(&cx.state, &q).await;
        let store = Store::open()?;
        let hidden = store.ui_state()?.hidden_agents;
        let used = store.chat_agents_used()?;
        for entry in payload["harnesses"].as_array_mut().into_iter().flatten() {
            entry["off"] = json!(local::model_routes::turned_off(entry, &hidden));
            let profile = entry["profile"]["id"].as_str();
            entry["hasChats"] = json!(used.iter().any(|(harness, used)| entry["id"]
                == harness.as_str()
                && used.as_deref() == profile));
            if entry["id"] == "opencode" && entry["profile"].is_null() {
                entry["offProviders"] = json!(local::model_routes::off_providers(entry, &hidden));
            }
            let harness = entry["id"].as_str().unwrap_or_default().to_string();
            local::model_routes::name_models(&harness, &mut entry["models"]);
            if harness == "claude-code" {
                entry["fullAccessNeedsRootConsent"] = json!(
                    local::harness::claude::full_access()
                        == local::harness::claude::FullAccess::NeedsRootConsent
                );
            }
        }
        Ok(payload)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct Empty {}

struct AllowClaudeRootFullAccess;

impl command::Command for AllowClaudeRootFullAccess {
    const NAME: &'static str = "harnesses.claude.allowRootFullAccess";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/harnesses/claude-code/root-full-access";
    type Path = ();
    type Input = ();
    type Output = Empty;
    type Error = ApiError;

    async fn handle(cx: command::Cx, (): (), (): ()) -> std::result::Result<Empty, ApiError> {
        system::settings::set_claude_root_full_access(true)
            .map_err(|e| anyhow!("could not save the full access confirmation: {e}"))?;
        cx.state.chat.emit(UiEvent::HarnessCatalog {});
        Ok(Empty {})
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct CreateAgentProfileReq {
    harness: String,
    name: String,
    icon: Option<Value>,
}

struct CreateAgentProfile;

impl command::Command for CreateAgentProfile {
    const NAME: &'static str = "agentProfiles.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/agent-profiles";
    type Path = ();
    type Input = CreateAgentProfileReq;
    type Output = CreatedId;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: CreateAgentProfileReq,
    ) -> std::result::Result<CreatedId, ApiError> {
        reject_if_moving(&cx.state)?;
        let id = tokio::task::spawn_blocking(move || {
            local::agent_profiles::create(&req.harness, &req.name, req.icon)
        })
        .await
        .map_err(|e| anyhow!("Agent account creation failed: {e}"))?
        .map_err(bad_request)?;
        cx.state.chat.emit(UiEvent::HarnessCatalog {});
        Ok(CreatedId { id })
    }
}

async fn remove_harness_install(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> std::result::Result<StatusCode, ApiError> {
    local::harness::managed::removable_key(&id).map_err(bad_request)?;
    let _data = state.data_dir_gate.lock().await;
    reject_if_moving(&state)?;
    let _setup = local::harness::managed::lock_installations()
        .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
    if !state
        .chat
        .remove_harness_install(Store::open()?, &id, async {
            let result = local::harness::managed::uninstall(&id).await;

            *state.harnesses.lock().await = None;
            state.chat.emit(UiEvent::HarnessCatalog {});

            result
        })
        .await?
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Wait for this agent’s running chats to finish or stop them, then remove it again."
                .into(),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, schemars::JsonSchema)]
struct AgentKeyPath {
    key: String,
}

struct EditAgent;

impl command::Command for EditAgent {
    const NAME: &'static str = "agents.edit";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/agents/{key}";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = AgentKeyPath;
    type Input = local::agent_profiles::Edit;
    type Output = Empty;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        AgentKeyPath { key }: AgentKeyPath,
        edit: local::agent_profiles::Edit,
    ) -> std::result::Result<Empty, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let relabels =
            tokio::task::spawn_blocking(move || local::agent_profiles::edit(&key, &edit))
                .await
                .map_err(|e| anyhow!("Agent update failed: {e}"))?
                .map_err(bad_request)?;
        if relabels {
            recheck_opencode(&state).await;
        } else {
            state.chat.emit(UiEvent::HarnessCatalog {});
        }
        Ok(Empty {})
    }
}

struct DeleteAgentProfile;

impl command::Command for DeleteAgentProfile {
    const NAME: &'static str = "agentProfiles.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/agent-profiles/{id}";
    type Path = EntryPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        reject_if_moving(&cx.state)?;
        let harness = local::agent_profiles::harness_of(&id)
            .ok_or_else(|| bad_request("Choose an existing agent account"))?;
        if let Ok(env) = local::agent_profiles::login_env(&id) {
            let bin = if harness == "claude-code" {
                local::harness::claude::find_claude()
            } else {
                local::harness::codex::find_codex()
            };
            if let Some(bin) = bin {
                let mut command = system::process::tokio_command(bin);
                if harness == "claude-code" {
                    command.args(["auth", "logout"]);
                } else {
                    command.arg("logout");
                }
                local::harness::prepare_env(&mut command);
                command
                    .envs(env)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true);
                let _ = tokio::time::timeout(std::time::Duration::from_secs(10), command.status())
                    .await;
            }
        }
        tokio::task::spawn_blocking(move || local::agent_profiles::remove(&id))
            .await
            .map_err(|e| anyhow!("Agent account removal failed: {e}"))?
            .map_err(bad_request)?;
        cx.state.chat.emit(UiEvent::HarnessCatalog {});
        Ok(OK)
    }
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct AcpHarnessInput {
    name: String,
    executable: String,
    #[serde(default)]
    arguments: Vec<String>,
}

impl AcpHarnessInput {
    fn definition(self, id: String) -> local::acp::Definition {
        local::acp::Definition {
            id,
            name: self.name,
            executable: self.executable,
            arguments: self.arguments,
            unknown: Default::default(),
        }
    }
}

struct ListAcpHarnesses;

impl command::Command for ListAcpHarnesses {
    const NAME: &'static str = "harnesses.acp.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses/acp";
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Value, ApiError> {
        Ok(json!(local::acp::definitions()))
    }
}

struct ListAcpPresets;

impl command::Command for ListAcpPresets {
    const NAME: &'static str = "harnesses.acp.presets";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/harnesses/acp/presets";
    type Path = ();
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Value, ApiError> {
        Ok(json!(local::acp::presets()))
    }
}

struct CreateAcpHarness;

impl command::Command for CreateAcpHarness {
    const NAME: &'static str = "harnesses.acp.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/harnesses/acp";
    type Path = ();
    type Input = AcpHarnessInput;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        input: AcpHarnessInput,
    ) -> std::result::Result<Value, ApiError> {
        let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
        local::acp::save(definition.clone(), true).map_err(bad_request)?;
        *cx.state.harnesses.lock().await = None;
        Ok(json!(definition))
    }
}

struct UpdateAcpHarness;

impl command::Command for UpdateAcpHarness {
    const NAME: &'static str = "harnesses.acp.update";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/harnesses/acp/{id}";
    type Path = EntryPath;
    type Input = AcpHarnessInput;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        EntryPath { id }: EntryPath,
        input: AcpHarnessInput,
    ) -> std::result::Result<Value, ApiError> {
        let definition = input.definition(id);
        local::acp::save(definition.clone(), false).map_err(bad_request)?;
        *cx.state.harnesses.lock().await = None;
        Ok(json!(definition))
    }
}

struct DeleteAcpHarness;

impl command::Command for DeleteAcpHarness {
    const NAME: &'static str = "harnesses.acp.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/harnesses/acp/{id}";
    type Path = EntryPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        EntryPath { id }: EntryPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        local::acp::remove(&id).map_err(bad_request)?;
        *cx.state.harnesses.lock().await = None;
        Ok(OK)
    }
}

struct TestAcpHarness;

impl command::Command for TestAcpHarness {
    const NAME: &'static str = "harnesses.acp.test";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/harnesses/acp/test";
    type Path = ();
    type Input = AcpHarnessInput;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        input: AcpHarnessInput,
    ) -> std::result::Result<Value, ApiError> {
        let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
        let mut result = local::acp::test_connection(&definition)
            .await
            .map_err(bad_request)?;
        result["harnessId"] = json!(local::acp::registered_definitions()
            .iter()
            .find(|registered| local::acp::same_launch(registered, &definition))
            .map(|registered| &registered.id));
        Ok(result)
    }
}

async fn harnesses_payload(state: &AppState, q: &HarnessQuery) -> Value {
    let mut payload = detected_harnesses(state, q).await;
    model_feed::annotate_models(&mut payload);
    payload
}

async fn detected_harnesses(state: &AppState, q: &HarnessQuery) -> Value {
    let retried = q.retry == Some(1) && state.claude.clear_runtime_rejection();
    if let (Some(1), Some(id)) = (q.refresh, q.harness.as_deref()) {
        if !state
            .harness_fill_in_flight
            .load(std::sync::atomic::Ordering::Acquire)
        {
            if let Some(info) = local::harness::detect_harness(id).await {
                publish_harness(state, &info).await;
            }
        }
    } else if q.refresh == Some(1) || retried {
        state.claude.reserve_auth_check();
        let harnesses = local::harness::detect_harnesses().await;
        let catalog = claude_catalog_request(&harnesses);
        let (mut payload, announce) = finish_harnesses_payload(state, harnesses, false).await;
        let cached_at = std::time::Instant::now();
        spawn_cursor_account_details(state, &mut payload, cached_at);
        *state.harnesses.lock().await = Some((cached_at, payload.clone()));
        if let Some(catalog) = catalog {
            enqueue_claude_catalog(state.clone(), cached_at, catalog);
        }
        emit_auth_announcement(state, announce);
        return payload;
    }
    let mut cache = state.harnesses.lock().await;
    if let Some((at, payload)) = cache.as_ref() {
        let auth = state.claude.auth_snapshot();
        let promotable = auth.state == local::harness::HarnessAuthState::Ready
            && !payload_has_ready_claude(payload);
        let wants_fill = payload_is_provisional(payload) || promotable;
        if at.elapsed() >= HARNESS_CACHE_TTL || (wants_fill && at.elapsed() >= FILL_RETRY_FLOOR) {
            spawn_catalog_fill(state.clone(), *at, uuid::Uuid::new_v4());
        }
        let mut out = payload.clone();
        drop(cache);
        overlay_claude_auth(&mut out, &auth);
        if let Err(error) = local::agent_profiles::reconcile(&mut out) {
            eprintln!("orx up: agent profiles: {error}");
        }
        return out;
    }
    seed_harnesses_locked(state, &mut cache).await
}

async fn publish_harness(state: &AppState, info: &local::harness::HarnessInfo) {
    let mut info = info.clone();
    apply_model_override(state, &mut info);
    if info.id == "claude-code" {
        if let Some(probe) = info.auth_observation.as_ref() {
            state.claude.observe_auth_probe(probe);
        }
    }
    let catalog = claude_catalog_request(std::slice::from_ref(&info));
    let mut cache = state.harnesses.lock().await;
    let claim = cache.is_some();
    if !claim {
        seed_harnesses_locked(state, &mut cache).await;
    }
    let Some((at, payload)) = cache.as_mut() else {
        return;
    };
    let Some(slot) = payload["harnesses"].as_array_mut().and_then(|all| {
        all.iter_mut()
            .find(|h| h["id"].as_str() == Some(info.id.as_str()) && h.get("profile").is_none())
    }) else {
        return;
    };
    *slot = json!(info);
    if claim {
        *at = std::time::Instant::now();
    }
    let cached_at = *at;
    let lookup_voided = claim
        && payload["harnesses"].as_array().is_some_and(|all| {
            all.iter()
                .any(|h| h["id"] == "cursor" && h["accountLoading"] == true)
        });
    if lookup_voided || info.id == "cursor" {
        spawn_cursor_account_details(state, payload, cached_at);
    }
    let base = payload["harnesses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry.get("profile").is_none())
        .cloned()
        .collect::<Vec<_>>();
    drop(cache);
    match local::agent_profiles::entries(&base).await {
        Ok(profiles) => {
            let mut cache = state.harnesses.lock().await;
            if let Some((at, payload)) = cache.as_mut() {
                if *at == cached_at {
                    if let Some(all) = payload["harnesses"].as_array_mut() {
                        all.retain(|entry| entry.get("profile").is_none());
                        all.extend(profiles);
                    }
                }
            }
        }
        Err(error) => eprintln!("orx up: agent profiles: {error}"),
    }
    if let Some(catalog) = catalog {
        enqueue_claude_catalog(state.clone(), cached_at, catalog);
    }
    state.chat.emit(UiEvent::HarnessCatalog {});
}

async fn seed_harnesses_locked(
    state: &AppState,
    cache: &mut Option<(std::time::Instant, Value)>,
) -> Value {
    let started = std::time::Instant::now();
    let harnesses = local::harness::detect_harnesses_snapshot().await;
    let installed = harnesses.iter().filter(|h| h.installed).count();
    let fill_id = uuid::Uuid::new_v4();
    let snapshot_ms = started.elapsed().as_millis() as u64;
    let (mut payload, _) = finish_harnesses_payload(state, harnesses, true).await;
    let cached_at = std::time::Instant::now();
    spawn_cursor_account_details(state, &mut payload, cached_at);
    *cache = Some((cached_at, payload.clone()));
    tokio::task::spawn_blocking(move || {
        crate::telemetry::harness::capture_detect(
            fill_id,
            "snapshot",
            snapshot_ms,
            None,
            installed,
            0,
        );
    });
    spawn_catalog_fill(state.clone(), cached_at, fill_id);
    payload
}

fn apply_model_override(state: &AppState, info: &mut local::harness::HarnessInfo) {
    if info.id == "opencode" {
        if let Some(model) = state.agent.model_override.as_deref() {
            local::harness::resolve_model(info, Some(model));
        }
    }
}

async fn finish_harnesses_payload(
    state: &AppState,
    harnesses: Vec<local::harness::HarnessInfo>,
    provisional: bool,
) -> (Value, Option<local::claude::AuthSnapshot>) {
    if !provisional {
        if let Some(probe) = harnesses
            .iter()
            .find(|h| h.id == "claude-code")
            .and_then(|h| h.auth_observation.as_ref())
        {
            state.claude.observe_auth_probe(probe);
        }
    }
    let mut harnesses = harnesses;
    for info in &mut harnesses {
        apply_model_override(state, info);
    }
    let mut payload = json!({ "harnesses": harnesses });
    let mut snapshot = state.claude.auth_snapshot();
    if snapshot.state == local::harness::HarnessAuthState::Ready && claude_unspawnable(&payload) {
        state.claude.defer_auth_verification(snapshot.generation);
        snapshot = state.claude.auth_snapshot();
    }
    let announce = (!provisional).then_some(snapshot.clone());
    overlay_claude_auth(&mut payload, &snapshot);
    if let Some(base) = payload["harnesses"].as_array() {
        match local::agent_profiles::entries(base).await {
            Ok(profiles) => {
                let all = payload["harnesses"].as_array_mut().unwrap();
                all.extend(profiles);
            }
            Err(error) => {
                eprintln!("orx up: agent profiles: {error}");
            }
        }
    }
    if let Err(error) = local::agent_profiles::reconcile(&mut payload) {
        eprintln!("orx up: agent profiles: {error}");
    }
    if !provisional {
        crate::telemetry::harness::capture_initial(&payload);
    }
    (payload, announce)
}

fn emit_auth_announcement(state: &AppState, announce: Option<local::claude::AuthSnapshot>) {
    if let Some(snap) = announce {
        if state.claude.claim_auth_announcement(snap.generation) {
            state.chat.emit(UiEvent::HarnessAuth {
                harness: "claude-code".to_string(),
                auth_state: snap.state,
            });
        }
    }
}

fn payload_is_provisional(payload: &Value) -> bool {
    payload["harnesses"].as_array().is_some_and(|all| {
        all.iter()
            .any(|h| h["catalogPending"].as_bool() == Some(true))
    })
}

fn spawn_cursor_account_details(
    state: &AppState,
    payload: &mut Value,
    cached_at: std::time::Instant,
) {
    let cursor = payload["harnesses"].as_array_mut().and_then(|items| {
        items.iter_mut().find(|h| {
            h["id"] == "cursor"
                && h["authenticated"] == true
                && h["catalogPending"].as_bool() != Some(true)
        })
    });
    if let Some(cursor) = cursor {
        if let Some(bin) = cursor["binPath"].as_str().map(std::path::PathBuf::from) {
            cursor["accountLoading"] = json!(true);
            let cache = state.harnesses.clone();
            tokio::spawn(async move {
                let details = local::harness::cursor::account_details(&bin).await;
                let mut cache = cache.lock().await;
                let Some((at, payload)) = cache.as_mut() else {
                    return;
                };
                if *at != cached_at {
                    return;
                }
                let Some(cursor) = payload["harnesses"]
                    .as_array_mut()
                    .and_then(|items| items.iter_mut().find(|h| h["id"] == "cursor"))
                else {
                    return;
                };
                cursor["accountLoading"] = json!(false);
                if let Some(details) = details {
                    for (source, target) in [("userEmail", "account"), ("subscriptionTier", "plan")]
                    {
                        if let Some(value) =
                            details[source].as_str().filter(|value| !value.is_empty())
                        {
                            cursor[target] = json!(value);
                        }
                    }
                }
            });
        }
    }
}

fn spawn_catalog_fill(state: AppState, snapshot_at: std::time::Instant, fill_id: uuid::Uuid) {
    if state
        .harness_fill_in_flight
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    state.claude.reserve_auth_check();
    tokio::spawn(async move {
        let _fill = FillGuard(state.harness_fill_in_flight.clone());
        let started = std::time::Instant::now();
        let mut stream = std::pin::pin!(local::harness::detect_harnesses_each());
        let mut ordered = Vec::new();
        let mut first_ready_ms = None;
        while let Some((index, mut info)) = futures::StreamExt::next(&mut stream).await {
            apply_model_override(&state, &mut info);
            if info.id == "claude-code" {
                if let Some(probe) = info.auth_observation.as_ref() {
                    state.claude.observe_auth_probe(probe);
                }
            }
            let mut published = false;
            {
                let mut cache = state.harnesses.lock().await;
                if let Some((at, payload)) = cache.as_mut() {
                    if *at == snapshot_at {
                        if let Some(slot) = payload["harnesses"].as_array_mut().and_then(|all| {
                            all.iter_mut().find(|h| {
                                h["id"].as_str() == Some(info.id.as_str())
                                    && h.get("profile").is_none()
                            })
                        }) {
                            *slot = json!(info);
                            published = true;
                        }
                    }
                }
            }
            if !published {
                ordered.push((index, info));
                continue;
            }
            state.chat.emit(UiEvent::HarnessCatalog {});
            if first_ready_ms.is_none()
                && info.agent_ready
                && (info.id != "claude-code"
                    || state.claude.auth_snapshot().state
                        == local::harness::HarnessAuthState::Ready)
            {
                first_ready_ms = Some(started.elapsed().as_millis() as u64);
            }
            ordered.push((index, info));
        }
        ordered.sort_by_key(|(index, _)| *index);
        let harnesses: Vec<local::harness::HarnessInfo> =
            ordered.into_iter().map(|(_, info)| info).collect();
        let catalog = claude_catalog_request(&harnesses);
        let (mut payload, announce) = finish_harnesses_payload(&state, harnesses, false).await;
        let installed = payload["harnesses"]
            .as_array()
            .map(|all| all.iter().filter(|h| h["installed"] == true).count())
            .unwrap_or(0);
        let ready = payload["harnesses"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|h| h["agentReady"] == true && h["catalogPending"] != true)
                    .count()
            })
            .unwrap_or(0);
        let mut catalog_at = None;
        let committed = {
            let mut cache = state.harnesses.lock().await;
            if !matches!(cache.as_ref(), Some((at, _)) if *at == snapshot_at) {
                false
            } else {
                if first_ready_ms.is_none() && ready > 0 {
                    first_ready_ms = Some(started.elapsed().as_millis() as u64);
                }
                let filled_at = std::time::Instant::now();
                spawn_cursor_account_details(&state, &mut payload, filled_at);
                *cache = Some((filled_at, payload));
                catalog_at = Some(filled_at);
                true
            }
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        tokio::task::spawn_blocking(move || {
            crate::telemetry::harness::capture_detect(
                fill_id,
                "full",
                duration_ms,
                first_ready_ms,
                installed,
                ready,
            );
        });
        if !committed {
            return;
        }
        if let (Some(catalog), Some(at)) = (catalog, catalog_at) {
            enqueue_claude_catalog(state.clone(), at, catalog);
        }
        state.chat.emit(UiEvent::HarnessCatalog {});
        emit_auth_announcement(&state, announce);
    });
}

struct FillGuard(Arc<std::sync::atomic::AtomicBool>);

impl Drop for FillGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SessionsQuery {
    project_id: Option<String>,
    scope: Option<String>,
    archived: Option<bool>,
    before_updated_at: Option<i64>,
    before_id: Option<String>,
}

fn sidebar_session_json(
    store: &Store,
    session: &StoredChatSession,
    busy: bool,
    background: Option<&Value>,
    catalog: &Value,
) -> Result<Value> {
    let mut value = local::chat::session_json_with(Some(store), session, busy);
    value["background"] = background.cloned().unwrap_or(Value::Null);
    local::chat::project_model(&mut value, session, catalog);
    value["awaitingInput"] = json!(store.chat_session_awaiting_input(&session.id, busy)?);
    value["lastTurn"] = json!(store.latest_chat_turn(&session.id)?.map(|turn| json!({
        "state": turn.state,
        "startedAt": turn.created_at,
        "errorKind": turn.error_kind,
        "error": turn.error_message,
    })));
    Ok(value)
}

fn sidebar_row_json(
    store: &Store,
    session: &StoredChatSession,
    busy: bool,
    background: Option<&Value>,
    catalog: &Value,
) -> Result<Value> {
    let mut value = sidebar_session_json(store, session, busy, background, catalog)?;
    value["lastRun"] = last_run_json(store, &session.id)?;
    Ok(value)
}

fn sidebar_totals(store: &Store) -> Result<crate::ui_event::SidebarTotals> {
    Ok(crate::ui_event::SidebarTotals {
        active: store.count_sidebar_chat_sessions(Some(false))?,
        archived: store.count_sidebar_chat_sessions(Some(true))?,
    })
}

fn sidebar_change(event: &UiEvent) -> Option<String> {
    match event {
        UiEvent::ChatSession { session } => session["id"].as_str().map(str::to_owned),
        UiEvent::ChatSessionDeleted { session_id }
        | UiEvent::ChatBusy { session_id, .. }
        | UiEvent::ChatBackground { session_id }
        | UiEvent::ChatBranch { session_id, .. } => Some(session_id.clone()),
        UiEvent::ChatMessage {
            session_id,
            message,
        } if message.parts.iter().any(|part| part.kind == "prompt") => Some(session_id.clone()),
        _ => None,
    }
}

#[derive(Default)]
struct SidebarChanges {
    chats: HashSet<String>,
    runs: HashSet<String>,
    lagged: bool,
}

impl SidebarChanges {
    fn is_empty(&self) -> bool {
        self.chats.is_empty() && self.runs.is_empty() && !self.lagged
    }

    fn chat_event(
        &mut self,
        event: std::result::Result<UiEvent, broadcast::error::RecvError>,
    ) -> bool {
        match event {
            Ok(event) => self.chats.extend(sidebar_change(&event)),
            Err(broadcast::error::RecvError::Lagged(_)) => self.lagged = true,
            Err(broadcast::error::RecvError::Closed) => return false,
        }
        true
    }

    fn run_event(
        &mut self,
        event: std::result::Result<crate::engine::bus::RunEvent, broadcast::error::RecvError>,
    ) {
        match event {
            Ok(crate::engine::bus::RunEvent::Changed { run_id, .. }) => {
                self.runs.insert(run_id);
            }
            Err(broadcast::error::RecvError::Lagged(_)) => self.lagged = true,
            _ => {}
        }
    }
}

async fn publish_sidebar_rows(
    state: AppState,
    mut events: broadcast::Receiver<UiEvent>,
    mut runs: broadcast::Receiver<crate::engine::bus::RunEvent>,
) {
    loop {
        let mut changes = SidebarChanges::default();
        while changes.is_empty() {
            tokio::select! {
                event = events.recv() => if !changes.chat_event(event) { return },
                event = runs.recv() => changes.run_event(event),
            }
        }
        let window = tokio::time::sleep(system::config::paced(Duration::from_millis(50)));
        tokio::pin!(window);
        loop {
            tokio::select! {
                _ = &mut window => break,
                event = events.recv() => if !changes.chat_event(event) { return },
                event = runs.recv() => changes.run_event(event),
            }
        }
        let _data_dir_guard = state.data_dir_gate.lock().await;
        if changes.lagged {
            state.chat.emit(UiEvent::ResyncRequired {});
            continue;
        }
        let busy = state.chat.busy_sessions().await;
        let background = match state.chat.waiting_on().await {
            Ok(background) => background,
            Err(error) => {
                eprintln!(
                    "orx up: could not read chats' background work for the sidebar: {error:#}"
                );
                state.chat.emit(UiEvent::ResyncRequired {});
                continue;
            }
        };
        let catalog = state
            .harnesses
            .lock()
            .await
            .as_ref()
            .map(|(_, catalog)| catalog.clone())
            .unwrap_or(Value::Null);
        let batch = tokio::task::spawn_blocking(move || -> Result<UiEvent> {
            let store = Store::open()?;
            let mut chats = changes.chats;
            for run_id in &changes.runs {
                chats.extend(store.run_followers(run_id)?);
            }
            let mut climbing: Vec<String> = chats.iter().cloned().collect();
            while let Some(id) = climbing.pop() {
                if let Some(parent) = store.delegation(&id)?.parent {
                    if chats.insert(parent.clone()) {
                        climbing.push(parent);
                    }
                }
            }
            let totals = sidebar_totals(&store)?;
            let live: Vec<&str> = busy
                .iter()
                .chain(background.keys())
                .map(String::as_str)
                .collect();
            let at_work: HashSet<String> = store
                .sidebar_chat_sessions_at_work(None, &live)?
                .into_iter()
                .map(|session| session.id)
                .collect();
            let cards = chats
                .into_iter()
                .map(|id| {
                    let row = store
                        .get_sidebar_chat_session(&id)?
                        .map(|session| {
                            sidebar_row_json(
                                &store,
                                &session,
                                busy.contains(&session.id),
                                background.get(&session.id),
                                &catalog,
                            )
                        })
                        .transpose()?;
                    Ok(crate::ui_event::SidebarCard {
                        at_work: at_work.contains(&id),
                        session_id: id,
                        session: row,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(UiEvent::ChatSidebar { cards, totals })
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|batch| batch);
        match batch {
            Ok(batch) => state.chat.emit(batch),
            Err(error) => {
                eprintln!("orx up: could not read changed sidebar rows: {error:#}");
                state.chat.emit(UiEvent::ResyncRequired {});
            }
        }
    }
}

fn last_run_json(store: &Store, session_id: &str) -> Result<Value> {
    let Some(run) = store.latest_chat_run(session_id)? else {
        return Ok(Value::Null);
    };
    Ok(match ApiRun::new(store, &run) {
        Ok(run) => json!(run),
        Err(error) => {
            eprintln!(
                "orx up: could not show run {} on chat {session_id}'s card: {error:#}",
                run.id
            );
            Value::Null
        }
    })
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ChatActiveRun {
    session_id: String,
    #[schemars(with = "Value")]
    run: ApiRun,
    experiment_name: Option<String>,
}

fn chat_active_runs_json(store: &Store) -> Result<Vec<ChatActiveRun>> {
    let mut rows = Vec::new();
    for (session_id, run) in store.chat_active_runs()? {
        let experiment_name = store
            .get_local_experiment(&run.experiment_id)?
            .map(|experiment| experiment.display_name().to_string());
        rows.push(ChatActiveRun {
            session_id,
            run: ApiRun::new(store, &run)?,
            experiment_name,
        });
    }
    Ok(rows)
}

struct ChatActiveRuns;

impl command::Command for ChatActiveRuns {
    const NAME: &'static str = "chats.activeRuns";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/active-runs";
    type Path = ();
    type Input = ();
    type Output = Vec<ChatActiveRun>;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<Vec<ChatActiveRun>, ApiError> {
        Ok(chat_active_runs_json(&Store::open()?)?)
    }
}

fn chat_shown_runs_json(store: &Store) -> Result<Value> {
    let mut failed_sessions = std::collections::BTreeSet::new();
    let rows = store
        .chat_shown_runs()?
        .into_iter()
        .filter_map(|item| {
            let run = match ApiRun::new(store, &item.run) {
                Ok(run) => run,
                Err(error) => {
                    eprintln!(
                        "orx up: could not show run {} above the composer: {error:#}",
                        item.run.id
                    );
                    failed_sessions.insert(item.session_id);
                    return None;
                }
            };
            Some(json!({
                "sessionId": item.session_id,
                "run": run,
                "experimentName": item.experiment_name,
                "experimentSlug": item.experiment_slug,
                "runNo": item.run_no,
                "runCount": item.run_count,
            }))
        })
        .collect::<Vec<_>>();
    let mut watched = std::collections::HashMap::new();
    let mut rows = rows;
    for row in &mut rows {
        let Some(chat) = row["sessionId"].as_str().map(str::to_owned) else {
            continue;
        };
        if !watched.contains_key(&chat) {
            let watch = crate::engine::watch::chat_summary(store, &chat).unwrap_or_else(|error| {
                eprintln!("orx up: could not read chat {chat}'s watcher summary: {error:#}");
                Value::Null
            });
            watched.insert(chat.clone(), watch);
        }
        row["watch"] = watched[&chat].clone();
    }
    Ok(json!({ "runs": rows, "failedSessions": failed_sessions }))
}

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ChatShownRunsQuery {
    #[serde(default)]
    include_failures: bool,
}

struct ChatShownRuns;

impl command::Command for ChatShownRuns {
    const NAME: &'static str = "chats.shownRuns";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/shown-runs";
    type Path = ();
    type Input = ChatShownRunsQuery;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        (): (),
        query: ChatShownRunsQuery,
    ) -> std::result::Result<Value, ApiError> {
        blocking_api(move || {
            let mut projection = chat_shown_runs_json(&Store::open()?)?;
            Ok(if query.include_failures {
                projection
            } else {
                projection["runs"].take()
            })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ShownRunPath {
    id: String,
    run_id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct Dismissed {
    dismissed: bool,
}

struct DismissShownRun;

impl command::Command for DismissShownRun {
    const NAME: &'static str = "chats.dismissShownRun";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/shown-runs/{run_id}/dismiss";
    type Path = ShownRunPath;
    type Input = ();
    type Output = Dismissed;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        ShownRunPath {
            id: session_id,
            run_id,
        }: ShownRunPath,
        (): (),
    ) -> std::result::Result<Dismissed, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            if store.get_chat_session(&session_id)?.is_none() {
                return Err(not_found("chat"));
            }
            local::resolve::resolve_run(&store, &run_id)?;
            match store.dismiss_chat_run(&session_id, &run_id)? {
                store::RunDismissal::Dismissed => Ok(Dismissed { dismissed: true }),
                store::RunDismissal::NotAssociated => Err(not_found("run in this chat")),
                store::RunDismissal::Refused(reason) => {
                    Err(ApiError(StatusCode::CONFLICT, reason.into()))
                }
            }
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SessionPath {
    id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SessionReply {
    session: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SidebarCursor {
    updated_at: i64,
    id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
enum ChatSessionList {
    Sidebar {
        sessions: Vec<Value>,
        next: Option<SidebarCursor>,
        total: i64,
        totals: crate::ui_event::SidebarTotals,
    },
    Sessions {
        sessions: Vec<Value>,
    },
}

struct ListChatSessions;

impl command::Command for ListChatSessions {
    const NAME: &'static str = "chats.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions";
    type Path = ();
    type Input = SessionsQuery;
    type Output = ChatSessionList;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        q: SessionsQuery,
    ) -> std::result::Result<ChatSessionList, ApiError> {
        let state = cx.state;
        let catalog = state
            .harnesses
            .lock()
            .await
            .as_ref()
            .map(|(_, catalog)| catalog.clone())
            .unwrap_or(Value::Null);
        let store = Store::open()?;
        if q.scope.as_deref() == Some("sidebar") {
            let before = match (q.before_updated_at, q.before_id.as_deref()) {
                (Some(at), Some(id)) => Some((at, id)),
                (None, None) => None,
                _ => return Err(bad_request("both cursor fields are required")),
            };
            let mut sessions = store.list_sidebar_chat_sessions(q.archived, before)?;
            let has_more = sessions.len() > 50;
            sessions.truncate(50);
            let next = sessions
                .last()
                .filter(|_| has_more)
                .map(|session| SidebarCursor {
                    updated_at: session.updated_at,
                    id: session.id.clone(),
                });
            let busy = state.chat.busy_sessions().await;
            let background = state.chat.waiting_on().await?;
            if before.is_none() {
                let live: Vec<&str> = busy
                    .iter()
                    .chain(background.keys())
                    .map(String::as_str)
                    .collect();
                for session in store.sidebar_chat_sessions_at_work(q.archived, &live)? {
                    if !sessions.iter().any(|listed| listed.id == session.id) {
                        sessions.push(session);
                    }
                }
            }
            let sessions: Vec<Value> = sessions
                .iter()
                .map(|session| {
                    sidebar_row_json(
                        &store,
                        session,
                        busy.contains(&session.id),
                        background.get(&session.id),
                        &catalog,
                    )
                })
                .collect::<Result<_>>()?;
            return Ok(ChatSessionList::Sidebar {
                sessions,
                next,
                total: store.count_sidebar_chat_sessions(q.archived)?,
                totals: sidebar_totals(&store)?,
            });
        }
        let sessions = match (q.project_id.as_deref(), q.scope.as_deref()) {
            (Some(project_id), _) => store.list_chat_sessions_by_project(project_id)?,
            (None, Some("all")) => store.list_all_chat_sessions()?,
            (None, _) => return Err(bad_request("projectId or scope=all is required")),
        };
        let busy = state.chat.busy_sessions().await;
        let background = state.chat.waiting_on().await?;
        let sessions: Vec<Value> = sessions
            .iter()
            .map(|s| {
                sidebar_session_json(
                    &store,
                    s,
                    busy.contains(&s.id),
                    background.get(&s.id),
                    &catalog,
                )
            })
            .collect::<Result<_>>()?;
        Ok(ChatSessionList::Sessions { sessions })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CreateChatSessionReq {
    profile: Option<String>,
    project_id: String,
    harness: Option<String>,
    model: Option<String>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    #[serde(default)]
    plan_mode: bool,
    reasoning_level: Option<String>,
    #[serde(default)]
    disabled_lit_sources: Option<Vec<String>>,
}

async fn selected_chat_model(
    state: &AppState,
    harness: &str,
    profile: Option<&str>,
    model: Option<&str>,
) -> Result<Option<String>> {
    let payload = harnesses_payload(state, &HarnessQuery::default()).await;
    local::harness::selected_model(&payload, harness, profile, model)
}

fn new_chat_settings(
    project_id: String,
    preferences: store::StoredUiState,
    catalog: &Value,
) -> Result<CreateChatSessionReq> {
    let harnesses = catalog
        .get("harnesses")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("OpenResearch could not load New Chat settings."))?;
    let saved = preferences.preferred_agent;
    let selected = match saved.as_ref() {
        Some(saved) => harnesses.iter().find(|h| {
            h.get("id").and_then(Value::as_str) == Some(&saved.harness)
                && h.get("profile")
                    .and_then(|p| p.get("id"))
                    .and_then(Value::as_str)
                    == saved.profile.as_deref()
        }),
        None => harnesses.iter().find(|h| {
            h.get("agentReady").and_then(Value::as_bool) == Some(true)
                && h["defaultModel"].is_string()
        }),
    }
    .ok_or_else(|| {
        anyhow!("Your New Chat agent is unavailable. Select an available agent in New Chat.")
    })?;
    if selected.get("agentReady").and_then(Value::as_bool) != Some(true) {
        return Err(anyhow!("Your New Chat agent is unavailable. Check its installation and sign-in in OpenResearch."));
    }
    let string = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_string);
    let harness = string(selected.get("id"));
    let models = selected.get("models").and_then(Value::as_array);
    let model = saved
        .as_ref()
        .and_then(|s| s.model.clone())
        .filter(|model| local::harness::concrete_model(model))
        .or_else(|| string(selected.get("defaultModel")));
    let metadata = models.and_then(|models| {
        models
            .iter()
            .find(|m| m.get("id").and_then(Value::as_str) == model.as_deref())
    });
    let options = selected.get("options");
    let choices = metadata
        .and_then(|m| m.get("reasoningLevels"))
        .or_else(|| options.and_then(|o| o.get("reasoningLevels")))
        .and_then(Value::as_array);
    let has = |choices: Option<&Vec<Value>>, id: &str| {
        choices.is_some_and(|choices| {
            choices
                .iter()
                .any(|c| c.get("id").and_then(Value::as_str) == Some(id))
        })
    };
    let model_default = string(metadata.and_then(|m| m.get("defaultReasoningLevel")));
    let default_reasoning = model_default
        .filter(|id| has(choices, id))
        .or_else(|| has(choices, "default").then(|| "default".to_string()))
        .or_else(|| string(options.and_then(|o| o.get("defaultReasoningLevel"))))
        .or_else(|| string(choices.and_then(|c| c.first()).and_then(|c| c.get("id"))));
    let reasoning_level = if choices.is_none_or(Vec::is_empty) {
        Some("default".to_string())
    } else {
        saved
            .as_ref()
            .and_then(|s| s.reasoning_level.clone())
            .filter(|id| has(choices, id))
            .or(default_reasoning)
    };
    let tiers = metadata
        .and_then(|m| m.get("serviceTiers"))
        .and_then(Value::as_array);
    let service_tier = if harness.as_deref() == Some("codex") && tiers.is_some() {
        Some(
            saved
                .as_ref()
                .and_then(|s| s.service_tier.clone())
                .filter(|id| id == "default" || has(tiers, id))
                .unwrap_or_else(|| "default".to_string()),
        )
    } else {
        None
    };
    let permission_mode = match saved.as_ref() {
        Some(saved) => saved.permission_mode.clone(),
        None => string(options.and_then(|o| o.get("defaultPermissionMode"))),
    };
    Ok(CreateChatSessionReq {
        profile: string(selected.get("profile").and_then(|p| p.get("id"))),
        project_id,
        harness,
        model,
        service_tier,
        permission_mode,
        plan_mode: false,
        reasoning_level,
        disabled_lit_sources: None,
    })
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ChatSessionDetail {
    session: Value,
    reported_model: Option<String>,
}

struct GetChatSession;

impl command::Command for GetChatSession {
    const NAME: &'static str = "chats.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = SessionPath;
    type Input = ();
    type Output = ChatSessionDetail;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<ChatSessionDetail, ApiError> {
        let (session, reported_model) = {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let reported_model = store.last_reported_chat_model(&id)?;
            (
                session,
                reported_model.map(|model| crate::local::model_routes::canonical(&model)),
            )
        };
        let busy = cx.state.chat.is_busy(&id).await;
        Ok(ChatSessionDetail {
            session: cx.state.chat.session_json(&session, busy).await,
            reported_model,
        })
    }
}

struct ChatReport;

impl command::Command for ChatReport {
    const NAME: &'static str = "chats.report";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/report";
    type Path = SessionPath;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<Value, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            Ok(crate::engine::watch::report::report_json(&store, &id)?)
        })
        .await
    }
}

struct RefreshChatReport;

impl command::Command for RefreshChatReport {
    const NAME: &'static str = "chats.report.refresh";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/refresh";
    type Path = SessionPath;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<Value, ApiError> {
        let state = cx.state;
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::engine::watch::report::retry(&state.chat, &store, &chat)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ReportReadReq {
    version: i64,
}

struct MarkChatReportRead;

impl command::Command for MarkChatReportRead {
    const NAME: &'static str = "chats.report.markRead";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/read";
    type Path = SessionPath;
    type Input = ReportReadReq;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: ReportReadReq,
    ) -> std::result::Result<Value, ApiError> {
        let state = cx.state;
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::engine::watch::report::mark_read(&state.chat, &store, &id, req.version)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ReportEnabledReq {
    enabled: bool,
}

struct SetChatReportEnabled;

impl command::Command for SetChatReportEnabled {
    const NAME: &'static str = "chats.report.setEnabled";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/enabled";
    type Path = SessionPath;
    type Input = ReportEnabledReq;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: ReportEnabledReq,
    ) -> std::result::Result<Value, ApiError> {
        let state = cx.state;
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            crate::engine::watch::report::set_enabled(&state.chat, &store, &chat, req.enabled)?
                .map_err(|why| ApiError(StatusCode::CONFLICT, why))
        })
        .await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct ReportRoute {
    harness: String,
    profile: Option<String>,
    model: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct ReportRoutes {
    models: Vec<ReportRoute>,
}

struct ChatReportModels;

impl command::Command for ChatReportModels {
    const NAME: &'static str = "chats.report.models";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/models";
    type Path = SessionPath;
    type Input = ();
    type Output = ReportRoutes;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<ReportRoutes, ApiError> {
        let catalog = harnesses_payload(&cx.state, &HarnessQuery::default()).await;
        blocking_api(move || {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let models = report_routes(&store, &catalog)?
                .into_iter()
                .map(|route| ReportRoute {
                    harness: route.harness,
                    profile: route.profile,
                    model: route.model,
                })
                .collect();
            Ok(ReportRoutes { models })
        })
        .await
    }
}

fn report_routes(
    store: &Store,
    catalog: &Value,
) -> std::result::Result<Vec<crate::engine::watch::WatchRoute>, ApiError> {
    crate::engine::watch::watch_routes(catalog, &store.ui_state()?)?.ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "orx is still reading which models your agents offer. Try again in a moment.".into(),
        )
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ReportModelReq {
    #[serde(default)]
    same: bool,
    harness: Option<String>,
    profile: Option<String>,
    model: Option<String>,
}

struct SetChatReportModel;

impl command::Command for SetChatReportModel {
    const NAME: &'static str = "chats.report.setModel";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/report/model";
    type Path = SessionPath;
    type Input = ReportModelReq;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: ReportModelReq,
    ) -> std::result::Result<Value, ApiError> {
        let state = cx.state;
        let pick = match (req.same, req.harness, req.model) {
            (true, None, None) => None,
            (false, Some(harness), Some(model)) => Some(crate::engine::watch::route_id(
                &harness,
                req.profile.as_deref(),
                &model,
            )),
            _ => {
                return Err(bad_request(
                    "Send either `same: true` or a `harness` and `model`.",
                ))
            }
        };
        let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
        blocking_api(move || {
            let store = Store::open()?;
            let chat = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let routes = report_routes(&store, &catalog)?;
            crate::engine::watch::check_pick(&chat, pick.as_deref(), &routes)
                .map_err(bad_request)?;
            store.set_chat_watch_route(&chat.id, pick.as_deref())?;
            crate::engine::watch::remember_routes(&catalog);
            Ok(crate::engine::watch::report::picked_model(
                &state.chat,
                &store,
                &chat.id,
            )?)
        })
        .await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SessionExperimentRow {
    #[schemars(with = "Value")]
    experiment: store::LocalExperiment,
    project_name: String,
    current_run: Option<Value>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SessionExperiments {
    experiments: Vec<SessionExperimentRow>,
}

struct ChatSessionExperiments;

impl command::Command for ChatSessionExperiments {
    const NAME: &'static str = "chats.experiments";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/experiments";
    type Path = SessionPath;
    type Input = ();
    type Output = SessionExperiments;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<SessionExperiments, ApiError> {
        let store = Store::open()?;
        store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let experiments = store
            .list_experiments_by_chat_session(&id)?
            .into_iter()
            .map(|row| {
                let current_run = row
                    .current_run
                    .map(|run| {
                        let mut value = serde_json::to_value(ApiRun::new(&store, &run)?)?;
                        value["cancelRequested"] = json!(run.cancel_requested);
                        value["endedAt"] = json!(run.ended_at);
                        Ok::<_, system::error::Error>(value)
                    })
                    .transpose()?;

                Ok(SessionExperimentRow {
                    experiment: row.experiment,
                    project_name: row.project_name,
                    current_run,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        Ok(SessionExperiments { experiments })
    }
}

struct CreateChatSession;

impl command::Command for CreateChatSession {
    const NAME: &'static str = "chats.create";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions";
    type Path = ();
    type Input = CreateChatSessionReq;
    type Output = SessionReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        mut req: CreateChatSessionReq,
    ) -> std::result::Result<SessionReply, ApiError> {
        let state = cx.state;
        let _admission = state.admit_project(&req.project_id)?;
        let store = Store::open()?;
        let project = local::resolve::resolve_project(&store, &req.project_id)?;
        let _scratch_guard = if project.is_unnamed_scratch() {
            let guard = state.project_creation_lock.clone().lock_owned().await;
            if !store.list_chat_sessions_by_project(&project.id)?.is_empty() {
                req.project_id = local::projects::scratch_project(&store)?.id;
            }
            Some(guard)
        } else {
            None
        };
        let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
        if req.harness.is_none() {
            if let Some(profile) = req.profile.as_deref() {
                req.harness = Some(
                    local::agent_profiles::harness_of(profile)
                        .ok_or_else(|| bad_request("Choose an existing agent account"))?
                        .to_string(),
                );
            }
        }
        if req.harness.is_none() {
            let mut preferences = store.ui_state()?;
            let project = store.project_settings(&req.project_id)?;
            let pinned = project.agent;
            let from_project = pinned.is_some();
            if pinned.is_some() {
                preferences.preferred_agent = pinned;
            }
            let disabled_lit_sources = req.disabled_lit_sources.take();
            req = new_chat_settings(req.project_id, preferences, &catalog).map_err(|error| {
                if from_project {
                    bad_request("This project's agent for new chats is unavailable. Check its installation and sign-in, or choose another agent in Project settings.")
                } else {
                    bad_request(error)
                }
            })?;
            req.disabled_lit_sources = disabled_lit_sources;
        }
        let harness = req
            .harness
            .ok_or_else(|| bad_request("no agent selected"))?;
        if !local::harness::is_chat_harness(&harness) {
            return Err(bad_request(format!("unknown harness: {harness}")));
        }
        let nonempty = |s: Option<String>| s.filter(|v| !v.trim().is_empty());
        let permission_mode = nonempty(req.permission_mode);
        let service_tier = nonempty(req.service_tier);
        if permission_mode
            .as_deref()
            .is_some_and(|mode| local::harness::permission_mode_for(&harness, mode).is_none())
        {
            return Err(bad_request(
                "invalid permission mode for the selected agent",
            ));
        }
        if service_tier
            .as_deref()
            .is_some_and(|tier| local::harness::service_tier_for(&harness, tier).is_none())
        {
            return Err(bad_request("invalid speed for the selected agent"));
        }
        if req.plan_mode && !local::harness::supports_command_plan(&harness) {
            return Err(bad_request("this agent activates Plan through permissions"));
        }
        if let Some(id) = &req.profile {
            local::agent_profiles::home(id, &harness).map_err(bad_request)?;
        }
        let model = local::harness::selected_model(
            &catalog,
            &harness,
            req.profile.as_deref(),
            req.model.as_deref(),
        )
        .map_err(bad_request)?;
        let disabled_lit_sources = req
            .disabled_lit_sources
            .map(project_settings::lit_sources)
            .transpose()
            .map_err(bad_request)?;
        let session = StoredChatSession {
            profile_id: req.profile,
            id: format!("chat_{}", uuid::Uuid::new_v4()),
            project_id: req.project_id,
            harness,
            native_session_id: None,
            native_fork_at: None,
            title: None,
            title_source: None,
            model,
            service_tier,
            permission_mode,
            plan_mode: req.plan_mode,
            plan_reset_pending: false,
            reasoning_level: nonempty(req.reasoning_level),
            archived: false,
            context_usage_json: None,
            bootstrap_context: None,
            goal: None,
            active_leaf_id: None,
            side_parent_session_id: None,
            side_parent_leaf_id: None,
            created_at: now_ms(),
            updated_at: now_ms(),
        };
        store.create_chat_session(&session)?;
        if let Some(disabled) = &disabled_lit_sources {
            store.set_chat_lit_sources(&session.id, Some(disabled))?;
        }
        state.chat.emit_session(Some(session.clone())).await;
        Ok(SessionReply {
            session: state.chat.session_json(&session, false).await,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct NativeChatView {
    harness: &'static str,
    native_id: String,
    title: Option<String>,
    cwd: Option<String>,
    updated_at: i64,
}

#[derive(Serialize, schemars::JsonSchema)]
struct NativeChats {
    chats: Vec<NativeChatView>,
}

struct ListNativeChats;

impl command::Command for ListNativeChats {
    const NAME: &'static str = "chats.native.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/native-sessions";
    type Path = ();
    type Input = ();
    type Output = NativeChats;
    type Error = ApiError;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<NativeChats, ApiError> {
        let chats = tokio::task::spawn_blocking(|| {
            let owned = Store::open()?.native_ids_outside(&[])?;
            Ok::<_, system::error::Error>(local::native_chats::list(
                &owned,
                local::native_chats::LISTING_LIMIT,
            ))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("native chat scan failed: {e}")))??;
        let chats = chats
            .into_iter()
            .map(|chat| NativeChatView {
                harness: chat.harness,
                native_id: chat.native_id,
                title: chat.title,
                cwd: chat.cwd,
                updated_at: chat.updated_at,
            })
            .collect();
        Ok(NativeChats { chats })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ImportNativeChatReq {
    project_id: String,
    harness: String,
    native_id: String,
    title: Option<String>,
}

struct ImportNativeChat;

impl command::Command for ImportNativeChat {
    const NAME: &'static str = "chats.native.import";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/native-sessions/import";
    type Path = ();
    type Input = ImportNativeChatReq;
    type Output = SessionReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: ImportNativeChatReq,
    ) -> std::result::Result<SessionReply, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        if !local::native_chats::is_importable(&req.harness) {
            return Err(bad_request("that agent's chats cannot be adopted"));
        }
        let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
        let native_model =
            local::native_chats::selection_model(&catalog, &req.harness, None, &req.native_id)?;
        let model =
            local::harness::selected_model(&catalog, &req.harness, None, native_model.as_deref())
                .map_err(bad_request)?;
        let _admission = state.admit_project(&req.project_id)?;
        let session = tokio::task::spawn_blocking(move || {
            local::chat::import_native_chat(
                &Store::open()?,
                &req.project_id,
                &req.harness,
                &req.native_id,
                req.title,
                model,
            )
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("import failed: {e}")))??;
        let session = state
            .chat
            .emit_session(Some(session))
            .await
            .ok_or_else(|| not_found("chat session"))?;
        Ok(SessionReply {
            session: state.chat.session_json(&session, false).await,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct OpenSideChatReq {
    agent: Option<store::StoredAgentSelection>,
}

struct OpenSideChat;

impl command::Command for OpenSideChat {
    const NAME: &'static str = "chats.openSide";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/side";
    type Path = SessionPath;
    type Input = OpenSideChatReq;
    type Output = SessionReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: OpenSideChatReq,
    ) -> std::result::Result<SessionReply, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        if let Some(agent) = &req.agent {
            check_agent(agent)?;
        }
        let parent = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        if parent.side_parent_session_id.is_some() {
            return Err(bad_request("a side chat cannot open its own side chat"));
        }
        let _admission = state.admit_project(&parent.project_id)?;
        harnesses_payload(&state, &HarnessQuery::default()).await;
        let session = state
            .chat
            .open_side_chat(&parent, req.agent)
            .await
            .map_err(|error| {
                if error.is::<local::harness::ModelSelectionError>() {
                    bad_request(error)
                } else {
                    ApiError::from(error)
                }
            })?;
        Ok(SessionReply {
            session: state.chat.session_json(&session, false).await,
        })
    }
}

struct DeleteChatSession;

impl command::Command for DeleteChatSession {
    const NAME: &'static str = "chats.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/chat/sessions/{id}";
    type Path = SessionPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let chat = state.chat.clone();
        let store = Store::open()?;
        let scratch = store
            .get_chat_session(&id)?
            .map(|session| store.get_local_project(&session.project_id))
            .transpose()?
            .flatten()
            .filter(store::LocalProject::is_unnamed_scratch);
        drop(store);
        tokio::spawn(async move {
            chat.delete_session(&id).await?;
            let Some(project) = scratch else {
                return Ok(());
            };
            let query = DeleteProjectQuery {
                delete_artifacts: true,
                only_unused_scratch: true,
            };
            match delete_project_inner(state, project.id.clone(), query).await {
                Ok(deleted) if !deleted.ok => {}
                Ok(deleted) => {
                    if let Some(Some(error)) = &deleted.artifacts_error {
                        eprintln!("orx up: {error}");
                    }
                    if let Err(error) = std::fs::remove_dir_all(&project.repo_path) {
                        eprintln!("orx up: could not remove {}: {error}", project.repo_path);
                    }
                }
                Err(error) => eprintln!(
                    "orx up: kept the scratch project {} after its last chat: {}",
                    project.id, error.1
                ),
            }
            Ok::<_, system::error::Error>(())
        })
        .await
        .map_err(|error| anyhow!("chat deletion task failed: {error}"))??;
        Ok(OK)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct UpdateChatSessionReq {
    agent: Option<store::StoredAgentSelection>,
    harness: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    profile: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    model: Option<Option<String>>,
    service_tier: Option<String>,
    reasoning_level: Option<String>,
    archived: Option<bool>,
    title: Option<String>,
    plan_mode: Option<bool>,
    permission_mode: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    goal: Option<Option<String>>,
    #[schemars(with = "Option<Value>")]
    autonomy: Option<serde::de::IgnoredAny>,
    notify_parent: Option<bool>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct NativeConfigurationInput {
    option_id: String,
    value: String,
}

struct SetChatConfiguration;

impl command::Command for SetChatConfiguration {
    const NAME: &'static str = "chats.configure";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/configuration";
    type Path = SessionPath;
    type Input = NativeConfigurationInput;
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        input: NativeConfigurationInput,
    ) -> std::result::Result<Value, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let store = Store::open()?;
        let session = store
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let saved = store
            .acp_session_state(&id)?
            .ok_or_else(|| bad_request("This chat is not an ACP session"))?;
        let _reservation;
        let client = match state.chat.acp.connected(&id).await {
            Ok(client) => {
                _reservation = None;
                client
            }
            Err(_) => {
                _reservation = Some(
                    local::chat::TurnGuard::claim(&state.chat, &id, None)
                        .await
                        .ok_or_else(|| {
                            bad_request(
                            "Chat is busy; try changing the option again after the turn finishes",
                        )
                        })?,
                );
                let native_id = session.native_session_id.as_deref().ok_or_else(|| {
                    bad_request("Start the conversation before changing agent options")
                })?;
                let project = local::resolve::resolve_project(&store, &session.project_id)?;
                let session_id = id.clone();
                let (cwd, _) = tokio::task::spawn_blocking(move || {
                    local::opencode::ensure_playbook(
                        &project,
                        &session_id,
                        Some(local::harness::acp::SESSION_SKILLS_DIR),
                    )
                })
                .await
                .map_err(bad_request)?
                .map_err(bad_request)?;
                let client = state
                    .chat
                    .acp
                    .get(&id, &saved.launch, &cwd)
                    .await
                    .map_err(bad_request)?;
                let mcp_servers = local::harness::acp::orx_mcp_servers(&id, state.chat.up_port())
                    .map_err(bad_request)?;
                match client.restore(native_id, &cwd, mcp_servers).await {
                    Ok(configuration) => store.set_acp_configuration(&id, &configuration)?,
                    Err(error) => {
                        state.chat.acp.stop(&id).await;
                        return Err(bad_request(error));
                    }
                }
                client.end_turn();
                client
            }
        };
        client
            .configure(&id, &input.option_id, &input.value)
            .await
            .map_err(bad_request)?;
        let session = Store::open()?.get_chat_session(&id)?;
        let session = state
            .chat
            .emit_session(session)
            .await
            .ok_or_else(|| bad_request("Chat session no longer exists"))?;
        Ok(state
            .chat
            .session_json(&session, state.chat.is_busy(&id).await)
            .await)
    }
}

fn check_agent(agent: &store::StoredAgentSelection) -> Result<(), ApiError> {
    if !local::harness::is_chat_harness(&agent.harness) {
        return Err(bad_request("Choose an available agent"));
    }
    if let Some(profile) = &agent.profile {
        local::agent_profiles::home(profile, &agent.harness).map_err(bad_request)?;
    }
    if agent
        .permission_mode
        .as_deref()
        .is_some_and(|mode| local::harness::permission_mode_for(&agent.harness, mode).is_none())
    {
        return Err(bad_request(
            "invalid permission mode for the selected agent",
        ));
    }
    if agent
        .service_tier
        .as_deref()
        .is_some_and(|tier| local::harness::service_tier_for(&agent.harness, tier).is_none())
    {
        return Err(bad_request("invalid speed for the selected agent"));
    }
    Ok(())
}

struct UpdateChatSession;

impl command::Command for UpdateChatSession {
    const NAME: &'static str = "chats.update";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/chat/sessions/{id}";
    type Path = SessionPath;
    type Input = UpdateChatSessionReq;
    type Output = SessionReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: UpdateChatSessionReq,
    ) -> std::result::Result<SessionReply, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let session = if req.agent.is_some() || req.harness.is_some() || req.profile.is_some() {
            let current = Store::open()?
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let mut selection = if let Some(agent) = req.agent {
                agent
            } else {
                let harness = req.harness.unwrap_or_else(|| current.harness.clone());
                let same_harness = harness == current.harness;
                let profile = req.profile.unwrap_or_else(|| {
                    if same_harness {
                        current.profile_id.clone()
                    } else {
                        None
                    }
                });
                let same_agent = same_harness && profile == current.profile_id;
                StoredAgentSelection {
                    profile,
                    harness,
                    model: req.model.unwrap_or_else(|| {
                        if same_agent {
                            current.model.clone()
                        } else {
                            None
                        }
                    }),
                    service_tier: req.service_tier.or_else(|| {
                        if same_harness {
                            current.service_tier.clone()
                        } else {
                            None
                        }
                    }),
                    permission_mode: req.permission_mode.or_else(|| {
                        if same_harness {
                            current.permission_mode.clone()
                        } else {
                            None
                        }
                    }),
                    reasoning_level: req.reasoning_level.or_else(|| {
                        if same_harness {
                            current.reasoning_level.clone()
                        } else {
                            None
                        }
                    }),
                }
            };
            check_agent(&selection)?;
            let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
            selection.model = local::harness::selected_model(
                &catalog,
                &selection.harness,
                selection.profile.as_deref(),
                selection.model.as_deref(),
            )
            .map_err(bad_request)?;
            state
                .chat
                .set_agent(&id, selection)
                .await
                .map_err(bad_request)?
        } else if let Some(title) = req.title {
            let title = title.trim();
            if title.is_empty() {
                return Err(bad_request("title cannot be empty"));
            }
            state
                .chat
                .set_title(&id, title)
                .await?
                .ok_or_else(|| not_found("chat session"))?
        } else if let Some(archived) = req.archived {
            if archived {
                if let Some(swarm) = Store::open()?.get_swarm_by_session(&id)? {
                    if matches!(swarm.status.as_str(), "running" | "paused") {
                        let _ = crate::local::swarm::control_swarm(
                            &state.chat,
                            &state.swarm_coordinator,
                            &swarm.id,
                            "stop",
                            Some(crate::local::swarm::ARCHIVED_REASON),
                            &crate::local::swarm::SwarmLimitChange::default(),
                        )
                        .await;
                    }
                }
            }
            let store = Store::open()?;
            store.set_chat_session_archived(&id, archived)?;
            state
                .chat
                .emit_session(store.get_chat_session(&id)?)
                .await
                .ok_or_else(|| not_found("chat session"))?
        } else if let Some(plan_mode) = req.plan_mode {
            state
                .chat
                .set_plan_mode(&id, plan_mode)
                .await?
                .ok_or_else(|| not_found("chat session"))?
        } else if let Some(goal) = req.goal {
            let goal = goal
                .map(|goal| goal.trim().to_string())
                .filter(|goal| !goal.is_empty());
            state
                .chat
                .set_goal(&id, goal.as_deref())
                .await?
                .ok_or_else(|| not_found("chat session"))?
        } else if let Some(permission_mode) = req.permission_mode {
            let harness = Store::open()?
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?
                .harness;
            if harness == "claude-code" {
                local::harness::claude::check_full_access(local::harness::permission_mode_for(
                    &harness,
                    &permission_mode,
                ))
                .map_err(bad_request)?;
            }
            state
                .chat
                .set_permission_mode(&id, &permission_mode)
                .await?
                .ok_or_else(|| not_found("chat session"))?
        } else if req.autonomy.is_some() {
            Store::open()?
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?
        } else if req.notify_parent == Some(false) {
            let store = Store::open()?;
            let parent = store.delegation(&id)?.parent;
            let session = local::chat::delegation::release_delegate(&store, &id)?
                .ok_or_else(|| not_found("chat session"))?;
            state.chat.emit_session(Some(session.clone())).await;
            if let Some(parent) = parent {
                state
                    .chat
                    .emit(UiEvent::ChatBackground { session_id: parent });
            }
            session
        } else {
            return Err(bad_request("nothing to update"));
        };
        let busy = state.chat.is_busy(&id).await;
        Ok(SessionReply {
            session: state.chat.session_json(&session, busy).await,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SubagentQuery {
    part_id: String,
}

struct ChatSubagent;

impl command::Command for ChatSubagent {
    const NAME: &'static str = "chats.subagent";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/subagent";
    type Path = SessionPath;
    type Input = SubagentQuery;
    type Output = Option<local::harness::api::WirePart>;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SessionPath { id }: SessionPath,
        query: SubagentQuery,
    ) -> std::result::Result<Option<local::harness::api::WirePart>, ApiError> {
        let session = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let mut messages = local::chat::list_messages(&id)?;
        let spawn = messages
            .iter_mut()
            .find_map(|message| {
                local::harness::api::find_part_mut(&mut message.parts, &query.part_id)
            })
            .ok_or_else(|| not_found("subagent"))?;
        Ok(local::chat::subagent::snapshot(&session, spawn)?)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct CitedPath {
    cited: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct CitedMessage {
    project_id: Option<String>,
    session_id: String,
    message_id: String,
    harness: Option<String>,
    preview: String,
}

struct CitedChatMessage;

impl command::Command for CitedChatMessage {
    const NAME: &'static str = "chats.citedMessage";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/messages/{cited}";
    type Path = CitedPath;
    type Input = ();
    type Output = CitedMessage;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        CitedPath { cited }: CitedPath,
        (): (),
    ) -> std::result::Result<CitedMessage, ApiError> {
        let store = Store::open()?;
        let message = local::chat::delegation::cited_message(&store, &cited)?
            .ok_or_else(|| not_found("message"))?;
        let source = local::chat::stored_to_wire(&message)
            .parts
            .into_iter()
            .find_map(|part| part.orx);
        let agent_chat = match &source {
            Some(source) => source.from.clone().filter(|from| from.starts_with("chat_")),
            None => (message.role == "assistant").then(|| message.session_id.clone()),
        };
        let harness = message
            .native_harness
            .clone()
            .filter(|_| message.role == "assistant")
            .or(agent_chat
                .map(|id| store.get_chat_session(&id))
                .transpose()?
                .flatten()
                .map(|session| session.harness));
        let preview =
            local::chat::delegation::preview(&local::chat::delegation::message_text(&message));
        let project_id = store
            .get_chat_session(&message.session_id)?
            .map(|session| session.project_id);
        Ok(CitedMessage {
            project_id,
            session_id: message.session_id,
            message_id: message.id,
            harness,
            preview,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ChatMessages {
    messages: Vec<local::harness::api::WireMessage>,
    queued: Vec<Value>,
    active_leaf_id: Option<String>,
}

struct ChatMessagesList;

impl command::Command for ChatMessagesList {
    const NAME: &'static str = "chats.messages";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/messages";
    type Path = SessionPath;
    type Input = ();
    type Output = ChatMessages;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<ChatMessages, ApiError> {
        let state = cx.state;
        // Messages first: these are two connections, so a turn writing between them
        // can only leave the leaf *ahead* of the list, which the client falls back on
        // safely — the other order hides a reply that is already in the list.
        let messages = local::chat::list_messages(&id)?;
        let session = Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        let queued = state.chat.queued_items(&id);
        Ok(ChatMessages {
            messages,
            queued,
            active_leaf_id: session.active_leaf_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SubmissionPath {
    id: String,
    client_id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct Submission {
    accepted: bool,
}

struct ChatSubmission;

impl command::Command for ChatSubmission {
    const NAME: &'static str = "chats.submission";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/chat/sessions/{id}/submissions/{client_id}";
    type Path = SubmissionPath;
    type Input = ();
    type Output = Submission;
    type Error = ApiError;

    async fn handle(
        _: command::Cx,
        SubmissionPath { id, client_id }: SubmissionPath,
        (): (),
    ) -> std::result::Result<Submission, ApiError> {
        let store = Store::open()?;
        if store.get_chat_session(&id)?.is_none() {
            return Err(not_found("chat session"));
        }
        Ok(Submission {
            accepted: store.has_chat_submission(&id, &client_id)?,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SendChatReq {
    text: String,
    client_turn_id: Option<String>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    model: Option<Option<String>>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    plan_mode: Option<bool>,
    reasoning_level: Option<String>,
    #[serde(default)]
    images: Vec<local::chat::ImageAttachment>,
    #[serde(default)]
    annotations: Vec<local::harness::api::TextAnnotation>,
    mode: Option<SendMode>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TakeOverChatReq {
    agent: store::StoredAgentSelection,
    #[serde(flatten)]
    message: SendChatReq,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum SendMode {
    Steer,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ShellCommandReq {
    command: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct MessageReply {
    message: local::harness::api::WireMessage,
}

struct RunShellCommand;

impl command::Command for RunShellCommand {
    const NAME: &'static str = "chats.shell";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/shell";
    type Path = SessionPath;
    type Input = ShellCommandReq;
    type Output = MessageReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: ShellCommandReq,
    ) -> std::result::Result<MessageReply, ApiError> {
        let state = cx.state;
        reject_if_stopping(&state)?;
        reject_if_moving(&state)?;
        let command = req.command.trim().to_string();
        if command.is_empty() {
            return Err(bad_request("command is required"));
        }
        if state.chat.is_busy(&id).await {
            return Err(ApiError(StatusCode::CONFLICT, "session is busy".into()));
        }
        let session_id = id.clone();
        let root = tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&session_id)?
                .ok_or_else(|| not_found("chat session"))?;
            let project = local::resolve::resolve_project(&store, &session.project_id)?;
            session_checkout_root(&store, &project, &session.id)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("shell task failed: {e}")))??;
        let message = state
            .chat
            .run_shell_command(&id, command, root)
            .await
            .map_err(ApiError::from)?;
        Ok(MessageReply { message })
    }
}

struct CompactChatSession;

impl command::Command for CompactChatSession {
    const NAME: &'static str = "chats.compact";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/compact";
    type Path = SessionPath;
    type Input = ();
    type Output = MessageReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<MessageReply, ApiError> {
        let state = cx.state;
        reject_if_stopping(&state)?;
        reject_if_moving(&state)?;
        if state.chat.is_busy(&id).await {
            return Err(ApiError(StatusCode::CONFLICT, "session is busy".into()));
        }
        let probe = id.clone();
        tokio::task::spawn_blocking(move || {
            Store::open()?
                .get_chat_session(&probe)?
                .ok_or_else(|| not_found("chat session"))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("compact task failed: {e}")))??;
        let message = state
            .chat
            .compact_session(&id)
            .await
            .map_err(ApiError::from)?;
        Ok(MessageReply { message })
    }
}

struct SendChatMessage;

impl command::Command for SendChatMessage {
    const NAME: &'static str = "chats.send";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/message";
    type Path = SessionPath;
    type Input = SendChatReq;
    type Output = Submitted;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: SendChatReq,
    ) -> std::result::Result<Submitted, ApiError> {
        submit_chat_message(cx.state, id, req, None).await
    }
}

struct TakeOverChat;

impl command::Command for TakeOverChat {
    const NAME: &'static str = "chats.takeOver";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/takeover";
    type Path = SessionPath;
    type Input = TakeOverChatReq;
    type Output = Submitted;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: TakeOverChatReq,
    ) -> std::result::Result<Submitted, ApiError> {
        submit_chat_message(cx.state, id, req.message, Some(req.agent)).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
enum Submitted {
    Turn {
        ok: bool,
        turn: local::chat::SendMessageResult,
    },
    Steered {
        ok: bool,
        steered: bool,
    },
}

async fn submit_chat_message(
    state: AppState,
    id: String,
    req: SendChatReq,
    agent: Option<store::StoredAgentSelection>,
) -> std::result::Result<Submitted, ApiError> {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    let store = Store::open()?;
    let session = store
        .get_chat_session(&id)?
        .ok_or_else(|| not_found("chat session"))?;
    let project = local::resolve::resolve_project(&store, &session.project_id)?;
    let takeover = agent
        .filter(|agent| agent.harness != session.harness || agent.profile != session.profile_id);
    let harness = takeover
        .as_ref()
        .map_or(session.harness, |agent| agent.harness.clone());
    let slash_skills = local::chat::builtin_slash_skill_names(&project, &req.text);
    let text = req.text.trim().to_string();
    let annotations = req
        .annotations
        .into_iter()
        .filter(|annotation| !annotation.text.trim().is_empty())
        .collect::<Vec<_>>();
    if text.is_empty() && req.images.is_empty() && annotations.is_empty() {
        return Err(bad_request("text is required"));
    }
    let overrides = local::chat::TurnOverrides {
        clear_model: req.model == Some(None),
        model: req.model.flatten(),
        service_tier: req.service_tier,
        permission_mode: req.permission_mode,
        permission_revision: None,
        plan_mode: req.plan_mode,
        plan_revision: None,
        reasoning_level: req.reasoning_level,
    };
    let conflict_or = |error: anyhow::Error| {
        if local::chat::is_client_turn_conflict(&error) {
            ApiError(StatusCode::CONFLICT, error.to_string())
        } else {
            ApiError::from(error)
        }
    };
    let (response, capture_message) = if let Some(mut agent) = takeover {
        check_agent(&agent)?;
        local::chat::refuse_acp_switch(&store, &id, &agent.harness).map_err(bad_request)?;
        let catalog = harnesses_payload(&state, &HarnessQuery::default()).await;
        agent.model = local::harness::selected_model(
            &catalog,
            &agent.harness,
            agent.profile.as_deref(),
            agent.model.as_deref(),
        )
        .map_err(bad_request)?;
        let result = state
            .chat
            .take_over(
                &id,
                agent,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
                None,
                true,
            )
            .await
            .map_err(conflict_or)?;
        let capture = !result.existing;
        (
            Submitted::Turn {
                ok: true,
                turn: result,
            },
            capture,
        )
    } else if matches!(req.mode, Some(SendMode::Steer)) {
        let result = state
            .chat
            .steer_message(
                &id,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
                None,
            )
            .await
            .map_err(conflict_or)?;
        match result {
            Some(turn) => {
                let capture = !turn.existing;
                (Submitted::Turn { ok: true, turn }, capture)
            }
            None => (
                Submitted::Steered {
                    ok: true,
                    steered: true,
                },
                true,
            ),
        }
    } else {
        let result = state
            .chat
            .send_message(
                &id,
                text,
                overrides,
                req.images,
                annotations,
                req.client_turn_id,
                None,
            )
            .await
            .map_err(conflict_or)?;
        let capture = !result.existing;
        (
            Submitted::Turn {
                ok: true,
                turn: result,
            },
            capture,
        )
    };
    if capture_message {
        account::telemetry::capture_chat_message_sent(&harness);
        for skill in slash_skills {
            account::telemetry::capture_skill_invoked(skill, "slash", Some(&harness));
        }
    }
    Ok(response)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct RecoverChatReq {
    action: String,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    service_tier: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    permission_mode: Option<Option<String>>,
    plan_mode: Option<bool>,
    #[serde(default, deserialize_with = "present_nullable_string")]
    #[schemars(with = "Option<String>")]
    reasoning_level: Option<Option<String>>,
}

fn present_nullable_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TurnPath {
    id: String,
    #[serde(rename = "turnId")]
    turn_id: String,
}

struct RecoverChatTurn;

impl command::Command for RecoverChatTurn {
    const NAME: &'static str = "chats.recoverTurn";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/turns/{turnId}/recover";
    type Path = TurnPath;
    type Input = RecoverChatReq;
    type Output = Submitted;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        TurnPath { id, turn_id }: TurnPath,
        req: RecoverChatReq,
    ) -> std::result::Result<Submitted, ApiError> {
        let state = cx.state;
        reject_if_stopping(&state)?;
        reject_if_moving(&state)?;
        let latest = Store::open()
            .and_then(|store| store.latest_chat_turn(&id))
            .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        if latest.is_some_and(|turn| turn.id != turn_id) {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "A later message replaced this turn.".into(),
            ));
        }
        let result = state
            .chat
            .recover_turn(
                &id,
                &turn_id,
                &req.action,
                local::chat::RecoveryOverrides {
                    model: req.model,
                    service_tier: req.service_tier,
                    permission_mode: req.permission_mode,
                    plan_mode: req.plan_mode,
                    reasoning_level: req.reasoning_level,
                },
            )
            .await
            .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
        Ok(Submitted::Turn {
            ok: true,
            turn: result,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ForkChatReq {
    message_id: String,
    text: Option<String>,
}

struct ForkChatTurn;

impl command::Command for ForkChatTurn {
    const NAME: &'static str = "chats.fork";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/fork";
    type Path = SessionPath;
    type Input = ForkChatReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: ForkChatReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        reject_if_stopping(&state)?;
        reject_if_moving(&state)?;
        let edit_text = match req.text {
            Some(text) if !text.trim().is_empty() => Some(text),
            Some(_) => return Err(bad_request("text is required")),
            None => None,
        };
        let invocation = if let Some(text) = edit_text.as_deref() {
            let store = Store::open()?;
            let session = store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            let project = local::resolve::resolve_project(&store, &session.project_id)?;
            let skills = local::chat::builtin_slash_skill_names(&project, text);
            Some((session.harness, skills))
        } else {
            None
        };
        let kind = edit_text
            .map(local::chat::ForkKind::Edit)
            .unwrap_or(local::chat::ForkKind::Retry);
        let started = state
            .chat
            .fork_turn(&id, &req.message_id, kind)
            .await
            .map_err(bad_request)?;
        if started {
            if let Some((harness, skills)) = invocation {
                account::telemetry::capture_chat_message_sent(&harness);
                for skill in skills {
                    account::telemetry::capture_skill_invoked(skill, "slash", Some(&harness));
                }
            }
        }
        Ok(OK)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SelectBranchReq {
    leaf_id: String,
}

struct SelectChatBranch;

impl command::Command for SelectChatBranch {
    const NAME: &'static str = "chats.selectBranch";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/branch";
    type Path = SessionPath;
    type Input = SelectBranchReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: SelectBranchReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        state
            .chat
            .select_branch(&id, &req.leaf_id)
            .await
            .map_err(bad_request)?;
        Ok(OK)
    }
}

async fn chat_attachment(
    Path(name): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    if !local::chat::stays_in_attachments_dir(&name) {
        return Err(bad_request("invalid attachment name"));
    }
    let (type_path, file) = tokio::task::spawn_blocking(move || {
        let path = local::chat::attachment_path(&local::chat::attachments_dir()?, &name);
        let file = std::fs::File::open(&path).map_err(|_| not_found("attachment"))?;
        let metadata = file.metadata().map_err(|_| not_found("attachment"))?;
        if !metadata.is_file() {
            return Err(not_found("attachment"));
        }
        let resolved = system::paths::canonicalize(&path).map_err(|_| not_found("attachment"))?;
        Ok((resolved.to_string_lossy().into_owned(), file))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("attachment task failed: {e}")))??;
    crate::commands::file_serve::disk_response(
        &type_path,
        file,
        local::files::presentation_for_path(&type_path),
        &method,
        &headers,
        "max-age=31536000, immutable",
    )
    .await
    .map_err(ApiError::from)
}

struct InterruptChat;

impl command::Command for InterruptChat {
    const NAME: &'static str = "chats.interrupt";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/interrupt";
    type Path = SessionPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        state.chat.interrupt_by_user(&id).await?;
        Ok(OK)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct LimitTimerReq {
    stopped: bool,
}

struct SetChatLimitTimer;

impl command::Command for SetChatLimitTimer {
    const NAME: &'static str = "chats.setLimitTimer";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/limit-timer";
    type Path = SessionPath;
    type Input = LimitTimerReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: LimitTimerReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        reject_if_stopping(&state)?;
        Store::open()?
            .get_chat_session(&id)?
            .ok_or_else(|| not_found("chat session"))?;
        state.chat.set_limit_timer(&id, req.stopped).await?;
        Ok(OK)
    }
}

struct StopAndArchiveChat;

impl command::Command for StopAndArchiveChat {
    const NAME: &'static str = "chats.stopAndArchive";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/stop-and-archive";
    type Path = SessionPath;
    type Input = ();
    type Output = Value;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        (): (),
    ) -> std::result::Result<Value, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        let chat = state.chat;
        let swarm_coordinator = state.swarm_coordinator;
        tokio::spawn(async move {
            let store = Store::open()?;
            store
                .get_chat_session(&id)?
                .ok_or_else(|| not_found("chat session"))?;
            if !chat.queued_items(&id).is_empty() {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "This chat has queued messages. Remove them, then mark it done.".into(),
                ));
            }
            chat.interrupt(&id).await?;
            let mut guard = local::chat::TurnGuard::claim(&chat, &id, None)
                .await
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::CONFLICT,
                        "The chat took on another turn. Try marking it done again.".into(),
                    )
                })?;
            chat.claude.interrupt_session(&id).await;
            chat.stop_delegates(&id).await?;

            let mut cancel_sessions = HashSet::from([id.clone()]);
            if let Some(swarm) = store.get_swarm_by_session(&id)? {
                if matches!(swarm.status.as_str(), "running" | "paused") {
                    local::swarm::control_swarm(
                        &chat,
                        &swarm_coordinator,
                        &swarm.id,
                        "stop",
                        Some(crate::local::swarm::ARCHIVED_REASON),
                        &local::swarm::SwarmLimitChange::default(),
                    )
                    .await
                    .map_err(|error| anyhow!("Could not stop swarm {}: {error}", swarm.id))?;
                }
                let fresh_swarm = store.get_swarm(&swarm.id)?.unwrap_or(swarm);
                for member in store.list_swarm_members(&fresh_swarm.id)? {
                    cancel_sessions.insert(member.session_id);
                }
                if let Some(companion_id) = fresh_swarm.companion_session_id.as_deref() {
                    cancel_sessions.insert(companion_id.to_string());
                    if companion_id != id {
                        let _ = chat.interrupt(companion_id).await;
                    }
                }
            }

            let reason = format!("Cancel requested by marking chat {id} done in the dashboard.");
            for (session, run) in store.chat_active_runs()? {
                if cancel_sessions.contains(&session)
                    && run.chat_session_id.as_deref() == Some(session.as_str())
                {
                    api_v2::cancel_run(
                        &run,
                        &reason,
                        Some(&store::StopContext::by(store::StopBy::User)),
                    )
                    .await
                    .map_err(|error| {
                        anyhow!("Could not stop experiment run {}: {error}", run.id)
                    })?;
                    store.dismiss_run_notices(&run.id, &session, now_ms())?;
                }
            }
            store.set_chat_session_archived(&id, true)?;
            guard.release().await;
            let session = chat
                .emit_session(store.get_chat_session(&id)?)
                .await
                .ok_or_else(|| not_found("chat session"))?;
            Ok(chat.session_json(&session, chat.is_busy(&id).await).await)
        })
        .await
        .map_err(|error| anyhow!("Could not finish marking the chat done: {error}"))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BackgroundTaskPath {
    id: String,
    task: String,
}

struct StopBackgroundTask;

impl command::Command for StopBackgroundTask {
    const NAME: &'static str = "chats.stopBackground";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/background/{task}/stop";
    type Path = BackgroundTaskPath;
    type Input = ();
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        BackgroundTaskPath { id, task }: BackgroundTaskPath,
        (): (),
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        if !state.chat.stop_background(&id, &task).await? {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "That background task has already finished.".into(),
            ));
        }
        Ok(OK)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct QueueItemPath {
    id: String,
    #[serde(rename = "itemId")]
    item_id: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct QueueRemoved {
    ok: bool,
    removed: bool,
}

struct CancelQueuedChat;

impl command::Command for CancelQueuedChat {
    const NAME: &'static str = "chats.queue.cancel";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}";
    type Path = QueueItemPath;
    type Input = ();
    type Output = QueueRemoved;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        QueueItemPath { id, item_id }: QueueItemPath,
        (): (),
    ) -> std::result::Result<QueueRemoved, ApiError> {
        let state = cx.state;
        let removed = state.chat.cancel_queued(&id, &item_id)?;
        Ok(QueueRemoved { ok: true, removed })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct QueueRetried {
    ok: bool,
    retried: bool,
}

struct RetryQueuedChat;

impl command::Command for RetryQueuedChat {
    const NAME: &'static str = "chats.queue.retry";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}";
    type Path = QueueItemPath;
    type Input = ();
    type Output = QueueRetried;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        QueueItemPath { id, item_id }: QueueItemPath,
        (): (),
    ) -> std::result::Result<QueueRetried, ApiError> {
        let state = cx.state;
        reject_if_stopping(&state)?;
        reject_if_moving(&state)?;
        let retried = state.chat.retry_queued(&id, &item_id)?;
        if !retried {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "queued message is no longer available for retry".into(),
            ));
        }
        Ok(QueueRetried { ok: true, retried })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct QueueSteered {
    ok: bool,
    steered: bool,
}

struct SteerQueuedChat;

impl command::Command for SteerQueuedChat {
    const NAME: &'static str = "chats.queue.steer";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/queue/{itemId}/steer";
    type Path = QueueItemPath;
    type Input = ();
    type Output = QueueSteered;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        QueueItemPath { id, item_id }: QueueItemPath,
        (): (),
    ) -> std::result::Result<QueueSteered, ApiError> {
        let state = cx.state;
        reject_if_stopping(&state)?;
        reject_if_moving(&state)?;
        match state.chat.steer_queued(&id, &item_id).await? {
            local::chat::SteerQueuedOutcome::Steered => Ok(QueueSteered {
                ok: true,
                steered: true,
            }),
            local::chat::SteerQueuedOutcome::Conflict(reason) => {
                Err(ApiError(StatusCode::CONFLICT, reason.into()))
            }
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct RespondReq {
    prompt_id: String,
    #[serde(default = "default_true")]
    approve: bool,
    #[serde(default)]
    resume_mode: Option<String>,
    #[serde(default)]
    answers: Vec<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    annotations: Vec<local::harness::api::TextAnnotation>,
    #[serde(default)]
    env: Vec<local::harness::api::EnvAnswer>,
}

fn default_true() -> bool {
    true
}

struct RespondChat;

impl command::Command for RespondChat {
    const NAME: &'static str = "chats.respond";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/chat/sessions/{id}/respond";
    type Path = SessionPath;
    type Input = RespondReq;
    type Output = OkReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        SessionPath { id }: SessionPath,
        req: RespondReq,
    ) -> std::result::Result<OkReply, ApiError> {
        let state = cx.state;
        reject_if_stopping(&state)?;
        state
            .chat
            .respond(local::harness::api::PromptAnswer {
                session_id: id,
                prompt_id: req.prompt_id,
                approve: req.approve,
                resume_mode: req.resume_mode,
                answers: req.answers,
                note: req.note,
                annotations: req
                    .annotations
                    .into_iter()
                    .filter(|annotation| !annotation.text.trim().is_empty())
                    .collect(),
                from: None,
                env: req.env,
            })
            .await
            .map_err(bad_request)?;
        Ok(OK)
    }
}

async fn bridge_permission(
    State(state): State<AppState>,
    Json(req): Json<BridgePermissionReq>,
) -> ApiResult {
    let decision = state
        .chat
        .request_permission(
            &req.session_id,
            &req.token,
            &req.tool_name,
            req.tool_input,
            req.tool_use_id.as_deref(),
        )
        .await
        .map_err(bad_request)?;
    Ok(Json(serde_json::to_value(decision).map_err(bad_request)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BridgePermissionReq {
    session_id: String,
    token: String,
    tool_name: String,
    #[serde(default)]
    tool_input: Value,
    #[serde(default)]
    tool_use_id: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct AgentStatusReply {
    running: bool,
    agents: Vec<local::opencode::AgentStatus>,
}

struct AgentStatus;

impl command::Command for AgentStatus {
    const NAME: &'static str = "agent.status";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/agent/status";
    type Path = ();
    type Input = ();
    type Output = AgentStatusReply;
    type Error = ApiError;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<AgentStatusReply, ApiError> {
        let agents = cx.state.agent.status().await;
        Ok(AgentStatusReply {
            running: !agents.is_empty(),
            agents,
        })
    }
}

async fn events(State(state): State<AppState>) -> Response {
    let Ok(client) = api_v2::event_client() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let (tx, rx) = mpsc::channel::<UiEvent>(16);
    // Subscribed before the snapshot, so no run change between them is lost.
    let runs = api_v2::run_events().ok();
    let chat = tx.clone();
    tokio::spawn(async move {
        event_loop(tx, runs).await;
        drop(client);
    });
    tokio::spawn(forward_chat_events(state.chat.subscribe(), chat));
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        loop {
            let event = rx.recv().await?;
            if let Some(event) = sse_event(&event) {
                return Some((Ok::<_, Infallible>(event), rx));
            }
        }
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn forward_chat_events(
    mut chat_rx: tokio::sync::broadcast::Receiver<UiEvent>,
    tx: mpsc::Sender<UiEvent>,
) {
    loop {
        let event = tokio::select! {
            _ = tx.closed() => return,
            event = chat_rx.recv() => event,
        };
        match event {
            Ok(event) => {
                if tx.send(event).await.is_err() {
                    return;
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                if tx.send(UiEvent::ResyncRequired {}).await.is_err() {
                    break;
                }
                continue;
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        }
    }
}

#[derive(Default)]
struct EventCursor {
    projects: HashMap<String, i64>,
    experiments: HashMap<String, i64>,
    files: HashMap<String, u64>,
    runs: HashMap<String, String>,
    tailed: HashSet<String>,
    followed: HashMap<String, Box<dyn Send>>,
    log_offsets: HashMap<String, u64>,
    log_generations: HashMap<String, String>,
    chat_shown_runs: Option<Value>,
    update: Option<updates::UpdateStatus>,
    update_sampled_at: Option<std::time::Instant>,
}

const UPDATE_SAMPLE_INTERVAL: Duration = Duration::from_secs(10);

async fn event_loop(
    tx: mpsc::Sender<UiEvent>,
    mut runs: Option<tokio::sync::broadcast::Receiver<crate::engine::bus::RunEvent>>,
) {
    use crate::engine::bus::RunEvent;
    use tokio::sync::broadcast::error::RecvError;
    let period = Duration::from_millis(500);
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut cursor = EventCursor::default();
    let mut first = true;
    let mut store = None;
    loop {
        let event = if first {
            None
        } else {
            // An idle store never sends, so a failed send can't be the only
            // disconnect signal — watch the receiver side too or the loop
            // leaks per closed EventSource.
            tokio::select! {
                _ = tick.tick() => None,
                _ = tx.closed() => return,
                event = async {
                    match runs.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => std::future::pending().await,
                    }
                } => Some(event),
            }
        };
        match &event {
            Some(Ok(RunEvent::Monitor { event, .. })) => {
                if tx
                    .send(UiEvent::RunMonitor(event.as_ref().clone()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Some(Ok(RunEvent::Grew { run_id, len, .. })) => {
                let event = UiEvent::RunLog {
                    run_id: run_id.clone(),
                    data_base64: String::new(),
                    offset: *len,
                    generation: None,
                };
                if tx.send(event).await.is_err() {
                    return;
                }
                continue;
            }
            Some(Ok(RunEvent::Notices { .. } | RunEvent::FlagReview { .. })) => continue,
            Some(Err(RecvError::Closed)) => {
                runs = None;
                continue;
            }
            _ => {}
        }
        if tx.is_closed() {
            return;
        }
        let collected = tokio::task::spawn_blocking(move || {
            let opening = store.is_none();
            let connection = match store.map_or_else(Store::open, Ok) {
                Ok(connection) => connection,
                Err(error) => {
                    eprintln!("orx up: could not open the dashboard event store: {error:#}");
                    return (cursor, None, Vec::new());
                }
            };
            let mut batch = if opening || event.is_none() {
                collect_events(&connection, &mut cursor).unwrap_or_default()
            } else {
                Vec::new()
            };
            if opening || event.is_some() {
                let event = event.filter(|_| !opening).and_then(std::result::Result::ok);
                batch.extend(run_events(&connection, &mut cursor, event).unwrap_or_default());
            }
            (cursor, Some(connection), batch)
        })
        .await;
        let (next, connection, batch) = match collected {
            Ok(collected) => collected,
            Err(error) => {
                eprintln!("orx up: could not collect dashboard events: {error}");
                return;
            }
        };
        cursor = next;
        store = connection;
        first = false;
        for ev in batch {
            if tx.send(ev).await.is_err() {
                return;
            }
        }
    }
}

#[derive(Deserialize)]
struct TaggedEvent {
    event: String,
    data: Value,
}

fn sse_event(event: &UiEvent) -> Option<Event> {
    match serde_json::to_value(event).and_then(serde_json::from_value::<TaggedEvent>) {
        Ok(TaggedEvent { event, data }) => {
            Some(Event::default().event(event).data(data.to_string()))
        }
        Err(error) => {
            eprintln!("orx up: could not encode a dashboard event: {error}");
            None
        }
    }
}

fn collect_events(store: &Store, cursor: &mut EventCursor) -> Result<Vec<UiEvent>> {
    let mut out = Vec::new();

    let sampled_update = cursor
        .update_sampled_at
        .is_none_or(|at| at.elapsed() >= UPDATE_SAMPLE_INTERVAL)
        .then(|| {
            cursor.update_sampled_at = Some(std::time::Instant::now());
            updates::status()
        })
        .filter(|update| cursor.update.as_ref() != Some(update));
    if let Some(update) = &sampled_update {
        out.push(UiEvent::UpdateStatus(update.clone()));
    }

    for project in store.list_local_projects()? {
        if cursor.projects.get(&project.id) != Some(&project.updated_at) {
            cursor
                .projects
                .insert(project.id.clone(), project.updated_at);
            out.push(UiEvent::ProjectUpdated {
                project: Box::new(ProjectView::of(project.clone())),
            });
        }
        push_experiment_events(store, &project.id, cursor, &mut out)?;
        let fp = local::files::fingerprint(&project);
        if cursor.files.get(&project.id) != Some(&fp) {
            cursor.files.insert(project.id.clone(), fp);
            out.push(UiEvent::FilesUpdated {
                project_id: project.id.to_string(),
            });
        }
    }

    let mut log_budget: u64 = 2_000_000;
    let tailed: Vec<String> = cursor.tailed.iter().cloned().collect();
    for run_id in tailed {
        let delta = push_log_delta(&run_id, cursor, &mut out, &mut log_budget);
        let live = cursor
            .runs
            .get(&run_id)
            .is_some_and(|status| !is_terminal_status(status));
        if !live && !delta {
            cursor.tailed.remove(&run_id);
        }
    }
    push_chat_run_events(store, cursor, &mut out)?;
    if let Some(update) = sampled_update {
        cursor.update = Some(update);
    }
    Ok(out)
}

fn push_chat_run_events(
    store: &Store,
    cursor: &mut EventCursor,
    out: &mut Vec<UiEvent>,
) -> Result<()> {
    let shown_runs = chat_shown_runs_json(store)?;
    if cursor.chat_shown_runs.as_ref() != Some(&shown_runs) {
        out.push(UiEvent::ChatRuns {});
        cursor.chat_shown_runs = Some(shown_runs);
    }
    Ok(())
}

fn run_events(
    store: &Store,
    cursor: &mut EventCursor,
    event: Option<crate::engine::bus::RunEvent>,
) -> Result<Vec<UiEvent>> {
    use crate::engine::bus::RunEvent;
    let first = event.is_none() && cursor.runs.is_empty();
    let runs = match &event {
        None => store.list_runs(200)?,
        Some(RunEvent::Changed { run_id, .. } | RunEvent::LogCollection { run_id }) => {
            store.get_run(run_id)?.into_iter().collect()
        }
        Some(RunEvent::Host { alias, root, state }) => {
            return Ok(vec![UiEvent::HostUpdated(api_v2::host_view(
                store, alias, root, state,
            )?)])
        }
        Some(RunEvent::Monitor { run_id, .. }) => {
            let Some(run) = store.get_run(run_id)? else {
                return Ok(Vec::new());
            };
            return Ok(vec![UiEvent::RunUpdated {
                run: json!(ApiRun::new(store, &run)?),
            }]);
        }
        Some(RunEvent::Grew { .. } | RunEvent::Notices { .. } | RunEvent::FlagReview { .. }) => {
            return Ok(Vec::new())
        }
    };
    let mut out = Vec::new();
    if event.is_none() {
        for (alias, root, state) in store.host_roots()? {
            out.push(UiEvent::HostUpdated(api_v2::host_view(
                store, &alias, &root, &state,
            )?));
        }
    }
    for run in runs {
        if !cursor.runs.contains_key(&run.id) {
            let start = if first && is_terminal_status(&run.status) {
                log_size(&run.id)
            } else {
                0
            };
            cursor.log_offsets.insert(run.id.clone(), start);
        }
        cursor.runs.insert(run.id.clone(), run.status.clone());
        cursor.tailed.insert(run.id.clone());
        if crate::engine::is_engine_row(&run) && !is_terminal_status(&run.status) {
            if !cursor.followed.contains_key(&run.id) {
                if let Ok(follow) = api_v2::follow_log(&run.id) {
                    cursor.followed.insert(run.id.clone(), follow);
                }
            }
        } else {
            cursor.followed.remove(&run.id);
        }
        out.push(UiEvent::RunUpdated {
            run: json!(ApiRun::new(store, &run)?),
        });
    }
    push_chat_run_events(store, cursor, &mut out)?;
    Ok(out)
}

fn push_experiment_events(
    store: &Store,
    project_id: &str,
    cursor: &mut EventCursor,
    out: &mut Vec<UiEvent>,
) -> Result<()> {
    for exp in store.list_experiments_by_project(project_id)? {
        if cursor.experiments.get(&exp.id) != Some(&exp.updated_at) {
            cursor.experiments.insert(exp.id.clone(), exp.updated_at);
            out.push(UiEvent::ExperimentUpdated {
                experiment: json!(exp),
            });
        }
    }
    Ok(())
}

fn push_log_delta(
    run_id: &str,
    cursor: &mut EventCursor,
    out: &mut Vec<UiEvent>,
    budget: &mut u64,
) -> bool {
    let offset = *cursor.log_offsets.entry(run_id.to_owned()).or_insert(0);
    let expected = cursor.log_generations.get(run_id).map(String::as_str);
    let Ok(snapshot) = remote::ssh::service::logs::read(run_id, offset, *budget, expected) else {
        return false;
    };
    let reset = expected.is_some_and(|generation| generation != snapshot.generation)
        || snapshot.offset != offset;
    if snapshot.bytes.is_empty() && !reset {
        return false;
    }
    *budget -= snapshot.bytes.len() as u64;
    cursor.log_offsets.insert(
        run_id.to_owned(),
        snapshot.offset + snapshot.bytes.len() as u64,
    );
    cursor
        .log_generations
        .insert(run_id.to_owned(), snapshot.generation.clone());
    out.push(UiEvent::RunLog {
        run_id: run_id.to_owned(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(&snapshot.bytes),
        offset: snapshot.offset,
        generation: Some(snapshot.generation),
    });
    true
}

fn log_size(run_id: &str) -> u64 {
    remote::ssh::service::logs::read(run_id, 0, 0, None).map_or(0, |snapshot| snapshot.size)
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
