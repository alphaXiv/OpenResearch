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
use crate::ui_event::{UiEvent, UiEvents};
use crate::updates;
use crate::workspace_state::{GlobalWorkspaceState, ProjectWorkspace, WorkspaceState};
use crate::{browser, UpArgs};
use agents::commands::HarnessQuery;
use agents::opencode::host::AgentHost;
use chats::ChatHost;
use remote::gateway::RemoteSessionStatus;
use remote::host::HostDescriptor;
use store::{is_terminal_status, SshHostTest, Store, StoredAgentSelection, UiStateChanges};
use system::error::{anyhow, Context as _, Result};
use system::now_ms;

pub(crate) mod agent_tools;
pub(crate) mod announcement;
pub(crate) mod api_v2;
pub(crate) mod caller;
pub(crate) mod command;
pub(crate) mod compute_settings;
pub(crate) mod frozen;
mod gpus;
mod harness_setup;
pub(crate) mod model_feed;
mod network;
mod public_feed;
pub(crate) mod runs;
mod search;
mod system_metrics;
mod terminals;
pub(crate) mod usage;
use ::runs::run::ApiRun;
use api::ErrorBody as _;
pub(crate) use api::ProjectIdPath;
use api::{bad_request, blocking_api, not_found, ApiError, OkReply, OK};
use chats::commands::{chat_shown_runs_json, sidebar_row_json, sidebar_totals, SessionPath};
use compute_settings::*;
use projects::commands::files::{
    validated_absolute_file_path, validated_project_file_path, AbsoluteFileQuery,
    ArtifactPathQuery, ProjectFileQuery, SaveFileError, FILE_WRITE_LIMIT,
};
use projects::commands::latex::{resolve_project_tex, OverleafFileQ};
use projects::commands::settings::{
    preferred_permission_mode, stored_agent_selection, StoredAgentSelectionReq,
};
pub(crate) use projects::commands::{double_option, Done};
use projects::view::{resolve_checkout_root, session_checkout_root, ProjectView};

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
    turns::env::set_up_auth_token(token.clone());
    turns::env::set_agent_key(lineage.agent_key);
    let remote_auth = persistent_host.then(|| RemoteAuth::new(&token));
    let clock: Arc<dyn system::clock::Clock> = Arc::new(system::clock::SystemClock::new());
    let engine = Arc::new(::runs::Engine::new(Store::open()?, clock.clone()));
    let runtime = ::runs::runtime::Runtime::new(
        engine.clone(),
        clock.clone(),
        system::data_dir::data_dir(),
        Some(remote::ssh::hosts::ssh_config()),
    );
    let instance = uuid::Uuid::new_v4().to_string();
    let project_lifecycle = Arc::new(ProjectLifecycle::default());
    let data_dir_move_in_progress = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));

    let agent = agents::opencode::host::host().clone();
    agent.set_model_override(args.model.clone());
    agent.start_reaper();
    let events = UiEvents::default();
    let chat = {
        let events = events.clone();
        ChatHost::new(move |event| events.emit(event))
    };
    let harness_fill_in_flight = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let host_events: Arc<dyn agents::api::HostEvents> = Arc::new(AgentHostEvents {
        events: events.clone(),
        fill_in_flight: harness_fill_in_flight.clone(),
    });
    for harness in agents::builtin_agents() {
        harness.start(host_events.clone());
    }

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
        events,
        harnesses: chat.harnesses.clone(),
        project_lifecycle,
        project_creation_lock: Arc::new(tokio::sync::Mutex::new(())),
        operations: Default::default(),
        publication_locks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        harness_fill_in_flight,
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
        swarm_coordinator: chats::swarm::SwarmCoordinatorHandle::new(),
    };
    state.terminals.adopt(remote::keep::entries()?).await;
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
        Ok(store) => projects::recover_project_moves(&store),
        Err(error) => {
            eprintln!("orx up: could not open the store to recover project moves: {error}")
        }
    });
    if let Err(error) = recovered.await {
        eprintln!("orx up: recovering interrupted project moves stopped: {error}");
    }
    turns::adoption::adopt_kept_work(&state.chat.turns, reachable).await?;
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
        state.events.subscribe(),
        engine.bus.subscribe(),
    ));
    tokio::spawn(chats::keep_turn_leases(
        state.chat.clone(),
        state.data_dir_move_in_progress.clone(),
        state.data_dir_gate.clone(),
    ));
    tokio::spawn(chats::run_notices::watch_run_notices(
        state.chat.clone(),
        engine.bus.subscribe(),
        state.data_dir_move_in_progress.clone(),
        state.data_dir_gate.clone(),
    ));
    tokio::spawn(chats::swarm::run_coordinator(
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
    spawn_background_tasks(remote_auth.is_none());
    if !persistent_host && !args.app_window {
        spawn_restart_when_idle(state.clone());
    }
    let live_events = state.events.clone();
    projects::overleaf_live::set_event_sink(Box::new(move |event| {
        live_events.emit(match event {
            projects::overleaf_live::LiveEvent::Status { key, status } => {
                UiEvent::OverleafLive { key, status }
            }
            projects::overleaf_live::LiveEvent::Pulled {
                key,
                project_id,
                session_id,
                paths,
            } => UiEvent::OverleafPulled {
                key,
                project_id,
                session_id,
                paths,
            },
        })
    }));

    let app = router(state.clone(), api.clone(), remote_auth.clone(), reach)
        .into_make_service_with_connect_info::<SocketAddr>();
    let url = format!("http://127.0.0.1:{actual_port}");
    crate::commands::remote_host::ServerDescriptor {
        instance,
        pid: std::process::id(),
        starttime: ::runs::process::identity(std::process::id())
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
    let monitor = tokio::spawn(::runs::monitor::keep_current(engine, stop.clone()));
    let reporter = tokio::spawn(chats::report::keep_reporting(
        state.chat.clone(),
        stop.clone(),
    ));
    let watcher = tokio::spawn(::runs::watch::keep_watching(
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
    state.chat.turns.stop_admitting();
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
        agents::ONE_SHOTS.finish().await;
        state.chat.turns.hand_off().await;
    } else if explicit_stop {
        state.chat.turns.interrupt_all().await;
    } else {
        state.chat.turns.stop_for_shutdown().await;
    }
    state.opencode_signins.shutdown().await;
    state.remote_sessions.shutdown().await;
    state.terminals.shutdown().await;
    if !hand_off {
        agents::shutdown().await;
        turns::adoption::stop_kept(|_| true, "orx up stopped").await;
    }
    state.chat.turns.release_turn_leases();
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
        remote::keep::root().join("lineage.json")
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
        use remote::keep::{Liveness, Owner, Record};
        let survives = remote::keep::entries()?.into_iter().any(|entry| {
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
        let dir = remote::keep::root();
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
    events: UiEvents,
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
    opencode_signins: Arc<agents::opencode::signin::SignIns>,
    terminals: Arc<terminals::Terminals>,
    swarm_coordinator: chats::swarm::SwarmCoordinatorHandle,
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
        .route("/api/projects/{id}/file/raw", get(project_raw_file))
        .route(
            "/api/projects/{id}/file/overleaf/upload",
            get(overleaf_upload),
        )
        .route("/api/files/abs/raw", get(absolute_raw_file))
        .route("/api/projects/{id}/files/file", get(serve_artifact))
        .route("/api/projects/{id}/terminal", get(project_terminal))
        .route("/api/events", get(events))
        .route("/api/settings/ssh/connect", get(ssh_connect))
        .route("/_orx/runtime", get(local_runtime))
        .route(
            "/_orx/workspaces/{id}/{*path}",
            axum::routing::any(remote_workspace),
        )
        .route("/api/settings/openresearch/login", get(openresearch_login))
        .route("/api/settings/alphaxiv/login", get(alphaxiv_login))
        .route("/api/settings/commands/run", get(run_settings_command))
        .route("/api/harnesses/setup", get(harness_setup::connect))
        .route("/api/internal/permissions", post(bridge_permission))
        .route("/api/internal/mcp", post(agent_tools::agent_tools))
        .route("/api/chat/attachments/{*name}", get(chat_attachment));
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

fn refused(err: system::error::Error) -> ApiError {
    match ApiError::from(err) {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, message) => bad_request(message),
        error => error,
    }
}

type ApiResult = std::result::Result<Json<Value>, ApiError>;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        input: FileManagerInput,
    ) -> std::result::Result<FileManagerOutput, ApiError> {
        let locale = input.locale.unwrap_or_default();
        let name = tokio::task::spawn_blocking(move || system::editors::file_manager_name(&locale))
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
    project: ProjectView,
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
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: CompleteOnboardingReq,
    ) -> std::result::Result<OnboardingCompletion, ApiError> {
        let state = cx.state;
        reject_if_moving(&state)?;
        if !agents::is_chat_harness(&req.harness) {
            return Err(bad_request(format!("unknown agent: {}", req.harness)));
        }
        let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
        let permission_mode = nonempty(req.permission_mode);
        if permission_mode
            .as_deref()
            .is_some_and(|mode| agents::permission_mode_for(&req.harness, mode).is_none())
        {
            return Err(bad_request(
                "invalid permission mode for the selected agent",
            ));
        }
        if let Some(profile) = &req.profile {
            agents::profiles::home(profile, &req.harness).map_err(bad_request)?;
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
            project: ProjectView::of(completion.project),
            selection: completion.selection,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct Instructions {
    content: String,
    version: String,
    path: std::path::PathBuf,
}

impl Instructions {
    fn of(path: std::path::PathBuf, snapshot: chats::instructions::Snapshot) -> Self {
        Self {
            content: snapshot.content,
            version: snapshot.version,
            path,
        }
    }
}

struct GetInstructions;

impl command::Command for GetInstructions {
    const NAME: &'static str = "settings.instructions.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/instructions";
    type Path = ();
    type Input = ();
    type Output = Instructions;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<Instructions, ApiError> {
        use chats::instructions;
        let path = instructions::path();
        let snapshot = tokio::task::spawn_blocking({
            let path = path.clone();
            move || instructions::read(&path)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
        Ok(Instructions::of(path, snapshot))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SaveInstructionsReq {
    content: String,
    base_version: String,
}

struct SaveInstructions;

impl command::Command for SaveInstructions {
    const NAME: &'static str = "settings.instructions.save";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/settings/instructions";
    type Path = ();
    type Input = SaveInstructionsReq;
    type Output = Instructions;
    type Error = SaveFileError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SaveInstructionsReq,
    ) -> std::result::Result<Instructions, SaveFileError> {
        use chats::instructions;
        let path = instructions::path();
        let written = tokio::task::spawn_blocking({
            let path = path.clone();
            move || instructions::write(&path, &req.content, &req.base_version)
        })
        .await
        .map_err(|e| ApiError::from(anyhow!(e)))?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
        match written {
            Ok(saved) => Ok(Instructions::of(path, saved)),
            Err(current) => Err(SaveFileError::Changed {
                error: "Your OpenResearch instructions changed since you opened them. Your edits are kept; review the saved version before saving again.",
                current_version: Some(current.version),
                exists: current.exists,
            }),
        }
    }
}

fn project_json(p: &store::LocalProject) -> Value {
    serde_json::to_value(ProjectView::of(p.clone())).expect("ProjectView serializes")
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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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

fn default_true() -> bool {
    true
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
    let project = ::runs::resolve::resolve_project(&Store::open()?, &id)?;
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
        let scratch = projects::git::TemporaryDirectory::new("orx-share")?;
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
    let project = ::runs::resolve::resolve_project(&Store::open()?, &id)?;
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
                let scratch = projects::git::TemporaryDirectory::new("orx-share")?;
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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
pub(super) struct Operation {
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
    type Cx = command::Cx;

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
            projects::expand_path(&file).map_err(bad_request)?,
            None,
            None,
        ),
        (None, Some(shared)) => {
            let slug = account::openresearch::published_project_slug(&shared)
                .ok_or_else(|| bad_request("That is not an OpenResearch project link."))?
                .to_owned();
            let download = projects::git::TemporaryDirectory::new("orx-import")?;
            (
                download.path().join("download.orx"),
                Some(slug),
                Some(download),
            )
        }
        (None, None) => {
            let upload = projects::git::TemporaryDirectory::new("orx-import")?;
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
                let target = projects::expand_path(&target)?;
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
    type Cx = command::Cx;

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
    let project = ::runs::resolve::resolve_project(&store, &id)?;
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
        let _ = state.chat.turns.interrupt(&session.id).await;
        agents::end_session(&session.id, agents::api::EndReason::Deleted).await;
    }
    let projects = store.list_local_projects()?;
    let artifacts = projects::files::plan_project_artifact_cleanup(
        &project,
        query.delete_artifacts,
        &projects,
    )?;
    let session_ids = sessions
        .iter()
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    let swarm_dispatch = chats::swarm::lock_swarm_dispatch().await;
    let mut ending_swarms = Vec::new();
    for swarm in store.list_project_swarms(&id)? {
        if matches!(swarm.status.as_str(), "running" | "paused") {
            let members = store.list_swarm_members(&swarm.id)?.len();
            ending_swarms.push((swarm.started_at, members));
        }
    }
    let project_id = id.clone();
    tokio::task::spawn_blocking(move || {
        let native_purge = (!session_ids.is_empty())
            .then_some(|| chats::ChatHost::purge_native_history_blocking(&store, &session_ids));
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
        agents::end_session(&session.id, agents::api::EndReason::Deleted).await;
        turns::targets::cleanup_session_transcript_artifacts(&session.id);
        chats::cleanup_session_worktree(&project, &session.id);
    }
    let _ = std::fs::remove_dir(projects::git::worktrees_root(&id));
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

pub(crate) fn absolute_config_dir() -> std::path::PathBuf {
    let dir = system::config::config_dir();
    std::path::absolute(&dir).unwrap_or(dir)
}

pub(crate) type LaunchSettings = std::collections::BTreeMap<String, Option<String>>;

pub(crate) async fn launch_settings(
    args: &crate::ExpRunArgs,
) -> Result<Option<(LaunchSettings, bool)>> {
    use compute::jobs::{kubernetes, ray, slurm};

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

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct PrewarmStarterPromptsReq {
    name: String,
    paper_id: Option<String>,
    path: Option<String>,
    locale: Option<String>,
    starter_agent: Option<agents::StarterAgent>,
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
    type Cx = command::Cx;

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
        chats::starter::prewarm(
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
    prompts: Option<Vec<chats::starter::StarterPrompt>>,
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
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: StarterPromptsQuery,
    ) -> std::result::Result<StarterPrompts, ApiError> {
        let state = cx.state;
        let (project, experiment_count) = tokio::task::spawn_blocking(move || {
            let store = Store::open()?;
            let project = ::runs::resolve::resolve_project(&store, &id)?;
            let experiment_count = store.list_experiments_by_project(&project.id)?.len();
            Ok::<_, ApiError>((project, experiment_count))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("starter task failed: {e}")))??;
        let harness = q
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|h| agents::is_chat_harness(h));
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
        let agent = agents::StarterAgent {
            profile: q.profile,
            harness: harness.to_string(),
            model,
        };
        let (prompts, blank) = match chats::starter::prompts(&project, &agent, locale).await {
            chats::starter::Starter::Blank => (Some(Vec::new()), true),
            chats::starter::Starter::Generated(prompts) => (prompts, false),
        };
        Ok(StarterPrompts { prompts, blank })
    }
}

async fn overleaf_upload(Path(id): Path<String>, Query(q): Query<OverleafFileQ>) -> Response {
    let built = tokio::task::spawn_blocking(move || {
        let (_, _, full) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())
            .map_err(|e| anyhow!("{}", e.1))?;
        let payload = projects::overleaf::collect(&full)?;
        projects::overleaf::upload_form_html(&payload)
    })
    .await;
    match built {
        Ok(Ok(html)) => Html(html).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Html(format!(
                "<!doctype html><meta charset=\"utf-8\"><p>{}</p>",
                projects::overleaf::escape(&e.to_string())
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
        let project = ::runs::resolve::resolve_project(&store, &id)?;
        let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(name) = ref_name {
            let (root, _) = resolve_checkout_root(&store, &project, None)?;
            let sha = projects::git::resolve_branch_commit(&root, name)?
                .ok_or_else(|| not_found("branch"))?;
            let size =
                projects::git::file_size_at(&root, &sha, &rel)?.ok_or_else(|| not_found("file"))?;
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
    let presentation = projects::files::presentation_for_path(&type_path);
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
    let presentation = projects::files::presentation_for_path(&type_path);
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

async fn serve_artifact(
    Path(id): Path<String>,
    Query(q): Query<ArtifactPathQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let (type_path, file) = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let project = ::runs::resolve::resolve_project(&store, &id)?;
        let path = projects::files::file_path(&project, &q.path).map_err(|_| not_found("file"))?;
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
    let presentation = projects::files::presentation_for_path(&type_path);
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
    } else if !stop_agents && !state.chat.turns.stop_admitting_unless_restart_stops().await {
        Some("an agent is working that a restart would stop.")
    } else {
        None
    };
    if let Some(blocked) = blocked {
        DRAINING.store(false, Ordering::SeqCst);
        return Err(blocked);
    }
    state.chat.turns.stop_admitting();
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

    for harness in agents::managed::harnesses() {
        let auth_states: Vec<&Value> = entries
            .iter()
            .filter(|entry| {
                entry["id"].as_str().is_some_and(|id| {
                    let agent = agents::managed::key(id);
                    agent == harness || agents::managed::runtime(&agent) == Some(harness)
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
                if let Some(info) = agents::detect_harness(harness).await {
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

struct AgentHostEvents {
    events: UiEvents,
    fill_in_flight: Arc<std::sync::atomic::AtomicBool>,
}

impl agents::api::HostEvents for AgentHostEvents {
    fn auth_changed(&self, harness: &str, auth_state: agents::HarnessAuthState) {
        self.events.emit(UiEvent::HarnessAuth {
            harness: harness.to_string(),
            auth_state,
        });
    }

    fn catalog_changed(&self) {
        self.events.emit(UiEvent::HarnessCatalog {});
    }

    fn catalog_filling(&self) -> bool {
        self.fill_in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    }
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
    type Cx = command::Cx;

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

struct SetEnvVar;

impl command::Command for SetEnvVar {
    const NAME: &'static str = "settings.env.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/env";
    type Path = ();
    type Input = SetEnvVarReq;
    type Output = EnvSettings;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        req: SetEnvVarReq,
    ) -> std::result::Result<EnvSettings, ApiError> {
        let state = cx.state;
        let key = req.key.trim().to_string();
        if let Some(error) = system::shell_env::env_key_error(&key) {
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
                    ::runs::resolve::resolve_project(&store, project)?;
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
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        EnvVarKey { key }: EnvVarKey,
        scope: EnvQuery,
    ) -> std::result::Result<EnvSettings, ApiError> {
        let state = cx.state;
        if !system::shell_env::valid_env_key(&key) {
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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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

struct MoveDataDir;

#[derive(Serialize, schemars::JsonSchema)]
struct MoveStarted {
    started: bool,
}

impl command::Command for MoveDataDir {
    const NAME: &'static str = "settings.dataDir.move";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/data-dir/move";
    type Path = ();
    type Input = DataDirReq;
    type Output = MoveStarted;
    type Error = ApiError;
    type Cx = command::Cx;

    fn status(_: &MoveStarted) -> StatusCode {
        StatusCode::ACCEPTED
    }

    async fn handle(
        cx: command::Cx,
        (): (),
        req: DataDirReq,
    ) -> std::result::Result<MoveStarted, ApiError> {
        move_data_dir(cx.state, req).await
    }
}

async fn move_data_dir(
    state: AppState,
    req: DataDirReq,
) -> std::result::Result<MoveStarted, ApiError> {
    use crate::local::datadir::TargetIntent;
    use std::sync::atomic::Ordering;

    ensure_not_env_forced()?;
    let path = req.path.trim().to_string();
    if path.is_empty() {
        return Err(bad_request("path is required"));
    }

    if state
        .data_dir_move_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "A data-directory move is already in progress.".into(),
        ));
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
        return Err(ApiError(StatusCode::CONFLICT, error.to_string()));
    }
    let (move_store, move_lock) = match Store::open().and_then(|store| {
        let lock = system::data_dir::acquire_data_dir_move_lock()?;
        Ok((store, lock))
    }) {
        Ok(claim) => claim,
        Err(_) => {
            release(&state);
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Another dashboard is moving or cleaning up the data directory; retry shortly."
                    .into(),
            ));
        }
    };
    let move_claimed = move_store
        .claim_data_dir_move(&move_token, &state.chat.turns.held_turn_leases())
        .unwrap_or(false);
    if !move_claimed {
        release(&state);
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Can't move while another dashboard has an active chat turn or storage move.".into(),
        ));
    }

    let release_move_claim = |token: &str| {
        if let Ok(store) = Store::open() {
            let _ = store.release_data_dir_move(token);
        }
    };

    let busy = state.chat.turns.busy_sessions().await;
    let active_runs = tokio::task::spawn_blocking(active_run_count)
        .await
        .unwrap_or(0);
    let active_operations = state.project_lifecycle.operation_count();
    if !busy.is_empty() || active_runs > 0 || active_operations > 0 {
        release_move_claim(&move_token);
        release(&state);
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "Can't move while work is in progress ({} active chat turn(s), \
                 {active_runs} active run(s), {active_operations} project operation(s)). \
                 Finish or stop them, then retry.",
                busy.len()
            ),
        ));
    }

    let entries = match remote::keep::entries() {
        Ok(entries) => entries,
        Err(error) => {
            release_move_claim(&move_token);
            release(&state);
            return Err(ApiError::from(error));
        }
    };
    let terminals = entries
        .into_iter()
        .filter(|entry| {
            use remote::keep::{Liveness, Owner, Record};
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
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "Can't move while project terminals are open ({terminals} open). \
                 Close them, then retry."
            ),
        ));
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
            return Err(bad_request(e));
        }
        Err(e) => {
            release_move_claim(&move_token);
            release(&state);
            return Err(ApiError::from(anyhow!("validate task failed: {e}")));
        }
    }

    let lock_target = std::path::PathBuf::from(&path);
    let next_lock =
        match tokio::task::spawn_blocking(move || DashboardLock::acquire(&lock_target)).await {
            Ok(Ok(lock)) => lock,
            Ok(Err(error)) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(ApiError(StatusCode::CONFLICT, error.to_string()));
            }
            Err(error) => {
                release_move_claim(&move_token);
                release(&state);
                return Err(ApiError::from(anyhow!(
                    "dashboard lock task failed: {error}"
                )));
            }
        };

    let chat = state.chat.clone();
    let events = state.events.clone();
    chat.shutdown_harnesses().await;
    turns::adoption::stop_kept(
        |owner| !matches!(owner, Some(remote::keep::Owner::Terminal { .. })),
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
        let events_for_progress = events.clone();
        let last = std::sync::Mutex::new(0i64);
        let on_progress = move |p: MoveProgress| {
            let now = system::now_ms();
            let mut guard = last.lock().unwrap();
            let is_edge = p.copied_bytes == 0 || p.copied_bytes >= p.total_bytes;
            if is_edge || now - *guard >= 120 {
                *guard = now;
                events_for_progress.emit(UiEvent::DataDirMoveProgress(p));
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
                events.emit(UiEvent::DataDirMoveDone(outcome));
                reopen.store(true, Ordering::SeqCst);
            }
            Ok(Err(e)) => events.emit(UiEvent::DataDirMoveError {
                error: e.to_string(),
            }),
            Err(e) => events.emit(UiEvent::DataDirMoveError {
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

    Ok(MoveStarted { started: true })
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

fn git_out(args: &[&str]) -> Option<String> {
    let out = projects::git::git_command().args(args).output().ok()?;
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

fn git_settings_json(github_status: projects::github::Status) -> GitSettings {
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

fn project_defaults_json(github_status: projects::github::Status) -> ProjectDefaultsSettings {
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
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<ProjectDefaultsSettings, ApiError> {
        Ok(project_defaults_json(projects::github::status().await))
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
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        req: SetProjectDefaultsReq,
    ) -> std::result::Result<ProjectDefaultsSettings, ApiError> {
        let github_status = projects::github::status().await;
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
    type Cx = command::Cx;

    async fn handle(_: command::Cx, (): (), (): ()) -> std::result::Result<GitSettings, ApiError> {
        let github_status = projects::github::status().await;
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
    type Cx = command::Cx;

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
        let github_status = projects::github::status().await;
        tokio::task::spawn_blocking(move || {
            for (key, value) in [("user.name", name), ("user.email", email)] {
                if let Some(v) = value.filter(|v| !v.is_empty()) {
                    let ok = projects::git::git_command()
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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<updates::UpdateStatus, ApiError> {
        updates::apply_now(true).await?;
        Ok(updates::status())
    }
}

pub(crate) struct AppWindowState;
pub(crate) struct QuitAppWindow;
pub(crate) struct StopHeadlessIfIdle;

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct AppWindowBusy {
    busy: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct HeadlessStopping {
    stopping: bool,
}

impl command::Command for AppWindowState {
    const NAME: &'static str = "appWindow.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/app-window";
    type Path = ();
    type Input = ();
    type Output = AppWindowBusy;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<AppWindowBusy, ApiError> {
        if !cx.state.app_window {
            return Err(not_found("route"));
        }
        Ok(AppWindowBusy {
            busy: api_v2::busy().await?,
        })
    }
}

impl command::Command for QuitAppWindow {
    const NAME: &'static str = "appWindow.quit";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/app-window/quit";
    type Path = ();
    type Input = ();
    type Output = ();
    type Error = ApiError;
    type Cx = command::Cx;

    fn status(_: &()) -> StatusCode {
        StatusCode::NO_CONTENT
    }

    async fn handle(cx: command::Cx, (): (), (): ()) -> std::result::Result<(), ApiError> {
        if !cx.state.app_window {
            return Err(not_found("route"));
        }
        tokio::spawn(async {
            api_v2::force_stop_runs().await;
            SHUTDOWN_REQUESTED.notify_one();
        });
        Ok(())
    }
}

impl command::Command for StopHeadlessIfIdle {
    const NAME: &'static str = "headless.stopIfIdle";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/headless/stop-if-idle";
    type Path = ();
    type Input = ();
    type Output = HeadlessStopping;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<HeadlessStopping, ApiError> {
        if !cx.state.headless {
            return Err(not_found("route"));
        }
        let stopping = stop_admitting_if_idle(api_v2::installed()?).await?;
        if stopping {
            eprintln!("orx up: stopping for `orx delete`");
            SHUTDOWN_REQUESTED.notify_one();
        }
        Ok(HeadlessStopping { stopping })
    }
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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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
    type Cx = command::Cx;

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

pub(crate) struct GetUiState;

impl command::Command for GetUiState {
    const NAME: &'static str = "settings.uiState.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/ui-state";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = crate::workspace_state::UiState;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<crate::workspace_state::UiState, ApiError> {
        let state = cx.state;
        let mut preferences = Store::open()?.ui_state()?;
        if let Some(selection) = preferences.preferred_agent.as_mut() {
            if selection
                .model
                .as_deref()
                .is_none_or(|model| !agents::concrete_model(model))
            {
                if let Some((_, catalog)) = state.harnesses.lock().await.as_ref() {
                    selection.model = agents::catalog_default(
                        catalog,
                        &selection.harness,
                        selection.profile.as_deref(),
                    );
                }
            }
        }
        Ok(crate::workspace_state::UiState(preferences))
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
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        UiStateProject { id }: UiStateProject,
        (): (),
    ) -> std::result::Result<Option<WorkspaceState>, ApiError> {
        tokio::task::spawn_blocking(
            move || -> std::result::Result<Option<WorkspaceState>, ApiError> {
                let store = Store::open()?;
                ::runs::resolve::resolve_project(&store, &id)?;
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
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        UiStateProject { id }: UiStateProject,
        workspace: WorkspaceState,
    ) -> std::result::Result<WorkspaceState, ApiError> {
        workspace.validate().map_err(bad_request)?;
        tokio::task::spawn_blocking(move || -> std::result::Result<WorkspaceState, ApiError> {
            let store = Store::open()?;
            if !store.set_project_workspace_state(&id, &workspace)? {
                ::runs::resolve::resolve_project(&store, &id)?;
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

struct SetUiState;

impl command::Command for SetUiState {
    const NAME: &'static str = "settings.uiState.set";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/settings/ui-state";
    type Path = ();
    type Input = SetUiStateReq;
    type Output = crate::workspace_state::UiState;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        mut req: SetUiStateReq,
    ) -> std::result::Result<crate::workspace_state::UiState, ApiError> {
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
            agents::profiles::validate_icon(icon).map_err(bad_request)?;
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
            state.events.emit(UiEvent::HarnessCatalog {});
        }
        Ok(crate::workspace_state::UiState(saved))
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
    type Cx = command::Cx;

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

pub(crate) struct EffectiveLitSources;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisabledLitSources {
    pub(crate) disabled_lit_sources: Vec<String>,
}

impl command::Command for EffectiveLitSources {
    const NAME: &'static str = "settings.litSources.effective";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/settings/lit-sources/effective";
    const AGENT: command::Agent = command::Agent::CLI;
    type Path = ();
    type Input = ();
    type Output = DisabledLitSources;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<DisabledLitSources, ApiError> {
        let caller = cx.caller()?;
        blocking_api(move || {
            let store = Store::open()?;
            let project = local::resolve::current_project(&store, &caller)?;
            let disabled_lit_sources = local::disabled_lit_sources(
                &store,
                caller.chat_session_id.as_deref(),
                project.as_ref().map(|project| project.id.as_str()),
            )?;
            Ok(DisabledLitSources {
                disabled_lit_sources,
            })
        })
        .await
    }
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
    type Cx = command::Cx;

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
        api_v2::ComputeAction::Connect,
        api_v2::ComputeArgs {
            backend: Some(backend_name.to_owned()),
            host: Some(host.clone()),
            ..Default::default()
        },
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

struct CloseProjectTerminal;

#[derive(Deserialize, schemars::JsonSchema)]
struct TerminalPath {
    id: String,
    terminal_id: String,
}

impl command::Command for CloseProjectTerminal {
    const NAME: &'static str = "projects.terminals.close";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}/terminals/{terminal_id}";
    type Path = TerminalPath;
    type Input = ();
    type Output = Acknowledged;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        TerminalPath { id, terminal_id }: TerminalPath,
        (): (),
    ) -> std::result::Result<Acknowledged, ApiError> {
        if !cx.state.terminals.close(&id, &terminal_id).await {
            return Err(not_found("terminal"));
        }
        Ok(Acknowledged { ok: true })
    }
}

fn project_terminal_root(project_id: &str, session_id: Option<&str>) -> Result<std::path::PathBuf> {
    let store = Store::open()?;
    let project = ::runs::resolve::resolve_project(&store, project_id)?;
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
    type Output = account::alphaxiv::Me;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<account::alphaxiv::Me, ApiError> {
        account::alphaxiv::me().await.map_err(alphaxiv_error)
    }
}

#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct AlphaXivFolderList(Value);

impl schemars::JsonSchema for AlphaXivFolderList {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AlphaXivFolders".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "parentId": { "type": ["string", "null"] },
                    "paperCount": { "type": "integer" },
                },
                "required": ["id", "name", "parentId", "paperCount"],
            },
        })
    }
}

#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct AlphaXivPage(Value);

impl schemars::JsonSchema for AlphaXivPage {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AlphaXivPage".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "papers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "paperGroupId": { "type": "string" },
                            "title": { "type": "string" },
                            "authors": { "type": "array", "items": { "type": "string" } },
                            "authorCount": { "type": "integer" },
                            "url": { "type": "string" },
                        },
                        "required": ["paperGroupId", "title", "authors", "authorCount", "url"],
                    },
                },
                "nextCursor": { "type": ["string", "null"] },
            },
            "required": ["papers", "nextCursor"],
        })
    }
}

pub(crate) async fn alphaxiv_folders() -> std::result::Result<AlphaXivFolderList, ApiError> {
    account::alphaxiv::folders()
        .await
        .map(AlphaXivFolderList)
        .map_err(alphaxiv_error)
}

struct AlphaXivFolders;

impl command::Command for AlphaXivFolders {
    const NAME: &'static str = "alphaxiv.folders";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/alphaxiv/folders";
    type Path = ();
    type Input = ();
    type Output = AlphaXivFolderList;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<AlphaXivFolderList, ApiError> {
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
) -> std::result::Result<AlphaXivPage, ApiError> {
    account::alphaxiv::papers(
        query.folder.as_deref(),
        query.cursor.as_deref(),
        query.search.as_deref(),
    )
    .await
    .map(AlphaXivPage)
    .map_err(alphaxiv_error)
}

struct AlphaXivPapers;

impl command::Command for AlphaXivPapers {
    const NAME: &'static str = "alphaxiv.papers";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/alphaxiv/papers";
    type Path = ();
    type Input = AlphaXivPapersQuery;
    type Output = AlphaXivPage;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        _: command::Cx,
        (): (),
        query: AlphaXivPapersQuery,
    ) -> std::result::Result<AlphaXivPage, ApiError> {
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
    let program = if argv[0] == "zcode" && agents::acp::runtime::executable_path("zcode").is_none()
    {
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
            agents::acp::runtime::executable_path("node"),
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
        agents::acp::runtime::executable_path(argv[0])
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

async fn remote_workspace(
    State(state): State<AppState>,
    Path((id, _)): Path<(String, String)>,
    request: axum::extract::Request,
) -> axum::response::Response {
    state.remote_sessions.serve_workspace(&id, request).await
}

async fn local_runtime() -> Json<Value> {
    Json(json!({
        "kind": "local",
        "version": env!("CARGO_PKG_VERSION"),
        "buildChannel": account::telemetry::build_channel(),
    }))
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
        if let Some(info) = agents::detect_harness("opencode").await {
            publish_harness(&state, &info).await;
        }
        state.events.emit(UiEvent::HarnessCatalog {});
    });
}

const HARNESS_CACHE_TTL: Duration = Duration::from_secs(60);

const FILL_RETRY_FLOOR: Duration = Duration::from_secs(5);

fn overlay_claude_auth(payload: &mut Value, snapshot: &agents::claude::AuthSnapshot) {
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
            && agents::claude::login_eligible_state(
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
        if snapshot.state != agents::HarnessAuthState::Ready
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
    if snapshot.state == agents::HarnessAuthState::Ready {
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
        agents::claude::auth_recovery_note(snapshot.method, snapshot.provider.as_deref())
    } else {
        match snapshot.state {
            agents::HarnessAuthState::NeedsLogin => {
                if agents::claude::login_eligible_state(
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
            agents::HarnessAuthState::Unknown => {
                "Open a terminal and run `claude auth status`, then re-check this agent."
            }
            agents::HarnessAuthState::Unsupported => {
                "Update Claude Code to 2.1.211 or newer, then re-check this agent."
            }
            agents::HarnessAuthState::Ready => unreachable!(),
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

fn claude_catalog_request(harnesses: &[agents::HarnessInfo]) -> Option<ClaudeCatalogRequest> {
    let claude = harnesses
        .iter()
        .find(|h| h.id == "claude-code" && h.agent_ready)?;
    if !agents::claude::external_provider(claude.auth_method, claude.auth_provider.as_deref()) {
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
                agents::claude::external_model_catalog(request.bin, request.ultracode).await;
            let empty = models.is_empty();
            let mut cache = state.harnesses.lock().await;
            let Some((at, payload)) = cache.as_mut() else {
                continue;
            };
            if *at != cached_at {
                continue;
            }
            let auth = agents::claude::host().auth_snapshot();
            if auth.state != agents::HarnessAuthState::Ready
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
            agents::resolve_entry(claude, default_model.as_deref()).expect("harness models");
            if empty {
                claude["agentNote"] = json!(
                    "Could not load Claude Code models. Re-check this agent or update Claude Code."
                );
            } else if let Some(object) = claude.as_object_mut() {
                object.remove("agentNote");
            }
            drop(cache);
            state.events.emit(UiEvent::HarnessCatalog {});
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

async fn remove_harness_install(state: AppState, id: String) -> std::result::Result<(), ApiError> {
    agents::managed::removable_key(&id).map_err(bad_request)?;
    let _data = state.data_dir_gate.lock().await;
    reject_if_moving(&state)?;
    let _setup = agents::managed::lock_installations()
        .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
    if !state
        .chat
        .remove_harness_install(Store::open()?, &id, async {
            let result = agents::managed::uninstall(&id).await;

            *state.harnesses.lock().await = None;
            state.events.emit(UiEvent::HarnessCatalog {});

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
    Ok(())
}

async fn harnesses_payload(state: &AppState, q: &HarnessQuery) -> Value {
    let mut payload = detected_harnesses(state, q).await;
    model_feed::annotate_models(&mut payload);
    payload
}

async fn detected_harnesses(state: &AppState, q: &HarnessQuery) -> Value {
    let retried = q.retry == Some(1) && agents::claude::host().clear_runtime_rejection();
    if let (Some(1), Some(id)) = (q.refresh, q.harness.as_deref()) {
        if !state
            .harness_fill_in_flight
            .load(std::sync::atomic::Ordering::Acquire)
        {
            if let Some(info) = agents::detect_harness(id).await {
                publish_harness(state, &info).await;
            }
        }
    } else if q.refresh == Some(1) || retried {
        agents::claude::host().reserve_auth_check();
        let harnesses = agents::detect_harnesses().await;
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
        let auth = agents::claude::host().auth_snapshot();
        let promotable =
            auth.state == agents::HarnessAuthState::Ready && !payload_has_ready_claude(payload);
        let wants_fill = payload_is_provisional(payload) || promotable;
        if at.elapsed() >= HARNESS_CACHE_TTL || (wants_fill && at.elapsed() >= FILL_RETRY_FLOOR) {
            spawn_catalog_fill(state.clone(), *at, uuid::Uuid::new_v4());
        }
        let mut out = payload.clone();
        drop(cache);
        overlay_claude_auth(&mut out, &auth);
        if let Err(error) = agents::profiles::reconcile(&mut out) {
            eprintln!("orx up: agent profiles: {error}");
        }
        return out;
    }
    seed_harnesses_locked(state, &mut cache).await
}

async fn publish_harness(state: &AppState, info: &agents::HarnessInfo) {
    let mut info = info.clone();
    apply_model_override(state, &mut info);
    if info.id == "claude-code" {
        if let Some(probe) = info.auth_observation.as_ref() {
            agents::claude::host().observe_auth_probe(probe);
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
    match agents::profiles::entries(&base).await {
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
    state.events.emit(UiEvent::HarnessCatalog {});
}

async fn seed_harnesses_locked(
    state: &AppState,
    cache: &mut Option<(std::time::Instant, Value)>,
) -> Value {
    let started = std::time::Instant::now();
    let harnesses = agents::detect_harnesses_snapshot().await;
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

fn apply_model_override(state: &AppState, info: &mut agents::HarnessInfo) {
    if info.id == "opencode" {
        if let Some(model) = state.agent.model_override() {
            agents::resolve_model(info, Some(model));
        }
    }
}

async fn finish_harnesses_payload(
    state: &AppState,
    harnesses: Vec<agents::HarnessInfo>,
    provisional: bool,
) -> (Value, Option<agents::claude::AuthSnapshot>) {
    if !provisional {
        if let Some(probe) = harnesses
            .iter()
            .find(|h| h.id == "claude-code")
            .and_then(|h| h.auth_observation.as_ref())
        {
            agents::claude::host().observe_auth_probe(probe);
        }
    }
    let mut harnesses = harnesses;
    for info in &mut harnesses {
        apply_model_override(state, info);
    }
    let mut payload = json!({ "harnesses": harnesses });
    let mut snapshot = agents::claude::host().auth_snapshot();
    if snapshot.state == agents::HarnessAuthState::Ready && claude_unspawnable(&payload) {
        agents::claude::host().defer_auth_verification(snapshot.generation);
        snapshot = agents::claude::host().auth_snapshot();
    }
    let announce = (!provisional).then_some(snapshot.clone());
    overlay_claude_auth(&mut payload, &snapshot);
    if let Some(base) = payload["harnesses"].as_array() {
        match agents::profiles::entries(base).await {
            Ok(profiles) => {
                let all = payload["harnesses"].as_array_mut().unwrap();
                all.extend(profiles);
            }
            Err(error) => {
                eprintln!("orx up: agent profiles: {error}");
            }
        }
    }
    if let Err(error) = agents::profiles::reconcile(&mut payload) {
        eprintln!("orx up: agent profiles: {error}");
    }
    if !provisional {
        crate::telemetry::harness::capture_initial(&payload);
    }
    (payload, announce)
}

fn emit_auth_announcement(state: &AppState, announce: Option<agents::claude::AuthSnapshot>) {
    if let Some(snap) = announce {
        if agents::claude::host().claim_auth_announcement(snap.generation) {
            state.events.emit(UiEvent::HarnessAuth {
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
                let details = agents::cursor::account_details(&bin).await;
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
    agents::claude::host().reserve_auth_check();
    tokio::spawn(async move {
        let _fill = FillGuard(state.harness_fill_in_flight.clone());
        let started = std::time::Instant::now();
        let mut stream = std::pin::pin!(agents::detect_harnesses_each());
        let mut ordered = Vec::new();
        let mut first_ready_ms = None;
        while let Some((index, mut info)) = futures::StreamExt::next(&mut stream).await {
            apply_model_override(&state, &mut info);
            if info.id == "claude-code" {
                if let Some(probe) = info.auth_observation.as_ref() {
                    agents::claude::host().observe_auth_probe(probe);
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
            state.events.emit(UiEvent::HarnessCatalog {});
            if first_ready_ms.is_none()
                && info.agent_ready
                && (info.id != "claude-code"
                    || agents::claude::host().auth_snapshot().state
                        == agents::HarnessAuthState::Ready)
            {
                first_ready_ms = Some(started.elapsed().as_millis() as u64);
            }
            ordered.push((index, info));
        }
        ordered.sort_by_key(|(index, _)| *index);
        let harnesses: Vec<agents::HarnessInfo> =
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
        state.events.emit(UiEvent::HarnessCatalog {});
        emit_auth_announcement(&state, announce);
    });
}

struct FillGuard(Arc<std::sync::atomic::AtomicBool>);

impl Drop for FillGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

fn sidebar_change(event: &UiEvent) -> Option<String> {
    match event {
        UiEvent::ChatSession { session } => Some(session.id.clone()),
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
        event: std::result::Result<::runs::bus::RunEvent, broadcast::error::RecvError>,
    ) {
        match event {
            Ok(::runs::bus::RunEvent::Changed { run_id, .. }) => {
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
    mut runs: broadcast::Receiver<::runs::bus::RunEvent>,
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
            state.events.emit(UiEvent::ResyncRequired {});
            continue;
        }
        let busy = state.chat.turns.busy_sessions().await;
        let background = match state.chat.waiting_on().await {
            Ok(background) => background,
            Err(error) => {
                eprintln!(
                    "orx up: could not read chats' background work for the sidebar: {error:#}"
                );
                state.events.emit(UiEvent::ResyncRequired {});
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
            Ok(batch) => state.events.emit(batch),
            Err(error) => {
                eprintln!("orx up: could not read changed sidebar rows: {error:#}");
                state.events.emit(UiEvent::ResyncRequired {});
            }
        }
    }
}

fn lit_sources(mut names: Vec<String>) -> Result<Vec<String>> {
    if let Some(unknown) = names.iter().find(|name| {
        !<crate::LitSource as clap::ValueEnum>::value_variants()
            .iter()
            .any(|source| source.as_str() == name.as_str())
    }) {
        return Err(anyhow!("Unknown literature source '{unknown}'."));
    }
    names.sort();
    names.dedup();
    Ok(names)
}

async fn selected_chat_model(
    state: &AppState,
    harness: &str,
    profile: Option<&str>,
    model: Option<&str>,
) -> Result<Option<String>> {
    let payload = harnesses_payload(state, &HarnessQuery::default()).await;
    agents::selected_model(&payload, harness, profile, model)
}

async fn chat_attachment(
    Path(name): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    if !chats::attachments::stays_in_attachments_dir(&name) {
        return Err(bad_request("invalid attachment name"));
    }
    let (type_path, file) = tokio::task::spawn_blocking(move || {
        let path =
            chats::attachments::attachment_path(&chats::attachments::attachments_dir()?, &name);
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
        projects::files::presentation_for_path(&type_path),
        &method,
        &headers,
        "max-age=31536000, immutable",
    )
    .await
    .map_err(ApiError::from)
}

async fn bridge_permission(
    State(state): State<AppState>,
    Json(req): Json<BridgePermissionReq>,
) -> ApiResult {
    let decision = state
        .chat
        .turns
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
    tokio::spawn(forward_chat_events(state.events.subscribe(), chat));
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
    mut runs: Option<tokio::sync::broadcast::Receiver<::runs::bus::RunEvent>>,
) {
    use ::runs::bus::RunEvent;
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
        let fp = projects::files::fingerprint(&project);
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
    let shown_runs = serde_json::to_value(chat_shown_runs_json(store)?)?;
    if cursor.chat_shown_runs.as_ref() != Some(&shown_runs) {
        out.push(UiEvent::ChatRuns {});
        cursor.chat_shown_runs = Some(shown_runs);
    }
    Ok(())
}

fn run_events(
    store: &Store,
    cursor: &mut EventCursor,
    event: Option<::runs::bus::RunEvent>,
) -> Result<Vec<UiEvent>> {
    use ::runs::bus::RunEvent;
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
                run: ApiRun::new(store, &run)?,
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
        if compute::handle::is_engine_row(&run) && !is_terminal_status(&run.status) {
            if !cursor.followed.contains_key(&run.id) {
                if let Ok(follow) = api_v2::follow_log(&run.id) {
                    cursor.followed.insert(run.id.clone(), follow);
                }
            }
        } else {
            cursor.followed.remove(&run.id);
        }
        out.push(UiEvent::RunUpdated {
            run: ApiRun::new(store, &run)?,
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
            out.push(UiEvent::ExperimentUpdated { experiment: exp });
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
