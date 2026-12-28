use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
#[cfg(unix)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt as _;
#[cfg(unix)]
use tokio::io::AsyncWriteExt as _;
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt as _, BufReader};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;

use crate::RemoteHostArgs;
#[cfg(unix)]
use crate::RemoteHostCommand;
use chats::Chats;
use remote_app::host::HostDescriptor;
#[cfg(unix)]
use remote_app::host::{
    ControlRequest, ControlResponse, RestartReq, StopPreview, StopRequest, ATTACHED_MARKER,
    HOST_MARKER, HOST_NOT_RESPONDING,
};
use store::Store;
use system::error::{anyhow, Context, Result};
pub(crate) use system::paths::canonical_data_dir;
use turns::Turns;

#[cfg(unix)]
static RESTART_BINARY: Mutex<Option<PathBuf>> = Mutex::new(None);
#[cfg(unix)]
static RESTART_REQUIRED_PROTOCOL: Mutex<Option<u32>> = Mutex::new(None);
#[cfg(unix)]
static RESTART_PROTOCOL_PIN_NONCE: Mutex<Option<String>> = Mutex::new(None);
#[cfg(unix)]
static RESTART_UPDATE_CHANNEL: Mutex<Option<String>> = Mutex::new(None);
pub(crate) static RESTART: tokio::sync::Notify = tokio::sync::Notify::const_new();
#[cfg(unix)]
pub(crate) static HAND_OFF: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[cfg(unix)]
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(unix)]
const START_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const COLD_START_TIMEOUT: Duration = Duration::from_secs(4 * 60);
#[cfg(unix)]
const ATTACHMENT_TIMEOUT: Duration = Duration::from_secs(20);
#[cfg(unix)]
const HEARTBEAT_GRACE: Duration = Duration::from_secs(2);
#[cfg(unix)]
const MAX_CONTROL_LINE: usize = 64 * 1024;

#[derive(Clone)]
pub(crate) struct RemoteAuth {
    attachments: Arc<RwLock<HashSet<[u8; 32]>>>,
    callback: [u8; 32],
}

impl RemoteAuth {
    pub(crate) fn new(callback: &str) -> Self {
        Self {
            attachments: Arc::new(RwLock::new(HashSet::new())),
            callback: digest(callback),
        }
    }

    #[cfg(unix)]
    pub(crate) fn register(&self, token: &str) {
        self.attachments.write().unwrap().insert(digest(token));
    }

    #[cfg(unix)]
    pub(crate) fn unregister(&self, token: &str) {
        self.attachments.write().unwrap().remove(&digest(token));
    }

    pub(crate) fn matches_attachment(&self, provided: &[u8]) -> bool {
        self.attachments.read().unwrap().contains(provided)
    }

    pub(crate) fn matches_callback(&self, provided: &[u8]) -> bool {
        constant_time_eq(provided, &self.callback)
    }

    pub(crate) fn attachment_count(&self) -> usize {
        self.attachments.read().unwrap().len()
    }
}

fn digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |difference, (left, right)| {
                difference | (left ^ right)
            })
            == 0
}

const LOCK_PROBE_RETRIES: u8 = 10;

pub(crate) struct DashboardLock {
    release: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for DashboardLock {
    fn drop(&mut self) {
        self.release.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl DashboardLock {
    pub(crate) fn acquire(data_dir: &Path) -> Result<Self> {
        let mut paths = vec![local_lock_path(data_dir)?, shared_path(data_dir, "lock")?];
        paths.dedup();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let result = (|| -> Result<()> {
                let mut locks = paths
                    .iter()
                    .map(|path| {
                        open_lock(path).map_err(|error| {
                            anyhow!("Could not open dashboard lock {}: {error}", path.display())
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;

                let mut probes_met = 0;
                let _guards = loop {
                    let claimed = locks
                        .iter_mut()
                        .zip(&paths)
                        .map(|(lock, path)| lock.try_write().map_err(|error| (path, error)))
                        .collect::<std::result::Result<Vec<_>, _>>();
                    match claimed {
                        Ok(guards) => break guards,
                        Err((path, error)) if !is_lock_conflict(&error) => {
                            return Err(lock_error(path, error))
                        }
                        Err(_) if probes_met == LOCK_PROBE_RETRIES => {
                            return Err(anyhow!(
                                "Another OpenResearch dashboard is already using this database."
                            ))
                        }
                        Err(_) => probes_met += 1,
                    }
                    std::thread::sleep(Duration::from_millis(20));
                };
                ready_tx.send(Ok(())).ok();
                let _ = release_rx.recv();
                Ok(())
            })();
            if let Err(error) = result {
                let _ = ready_tx.send(Err(error.to_string()));
            }
        });
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                release: Some(release_tx),
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(anyhow!(error))
            }
            Err(_) => {
                let _ = thread.join();
                Err(anyhow!("dashboard lock thread exited"))
            }
        }
    }
}

pub(crate) struct ControlServer {
    task: tokio::task::JoinHandle<()>,
    socket_path: PathBuf,
    descriptor_path: PathBuf,
    instance_id: String,
}

impl ControlServer {
    pub(crate) async fn shutdown(self) {
        let Self {
            task,
            socket_path,
            descriptor_path,
            instance_id,
        } = self;
        task.abort();
        let _ = task.await;
        let _ = std::fs::remove_file(socket_path);
        if read_descriptor(&descriptor_path).is_some_and(|descriptor| {
            descriptor.instance_id == instance_id && !keeper_client::handing_off()
        }) {
            let _ = std::fs::remove_file(descriptor_path);
        }
    }
}

#[cfg(unix)]
pub(crate) enum HostRequest {
    HandOff {
        commit: Box<dyn FnOnce() -> std::result::Result<(), String> + Send>,
        reply: HostReply,
    },
    Restart {
        stops: RestartReq,
        reply: HostReply,
    },
}

#[cfg(unix)]
type HostReply = tokio::sync::oneshot::Sender<std::result::Result<(), String>>;

#[cfg(unix)]
pub(crate) type HostRequests = tokio::sync::mpsc::Sender<HostRequest>;

#[cfg(not(unix))]
pub(crate) struct HostRequests;

#[cfg(not(unix))]
pub(crate) async fn start_control_server(
    _descriptor: HostDescriptor,
    _auth: RemoteAuth,
    _chat: Arc<Chats>,
    _turns: Arc<Turns>,
    _stopping: Arc<AtomicBool>,
    _stop: Option<watch::Sender<bool>>,
    _requests: HostRequests,
) -> Result<ControlServer> {
    Err(anyhow!(
        "Running as a persistent remote host needs a Unix domain socket for its control \
         channel, which Windows does not provide."
    ))
}

#[cfg(unix)]
#[derive(Clone)]
struct ControlContext {
    descriptor: HostDescriptor,
    auth: RemoteAuth,
    chat: Arc<Chats>,
    turns: Arc<Turns>,
    stopping: Arc<AtomicBool>,
    stop: Option<watch::Sender<bool>>,
    requests: HostRequests,
    control_gate: Arc<tokio::sync::Mutex<()>>,
}

#[cfg(unix)]
pub(crate) async fn start_control_server(
    descriptor: HostDescriptor,
    auth: RemoteAuth,
    chat: Arc<Chats>,
    turns: Arc<Turns>,
    stopping: Arc<AtomicBool>,
    stop: Option<watch::Sender<bool>>,
    requests: HostRequests,
) -> Result<ControlServer> {
    let data_dir = canonical_data_dir()?;
    let socket_path = control_socket_path(&data_dir)?;
    if let Ok(metadata) = std::fs::symlink_metadata(&socket_path) {
        if metadata.file_type().is_symlink() || metadata_uid(&metadata) != effective_uid() {
            return Err(anyhow!(
                "Refusing to replace an unsafe remote-host control socket."
            ));
        }
        std::fs::remove_file(&socket_path)?;
    }
    let listener = UnixListener::bind(&socket_path)?;
    set_mode(&socket_path, 0o600)?;
    let descriptor_path = descriptor_path(&data_dir)?;
    write_descriptor(&descriptor_path, &descriptor)?;
    let instance_id = descriptor.instance_id.clone();
    let context = ControlContext {
        descriptor,
        auth,
        chat,
        turns,
        stopping,
        stop,
        requests,
        control_gate: Arc::new(tokio::sync::Mutex::new(())),
    };
    let task = tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(connection) => connection,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            if stream
                .peer_cred()
                .map(|credentials| credentials.uid() != effective_uid())
                .unwrap_or(true)
            {
                continue;
            }
            let context = context.clone();
            tokio::spawn(async move {
                let _ = handle_control(stream, context).await;
            });
        }
    });
    Ok(ControlServer {
        task,
        socket_path,
        descriptor_path,
        instance_id,
    })
}

