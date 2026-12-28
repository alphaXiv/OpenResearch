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
use account::StoredAgentSelection;
use account::UiStateChanges;
use agents::commands::HarnessQuery;
use chats::Chats;
use remote_app::host::HostDescriptor;
use runs::is_terminal_status;
use store::{SshHostTest, Store};
use system::error::{anyhow, Context as _, Result};
use system::holds::{Hold, PendingSession, PendingWrite, SessionKind};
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
pub(crate) mod event_socket;
mod event_stream;
pub(crate) mod frozen;
mod git_settings;
mod harness_catalog;
mod harness_setup;
mod install_cli;
mod instructions;
pub(crate) mod lit_sources;
mod network;
mod onboarding;
pub(crate) mod openresearch_settings;
mod pictures;
mod project_terminal;
pub(crate) mod pty;
mod publish;
mod raw_files;
mod self_update;
mod sidebar;
pub(crate) mod sign_in;
mod starter_prompts;
mod telemetry_settings;
mod terminals;
pub(crate) mod trackio;
pub(crate) mod ui_state;
mod uploads;
pub(crate) mod usage;

mod server {
    pub(crate) mod guard;
    pub(crate) mod restart;
    pub(crate) mod routes;
    pub(crate) mod state;
}
use ::runs::commands::refused;
use agents::catalog::{payload_is_provisional, Catalog, CatalogChange};
pub(crate) use api::ProjectIdPath;
use api::{bad_request, blocking_api, not_found, Acknowledged, ApiError, OkReply, OK};
use command_terminal::{
    close_socket, command_terminal, continue_in_shell, interactive_shell, reject_cross_origin,
    run_settings_command, send_terminal_error,
};
use compute_settings::*;
use delete_project::{delete_project_inner, DeleteProjectQuery};
use harness_catalog::{remove_harness_install, spawn_agent_preflight, spawn_agent_updates};
use project_terminal::project_terminal_root;
use projects::routes::files::{
    validated_absolute_file_path, validated_project_file_path, AbsoluteFileQuery,
    ArtifactPathQuery, ProjectFileQuery, SaveFileError,
};
use projects::routes::latex::{overleaf_upload_page, OverleafFileQ};
use projects::routes::settings::{
    preferred_permission_mode, stored_agent_selection, StoredAgentSelectionReq,
};
use projects::routes::ProjectView;
pub(crate) use projects::routes::{double_option, Done};
use pty::{
    apply_resize, relay_pty, same_origin, ssh_connect, start_pty_with_env, terminal_env,
    PtySession, DEFAULT_PTY_SIZE,
};
use server::state::*;
pub(crate) use server::{guard::*, restart::*, routes::*};

const TOOK_OVER_REMOTE_HOST_ENV: &str = "ORX_TOOK_OVER_REMOTE_HOST";

