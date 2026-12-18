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
use remote::host::HostDescriptor;
use store::{is_terminal_status, SshHostTest, Store, StoredAgentSelection, UiStateChanges};
use system::error::{anyhow, Context as _, Result};
use system::holds::{Hold, PendingSession, SessionKind};
use system::now_ms;

pub(crate) mod agent_tools;
pub(crate) mod api_v2;
pub(crate) mod app_window;
pub(crate) mod caller;
pub(crate) mod command;
mod command_terminal;
pub(crate) mod compute_settings;
mod data_dir;
mod delete_project;
mod env_vars;
mod event_stream;
pub(crate) mod frozen;
mod git_settings;
mod harness_catalog;
mod harness_setup;
mod install_cli;
mod instructions;
pub(crate) mod lit_sources;
pub(crate) mod model_feed;
mod network;
mod onboarding;
pub(crate) mod openresearch_settings;
mod project_terminal;
pub(crate) mod pty;
mod publish;
mod raw_files;
mod search;
mod self_update;
mod sidebar;
pub(crate) mod sign_in;
mod starter_prompts;
mod system_metrics;
mod telemetry_settings;
mod terminals;
pub(crate) mod trackio;
pub(crate) mod ui_state;
pub(crate) mod usage;
use ::runs::commands::refused;
use ::runs::run::ApiRun;
pub(crate) use api::ProjectIdPath;
use api::{bad_request, blocking_api, not_found, Acknowledged, ApiError, OkReply, OK};
use chats::commands::{chat_shown_runs_json, sidebar_session_json, sidebar_totals, SessionPath};
use command_terminal::{
    close_socket, command_terminal, continue_in_shell, interactive_shell, reject_cross_origin,
    run_settings_command, send_terminal_error,
};
use compute_settings::*;
use delete_project::{delete_project_inner, DeleteProjectQuery};
use harness_catalog::{
    detected_harnesses, harnesses_payload, payload_is_provisional, prune_opencode_provider,
    publish_harness, recheck_opencode, refresh_harness, remove_harness_install,
    spawn_agent_preflight, spawn_agent_updates, AgentHostEvents, HarnessCatalog,
};
use project_terminal::project_terminal_root;
use projects::commands::files::{
    validated_absolute_file_path, validated_project_file_path, AbsoluteFileQuery,
    ArtifactPathQuery, ProjectFileQuery, SaveFileError,
};
use projects::commands::latex::{resolve_project_tex, OverleafFileQ};
use projects::commands::settings::{
    preferred_permission_mode, stored_agent_selection, StoredAgentSelectionReq,
};
pub(crate) use projects::commands::{double_option, Done};
use projects::view::{resolve_checkout_root, session_checkout_root, ProjectView};
use pty::{
    apply_resize, relay_pty, same_origin, ssh_connect, start_pty_with_env, terminal_env,
    PtySession, DEFAULT_PTY_SIZE,
};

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
    if !args.remote_host && !args.headless {
        let data_dir = crate::commands::remote_host::canonical_data_dir()?;
        if let Some(server) =
            crate::commands::remote_host::ServerDescriptor::live(&data_dir).await?
        {
            if server.remote_host
                || crate::commands::remote_host::is_remote_auth_server(server.port).await
            {
                #[cfg(unix)]
                match crate::commands::remote_host::hand_off_remote_host(&data_dir, &server).await?
                {
                    crate::commands::remote_host::TakeoverOutcome::HandedOff { instance_id } => {
                        std::env::set_var("ORX_REMOTE_INSTANCE", instance_id);
                    }
                    crate::commands::remote_host::TakeoverOutcome::NewerHost { build } => {
                        return Err(anyhow!(
                            "A newer OpenResearch remote host ({build}) is running on this \
                             computer. Update OpenResearch, then start it again."
                        ));
                    }
                    crate::commands::remote_host::TakeoverOutcome::Refused(message) => {
                        return Err(anyhow!(message));
                    }
                }
                #[cfg(not(unix))]
                return Err(anyhow!(
                    "An OpenResearch remote host is already running on port {}.",
                    server.port
                ));
            } else if !args.app_window {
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
    let dual_remote_host = cfg!(unix) && !persistent_host && !args.headless;
    let remote_auth = (persistent_host || dual_remote_host).then(|| RemoteAuth::new(&token));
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
    let catalog_slot: Arc<std::sync::OnceLock<Arc<HarnessCatalog>>> =
        Arc::new(std::sync::OnceLock::new());
    let chat = {
        let events = events.clone();
        let catalog = catalog_slot.clone();
        ChatHost::new(move |event| {
            if let chats::ChatEvent::HarnessAuth {
                ref harness,
                ref profile,
                auth_state,
            } = event
            {
                if let Some(catalog) = catalog.get() {
                    if let Some(profile) = profile.as_deref() {
                        catalog.mark_profile_auth(harness, profile, auth_state);
                    } else {
                        catalog.republish();
                    }
                }
            }
            events.emit(event);
        })
    };
    let harnesses = Arc::new(HarnessCatalog::new(
        chat.harnesses.clone(),
        data_dir_move_in_progress.clone(),
    ));
    let _ = catalog_slot.set(harnesses.clone());
    let host_events: Arc<dyn agents::api::HostEvents> = Arc::new(AgentHostEvents {
        events: events.clone(),
        catalog: harnesses.clone(),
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

    let host_instance_id =
        (persistent_host || dual_remote_host).then(crate::commands::remote_host::instance_id);
    let remote_instance_id =
        persistent_host.then(|| host_instance_id.clone().expect("persistent instance id"));
    let state = AppState {
        agent: agent.clone(),
        chat: chat.clone(),
        events,
        harnesses,
        project_lifecycle,
        project_creation_lock: Arc::new(tokio::sync::Mutex::new(())),
        operations: Default::default(),
        publication_locks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        data_dir_move_in_progress,
        data_dir_gate: Arc::new(tokio::sync::Mutex::new(())),
        remote_sessions: remote::gateway::RemoteSessionManager::new(),
        remote_instance_id: remote_instance_id.clone(),
        remote_auth: remote_auth.clone(),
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
    account::commands::announcement::spawn_refresh();
    let skip_demo_prewarm = cfg!(debug_assertions)
        && std::env::var_os("ORX_SKIP_DEMO_PREWARM")
            .is_some_and(|value| !value.is_empty() && value != "0");
    if !persistent_host && !skip_demo_prewarm {
        let move_in_progress = state.data_dir_move_in_progress.clone();
        let gate = state.data_dir_gate.clone();
        tokio::task::spawn_blocking(move || local::demo::prewarm(move_in_progress, gate));
    }
    tokio::spawn(sidebar::publish_sidebar_rows(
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
    spawn_background_tasks(!persistent_host);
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

    let primary_remote_auth = persistent_host.then(|| {
        remote_auth
            .clone()
            .expect("persistent host has remote auth")
    });
    let app = router(state.clone(), api.clone(), primary_remote_auth, reach)
        .into_make_service_with_connect_info::<SocketAddr>();
    let (remote_endpoint, control_port) = if dual_remote_host {
        let remote_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|error| {
                anyhow!("Could not bind the remote-host loopback listener: {error}")
            })?;
        let remote_port = remote_listener.local_addr()?.port();
        let mut remote_state = state.clone();
        remote_state.remote_instance_id = host_instance_id.clone();
        let remote_app = router(
            remote_state,
            api.clone(),
            remote_auth.clone(),
            up_remote::Reach::Loopback,
        )
        .into_make_service_with_connect_info::<SocketAddr>();
        (Some((remote_listener, remote_app)), remote_port)
    } else {
        (None, actual_port)
    };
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
        remote_host: persistent_host,
        headless: args.headless,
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
    let control_server = if persistent_host || dual_remote_host {
        Some(
            crate::commands::remote_host::start_control_server(
                HostDescriptor {
                    instance_id: host_instance_id.clone().expect("host instance id"),
                    restarting_until: None,
                    hostname: crate::commands::remote_host::hostname(),
                    port: control_port,
                    version: env!("CARGO_PKG_VERSION").into(),
                    build_id: Some(account::updates::current_build_id().into()),
                    dashboard_protocol: remote::gateway::DASHBOARD_PROTOCOL,
                    control_protocol: remote::host::CONTROL_PROTOCOL,
                },
                remote_auth.clone().expect("remote auth"),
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
    if control_server.is_some() {
        let state = state.clone();
        tokio::spawn(async move {
            crate::commands::remote_host::RESTART.notified().await;
            loop {
                if begin_restart(&state, true, false, Duration::ZERO)
                    .await
                    .is_ok()
                {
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
                    match state.harnesses.cached_payload() {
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
    let mut window_gone = false;
    let has_control = control_server.is_some();
    let served = tokio::select! {
        result = serve_listeners(listener, app, remote_endpoint) => result,
        changed = stop_rx.changed(), if has_control => {
            explicit_stop = changed.is_ok() && *stop_rx.borrow();
            Ok(())
        }
        _ = restart.notified() => { restarting = true; Ok(()) }
        _ = remote_hand_off(), if persistent_host || args.headless => { handing_off = true; Ok(()) }
        _ = hand_off_signal(), if !persistent_host => { handing_off = true; Ok(()) }
        _ = window_closed(), if args.app_window => {
            handing_off = true;
            window_gone = true;
            Ok(())
        }
        _ = async {
            if persistent_host {
                persistent_shutdown_signal().await;
            } else {
                shutdown_signal().await;
                eprintln!("orx up: shutting down");
            }
        } => Ok(()),
    };
    let hand_off_to_persistent = cfg!(unix)
        && args.app_window
        && !restarting
        && !explicit_stop
        && remote_auth
            .as_ref()
            .is_some_and(|auth| auth.attachment_count() > 0)
        && (window_gone || !app_window::quit_had_work());
    let hand_off =
        handing_off || hand_off_to_persistent || restarting && !state.reopen.load(Ordering::SeqCst);
    if has_control {
        stopping.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    #[cfg(unix)]
    if hand_off_to_persistent {
        if let Err(error) = crate::commands::remote_host::mark_restarting(&data_dir) {
            eprintln!("orx up: could not mark remote host hand-off: {error:#}");
        }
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
        if !restarting {
            if let Err(error) = crate::commands::remote_host::ServerDescriptor::withdraw(&data_dir)
            {
                eprintln!(
                    "orx up: could not withdraw the server descriptor before hand-off: {error:#}"
                );
            }
            #[cfg(unix)]
            if hand_off_to_persistent {
                if let Some(instance) = host_instance_id.as_deref() {
                    if let Err(error) =
                        crate::commands::remote_host::spawn_persistent_hand_off(&data_dir, instance)
                    {
                        eprintln!(
                            "orx up: could not hand off attached remotes to a persistent host: {error:#}"
                        );
                    }
                }
            }
        }
    }
    if restarting {
        drop(backend_lock);
        if let Err(error) = crate::commands::remote_host::ServerDescriptor::withdraw(&data_dir) {
            eprintln!(
                "orx up: could not withdraw the server descriptor before restarting: {error:#}"
            );
        }
        if !state.reopen.load(Ordering::SeqCst)
            && !updates::updated_exe_on_disk().await
            && (!persistent_host || updates::deferred_update_due())
        {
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
        drop(swap_settled);
        #[cfg(unix)]
        if let Some(instance) = remote_instance_id.as_deref() {
            let error = crate::commands::remote_host::relaunch(instance, actual_port);
            return Err(anyhow!("Could not restart the remote host: {error}"));
        }
        if let Some(instance) = host_instance_id.as_deref() {
            std::env::set_var("ORX_REMOTE_INSTANCE", instance);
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

async fn serve_listeners(
    listener: tokio::net::TcpListener,
    app: axum::extract::connect_info::IntoMakeServiceWithConnectInfo<Router, SocketAddr>,
    remote: Option<(
        tokio::net::TcpListener,
        axum::extract::connect_info::IntoMakeServiceWithConnectInfo<Router, SocketAddr>,
    )>,
) -> std::io::Result<()> {
    match remote {
        Some((remote_listener, remote_app)) => tokio::select! {
            result = axum::serve(listener, app) => result,
            result = axum::serve(remote_listener, remote_app) => result,
        },
        None => axum::serve(listener, app).await,
    }
}

async fn remote_hand_off() {
    #[cfg(unix)]
    {
        crate::commands::remote_host::HAND_OFF.notified().await;
    }
    #[cfg(not(unix))]
    {
        std::future::pending::<()>().await;
    }
}

#[derive(Clone)]
struct AppState {
    agent: Arc<AgentHost>,
    chat: Arc<ChatHost>,
    events: UiEvents,
    harnesses: Arc<HarnessCatalog>,
    project_lifecycle: Arc<ProjectLifecycle>,
    project_creation_lock: Arc<tokio::sync::Mutex<()>>,
    operations: publish::Operations,
    publication_locks: Arc<tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    data_dir_move_in_progress: Arc<std::sync::atomic::AtomicBool>,
    data_dir_gate: Arc<tokio::sync::Mutex<()>>,
    remote_sessions: remote::gateway::RemoteSessionManager,
    remote_instance_id: Option<String>,
    remote_auth: Option<RemoteAuth>,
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
        .route("/api/projects/{id}/share", post(publish::share_project))
        .route(
            "/api/projects/{id}/publish",
            post(publish::publish_project_link),
        )
        .route("/api/projects/import", post(publish::import_shared_project))
        .route(
            "/api/projects/{id}/file/raw",
            get(raw_files::project_raw_file),
        )
        .route(
            "/api/projects/{id}/view/{root}/{*path}",
            get(raw_files::project_view_file),
        )
        .route(
            "/api/projects/{id}/file/overleaf/upload",
            get(raw_files::overleaf_upload),
        )
        .route("/api/files/abs/raw", get(raw_files::absolute_raw_file))
        .route(
            "/api/files/abs/view/{*path}",
            get(raw_files::absolute_view_file),
        )
        .route(
            "/api/projects/{id}/files/file",
            get(raw_files::serve_artifact),
        )
        .route(
            "/api/projects/{id}/terminal",
            get(project_terminal::project_terminal),
        )
        .route("/api/events", get(event_stream::events))
        .route("/api/settings/ssh/connect", get(ssh_connect))
        .route("/_orx/runtime", get(local_runtime))
        .route(
            "/_orx/workspaces/{id}/{*path}",
            axum::routing::any(remote_workspace),
        )
        .route(
            "/api/settings/openresearch/login",
            get(sign_in::openresearch_login),
        )
        .route("/api/settings/alphaxiv/login", get(sign_in::alphaxiv_login))
        .route("/api/settings/commands/run", get(run_settings_command))
        .route("/api/harnesses/setup", get(harness_setup::connect))
        .route("/api/internal/permissions", post(bridge_permission))
        .route("/api/internal/mcp", post(agent_tools::agent_tools))
        .route("/api/headless/hand-off", post(headless_hand_off))
        .route("/api/chat/attachments", post(upload_chat_attachment))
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
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .map(|value| value.to_str().unwrap_or_default())
        };
        let protocol = header(remote::gateway::PROTOCOL_HEADER);
        if let Some(refusal) = laptop_mismatch(protocol, header(remote::gateway::BUILD_HEADER)) {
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

fn laptop_mismatch(protocol: Option<&str>, build: Option<&str>) -> Option<String> {
    let ours = account::updates::current_build_id();
    match (protocol.map(str::parse::<u32>), build) {
        (Some(Ok(protocol)), _) if protocol == remote::gateway::DASHBOARD_PROTOCOL => None,
        (Some(Ok(protocol)), _) if protocol < remote::gateway::DASHBOARD_PROTOCOL => Some(format!(
            "This machine runs OpenResearch {ours}, too new for the computer opening it. Update OpenResearch on that computer, then reconnect."
        )),
        (Some(_), _) => Some(format!(
            "This machine runs OpenResearch {ours}, too old for the computer opening it. Reconnect to it from that computer to update it."
        )),
        (None, Some(laptop)) if laptop == ours => None,
        (None, Some(laptop)) => Some(format!(
            "This machine runs OpenResearch {ours}, but the computer opening it runs {laptop}, and they must match. Reconnect to it from that computer to bring them to the same version."
        )),
        (None, None) => Some(format!(
            "This machine runs OpenResearch {ours}, newer than the computer opening it. Update OpenResearch on that computer, then reconnect."
        )),
    }
}

async fn headless_hand_off(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> std::result::Result<StatusCode, ApiError> {
    if !state.headless {
        return Err(not_found("route"));
    }
    let provided = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "Unauthorized".into()))?;
    let expected = turns::env::up_auth_token().unwrap_or_default();
    if expected.is_empty() || provided != expected {
        return Err(ApiError(StatusCode::UNAUTHORIZED, "Unauthorized".into()));
    }
    #[cfg(unix)]
    crate::commands::remote_host::HAND_OFF.notify_one();
    Ok(StatusCode::NO_CONTENT)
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
            | "/api/headless/hand-off"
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

fn project_json(p: &store::LocalProject) -> Value {
    serde_json::to_value(ProjectView::of(p.clone())).expect("ProjectView serializes")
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

static DRAINING: AtomicBool = AtomicBool::new(false);
static IDLE_EXIT: AtomicBool = AtomicBool::new(false);

async fn stop_admitting_if_idle(api: &api_v2::Api) -> Result<bool> {
    IDLE_EXIT.store(true, Ordering::SeqCst);
    let idle = api
        .busy()
        .await
        .map(|busy| !busy && system::holds::is_empty());
    if !matches!(idle, Ok(true)) {
        IDLE_EXIT.store(false, Ordering::SeqCst);
    }
    idle
}

// Count first, then check: paired with the drain's set-then-count, one side always sees the other.
async fn admit(hold: impl Fn() -> Hold, drains: bool) -> Option<Hold> {
    loop {
        let held = hold();
        if IDLE_EXIT.load(Ordering::SeqCst) {
            return None;
        }
        if !drains || !DRAINING.load(Ordering::SeqCst) {
            return Some(held);
        }
        drop(held);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn admit_session(session: PendingSession) -> std::result::Result<Hold, StatusCode> {
    admit(|| Hold::session(session.clone()), true)
        .await
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)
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
    let write = !request.method().is_safe();
    let described = format!("{} {}", request.method(), request.uri().path());
    let Some(held) = admit(|| Hold::request(described.clone(), write), write).await else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    next.run(request)
        .await
        .map(|body| axum::body::Body::new(HeldBody { body, _held: held }))
}

struct HeldBody {
    body: axum::body::Body,
    _held: Hold,
}

impl axum::body::HttpBody for HeldBody {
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
            tokio::time::sleep(event_stream::UPDATE_SAMPLE_INTERVAL).await;
            let status = updates::status();
            if !(status.auto_update
                && status.restart_required
                && (updates::deferred_update_due() || updates::updated_exe_on_disk().await))
            {
                continue;
            }
            if begin_restart(&state, false, false, Duration::ZERO)
                .await
                .is_ok()
            {
                state.restart.notify_one();
                return;
            }
        }
    });
}

static RESTART_COMMITTED: tokio::sync::Mutex<bool> = tokio::sync::Mutex::const_new(false);

async fn begin_restart(
    state: &AppState,
    stop_agents: bool,
    stop_sessions: bool,
    wait: Duration,
) -> std::result::Result<(), String> {
    let mut committed = RESTART_COMMITTED.lock().await;
    if *committed {
        return Ok(());
    }
    DRAINING.store(true, Ordering::SeqCst);
    if let Some(blocked) = restart_blocker(state, stop_agents, stop_sessions, wait).await {
        DRAINING.store(false, Ordering::SeqCst);
        return Err(format!("OpenResearch can't restart yet: {blocked}"));
    }
    state.chat.turns.stop_admitting();
    *committed = true;
    Ok(())
}

async fn restart_blocker(
    state: &AppState,
    stop_agents: bool,
    stop_sessions: bool,
    wait: Duration,
) -> Option<String> {
    let own = format!(
        "POST {}",
        <self_update::RestartAfterUpdate as command::Command>::PATH
    );
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let writes = system::holds::writes();
        let Some(write) = writes.iter().find(|write| **write != own) else {
            break;
        };
        if tokio::time::Instant::now() >= deadline {
            return Some(format!(
                "a change is still being saved ({write}). Try again in a moment."
            ));
        }
        tokio::time::sleep(system::config::paced(Duration::from_millis(50))).await;
    }

    let sessions = system::holds::sessions();
    if sessions
        .iter()
        .any(|session| session.kind == SessionKind::DataDirectoryMove)
    {
        return Some("the data folder is moving. Try again once the move finishes.".into());
    }
    let mut stopped = sessions
        .iter()
        .filter(|session| !session.survives_restart());
    if let (false, Some(session)) = (stop_sessions, stopped.next()) {
        let more = match stopped.count() {
            0 => String::new(),
            1 => " One more task is also running.".into(),
            others => format!(" {others} more tasks are also running."),
        };
        return Some(format!(
            "{} Try again once it finishes.{more}",
            restart_stops(session)
        ));
    }

    if !stop_agents && !state.chat.turns.stop_admitting_unless_restart_stops().await {
        return Some("an agent is working that a restart would stop.".into());
    }
    None
}

fn restart_stops(session: &PendingSession) -> String {
    let detail = session.detail.as_deref().unwrap_or_default();
    match session.kind {
        SessionKind::Command => format!("`{detail}` is still running in Settings."),
        SessionKind::SignIn => format!("the {detail} sign-in is still open."),
        SessionKind::AgentSetup => "an agent is still being set up.".into(),
        SessionKind::Ssh => format!("an SSH session to {detail} is still open."),
        SessionKind::Share => "a project is still being shared.".into(),
        SessionKind::Import => "a project is still being imported.".into(),
        SessionKind::Terminal => "a terminal is still open.".into(),
        SessionKind::DataDirectoryMove => "the data folder is moving.".into(),
    }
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

#[derive(Deserialize)]
struct UploadAttachmentQuery {
    name: Option<String>,
}

struct StagedFileGuard(Option<std::path::PathBuf>);

impl Drop for StagedFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

async fn upload_chat_attachment(
    State(state): State<AppState>,
    Query(query): Query<UploadAttachmentQuery>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> std::result::Result<Json<chats::attachments::UploadedAttachment>, ApiError> {
    reject_if_stopping(&state)?;
    reject_if_moving(&state)?;
    let media_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("application/octet-stream")
        .to_string();
    let name = query.name;
    let staged = tokio::task::spawn_blocking(move || {
        chats::attachments::prepare_upload(&media_type, name.as_deref())
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("attachment upload task failed: {error}")))??;
    let mut guard = StagedFileGuard(Some(staged.staging_path.clone()));
    let mut out = tokio::fs::File::create(&staged.staging_path)
        .await
        .map_err(|error| ApiError::from(anyhow!("Could not stage the attachment: {error}")))?;
    let mut stream = body.into_data_stream();
    let mut size: u64 = 0;
    while let Some(chunk) = futures::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|error| bad_request(format!("Upload failed: {error}")))?;
        size += chunk.len() as u64;
        tokio::io::AsyncWriteExt::write_all(&mut out, &chunk)
            .await
            .map_err(|error| ApiError::from(anyhow!("Could not write the attachment: {error}")))?;
    }
    tokio::io::AsyncWriteExt::flush(&mut out)
        .await
        .map_err(|error| ApiError::from(anyhow!("Could not finish the attachment: {error}")))?;
    drop(out);
    reject_if_moving(&state)?;
    let folder = staged.folder;
    let staging_path = staged.staging_path;
    let final_path = staged.final_path;
    tokio::task::spawn_blocking(move || -> Result<()> {
        std::fs::create_dir(&folder)
            .map_err(|e| anyhow!("Could not create {}: {}", folder.display(), e))?;
        if let Err(e) = std::fs::rename(&staging_path, &final_path) {
            let _ = std::fs::remove_dir(&folder);
            return Err(anyhow!("Could not save {}: {}", final_path.display(), e));
        }
        Ok(())
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("attachment finalize task failed: {error}")))??;
    guard.0 = None;
    Ok(Json(chats::attachments::UploadedAttachment {
        file_name: staged.file_name,
        display_name: staged.display_name,
        size,
    }))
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
        crate::commands::file_serve::Serve::Raw,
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