#[cfg(unix)]
async fn handle_control(stream: UnixStream, context: ControlContext) -> Result<()> {
    let ControlContext {
        descriptor,
        auth,
        chat,
        turns,
        stopping,
        stop,
        requests,
        control_gate,
    } = context;
    let mut reader = BufReader::new(stream);
    let line = tokio::time::timeout(CONTROL_TIMEOUT, read_bounded_line(&mut reader))
        .await
        .map_err(|_| anyhow!("Timed out reading a remote-host control message."))??;
    let request: ControlRequest = serde_json::from_str(&line)?;
    match request {
        ControlRequest::Restart {
            expected_instance_id,
            binary,
            required_dashboard_protocol,
            update_channel,
            requester_version,
            requester_build_id,
            legacy_fallback,
            stops,
        } => {
            let _control = control_gate.lock().await;
            if legacy_fallback {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "This OpenResearch remote host supports direct hand-off. Retry \
                                without legacy fallback."
                            .into(),
                    },
                )
                .await?;
                return Ok(());
            }
            if let Err(error) = verify_expected(&descriptor, Some(&expected_instance_id)) {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: error.to_string(),
                    },
                )
                .await?;
                return Ok(());
            }
            if let Some(version) = requester_version.as_deref() {
                let our_version = account::updates::current_version();
                let our_build = account::updates::current_build_id();
                if account::updates::build_is_newer(
                    (&our_version, our_build),
                    version,
                    requester_build_id.as_deref(),
                ) {
                    write_response(
                        reader.get_mut(),
                        &ControlResponse::Error {
                            error: format!(
                                "A newer OpenResearch remote host ({our_build}) is running on this \
                                 computer. Update OpenResearch, then start it again."
                            ),
                        },
                    )
                    .await?;
                    return Ok(());
                }
            }
            if stopping.load(Ordering::SeqCst) {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "The remote OpenResearch host is already stopping.".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            let descriptor_file = match canonical_data_dir().and_then(|dir| descriptor_path(&dir)) {
                Ok(path) => path,
                Err(error) => {
                    write_response(
                        reader.get_mut(),
                        &ControlResponse::Error {
                            error: format!(
                                "Could not resolve the remote host descriptor path: {error}"
                            ),
                        },
                    )
                    .await?;
                    return Ok(());
                }
            };
            let protocol_pin_nonce = match required_dashboard_protocol {
                Some(protocol) => match crate::updates::pin_required_protocol(protocol) {
                    Ok(nonce) => Some(nonce),
                    Err(error) => {
                        write_response(
                            reader.get_mut(),
                            &ControlResponse::Error {
                                error: format!(
                                    "Could not pin required dashboard protocol before restarting: \
                                     {error}"
                                ),
                            },
                        )
                        .await?;
                        return Ok(());
                    }
                },
                None => None,
            };
            let restarting = HostDescriptor {
                restarting_until: Some(unix_seconds() + START_TIMEOUT.as_secs()),
                ..descriptor.clone()
            };
            let begun = match write_descriptor(&descriptor_file, &restarting) {
                Ok(()) => {
                    let already_stopping =
                        || Err("The remote OpenResearch host is already stopping.".into());
                    let (reply, begun) = tokio::sync::oneshot::channel();
                    match requests.send(HostRequest::Restart { stops, reply }).await {
                        Ok(()) => begun.await.unwrap_or_else(|_| already_stopping()),
                        Err(_) => already_stopping(),
                    }
                }
                Err(error) => Err(format!(
                    "Could not update the remote host descriptor: {error}"
                )),
            };
            if let Err(mut message) = begun {
                if let Err(error) = write_descriptor(&descriptor_file, &descriptor) {
                    message.push_str(&format!(
                        " (also could not restore the remote host descriptor: {error})"
                    ));
                }
                if let Some(nonce) = protocol_pin_nonce.as_deref() {
                    if let Err(cleanup_error) =
                        crate::updates::clear_required_protocol_pin_for_nonce(nonce)
                    {
                        message.push_str(&format!(
                            " (also could not clear the required update protocol pin: {cleanup_error})"
                        ));
                    }
                }
                write_response(reader.get_mut(), &ControlResponse::Error { error: message })
                    .await?;
                return Ok(());
            }
            *RESTART_BINARY.lock().unwrap() = Some(binary);
            *RESTART_REQUIRED_PROTOCOL.lock().unwrap() = required_dashboard_protocol;
            *RESTART_PROTOCOL_PIN_NONCE.lock().unwrap() = protocol_pin_nonce;
            *RESTART_UPDATE_CHANNEL.lock().unwrap() = update_channel;
            stopping.store(true, Ordering::SeqCst);
            let response = write_response(
                reader.get_mut(),
                &ControlResponse::Stopping {
                    descriptor: restarting,
                },
            )
            .await;
            RESTART.notify_one();
            response?;
        }
        ControlRequest::Status => {
            if stopping.load(Ordering::SeqCst) {
                let descriptor = read_descriptor(&descriptor_path(&canonical_data_dir()?)?)
                    .unwrap_or(descriptor);
                write_response(reader.get_mut(), &ControlResponse::Stopping { descriptor }).await?;
                return Ok(());
            }
            let active_runs = active_run_count().unwrap_or_else(|error| {
                eprintln!("orx up: could not count running experiments, so at least one is assumed: {error:#}");
                1
            });
            let preview = stop_preview(&chat, &turns, &auth, active_runs).await;
            write_response(
                reader.get_mut(),
                &ControlResponse::Status {
                    descriptor,
                    preview,
                },
            )
            .await?;
        }
        ControlRequest::Attach {
            expected_instance_id,
            token,
        } => {
            let _control = control_gate.lock().await;
            if stopping.load(Ordering::SeqCst) {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "The remote OpenResearch host is stopping.".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            if expected_instance_id != descriptor.instance_id {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "The remote OpenResearch host changed. Retry the connection.".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            validate_token(&token)?;
            auth.register(&token);
            if let Err(error) =
                write_response(reader.get_mut(), &ControlResponse::Attached { descriptor }).await
            {
                auth.unregister(&token);
                return Err(error);
            }
            drop(_control);
            let result = async {
                loop {
                    let line = heartbeat_timeout(read_bounded_line(&mut reader))
                        .await
                        .map_err(|_| anyhow!("Remote attachment heartbeat expired."))??;
                    if line != "ping" {
                        return Err(anyhow!("Invalid remote attachment heartbeat."));
                    }
                }
            }
            .await;
            auth.unregister(&token);
            result?;
        }
        ControlRequest::Stop {
            expected_instance_id,
            expected_preview,
            legacy_fallback,
        } => {
            let _control = control_gate.lock().await;
            if legacy_fallback {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "This OpenResearch remote host supports direct hand-off. Retry \
                                without legacy fallback."
                            .into(),
                    },
                )
                .await?;
                return Ok(());
            }
            let Some(stop) = stop.as_ref() else {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "This computer is running an interactive OpenResearch desktop or \
                                local dashboard. Disconnect without stopping the host, or quit \
                                OpenResearch on that computer."
                            .into(),
                    },
                )
                .await?;
                return Ok(());
            };
            if stopping.load(Ordering::SeqCst) {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "The remote OpenResearch host is already stopping.".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            let active_runs = match active_run_count() {
                Ok(count) => count,
                Err(error) => {
                    write_response(
                        reader.get_mut(),
                        &ControlResponse::Error {
                            error: format!(
                                "Could not check for running experiments on this machine, so \
                                 OpenResearch was not stopped. Try again. The error was: \
                                 {error:#}"
                            ),
                        },
                    )
                    .await?;
                    return Ok(());
                }
            };
            let preview = stop_preview(&chat, &turns, &auth, active_runs).await;
            if expected_instance_id != descriptor.instance_id || expected_preview != preview {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Conflict {
                        error: "Remote activity changed. Review the current work before stopping."
                            .into(),
                        descriptor,
                        preview,
                    },
                )
                .await?;
                return Ok(());
            }
            if stopping
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "The remote OpenResearch host is already stopping.".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            let response = write_response(reader.get_mut(), &ControlResponse::Accepted).await;
            let _ = stop.send(true);
            response?;
        }
        ControlRequest::HandOff {
            expected_instance_id,
            version,
            build_id,
        } => {
            let _control = control_gate.lock().await;
            if let Err(error) = verify_expected(&descriptor, Some(&expected_instance_id)) {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: error.to_string(),
                    },
                )
                .await?;
                return Ok(());
            }
            let our_version = account::updates::current_version();
            let our_build = account::updates::current_build_id();
            if account::updates::build_is_newer(
                (&our_version, our_build),
                &version,
                build_id.as_deref(),
            ) {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: format!(
                            "A newer OpenResearch remote host ({our_build}) is running on this \
                             computer. Update OpenResearch, then start it again."
                        ),
                    },
                )
                .await?;
                return Ok(());
            }
            if stopping.load(Ordering::SeqCst) {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "The remote OpenResearch host is already stopping.".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            if stop.is_none() {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "This OpenResearch dashboard does not accept remote hand-off."
                            .into(),
                    },
                )
                .await?;
                return Ok(());
            }
            let mut next_descriptor = descriptor;
            next_descriptor.restarting_until = Some(unix_seconds() + START_TIMEOUT.as_secs());
            let published = next_descriptor.clone();
            let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
            let request = HostRequest::HandOff {
                commit: Box::new(move || {
                    let data_dir = canonical_data_dir().map_err(|error| format!("{error:#}"))?;
                    let path = descriptor_path(&data_dir).map_err(|error| format!("{error:#}"))?;
                    write_descriptor(&path, &published).map_err(|error| format!("{error:#}"))
                }),
                reply: reply_tx,
            };
            if requests.send(request).await.is_err() {
                write_response(
                    reader.get_mut(),
                    &ControlResponse::Error {
                        error: "The remote OpenResearch host is already stopping.".into(),
                    },
                )
                .await?;
                return Ok(());
            }
            match reply_rx.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    write_response(reader.get_mut(), &ControlResponse::Error { error }).await?;
                    return Ok(());
                }
                Err(_) => {
                    write_response(
                        reader.get_mut(),
                        &ControlResponse::Error {
                            error: "The remote OpenResearch host is already stopping.".into(),
                        },
                    )
                    .await?;
                    return Ok(());
                }
            }
            stopping.store(true, Ordering::SeqCst);
            let response = write_response(
                reader.get_mut(),
                &ControlResponse::HandingOff {
                    descriptor: next_descriptor,
                },
            )
            .await;
            HAND_OFF.notify_one();
            response?;
        }
    }
    Ok(())
}