pub async fn run(args: UpArgs) -> Result<()> {
    let reach = match args.host {
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) => up_remote::Reach::Loopback,
        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED) => up_remote::Reach::Lan,
        _ => {
            return Err(anyhow!(
                "orx up: --host takes 127.0.0.1, or 0.0.0.0 to serve your private network"
            ))
        }
    };
    #[cfg(unix)]
    let mut took_over_remote_port: Option<u16> = None;
    #[cfg(not(unix))]
    let took_over_remote_port: Option<u16> = None;
    #[cfg(unix)]
    let mut prebound_listener: Option<tokio::net::TcpListener> = None;
    #[cfg(not(unix))]
    let prebound_listener: Option<tokio::net::TcpListener> = None;
    let mut window = tokio::spawn(async move {
        if args.app_window {
            window_closed().await;
        } else {
            std::future::pending().await
        }
    });
    if !args.remote_host && !args.headless {
        use crate::commands::remote_host::{
            await_start, with_start_notice, ServerDescriptor, COLD_START_TIMEOUT,
        };
        let data_dir = crate::commands::remote_host::canonical_data_dir()?;
        let deadline = tokio::time::Instant::now() + COLD_START_TIMEOUT;
        let restores_remote_host = std::env::var_os(TOOK_OVER_REMOTE_HOST_ENV).is_some();
        let started = await_start(&data_dir, deadline, || ServerDescriptor::live(&data_dir));
        let running = tokio::select! {
            running = with_start_notice(started) => running?,
            _ = &mut window, if !restores_remote_host => return Ok(()),
        };
        if let Some(server) = running {
            let remote_auth_server = if server.remote_host {
                true
            } else {
                crate::commands::remote_host::is_remote_auth_server(server.port).await?
            };
            if remote_auth_server {
                if args.port != 0 && args.port == server.port {
                    return Err(anyhow!(
                        "Port {} is currently serving an authenticated remote host and cannot be \
                         bound as the unauthenticated local dashboard. Pass a different --port.",
                        args.port
                    ));
                }
                #[cfg(unix)]
                {
                    let bound = tokio::net::TcpListener::bind((args.host, args.port))
                        .await
                        .map_err(|error| match error.kind() {
                            std::io::ErrorKind::AddrInUse => anyhow!(
                                "Another program is using port {}. Quit it and try again.",
                                args.port
                            ),
                            _ => anyhow!(
                                "Could not bind {}: {}",
                                SocketAddr::new(args.host, args.port),
                                error
                            ),
                        })?;
                    match crate::commands::remote_host::hand_off_remote_host(
                        &data_dir,
                        &server,
                        &mut window,
                    )
                    .await?
                    {
                        crate::commands::remote_host::TakeoverOutcome::HandedOff {
                            instance_id,
                        } => {
                            // SAFETY: Rust code reads the environment only through std, which locks
                            // it. This does not cover a C library reading it on another thread at
                            // the same moment.
                            unsafe {
                                std::env::set_var("ORX_REMOTE_INSTANCE", instance_id);
                                std::env::set_var(TOOK_OVER_REMOTE_HOST_ENV, "1");
                            }
                            took_over_remote_port = Some(server.port);
                            prebound_listener = Some(bound);
                        }
                        crate::commands::remote_host::TakeoverOutcome::Exited => {
                            prebound_listener = Some(bound);
                        }
                        crate::commands::remote_host::TakeoverOutcome::WindowClosed => {
                            return Ok(());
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
                }
                #[cfg(not(unix))]
                return Err(anyhow!(
                    "An OpenResearch remote host is already running on port {}.",
                    server.port
                ));
            } else if args.app_window {
                #[cfg(unix)]
                let handed_off = tokio::select! {
                    handed_off = crate::commands::remote_host::hand_off_headless(
                        &data_dir, &server, deadline,
                    ) => handed_off?,
                    _ = &mut window, if !restores_remote_host => return Ok(()),
                };
                #[cfg(not(unix))]
                let handed_off = false;
                if !handed_off {
                    return Err(anyhow!(
                        "OpenResearch is already running at http://127.0.0.1:{}. Quit this window, \
                         then open OpenResearch again.",
                        server.port
                    ));
                }
            } else {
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
    crate::store_import::prepare(&system::paths::data_dir())?;
    let took_over_remote_host = std::env::var_os(TOOK_OVER_REMOTE_HOST_ENV).is_some();
    if window.is_finished() && !took_over_remote_host {
        return Ok(());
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
    if backend_lock.is_some() {
        updates::clear_required_protocol_pin_from_env();
    } else {
        // SAFETY: Rust code reads the environment only through std, which locks it. This does not
        // cover a C library reading it on another thread at the same moment.
        unsafe { std::env::remove_var(updates::PROTOCOL_PIN_NONCE_ENV) };
    }
    let inherited = Lineage::inherited()?;
    let continues = inherited.is_some() || std::env::var_os("ORX_REMOTE_INSTANCE").is_some();
    if persistent_host && !continues {
        if let Err(error) = account::alphaxiv::forget_forwarded() {
            eprintln!("orx up: could not forget the alphaXiv sign-in forwarded to the previous host: {error}");
        }
    }
    #[cfg(unix)]
    let recorded_remote_port = crate::commands::remote_host::recorded_remote_port(&data_dir);
    #[cfg(not(unix))]
    let recorded_remote_port: Option<u16> = None;
    let protected_remote_port = |candidate: u16| {
        took_over_remote_port == Some(candidate)
            || recorded_remote_port == Some(candidate)
            || inherited
                .as_ref()
                .is_some_and(|lineage| lineage.remote_only && lineage.port == candidate)
    };
    if !persistent_host && port != 0 && protected_remote_port(port) {
        return Err(anyhow!(
            "Port {port} is reserved for an authenticated remote host and cannot be bound as \
             the unauthenticated local dashboard. Pass a different --port."
        ));
    }
    let dual_remote_host = cfg!(unix) && !persistent_host && !args.headless;
    let remote_listener = if dual_remote_host {
        let preferred_remote = inherited
            .as_ref()
            .filter(|lineage| {
                protected_remote_port(lineage.port) || (args.app_window && lineage.port != port)
            })
            .map(|lineage| lineage.port)
            .or(took_over_remote_port)
            .or(recorded_remote_port);
        let taken_remote = match preferred_remote {
            Some(recorded) => match tokio::net::TcpListener::bind(("127.0.0.1", recorded)).await {
                Ok(listener) => Some(listener),
                Err(error) => {
                    eprintln!(
                        "orx up: could not take back port {recorded}, which kept agents call: {error}"
                    );
                    None
                }
            },
            None => None,
        };
        Some(match taken_remote {
            Some(listener) => listener,
            None => tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(|error| {
                    anyhow!("Could not bind the remote-host loopback listener: {error}")
                })?,
        })
    } else {
        None
    };
    let remote_port = remote_listener
        .as_ref()
        .map(tokio::net::TcpListener::local_addr)
        .transpose()?
        .map(|addr| addr.port());
    let recorded = inherited
        .as_ref()
        .filter(|lineage| {
            (persistent_host || !protected_remote_port(lineage.port))
                && remote_port != Some(lineage.port)
        })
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
    let listener = match (taken_back, prebound_listener) {
        (Some(listener), _) => listener,
        (None, Some(listener)) => listener,
        (None, None) => tokio::net::TcpListener::bind((args.host, port))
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
    let inherited = inherited
        .filter(|lineage| lineage.port == actual_port || remote_port == Some(lineage.port));
    let reachable = inherited.is_some();
    let mut lineage = inherited.unwrap_or_else(|| {
        let port = took_over_remote_port.and(remote_port);
        Lineage::fresh(port.unwrap_or(actual_port), persistent_host)
    });
    if persistent_host || remote_port == Some(lineage.port) {
        lineage.remote_only = true;
    }
    if let Err(error) = lineage.record() {
        eprintln!("orx up: agents started now will not survive a restart: {error:#}");
    }
    let token = lineage.token.clone();
    let agent_env = Arc::new(turns::AgentEnv::new(
        lineage.port,
        token.clone(),
        lineage.agent_key,
        crate::OWNERS.chats,
    ));
    let remote_auth = (persistent_host || dual_remote_host).then(|| RemoteAuth::new(&token));
    let clock: Arc<dyn system::clock::Clock> = Arc::new(system::clock::SystemClock::new());
    let leases = system::lease::Leases::default();
    let bound_runs = Arc::new(std::sync::OnceLock::new());
    let compute = Arc::new(command::compute_wiring(bound_runs.clone()));
    let runs = ::runs::Runs::new(
        clock.clone(),
        system::paths::data_dir(),
        Some(ssh::hosts::ssh_config()),
        compute.clone(),
        leases.clone(),
        crate::OWNERS,
    )?;
    if bound_runs.set(Arc::downgrade(&runs)).is_err() {
        eprintln!("orx up: the run engine was already bound to its compute settings");
    }
    let instance = uuid::Uuid::new_v4().to_string();
    let project_lifecycle = Arc::new(ProjectLifecycle::default());
    let data_dir_move_in_progress = Arc::new(AtomicBool::new(false));
    let data_dir_gate = Arc::new(tokio::sync::Mutex::new(()));
    let terminals: Arc<terminals::Terminals> = Arc::default();
    let stopping = Arc::new(AtomicBool::new(false));

    let events = UiEvents::default();
    let published_harnesses = Arc::new(std::sync::Mutex::new(None));
    let harnesses = {
        let events = events.clone();
        Catalog::new(
            published_harnesses.clone(),
            data_dir_move_in_progress.clone(),
            move |change| match change {
                CatalogChange::Catalog => events.emit(UiEvent::HarnessCatalog {}),
                CatalogChange::Auth { harness, state } => events.emit(UiEvent::HarnessAuth {
                    harness: harness.clone(),
                    auth_state: state,
                }),
                CatalogChange::Usage => events.emit(UiEvent::UsageChanged {}),
                CatalogChange::Detected(report) => crate::telemetry::harness::capture_detect(
                    report.fill,
                    report.depth,
                    report.ms,
                    report.first_ready_ms,
                    report.installed,
                    report.ready,
                ),
                CatalogChange::Settled(payload) => {
                    crate::telemetry::harness::capture_initial(payload)
                }
            },
        )
    };
    agents::start(args.model.clone(), harnesses.clone(), crate::OWNERS.chats);
    tokio::spawn(agents::models::prices::keep_fresh());

    let host_instance_id =
        (persistent_host || dual_remote_host).then(crate::commands::remote_host::instance_id);
    let remote_instance_id =
        persistent_host.then(|| host_instance_id.clone().expect("persistent instance id"));
    let event_clients = api_v2::EventClients::default();
    let remote_sessions =
        remote_app::gateway::RemoteSessionManager::new(Arc::new(crate::commands::up_remote::Orx {
            event_clients: event_clients.clone(),
        }));
    terminals.adopt(keeper_client::entries()?).await;
    if let Err(error) = remote_sessions.restore().await {
        eprintln!("orx up: {error:#}");
    }
    if !persistent_host {
        let remote_sessions = remote_sessions.clone();
        tokio::spawn(async move { remote_sessions.update_saved_remotes().await });
    }
    let recovered = tokio::task::spawn_blocking(|| match Store::open() {
        Ok(store) => projects::recover_moves(&store, crate::OWNERS, &|chat, request| {
            chats::Chats::restore_project_move(&store, chat, request)
        }),
        Err(error) => {
            eprintln!("orx up: could not open the store to recover project moves: {error}")
        }
    });
    if let Err(error) = recovered.await {
        eprintln!("orx up: recovering interrupted project moves stopped: {error}");
    }
    let (chat, turns) = {
        let events = events.clone();
        let catalog = harnesses.clone();
        let lifecycle = project_lifecycle.clone();
        let moving = data_dir_move_in_progress.clone();
        let closing = terminals.clone();
        Chats::start(chats::Deps {
            owners: crate::OWNERS,
            events: Box::new(move |event| {
                if let chats::ChatEvent::HarnessAuth {
                    ref harness,
                    ref profile,
                    auth_state,
                } = event
                {
                    if let Some(profile) = profile.as_deref() {
                        catalog.mark_profile_auth(harness, profile, auth_state);
                    } else {
                        catalog.republish();
                    }
                }
                events.emit(event);
            }),
            env: agent_env.clone(),
            runs: runs.clone(),
            demo_turn_context: crate::local::demo::turn_context,
            ensure_offered: Box::new(agents::commands::model_feed::ensure_offered),
            lease_gate: turns::LeaseGate::new(
                leases.clone(),
                data_dir_move_in_progress.clone(),
                data_dir_gate.clone(),
            ),
            project_change: Box::new(move |project| {
                let change = lifecycle.begin_delete(project)?;
                let moving = moving.load(Ordering::SeqCst);
                (!moving).then(|| Box::new(change) as Box<dyn Send>)
            }),
            session_teardown: Box::new(move |session_id| {
                let terminals = closing.clone();
                let session_id = session_id.to_string();
                Box::pin(async move {
                    terminals
                        .close_where(|_, session| session == Some(session_id.as_str()))
                        .await;
                })
            }),
            harnesses: published_harnesses,
            reachable,
            readonly_orx: crate::commands::plan_gate::readonly_orx,
        })
        .await?
    };

    let api = Arc::new(api_v2::Api::new(
        instance.clone(),
        token.clone(),
        runs.clone(),
        launch_admission(
            project_lifecycle.clone(),
            data_dir_move_in_progress.clone(),
            stopping.clone(),
        ),
        turns.clone(),
        system::paths::data_dir(),
        event_clients,
    )?);

    let state = Server {
        runs: api.clone(),
        chat: chat.clone(),
        turns,
        agent_env,
        compute,
        events,
        harnesses,
        lifecycle: Arc::new(Lifecycle {
            projects: project_lifecycle,
            project_creation_lock: Arc::new(tokio::sync::Mutex::new(())),
            publication_locks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            operations: Default::default(),
            data_dir_move_in_progress,
            data_dir_gate,
            stopping: stopping.clone(),
            dashboard_locks: Arc::new(std::sync::Mutex::new(vec![dashboard_lock])),
            restart: Arc::new(tokio::sync::Notify::new()),
            reopen: Arc::default(),
            leases,
        }),
        remote_sessions,
        remote_auth: remote_auth.clone(),
        trackio: Arc::default(),
        sign_ins: Arc::default(),
        terminals,
        uploads: Arc::default(),
        mode: Mode {
            app_window: args.app_window,
            headless: args.headless,
            remote_instance_id: remote_instance_id.clone(),
        },
    };

    spawn_agent_preflight(state.clone());
    spawn_agent_updates(state.clone());
    agents::commands::model_feed::spawn_refresh(state.harnesses.clone());
    account::commands::announcement::spawn_refresh();
    let skip_demo_prewarm = cfg!(debug_assertions)
        && std::env::var_os("ORX_SKIP_DEMO_PREWARM")
            .is_some_and(|value| !value.is_empty() && value != "0");
    if !persistent_host && !skip_demo_prewarm {
        let move_in_progress = state.lifecycle.data_dir_move_in_progress.clone();
        let gate = state.lifecycle.data_dir_gate.clone();
        tokio::task::spawn_blocking(move || local::demo::prewarm(move_in_progress, gate));
    }
    tokio::spawn(sidebar::publish_sidebar_rows(
        state.clone(),
        state.events.subscribe(),
        runs.events(),
    ));
    runs.start();
    tokio::spawn(reclaim_orphaned_run_artifacts(
        state.lifecycle.leases.clone(),
        state.lifecycle.data_dir_move_in_progress.clone(),
        state.lifecycle.data_dir_gate.clone(),
    ));
    tokio::spawn(runs.clone().sweep_remote_cleanups(
        state.lifecycle.data_dir_move_in_progress.clone(),
        state.lifecycle.data_dir_gate.clone(),
    ));
    spawn_background_tasks(!persistent_host);
    if !persistent_host && !args.app_window {
        spawn_restart_when_idle(state.clone());
    }

    let primary_remote_auth = persistent_host.then(|| {
        remote_auth
            .clone()
            .expect("persistent host has remote auth")
    });
    let app = router(state.clone(), api.clone(), primary_remote_auth, reach)
        .into_make_service_with_connect_info::<SocketAddr>();
    let (remote_endpoint, control_port) = match remote_listener {
        Some(remote_listener) => {
            let remote_port = remote_port.expect("remote listener port");
            let mut remote_state = state.clone();
            remote_state.mode.remote_instance_id = host_instance_id.clone();
            let remote_app = router(
                remote_state,
                api.clone(),
                remote_auth.clone(),
                up_remote::Reach::Loopback,
            )
            .into_make_service_with_connect_info::<SocketAddr>();
            (Some((remote_listener, remote_app)), remote_port)
        }
        None => (None, actual_port),
    };
    let url = format!("http://127.0.0.1:{actual_port}");
    let record = crate::commands::remote_host::ServerDescriptor {
        instance: instance.clone(),
        pid: std::process::id(),
        starttime: ::runs::process::identity(std::process::id())
            .map_or(0, |identity| identity.starttime),
        port: actual_port,
        version: env!("CARGO_PKG_VERSION").into(),
        proto: 2,
        token,
        remote_host: persistent_host,
        headless: args.headless,
    };
    let hostname =
        (persistent_host || dual_remote_host).then(crate::commands::remote_host::hostname);
    record.publish(&data_dir)?;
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
    #[cfg(unix)]
    let host_requests = {
        use crate::commands::remote_host::HostRequest;

        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let state = state.clone();
        tokio::spawn(async move {
            let wait = Duration::from_secs(3);
            while let Some(request) = rx.recv().await {
                let (result, reply) = match request {
                    HostRequest::HandOff { commit, reply } => {
                        (begin_hand_off(&state, wait, commit).await, reply)
                    }
                    HostRequest::Restart { stops, reply } => {
                        (begin_restart(&state, stops, wait).await, reply)
                    }
                };
                let _ = reply.send(result);
            }
        });
        tx
    };
    #[cfg(not(unix))]
    let host_requests = crate::commands::remote_host::HostRequests;
    let control_server = if persistent_host || dual_remote_host {
        Some(
            crate::commands::remote_host::start_control_server(
                HostDescriptor {
                    instance_id: host_instance_id.clone().expect("host instance id"),
                    restarting_until: None,
                    hostname: hostname.expect("hostname"),
                    port: control_port,
                    version: env!("CARGO_PKG_VERSION").into(),
                    build_id: Some(account::updates::current_build_id().into()),
                    dashboard_protocol: remote_app::gateway::DASHBOARD_PROTOCOL,
                    control_protocol: remote_app::host::CONTROL_PROTOCOL,
                    applies_staged_updates: true,
                },
                remote_auth.clone().expect("remote auth"),
                state.chat.clone(),
                state.turns.clone(),
                stopping.clone(),
                persistent_host.then_some(stop_tx),
                host_requests,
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
    if let Some(session) = system::shell_env::detect_ssh_session() {
        eprint!("{}", session.instructions(actual_port));
    } else {
        eprintln!("orx up: dashboard on {url}");
        if let Some(warning) = system::process::missing_toolchain() {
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
        let restart = state.lifecycle.restart.clone();
        tokio::spawn(async move {
            crate::commands::remote_host::RESTART.notified().await;
            restart.notify_one();
        });
    }
    let restart = state.lifecycle.restart.clone();
    let (stop_monitoring, stop) = tokio::sync::watch::channel(());
    let monitor = tokio::spawn(::runs::monitor::keep_current(runs.clone(), stop.clone()));
    let watcher = tokio::spawn(::runs::watch::keep_watching(
        runs.clone(),
        {
            let state = state.clone();
            move || {
                let state = state.clone();
                async move {
                    match state.harnesses.cached_payload() {
                        Some(payload) => payload,
                        None => state.harnesses.detected(&HarnessQuery::default()).await,
                    }
                }
            }
        },
        stop.clone(),
    ));
    let record = tokio::spawn(record.keep_published(data_dir.clone(), stop));
    let mut restarting = false;
    let mut handing_off = false;
    let mut explicit_stop = false;
    let mut window_gone = false;
    let has_control = control_server.is_some();
    let served = tokio::select! {
        result = serve_listeners(listener, app, remote_endpoint) => result,
        changed = stop_rx.changed(), if persistent_host => {
            explicit_stop = changed.is_ok() && *stop_rx.borrow();
            Ok(())
        }
        _ = restart.notified() => { restarting = true; Ok(()) }
        _ = remote_hand_off(), if persistent_host || args.headless => { handing_off = true; Ok(()) }
        _ = hand_off_signal(), if !persistent_host => { handing_off = true; Ok(()) }
        _ = &mut window => {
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
        && (window_gone && took_over_remote_host
            || remote_auth
                .as_ref()
                .is_some_and(|auth| auth.attachment_count() > 0))
        && (window_gone || !app_window::quit_had_work());
    let hand_off = handing_off
        || hand_off_to_persistent
        || restarting && !state.lifecycle.reopen.load(Ordering::SeqCst);
    if has_control {
        stopping.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    #[cfg(unix)]
    if hand_off_to_persistent {
        if let Err(error) = crate::commands::remote_host::mark_restarting(&data_dir) {
            eprintln!("orx up: could not mark remote host hand-off: {error:#}");
        }
    }
    state.turns.stop_admitting();
    drop(stop_monitoring);
    for (name, task) in [
        ("run monitor", monitor),
        ("watcher", watcher),
        ("server record", record),
    ] {
        if let Err(error) = task.await {
            eprintln!("orx up: shutting down the {name}: {error}");
        }
    }
    if hand_off {
        agents::ONE_SHOTS.finish().await;
        state.turns.hand_off().await;
    } else if explicit_stop {
        state.turns.interrupt_all().await;
    } else {
        state.turns.stop_for_shutdown().await;
    }
    state.sign_ins.shutdown().await;
    state.remote_sessions.shutdown().await;
    state.terminals.shutdown().await;
    if !hand_off {
        agents::shutdown().await;
        state.turns.stop_kept().await;
    }
    state.turns.release_turn_leases();
    if let Some(server) = control_server {
        server.shutdown().await;
    }
    if hand_off {
        if let Err(error) =
            crate::commands::remote_host::ServerDescriptor::announce_relaunch(&data_dir, None)
        {
            eprintln!("orx up: the CLI will not wait out this restart: {error:#}");
        }
    }
    if hand_off || restarting {
        if let Err(error) =
            crate::commands::remote_host::ServerDescriptor::withdraw(&data_dir, &instance)
        {
            eprintln!(
                "orx up: could not withdraw the server descriptor before hand-off: {error:#}"
            );
        }
    }
    state.lifecycle.dashboard_locks.lock().unwrap().clear();
    served.map_err(|error| anyhow!("orx up: server error: {error}"))?;
    if hand_off && !restarting {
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
    if restarting {
        #[cfg(unix)]
        let restart_binary = (!persistent_host)
            .then(crate::commands::remote_host::take_restart_binary)
            .flatten();
        #[cfg(unix)]
        let restart_required_protocol =
            crate::commands::remote_host::take_restart_required_protocol();
        #[cfg(not(unix))]
        let restart_required_protocol: Option<u32> = None;
        #[cfg(unix)]
        let restart_protocol_pin_nonce =
            crate::commands::remote_host::take_restart_protocol_pin_nonce();
        #[cfg(not(unix))]
        let restart_protocol_pin_nonce: Option<String> = None;
        #[cfg(unix)]
        let restart_update_channel = crate::commands::remote_host::take_restart_update_channel();
        #[cfg(not(unix))]
        let restart_update_channel: Option<String> = None;
        match restart_update_channel.as_deref() {
            Some("stable") => {
                account::updates::set_channel_override(system::settings::ReleaseChannel::Stable);
            }
            Some("canary") => {
                account::updates::set_channel_override(system::settings::ReleaseChannel::Canary);
            }
            _ => {}
        }
        #[cfg(unix)]
        let switching_binary = restart_binary
            .as_ref()
            .is_some_and(|chosen| !same_install_binary(chosen));
        #[cfg(not(unix))]
        let switching_binary = false;
        let should_apply_update = !switching_binary
            && !state.lifecycle.reopen.load(Ordering::SeqCst)
            && !updates::updated_exe_on_disk().await
            && (!persistent_host
                || restart_required_protocol.is_some()
                || updates::deferred_update_due());
        if should_apply_update {
            drop(backend_lock);
            eprintln!("orx up: installing the update before restarting");
            let failures = updates::failure_count();
            if let Err(err) = updates::apply_now_with_options(
                false,
                restart_required_protocol,
                restart_update_channel.as_deref(),
            )
            .await
            {
                eprintln!("orx up: {err} Restarting on this version.");
            }
            if !updates::updated_exe_on_disk().await
                && updates::failure_count() == failures
                && !updates::updater_running()
            {
                updates::record_attempt(false);
            }
            let swap_settled = tokio::task::spawn_blocking(move || {
                updates::BackendLock::acquire(backend_lock_path)
            })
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
        } else {
            drop(backend_lock);
        }
        if let Some(nonce) = restart_protocol_pin_nonce.as_deref() {
            // SAFETY: Rust code reads the environment only through std, which locks it. This does
            // not cover a C library reading it on another thread at the same moment.
            unsafe { std::env::set_var(updates::PROTOCOL_PIN_NONCE_ENV, nonce) };
        }
        #[cfg(unix)]
        if let Some(instance) = remote_instance_id.as_deref() {
            let error = crate::commands::remote_host::relaunch(instance, actual_port);
            if let Some(nonce) = restart_protocol_pin_nonce.as_deref() {
                if let Err(cleanup_error) = updates::clear_required_protocol_pin_for_nonce(nonce) {
                    eprintln!(
                        "orx up: could not clear required update protocol pin: {cleanup_error:#}"
                    );
                }
            }
            return Err(anyhow!("Could not restart the remote host: {error}"));
        }
        if let Some(instance) = host_instance_id.as_deref() {
            // SAFETY: Rust code reads the environment only through std, which locks it. This does
            // not cover a C library reading it on another thread at the same moment.
            unsafe { std::env::set_var("ORX_REMOTE_INSTANCE", instance) };
        }
        eprintln!("orx up: restarting");
        #[cfg(unix)]
        let err = updates::relaunch_with(restart_binary);
        #[cfg(not(unix))]
        let err = updates::relaunch();
        if let Some(nonce) = restart_protocol_pin_nonce.as_deref() {
            if let Err(cleanup_error) = updates::clear_required_protocol_pin_for_nonce(nonce) {
                eprintln!(
                    "orx up: could not clear required update protocol pin: {cleanup_error:#}"
                );
            }
        }
        return Err(anyhow!("orx up: could not restart: {err}"));
    }
    Ok(())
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

#[cfg(unix)]
fn same_install_binary(chosen: &std::path::Path) -> bool {
    let Ok(current) = crate::commands::remote_host::current_launch_binary() else {
        return false;
    };
    current == chosen
        || system::paths::canonicalize(&current)
            .ok()
            .zip(system::paths::canonicalize(chosen).ok())
            .is_some_and(|(left, right)| left == right)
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

pub(crate) fn absolute_config_dir() -> std::path::PathBuf {
    let dir = system::paths::config_dir();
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
            account::telemetry::retry_outbox(crate::OWNERS);
        }
    });
}

const ORPHANED_RUN_SCAN_INTERVAL: Duration = Duration::from_secs(60);

async fn reclaim_orphaned_run_artifacts(
    leases: system::lease::Leases,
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
                let held = leases.clone();
                match tokio::task::spawn_blocking(move || {
                    ::runs::cleanup_orphaned_run_artifacts(&Store::open()?, &held)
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
                        (|store: &Store, leases: &system::lease::Leases| {
                            ::chats::Chats::clean_orphaned_attachments(store, leases)
                        })
                            as fn(&Store, &system::lease::Leases) -> Result<bool>,
                    ),
                    ("native chat history", |store: &Store, leases| {
                        ::chats::Chats::clean_orphaned_native_sessions(store, leases)
                    }),
                ];
                for (label, sweep) in sweeps {
                    let held = leases.clone();
                    match tokio::task::spawn_blocking(move || sweep(&Store::open()?, &held)).await {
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