pub(crate) fn active_run_count() -> Result<usize> {
    // Read-only: opening for writing queues behind every chat writer, past the control timeout.
    let store = Store::open_read_only(system::paths::data_dir())?;
    runs::count_active_runs(&store, compute::jobs::localbox::orphaned_job_is_running)
}

#[cfg(unix)]
async fn stop_preview(
    chat: &Chats,
    turns: &Arc<Turns>,
    auth: &RemoteAuth,
    active_run_count: usize,
) -> StopPreview {
    StopPreview {
        active_turn_count: turns.busy().await.len(),
        queued_message_count: chat.queued_count(),
        pending_permission_count: turns.permissions().pending_permission_count(),
        active_run_count,
        attachment_count: auth.attachment_count(),
    }
}

#[cfg(not(unix))]
pub(crate) async fn run(_args: RemoteHostArgs) -> Result<()> {
    Err(anyhow!(
        "`orx remote-host` needs a Unix domain socket for its control channel, which Windows \
         does not provide."
    ))
}

#[cfg(unix)]
pub(crate) async fn run(args: RemoteHostArgs) -> Result<()> {
    match args.command {
        RemoteHostCommand::Ensure { expected_instance } => ensure(expected_instance).await,
        RemoteHostCommand::Status => print_status().await,
        RemoteHostCommand::Restart {
            expected_instance,
            require_dashboard_protocol,
            channel,
            stop_agents,
            stop_sessions,
        } => {
            let stops = RestartReq {
                stop_agents,
                stop_sessions,
            };
            restart(
                &expected_instance,
                require_dashboard_protocol,
                channel,
                stops,
            )
            .await
        }
        RemoteHostCommand::Attach { expected_instance } => attach(&expected_instance).await,
        RemoteHostCommand::Stop => stop().await,
    }
}

#[cfg(unix)]
async fn ensure(expected_instance: Option<String>) -> Result<()> {
    let data_dir = canonical_data_dir()?;
    let deadline = tokio::time::Instant::now() + COLD_START_TIMEOUT;
    loop {
        let descriptor = read_descriptor(&descriptor_path(&data_dir)?);
        if !descriptor.as_ref().is_some_and(|descriptor| {
            descriptor
                .restarting_until
                .is_some_and(|until| until > unix_seconds())
        }) {
            break;
        }
        verify_expected(descriptor.as_ref().unwrap(), expected_instance.as_deref())?;
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!(
                "Timed out waiting for the OpenResearch host to restart."
            ));
        }
        tokio::time::sleep(system::clock::paced(Duration::from_millis(100))).await;
    }
    if expected_instance.is_some() {
        let expected = await_start(&data_dir, deadline, || async {
            match live_descriptor(&data_dir).await? {
                LiveHost::Running(descriptor) => {
                    verify_expected(&descriptor, expected_instance.as_deref())?;
                    Ok(Some(descriptor))
                }
                LiveHost::Stopping(descriptor) => {
                    verify_expected(&descriptor, expected_instance.as_deref())?;
                    Err(anyhow!(
                        "The expected OpenResearch host is stopping. Retry after it exits."
                    ))
                }
                LiveHost::Missing => {
                    if published_server(&data_dir).is_some_and(|server| server.headless) {
                        ensure_server_lock_free(&data_dir)?;
                    }
                    Ok(None)
                }
            }
        })
        .await?;
        if let Some(descriptor) = expected {
            return print_descriptor(&descriptor);
        }
        ensure_server_lock_free(&data_dir)?;
        return Err(anyhow!(
            "The expected OpenResearch host is no longer running. Start a new host explicitly."
        ));
    }
    if let LiveHost::Running(descriptor) = live_descriptor(&data_dir).await? {
        return print_descriptor(&descriptor);
    }

    let started = ensure_started(&data_dir, deadline, ServerMode::Persistent, || async {
        match live_descriptor(&data_dir).await? {
            LiveHost::Running(descriptor) => Ok(Some(descriptor)),
            LiveHost::Stopping(_) => {
                wait_for_server_lock_free(&data_dir, deadline).await?;
                Ok(None)
            }
            LiveHost::Missing => {
                if let Some(server) = ServerDescriptor::live(&data_dir).await? {
                    hand_off_headless(&data_dir, &server, deadline).await?;
                }
                Ok(None)
            }
        }
    })
    .await?;
    print_descriptor(&started)
}

#[cfg(unix)]
async fn print_status() -> Result<()> {
    let data_dir = canonical_data_dir()?;
    let response = control_exchange(&data_dir, &ControlRequest::Status).await?;
    if !server_lock_is_held(&data_dir)? {
        return Err(anyhow!("The remote-host descriptor is stale."));
    }
    println!("{HOST_MARKER}{}", serde_json::to_string(&response)?);
    Ok(())
}

#[cfg(unix)]
async fn heartbeat_timeout<T>(
    read: impl std::future::Future<Output = T>,
) -> Result<T, tokio::time::error::Elapsed> {
    tokio::pin!(read);
    match tokio::time::timeout(system::clock::paced(ATTACHMENT_TIMEOUT), &mut read).await {
        Ok(line) => Ok(line),
        Err(_) => tokio::time::timeout(HEARTBEAT_GRACE, read).await,
    }
}

#[cfg(unix)]
async fn attach(expected_instance: &str) -> Result<()> {
    let mut input = BufReader::new(tokio::io::stdin());
    let token = tokio::time::timeout(Duration::from_secs(10), read_bounded_line(&mut input))
        .await
        .map_err(|_| anyhow!("Timed out waiting for the remote attachment credential."))??;
    validate_token(&token)?;
    let data_dir = canonical_data_dir()?;
    let mut stream = UnixStream::connect(control_socket_path(&data_dir)?).await?;
    write_request(
        &mut stream,
        &ControlRequest::Attach {
            expected_instance_id: expected_instance.to_string(),
            token,
        },
    )
    .await?;
    let mut reader = BufReader::new(stream);
    let response: ControlResponse = serde_json::from_str(&read_bounded_line(&mut reader).await?)?;
    match response {
        ControlResponse::Attached { .. } => {
            let mut stdout = tokio::io::stdout();
            stdout
                .write_all(format!("{ATTACHED_MARKER}\n").as_bytes())
                .await?;
            stdout.flush().await?;
        }
        ControlResponse::Error { error } => return Err(anyhow!(error)),
        _ => return Err(anyhow!("Unexpected remote-host attachment response.")),
    }

    loop {
        let mut line = String::new();
        match heartbeat_timeout(input.read_line(&mut line)).await {
            Ok(Ok(read)) if read > 0 && line.trim() == "ping" => {
                reader.get_mut().write_all(b"ping\n").await?;
                reader.get_mut().flush().await?;
            }
            _ => return Ok(()),
        }
    }
}

#[cfg(unix)]
fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_secs()
}

#[cfg(unix)]
pub(crate) fn current_launch_binary() -> Result<PathBuf> {
    #[cfg(all(desktop_app, target_os = "linux"))]
    if let Some(appimage) = crate::updates::running_appimage() {
        return Ok(appimage);
    }
    Ok(system::paths::spawnable_exe()?)
}

#[cfg(unix)]
async fn restart(
    expected_instance: &str,
    required_dashboard_protocol: Option<u32>,
    update_channel: Option<String>,
    stops: RestartReq,
) -> Result<()> {
    let binary = current_launch_binary()?;
    let response = control_exchange(
        &canonical_data_dir()?,
        &ControlRequest::Restart {
            expected_instance_id: expected_instance.into(),
            binary,
            required_dashboard_protocol,
            update_channel,
            requester_version: None,
            requester_build_id: None,
            legacy_fallback: false,
            stops,
        },
    )
    .await?;
    match response {
        ControlResponse::Stopping { .. } => Ok(()),
        ControlResponse::Error { error } => Err(anyhow!(error)),
        _ => Err(anyhow!(
            "The remote host refused to restart. Reconnect and try again."
        )),
    }
}

pub(crate) fn instance_id() -> String {
    let instance =
        std::env::var("ORX_REMOTE_INSTANCE").unwrap_or_else(|_| uuid::Uuid::new_v4().to_string());
    // SAFETY: Rust code reads the environment only through std, which locks it. This does not
    // cover a C library reading it on another thread at the same moment.
    unsafe { std::env::remove_var("ORX_REMOTE_INSTANCE") };
    instance
}

#[cfg(unix)]
pub(crate) fn take_restart_binary() -> Option<PathBuf> {
    RESTART_BINARY.lock().unwrap().take()
}

#[cfg(unix)]
pub(crate) fn take_restart_required_protocol() -> Option<u32> {
    RESTART_REQUIRED_PROTOCOL.lock().unwrap().take()
}

#[cfg(unix)]
pub(crate) fn take_restart_protocol_pin_nonce() -> Option<String> {
    RESTART_PROTOCOL_PIN_NONCE.lock().unwrap().take()
}

#[cfg(unix)]
pub(crate) fn take_restart_update_channel() -> Option<String> {
    RESTART_UPDATE_CHANNEL.lock().unwrap().take()
}

#[cfg(unix)]
pub(crate) fn relaunch(instance: &str, port: u16) -> std::io::Error {
    use std::os::unix::process::CommandExt as _;
    let exe = match take_restart_binary() {
        Some(path) => Ok(path),
        None => {
            #[cfg(all(desktop_app, target_os = "linux"))]
            if let Some(appimage) = crate::updates::running_appimage() {
                Ok(appimage)
            } else {
                system::paths::spawnable_exe()
            }
            #[cfg(not(all(desktop_app, target_os = "linux")))]
            {
                system::paths::spawnable_exe()
            }
        }
    };
    let Ok(exe) = exe else {
        return std::io::Error::other("could not resolve remote host executable");
    };
    let mut command = system::process::command(&exe);
    if exe
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".appimage"))
    {
        system::shell_env::restore_host_gui_env(&mut command);
        command.arg("server");
    }
    command
        .args([
            "up",
            "--remote-host",
            "--no-browser",
            "--port",
            &port.to_string(),
        ])
        .env("ORX_REMOTE_INSTANCE", instance)
        .stdin(std::process::Stdio::inherit())
        .exec()
}

#[cfg(unix)]
async fn stop() -> Result<()> {
    let mut input = BufReader::new(tokio::io::stdin());
    let request: StopRequest = serde_json::from_str(&read_bounded_line(&mut input).await?)?;
    let data_dir = canonical_data_dir()?;
    let response = control_exchange(
        &data_dir,
        &ControlRequest::Stop {
            expected_instance_id: request.expected_instance_id,
            expected_preview: request.expected_preview,
            legacy_fallback: false,
        },
    )
    .await?;
    println!("{HOST_MARKER}{}", serde_json::to_string(&response)?);
    Ok(())
}

#[cfg(unix)]
enum LiveHost {
    Running(HostDescriptor),
    Stopping(HostDescriptor),
    Missing,
}

#[cfg(unix)]
async fn live_descriptor(data_dir: &Path) -> Result<LiveHost> {
    let response = match control_exchange(data_dir, &ControlRequest::Status).await {
        Ok(response) => Ok(response),
        Err(error) if error.is::<tokio::time::error::Elapsed>() => Err(error),
        Err(_) => return Ok(LiveHost::Missing),
    };
    if !server_lock_is_held(data_dir).unwrap_or(false) {
        return Ok(LiveHost::Missing);
    }
    Ok(match response? {
        ControlResponse::Status { descriptor, .. } => LiveHost::Running(descriptor),
        ControlResponse::Stopping { descriptor } => LiveHost::Stopping(descriptor),
        _ => LiveHost::Missing,
    })
}

#[cfg(unix)]
fn server_lock_is_held(data_dir: &Path) -> Result<bool> {
    lock_is_held(&shared_path(data_dir, "lock")?)
}

fn lock_is_held(path: &Path) -> Result<bool> {
    let lock = open_lock(path)?;
    match lock.try_read() {
        Ok(_) => Ok(false),
        Err(error) if is_lock_conflict(&error) => Ok(true),
        Err(error) => Err(lock_error(path, error)),
    }
}

#[cfg(unix)]
async fn wait_for_server_lock_free(data_dir: &Path, deadline: tokio::time::Instant) -> Result<()> {
    tokio::time::timeout_at(deadline, async {
        loop {
            if !server_lock_is_held(data_dir)? {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| anyhow!("Timed out waiting for the previous OpenResearch host to stop."))?
}

#[cfg(unix)]
async fn control_exchange(data_dir: &Path, request: &ControlRequest) -> Result<ControlResponse> {
    tokio::time::timeout(CONTROL_TIMEOUT, async {
        let mut stream = UnixStream::connect(control_socket_path(data_dir)?).await?;
        write_request(&mut stream, request).await?;
        let mut reader = BufReader::new(stream);
        let line = read_bounded_line(&mut reader).await?;
        Ok::<_, system::error::Error>(serde_json::from_str(&line)?)
    })
    .await
    .map_err(|elapsed| {
        system::error::Error::new(elapsed)
            .context(format!("{HOST_NOT_RESPONDING} Try again in a moment."))
    })?
}

#[cfg(unix)]
async fn write_request(stream: &mut UnixStream, request: &ControlRequest) -> Result<()> {
    stream
        .write_all(serde_json::to_string(request)?.as_bytes())
        .await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(unix)]
async fn write_response(stream: &mut UnixStream, response: &ControlResponse) -> Result<()> {
    stream
        .write_all(serde_json::to_string(response)?.as_bytes())
        .await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(unix)]
async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> Result<String> {
    let mut line = String::new();
    let read = (&mut *reader)
        .take((MAX_CONTROL_LINE + 1) as u64)
        .read_line(&mut line)
        .await?;
    if read == 0 {
        return Err(anyhow!("Remote-host control message was empty."));
    }
    if read > MAX_CONTROL_LINE {
        return Err(anyhow!("Remote-host control message was too large."));
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

#[cfg(unix)]
fn validate_token(token: &str) -> Result<()> {
    if token.len() < 32 || token.len() > 256 || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(anyhow!("Invalid remote attachment credential."));
    }
    Ok(())
}

#[cfg(unix)]
fn verify_expected(descriptor: &HostDescriptor, expected: Option<&str>) -> Result<()> {
    if expected.is_some_and(|expected| expected != descriptor.instance_id) {
        return Err(anyhow!(
            "A different OpenResearch host is running on {}. Start a new connection explicitly.",
            descriptor.hostname
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn print_descriptor(descriptor: &HostDescriptor) -> Result<()> {
    println!("{HOST_MARKER}{}", serde_json::to_string(descriptor)?);
    Ok(())
}

static READY_PIPE: Mutex<Option<File>> = Mutex::new(None);

pub(crate) fn prepare_readiness_pipe() -> Result<()> {
    let Some(pipe) = std::env::var_os("ORX_SERVER_READY_PIPE") else {
        return Ok(());
    };
    // SAFETY: `main` calls this before it starts any thread.
    unsafe { std::env::remove_var("ORX_SERVER_READY_PIPE") };
    #[cfg(unix)]
    let file = {
        let pipe: usize = pipe.to_string_lossy().parse()?;
        use std::os::fd::FromRawFd as _;
        let pipe = i32::try_from(pipe)?;
        // SAFETY: the parent passed this process the write end of its readiness pipe in
        // ORX_SERVER_READY_PIPE, removed above, so nothing else here owns or closes the fd.
        let file = unsafe { File::from_raw_fd(pipe) };
        // SAFETY: `pipe` is the open fd `file` now owns; F_SETFD only changes its flags.
        if unsafe { libc::fcntl(pipe, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(std::io::Error::last_os_error().into());
        }
        file
    };
    #[cfg(windows)]
    let file = OpenOptions::new().write(true).open(pipe)?;
    *READY_PIPE.lock().unwrap() = Some(file);
    Ok(())
}

#[derive(Clone, Copy)]
enum ServerMode {
    Persistent,
    Headless,
}

impl ServerMode {
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Persistent => &["up", "--no-browser", "--remote-host", "--port", "0"],
            Self::Headless => &["up", "--headless", "--port", "0"],
        }
    }
}

enum Readiness {
    #[cfg(unix)]
    Pipe(tokio::net::unix::pipe::Receiver),
    #[cfg(windows)]
    Named(tokio::net::windows::named_pipe::NamedPipeServer),
}

impl Readiness {
    async fn wait(self) -> std::io::Result<()> {
        let mut byte = [0];
        match self {
            #[cfg(unix)]
            Self::Pipe(mut reader) => reader.read_exact(&mut byte).await?,
            #[cfg(windows)]
            Self::Named(mut server) => {
                server.connect().await?;
                server.read_exact(&mut byte).await?
            }
        };
        Ok(())
    }
}

fn spawn_detached_host(
    data_dir: &Path,
    mode: ServerMode,
    extra_env: Option<(&str, &str)>,
) -> Result<(std::process::Child, Option<Readiness>)> {
    #[cfg(unix)]
    if matches!(mode, ServerMode::Persistent) {
        ensure_server_lock_free(data_dir)?;
    }
    #[cfg(unix)]
    let readiness = if matches!(mode, ServerMode::Headless) {
        Some(std::io::pipe()?)
    } else {
        None
    };
    #[cfg(windows)]
    let readiness = if matches!(mode, ServerMode::Headless) {
        let path = format!(r"\\.\pipe\orx-ready-{}", uuid::Uuid::new_v4());
        let server = tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&path)?;
        Some((server, path))
    } else {
        None
    };
    #[cfg(all(desktop_app, target_os = "linux"))]
    let (executable, appimage_mode) = match crate::updates::running_appimage() {
        Some(appimage) => (appimage, true),
        None => (std::env::current_exe()?, false),
    };
    #[cfg(not(all(desktop_app, target_os = "linux")))]
    let (executable, appimage_mode) = (std::env::current_exe()?, false);
    let log_path = runtime_path(data_dir, "log")?;
    let log = open_runtime_log(&log_path)?;
    let mut command = system::process::command(&executable);
    if appimage_mode {
        system::shell_env::restore_host_gui_env(&mut command);
        command.arg("server");
    }
    command
        .args(mode.args())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    if matches!(mode, ServerMode::Headless) {
        command.env("ORX_DATA_DIR", data_dir);
    }
    if let Some((key, value)) = extra_env {
        command.env(key, value);
    }
    #[cfg(unix)]
    if let Some((_, writer)) = &readiness {
        use std::os::fd::AsRawFd as _;
        command.env("ORX_SERVER_READY_PIPE", writer.as_raw_fd().to_string());
    }
    #[cfg(windows)]
    if let Some((_, path)) = &readiness {
        command.env("ORX_SERVER_READY_PIPE", path);
    }
    // SAFETY: the pre_exec hook runs in the forked child before exec and only calls fcntl and
    // setsid, which are async-signal-safe and allocate nothing. `ready_fd` is the pipe's write
    // end, kept open by `readiness` until after spawn.
    #[cfg(unix)]
    unsafe {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::process::CommandExt as _;
        let ready_fd = readiness.as_ref().map(|(_, writer)| writer.as_raw_fd());
        command.pre_exec(move || {
            if let Some(fd) = ready_fd {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            if libc::setsid() == -1 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    #[cfg(not(windows))]
    let spawned = command.spawn();
    #[cfg(windows)]
    let spawned = {
        use windows_sys::Win32::Foundation::{
            GetHandleInformation, SetHandleInformation, HANDLE_FLAG_INHERIT,
        };
        use windows_sys::Win32::System::Console::{
            GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        };
        let inheritable: Vec<_> = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .into_iter()
            // SAFETY: GetStdHandle takes a constant id and only reads this process's handle table.
            .map(|id| unsafe { GetStdHandle(id) })
            // SAFETY: `handle` came from GetStdHandle and `flags` outlives the call; an invalid or
            // null handle makes GetHandleInformation fail rather than touch memory.
            .filter(|&handle| unsafe {
                let mut flags = 0;
                GetHandleInformation(handle, &mut flags) != 0
                    && flags & HANDLE_FLAG_INHERIT != 0
                    && SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) != 0
            })
            .collect();
        let spawned = command.spawn();
        for handle in inheritable {
            // SAFETY: `handle` is a std handle this process still owns; this restores the flag cleared above.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
        }
        spawned
    };

    match spawned {
        Ok(child) => {
            #[cfg(unix)]
            let readiness = readiness
                .map(|(reader, _)| {
                    tokio::net::unix::pipe::Receiver::from_owned_fd(reader.into())
                        .map(Readiness::Pipe)
                })
                .transpose()?;
            #[cfg(windows)]
            let readiness = readiness.map(|(server, _)| Readiness::Named(server));
            return Ok((child, readiness));
        }
        Err(error) if matches!(mode, ServerMode::Headless) => return Err(error.into()),
        Err(_) => {}
    }
    let log = open_runtime_log(&log_path)?;
    let mut fallback = system::process::command("nohup");
    if appimage_mode {
        system::shell_env::restore_host_gui_env(&mut fallback);
    }
    fallback.arg(&executable);
    if appimage_mode {
        fallback.arg("server");
    }
    if let Some((key, value)) = extra_env {
        fallback.env(key, value);
    }
    let child = fallback
        .args(mode.args())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()
        .map_err(|error| anyhow!("Could not start the persistent OpenResearch host: {error}"))?;
    Ok((child, None))
}

#[cfg(unix)]
pub(crate) async fn hand_off_headless(
    data_dir: &Path,
    server: &ServerDescriptor,
    deadline: tokio::time::Instant,
) -> Result<bool> {
    let handed_off = server.headless && request_headless_hand_off(server).await?;
    if handed_off {
        wait_for_server_lock_free(data_dir, deadline).await?;
    }
    Ok(handed_off)
}

#[cfg(unix)]
async fn request_headless_hand_off(server: &ServerDescriptor) -> Result<bool> {
    let url = format!("http://127.0.0.1:{}/api/headless/hand-off", server.port);
    let client = system::net::loopback_client()
        .build()
        .context("Could not build loopback HTTP client")?;
    let response = client
        .post(&url)
        .bearer_auth(&server.token)
        .json(&serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "buildId": account::updates::current_build_id(),
        }))
        .timeout(CONTROL_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("Could not request headless server hand-off at {url}"))?;
    match response.status() {
        status if status.is_success() => Ok(true),
        reqwest::StatusCode::NOT_FOUND => Ok(false),
        status => {
            let detail = response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|value| value["error"].as_str().map(str::to_string));
            match detail {
                Some(message) => Err(anyhow!("{message}")),
                None => Err(anyhow!(
                    "Headless OpenResearch server at {url} refused hand-off ({status})"
                )),
            }
        }
    }
}

#[cfg(unix)]
fn published_server(data_dir: &Path) -> Option<ServerDescriptor> {
    let path = runtime_path(data_dir, "server.json").ok()?;
    let descriptor: ServerDescriptor = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    runs::process::identity(descriptor.pid)
        .is_some_and(|identity| identity.starttime == descriptor.starttime)
        .then_some(descriptor)
}

#[cfg(unix)]
pub(crate) fn mark_restarting(data_dir: &Path) -> Result<()> {
    let path = descriptor_path(data_dir)?;
    if let Some(mut descriptor) = read_descriptor(&path) {
        descriptor.restarting_until = Some(unix_seconds() + START_TIMEOUT.as_secs());
        write_descriptor(&path, &descriptor)?;
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn spawn_persistent_hand_off(data_dir: &Path, instance_id: &str) -> Result<()> {
    let _ = spawn_detached_host(
        data_dir,
        ServerMode::Persistent,
        Some(("ORX_REMOTE_INSTANCE", instance_id)),
    )?;
    Ok(())
}

pub(crate) async fn is_remote_auth_server(port: u16) -> Result<bool> {
    let url = format!("http://127.0.0.1:{port}/api/health");
    let client = system::net::loopback_client()
        .build()
        .context("Could not build loopback HTTP client")?;
    let response = client
        .get(&url)
        .timeout(Duration::from_millis(500))
        .send()
        .await
        .with_context(|| format!("Could not check OpenResearch server health at {url}"))?;
    match response.status() {
        reqwest::StatusCode::UNAUTHORIZED => Ok(true),
        status if status.is_success() => Ok(false),
        status => Err(anyhow!(
            "OpenResearch server at {url} returned unexpected status {status}"
        )),
    }
}

#[cfg(unix)]
pub(crate) fn recorded_remote_port(data_dir: &Path) -> Option<u16> {
    let path = descriptor_path(data_dir).ok()?;
    read_descriptor(&path).map(|descriptor| descriptor.port)
}

#[cfg(unix)]
pub(crate) enum TakeoverOutcome {
    HandedOff { instance_id: String },
    Exited,
    WindowClosed,
    NewerHost { build: String },
    Refused(String),
}

#[cfg(unix)]
pub(crate) async fn hand_off_remote_host(
    data_dir: &Path,
    server: &ServerDescriptor,
    window: &mut tokio::task::JoinHandle<()>,
) -> Result<TakeoverOutcome> {
    let descriptor = {
        let mut attempts = 0_u8;
        loop {
            let status = match control_exchange(data_dir, &ControlRequest::Status).await {
                Ok(response) => response,
                Err(error) => {
                    return Ok(TakeoverOutcome::Refused(format!(
                        "An OpenResearch remote host (PID {}) is using this database, but its control \
                         socket did not answer ({error}). Stop it with `kill {}`, then restart OpenResearch.",
                        server.pid, server.pid
                    )));
                }
            };
            match status {
                ControlResponse::Status { descriptor, .. } => break descriptor,
                ControlResponse::Stopping { descriptor } if attempts < 2 => {
                    attempts += 1;
                    let restarting = descriptor
                        .restarting_until
                        .is_some_and(|until| until > unix_seconds());
                    let settled = async {
                        if restarting {
                            return wait_for_restarted_host(data_dir, &descriptor.instance_id)
                                .await;
                        }
                        let deadline = tokio::time::Instant::now() + START_TIMEOUT;
                        wait_for_server_lock_free(data_dir, deadline).await
                    };
                    tokio::select! {
                        settled = settled => settled?,
                        _ = &mut *window => return Ok(TakeoverOutcome::WindowClosed),
                    }
                    if !restarting && matches!(live_descriptor(data_dir).await?, LiveHost::Missing)
                    {
                        return Ok(TakeoverOutcome::Exited);
                    }
                }
                ControlResponse::Stopping { .. } => {
                    return Ok(TakeoverOutcome::Refused(format!(
                        "An OpenResearch remote host (PID {}) is still stopping. Wait a moment \
                         and try again.",
                        server.pid
                    )));
                }
                ControlResponse::Error { error } => return Ok(TakeoverOutcome::Refused(error)),
                _ => {
                    return Ok(TakeoverOutcome::Refused(format!(
                        "An OpenResearch remote host (PID {}) returned an unexpected control response. \
                         Stop it with `kill {}`, then restart OpenResearch.",
                        server.pid, server.pid
                    )));
                }
            }
        }
    };
    let their_build = descriptor
        .build_id
        .as_deref()
        .unwrap_or(&descriptor.version);
    let newer = semver::Version::parse(&descriptor.version).is_ok_and(|version| {
        account::updates::build_is_newer(
            (&version, their_build),
            env!("CARGO_PKG_VERSION"),
            Some(account::updates::current_build_id()),
        )
    });
    if newer {
        return Ok(TakeoverOutcome::NewerHost {
            build: their_build.to_string(),
        });
    }
    let hand_off_request = |expected_instance_id: String| ControlRequest::HandOff {
        expected_instance_id,
        version: env!("CARGO_PKG_VERSION").into(),
        build_id: Some(account::updates::current_build_id().into()),
    };
    if window.is_finished() {
        return Ok(TakeoverOutcome::WindowClosed);
    }
    match control_exchange(data_dir, &hand_off_request(descriptor.instance_id.clone())).await {
        Ok(ControlResponse::HandingOff { descriptor }) => {
            wait_for_server_lock_free(data_dir, tokio::time::Instant::now() + START_TIMEOUT)
                .await?;
            return Ok(TakeoverOutcome::HandedOff {
                instance_id: descriptor.instance_id,
            });
        }
        Ok(ControlResponse::Error { error }) => return Ok(TakeoverOutcome::Refused(error)),
        Ok(_) | Err(_) if descriptor.applies_staged_updates => {
            return Ok(TakeoverOutcome::Refused(format!(
                "The OpenResearch remote host ({their_build}, PID {}) did not accept hand-off. \
                 Stop it with `kill {}`, then restart OpenResearch.",
                server.pid, server.pid
            )));
        }
        Ok(_) | Err(_) => {}
    }
    if window.is_finished() {
        return Ok(TakeoverOutcome::WindowClosed);
    }
    if let Ok(binary) = current_launch_binary() {
        match control_exchange(
            data_dir,
            &ControlRequest::Restart {
                expected_instance_id: descriptor.instance_id.clone(),
                binary,
                required_dashboard_protocol: None,
                update_channel: None,
                requester_version: Some(env!("CARGO_PKG_VERSION").into()),
                requester_build_id: Some(account::updates::current_build_id().into()),
                legacy_fallback: true,
                stops: RestartReq::default(),
            },
        )
        .await
        {
            Ok(ControlResponse::Stopping {
                descriptor: restarting,
            }) => {
                tokio::select! {
                    biased;
                    _ = &mut *window => return Ok(TakeoverOutcome::WindowClosed),
                    restarted = wait_for_restarted_host(data_dir, &restarting.instance_id) => restarted?,
                }
                match control_exchange(data_dir, &hand_off_request(restarting.instance_id)).await? {
                    ControlResponse::HandingOff { descriptor } => {
                        wait_for_server_lock_free(
                            data_dir,
                            tokio::time::Instant::now() + START_TIMEOUT,
                        )
                        .await?;
                        return Ok(TakeoverOutcome::HandedOff {
                            instance_id: descriptor.instance_id,
                        });
                    }
                    ControlResponse::Error { error } => return Ok(TakeoverOutcome::Refused(error)),
                    _ => {
                        return Ok(TakeoverOutcome::Refused(format!(
                            "The restarted OpenResearch remote host (PID {}) did not accept \
                             hand-off. Stop it with `kill {}`, then restart OpenResearch.",
                            server.pid, server.pid
                        )));
                    }
                }
            }
            Ok(ControlResponse::Error { error }) => return Ok(TakeoverOutcome::Refused(error)),
            Ok(_) | Err(_) => {}
        }
    }
    if let Ok(ControlResponse::Status {
        descriptor: latest_descriptor,
        preview: latest_preview,
    }) = control_exchange(data_dir, &ControlRequest::Status).await
    {
        let latest_build = latest_descriptor
            .build_id
            .as_deref()
            .unwrap_or(&latest_descriptor.version);
        let latest_newer =
            semver::Version::parse(&latest_descriptor.version).is_ok_and(|version| {
                account::updates::build_is_newer(
                    (&version, latest_build),
                    env!("CARGO_PKG_VERSION"),
                    Some(account::updates::current_build_id()),
                )
            });
        if latest_newer {
            return Ok(TakeoverOutcome::NewerHost {
                build: latest_build.to_string(),
            });
        }
        let idle_work = latest_preview.active_turn_count == 0
            && latest_preview.queued_message_count == 0
            && latest_preview.pending_permission_count == 0
            && latest_preview.active_run_count == 0;
        if idle_work
            && !latest_descriptor.applies_staged_updates
            && latest_descriptor.instance_id == descriptor.instance_id
            && latest_descriptor.version == descriptor.version
            && latest_descriptor.build_id == descriptor.build_id
            && ServerDescriptor::live(data_dir)
                .await?
                .is_some_and(|live| live.pid == server.pid)
            && !window.is_finished()
        {
            let _ = mark_restarting(data_dir);
            if let Ok(ControlResponse::Accepted) = control_exchange(
                data_dir,
                &ControlRequest::Stop {
                    expected_instance_id: latest_descriptor.instance_id.clone(),
                    expected_preview: latest_preview,
                    legacy_fallback: true,
                },
            )
            .await
            {
                wait_for_server_lock_free(data_dir, tokio::time::Instant::now() + START_TIMEOUT)
                    .await?;
                return Ok(TakeoverOutcome::HandedOff {
                    instance_id: latest_descriptor.instance_id,
                });
            }
        }
    }
    Ok(TakeoverOutcome::Refused(format!(
        "An older OpenResearch remote host ({their_build}, PID {}) is running on this computer \
         with active work. Stop it from the connected computer or run `kill {}`, then restart \
         OpenResearch.",
        server.pid, server.pid
    )))
}

#[cfg(unix)]
async fn wait_for_restarted_host(data_dir: &Path, expected_instance: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + COLD_START_TIMEOUT;
    let path = descriptor_path(data_dir)?;
    let restarting = || {
        read_descriptor(&path).is_some_and(|descriptor| {
            descriptor.instance_id == expected_instance
                && descriptor
                    .restarting_until
                    .is_some_and(|until| until > unix_seconds())
        })
    };
    while restarting() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(system::clock::paced(Duration::from_millis(100))).await;
    }

    await_start(data_dir, deadline, || async {
        match live_descriptor(data_dir).await? {
            LiveHost::Running(descriptor) if descriptor.instance_id == expected_instance => {
                Ok(Some(()))
            }
            LiveHost::Running(_) => Err(anyhow!(
                "A different OpenResearch host started during hand-off."
            )),
            _ => Ok(None),
        }
    })
    .await?
    .ok_or_else(|| {
        anyhow!("The previous OpenResearch host did not start again for the hand-off. Start OpenResearch again.")
    })
}

fn open_runtime_log(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    set_mode(path, 0o600)?;
    Ok(file)
}

#[cfg(unix)]
fn ensure_server_lock_free(data_dir: &Path) -> Result<()> {
    if !server_lock_is_held(data_dir)? {
        return Ok(());
    }
    let host = descriptor_path(data_dir)
        .ok()
        .and_then(|path| read_descriptor(&path))
        .map(|descriptor| descriptor.hostname)
        .unwrap_or_else(|| "the remote machine".into());
    if let Some(ServerDescriptor { pid, .. }) = published_server(data_dir) {
        return Err(anyhow!(
            "Another OpenResearch dashboard (PID {pid}) is using this database on {host}. \
             Stop it (`kill {pid}`) or update it before starting a persistent host."
        ));
    }
    Err(anyhow!(
        "Another OpenResearch dashboard is using this database on {host}. Stop it before starting a persistent host."
    ))
}

fn is_lock_conflict(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::WouldBlock
}

fn lock_error(path: &Path, error: std::io::Error) -> anyhow::Error {
    anyhow!("Could not lock dashboard lock {}: {error}", path.display())
}

fn open_lock(path: &Path) -> Result<fd_lock::RwLock<File>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(anyhow!("Unsafe OpenResearch dashboard lock."));
    }
    #[cfg(unix)]
    {
        if metadata_uid(&metadata) != effective_uid() {
            return Err(anyhow!("Unsafe OpenResearch dashboard lock."));
        }
        set_mode(path, 0o600)?;
    }
    Ok(fd_lock::RwLock::new(file))
}

pub(crate) fn hostname() -> String {
    system::process::command("hostname")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|hostname| hostname.trim().to_string())
        .filter(|hostname| !hostname.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "remote host".into())
}

#[cfg(unix)]
fn descriptor_path(data_dir: &Path) -> Result<PathBuf> {
    shared_path(data_dir, "json")
}

#[cfg(unix)]
fn control_socket_path(data_dir: &Path) -> Result<PathBuf> {
    runtime_path(data_dir, "sock")
}

pub(crate) fn served_version(data_dir: &Path) -> Option<String> {
    let descriptor: serde_json::Value =
        serde_json::from_slice(&std::fs::read(runtime_path(data_dir, "server.json").ok()?).ok()?)
            .ok()?;
    descriptor["version"].as_str().map(str::to_string)
}

pub(crate) fn runtime_path(data_dir: &Path, extension: &str) -> Result<PathBuf> {
    #[cfg(unix)]
    let root = PathBuf::from(format!("/tmp/orx-{}", effective_uid()));
    #[cfg(unix)]
    ensure_private_dir(&root)?;
    #[cfg(not(unix))]
    let root = {
        let root = data_dir.join("runtime");
        std::fs::create_dir_all(&root)?;
        root
    };
    let lock_key = normalize_lock_key(data_dir)?;
    let hash = Sha256::digest(lock_key.as_os_str().as_encoded_bytes());
    let name = hash
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(root.join(format!("{name}.{extension}")))
}

fn local_lock_path(data_dir: &Path) -> Result<PathBuf> {
    if cfg!(unix) {
        runtime_path(data_dir, "lock")
    } else {
        shared_path(data_dir, "lock")
    }
}

fn shared_path(data_dir: &Path, extension: &str) -> Result<PathBuf> {
    let normalized = normalize_lock_key(data_dir)?;
    let parent = normalized
        .parent()
        .ok_or_else(|| anyhow!("OpenResearch data directory must have a parent."))?;
    let hash = Sha256::digest(normalized.as_os_str().as_encoded_bytes());
    let name = hash
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let prefix = format!(".orx-remote-{name}");
    let inside = normalized.join(format!("{prefix}.{extension}"));
    let sibling_lock = parent.join(format!("{prefix}.lock"));
    let use_inside = !sibling_lock.exists()
        && (normalized.join(format!("{prefix}.lock")).exists()
            || normalized.join(format!("{prefix}.start.lock")).exists()
            || !directory_writable(parent));
    Ok(if use_inside {
        inside
    } else {
        parent.join(format!("{prefix}.{extension}"))
    })
}

#[cfg(unix)]
fn directory_writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;

    std::ffi::CString::new(path.as_os_str().as_bytes())
        // SAFETY: `path` is a NUL-terminated CString that outlives the call; access only reads it.
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 })
}

#[cfg(not(unix))]
fn directory_writable(_path: &Path) -> bool {
    true
}

fn normalize_lock_key(path: &Path) -> Result<PathBuf> {
    if let Ok(path) = system::paths::canonicalize(path) {
        return Ok(path);
    }
    let mut current = path;
    let mut missing = Vec::new();
    while !current.exists() {
        missing.push(
            current
                .file_name()
                .ok_or_else(|| anyhow!("OpenResearch data directory must have a name."))?,
        );
        current = current
            .parent()
            .ok_or_else(|| anyhow!("OpenResearch data directory must have a parent."))?;
    }
    let mut normalized = system::paths::canonicalize(current)?;
    for component in missing.into_iter().rev() {
        normalized.push(component);
    }
    Ok(normalized)
}

#[cfg(unix)]
fn ensure_private_dir(path: &Path) -> Result<()> {
    use anyhow::Context as _;
    use std::os::unix::fs::DirBuilderExt as _;
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot create {}", path.display()))
        }
    }
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("Cannot inspect {}", path.display()))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata_uid(&metadata) != effective_uid()
        || metadata_mode(&metadata) & 0o077 != 0
    {
        return Err(anyhow!(
            "Unsafe remote-host runtime directory {}.",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn write_descriptor(path: &Path, descriptor: &HostDescriptor) -> Result<()> {
    system::paths::atomic_write_with_mode(
        path,
        serde_json::to_string(descriptor)?.as_bytes(),
        Some(0o600),
    )
}

fn read_descriptor(path: &Path) -> Option<HostDescriptor> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

#[cfg(unix)]
fn effective_uid() -> u32 {
    // SAFETY: geteuid takes no arguments, cannot fail and touches no memory.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn metadata_uid(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt as _;
    metadata.uid()
}

#[cfg(unix)]
fn metadata_mode(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt as _;
    metadata.mode()
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct ServerDescriptor {
    pub instance: String,
    pub pid: u32,
    pub starttime: u64,
    pub port: u16,
    pub version: String,
    pub proto: u32,
    pub token: String,
    #[serde(default)]
    pub remote_host: bool,
    #[serde(default)]
    pub headless: bool,
}

impl ServerDescriptor {
    pub fn agent_session(port: Option<String>, token: Option<String>) -> Result<Option<Self>> {
        match (port, token) {
            (None, None) => Ok(None),
            (Some(port), Some(token)) if !token.is_empty() => {
                let port = port.parse()?;
                let version = canonical_data_dir()
                    .ok()
                    .and_then(|data_dir| {
                        std::fs::read(runtime_path(&data_dir, "server.json").ok()?).ok()
                    })
                    .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
                    .filter(|published| published.port == port)
                    .map(|published| published.version)
                    .unwrap_or_default();
                Ok(Some(Self {
                    instance: String::new(),
                    pid: 0,
                    starttime: 0,
                    port,
                    version,
                    proto: 2,
                    token,
                    remote_host: false,
                    headless: false,
                }))
            }
            _ => Err(anyhow!(
                "Agent server credentials are incomplete. Restart this agent session."
            )),
        }
    }

    pub fn publish(&self, data_dir: &Path) -> Result<()> {
        system::paths::atomic_write_with_mode(
            &runtime_path(data_dir, "server.json")?,
            &serde_json::to_vec(self)?,
            Some(0o600),
        )?;
        match std::fs::remove_file(runtime_path(data_dir, "relaunch.json")?) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        if let Some(mut file) = READY_PIPE.lock().unwrap().take() {
            match std::io::Write::write_all(&mut file, &[1]) {
                Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
                    return Err(error.into())
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(crate) async fn keep_published(
        self,
        data_dir: PathBuf,
        mut stop: tokio::sync::watch::Receiver<()>,
    ) {
        if cfg!(windows) {
            return;
        }
        while tokio::time::timeout(
            system::clock::paced(Duration::from_secs(60)),
            stop.changed(),
        )
        .await
        .is_err()
        {
            let restored = runtime_path(&data_dir, "server.json").and_then(|path| {
                if path.try_exists()? {
                    return Ok(());
                }
                self.publish(&data_dir)
            });
            if let Err(error) = restored {
                eprintln!("orx up: commands can't find this server: {error:#}");
            }
        }
    }

    pub(crate) fn withdraw(data_dir: &Path, instance: &str) -> Result<()> {
        let path = runtime_path(data_dir, "server.json")?;
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if serde_json::from_slice::<Self>(&bytes)
            .is_ok_and(|published| published.instance != instance)
        {
            return Ok(());
        }
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn announce_relaunch(data_dir: &Path, successor: Option<u32>) -> Result<()> {
        let until = system::now_ms() + RELAUNCH_WAIT.as_millis() as i64;
        let mut announcement = serde_json::json!({ "until": until });
        if let Some(pid) = successor {
            announcement["pid"] = pid.into();
        }
        system::paths::atomic_write_with_mode(
            &runtime_path(data_dir, "relaunch.json")?,
            &serde_json::to_vec(&announcement)?,
            Some(0o600),
        )
    }

    #[cfg(windows)]
    pub(crate) fn announced_successor(data_dir: &Path) -> Option<u32> {
        let announcement: serde_json::Value = serde_json::from_slice(
            &std::fs::read(runtime_path(data_dir, "relaunch.json").ok()?).ok()?,
        )
        .ok()?;
        let until = announcement["until"].as_i64()?;
        (until > system::now_ms())
            .then(|| announcement["pid"].as_u64())
            .flatten()
            .and_then(|pid| u32::try_from(pid).ok())
    }

    async fn relaunched(data_dir: &Path) -> Result<Option<Self>> {
        loop {
            let announced = std::fs::read(runtime_path(data_dir, "relaunch.json")?)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .and_then(|announcement| announcement["until"].as_i64());
            if announced.is_none_or(|until| until <= system::now_ms()) {
                return Ok(None);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            if let Some(descriptor) = Self::live(data_dir).await? {
                return Ok(Some(descriptor));
            }
        }
    }

    pub(crate) async fn live(data_dir: &Path) -> Result<Option<Self>> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let path = runtime_path(data_dir, "server.json")?;
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(anyhow!(
                    "Unsafe server descriptor. Remove it and restart OpenResearch."
                ));
            }
            #[cfg(unix)]
            if metadata_uid(&metadata) != effective_uid() || metadata_mode(&metadata) & 0o077 != 0 {
                return Err(anyhow!(
                    "Unsafe server descriptor. Remove it and restart OpenResearch."
                ));
            }
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.custom_flags(libc::O_NOFOLLOW);
            }
            let mut file = options.open(&path)?;
            #[cfg(unix)]
            {
                let metadata = file.metadata()?;
                if metadata_uid(&metadata) != effective_uid()
                    || metadata_mode(&metadata) & 0o077 != 0
                {
                    return Err(anyhow!(
                        "Unsafe server descriptor. Remove it and restart OpenResearch."
                    ));
                }
            }
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(&mut file, 65537), &mut bytes)?;
            let descriptor: Self = match serde_json::from_slice(&bytes) {
                Ok(value) => value,
                Err(_) => return Ok(None),
            };
            if runs::process::identity(descriptor.pid)
                .is_none_or(|identity| identity.starttime != descriptor.starttime)
            {
                return Ok(None);
            }
            if descriptor.proto != 2 || descriptor.token.is_empty() {
                return Err(anyhow!("The running OpenResearch server uses an unsupported discovery protocol. Restart it with this version of orx."));
            }
            let nonce = uuid::Uuid::new_v4().to_string();
            let response = system::net::loopback_client()
                .build()?
                .get(format!("http://127.0.0.1:{}/api/v2/hello", descriptor.port))
                .query(&[("nonce", &nonce)])
                .timeout(Duration::from_millis(500))
                .send()
                .await;
            let hello = match response {
                Ok(response) if response.status().is_success() => {
                    response.json::<serde_json::Value>().await.ok()
                }
                _ => None,
            };
            let Some(hello) = hello else {
                if tokio::time::Instant::now() >= deadline {
                    return Err(anyhow!(
                        "The running OpenResearch server is not ready. Try again shortly."
                    ));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let verified = hello["instance"].as_str() == Some(&descriptor.instance)
                && hello["proto"] == 2
                && hello["proof"].as_str().is_some_and(|proof| {
                    use base64::Engine as _;
                    use hmac::Mac;
                    let Ok(proof) = base64::engine::general_purpose::STANDARD.decode(proof) else {
                        return false;
                    };
                    hello_mac(&descriptor.token, &descriptor.instance, &nonce)
                        .verify_slice(&proof)
                        .is_ok()
                });
            if !verified {
                return Err(anyhow!("The running OpenResearch server could not be verified. Restart it before trying again."));
            }
            return Ok(Some(descriptor));
        }
    }
}

async fn pause_for_start(deadline: tokio::time::Instant) -> Result<()> {
    if tokio::time::Instant::now() >= deadline {
        return Err(anyhow!(
            "Another OpenResearch process is still starting. Wait a minute, then try again. If it keeps failing, quit OpenResearch first."
        ));
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    Ok(())
}

pub(crate) async fn await_start<T, Fut>(
    data_dir: &Path,
    deadline: tokio::time::Instant,
    inspect: impl Fn() -> Fut,
) -> Result<Option<T>>
where
    Fut: std::future::Future<Output = Result<Option<T>>>,
{
    let local_lock = local_lock_path(data_dir)?;
    loop {
        if let Some(running) = inspect().await? {
            return Ok(Some(running));
        }
        if !lock_is_held(&local_lock)? {
            return Ok(None);
        }
        pause_for_start(deadline).await?;
    }
}

async fn ensure_started<T, Fut>(
    data_dir: &Path,
    deadline: tokio::time::Instant,
    mode: ServerMode,
    inspect: impl Fn() -> Fut,
) -> Result<T>
where
    Fut: std::future::Future<Output = Result<Option<T>>>,
{
    let path = shared_path(data_dir, "start.lock")?;
    let mut lock = open_lock(&path)?;
    let _guard = loop {
        match lock.try_write() {
            Ok(guard) => break guard,
            Err(error) if is_lock_conflict(&error) => {}
            Err(error) => return Err(lock_error(&path, error)),
        }
        #[cfg(unix)]
        if server_lock_is_held(data_dir)?
            && !lock_is_held(&local_lock_path(data_dir)?)?
            && published_server(data_dir).is_none()
        {
            return Err(anyhow!(
                "{} is in use, but no OpenResearch on this computer answers. If you just started one, try again in a minute. If another computer shares the folder, stop OpenResearch there first.",
                data_dir.display()
            ));
        }
        pause_for_start(deadline).await?;
    };
    if let Some(running) = await_start(data_dir, deadline, &inspect).await? {
        return Ok(running);
    }

    let log = runtime_path(data_dir, "log")?;
    let logged_before = log.metadata().map_or(0, |log| log.len());
    let (mut child, readiness) = spawn_detached_host(data_dir, mode, None)?;
    let signal = async {
        match readiness {
            Some(readiness) => readiness.wait().await,
            None => Ok(()),
        }
    };
    tokio::pin!(signal);
    let mut signalled = false;
    loop {
        if let Some(running) = inspect().await? {
            return Ok(running);
        }
        if let Some(status) = child.try_wait()? {
            return Err(anyhow!(
                "OpenResearch server exited ({status}). See {}.{}",
                log.display(),
                last_message(&log, logged_before)
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(anyhow!(
                "OpenResearch (pid {}) is still starting. Wait a minute, then try again. Its log is {}.",
                child.id(),
                log.display()
            ));
        }
        tokio::select! {
            _ = &mut signal, if !signalled => signalled = true,
            () = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }
}

fn last_message(log: &Path, logged_before: u64) -> String {
    use std::io::{Read as _, Seek as _};

    let mut end = Vec::new();
    let read = File::open(log).and_then(|mut file| {
        let size = file.metadata()?.len();
        file.seek(std::io::SeekFrom::Start(
            logged_before.max(size.saturating_sub(8192)),
        ))?;
        file.read_to_end(&mut end)
    });
    if let Err(error) = read {
        return format!(" The log could not be read: {error}");
    }
    String::from_utf8_lossy(&end)
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map_or_else(String::new, |line| format!(" Its last message was: {line}"))
}

pub(crate) async fn discover() -> Result<ServerDescriptor> {
    if let Some(descriptor) = ServerDescriptor::agent_session(
        std::env::var("ORX_UP_PORT").ok(),
        std::env::var("ORX_UP_AUTH_TOKEN").ok(),
    )? {
        return Ok(descriptor);
    }
    discover_at(canonical_data_dir()?).await
}

pub(crate) const RELAUNCH_WAIT: Duration = Duration::from_secs(120);

async fn discover_at(data_dir: PathBuf) -> Result<ServerDescriptor> {
    if let Some(descriptor) = ServerDescriptor::live(&data_dir).await? {
        return Ok(descriptor);
    }
    with_start_notice(async {
        if let Some(descriptor) = ServerDescriptor::relaunched(&data_dir).await? {
            return Ok(descriptor);
        }
        let mode = if super::up::kept_agents_call_remote_host()? {
            ServerMode::Persistent
        } else {
            ServerMode::Headless
        };
        ensure_started(
            &data_dir,
            tokio::time::Instant::now() + Duration::from_secs(60),
            mode,
            || ServerDescriptor::live(&data_dir),
        )
        .await
    })
    .await
}

pub(crate) async fn with_start_notice<T>(start: impl std::future::Future<Output = T>) -> T {
    tokio::pin!(start);
    if let Ok(started) = tokio::time::timeout(Duration::from_secs(2), &mut start).await {
        return started;
    }
    eprintln!("Starting OpenResearch… The first start after an update can take a minute.");
    start.await
}

pub(crate) fn hello_proof(token: &str, instance: &str, nonce: &str) -> String {
    use base64::Engine as _;
    use hmac::Mac;
    base64::engine::general_purpose::STANDARD
        .encode(hello_mac(token, instance, nonce).finalize().into_bytes())
}

fn hello_mac(token: &str, instance: &str, nonce: &str) -> hmac::Hmac<Sha256> {
    use hmac::Mac;
    let mut mac = hmac::Hmac::<Sha256>::new_from_slice(token.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(instance.as_bytes());
    mac.update(b"\0");
    mac.update(nonce.as_bytes());
    mac
}

pub(crate) async fn ask_active_runs() -> Result<ssh::service::ActiveRuns> {
    let data_dir = canonical_data_dir()?;
    let server = ServerDescriptor::live(&data_dir).await?.ok_or_else(|| {
        anyhow!("OpenResearch is not running, so the SSH service can't tell which runs are active.")
    })?;
    let url = format!(
        "http://127.0.0.1:{}/api/ssh-service/active-runs",
        server.port
    );
    let response = system::net::loopback_client()
        .timeout(Duration::from_secs(30))
        .build()?
        .get(&url)
        .bearer_auth(&server.token)
        .send()
        .await
        .with_context(|| format!("Could not ask OpenResearch at {url} for active runs"))?;
    if !response.status().is_success() {
        return Err(crate::plane::local_plane::refused(response).await);
    }
    response
        .json()
        .await
        .with_context(|| format!("OpenResearch at {url} answered active runs unreadably"))
}
