use super::compute_settings::record_ssh_host_test;
use super::{api_v2, bad_request, harness_setup, Active, ApiError, ApiResult, AppState};
use crate::commands::up::cmd::ApiErrorResponse as _;
use crate::commands::up_remote;
use crate::error::{anyhow, Result};
use crate::local;
use crate::store::StoreExt;
use crate::store::{now_ms, SshHostTest, Store};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use orx_projects::commands::files::{resolve_checkout_root, session_checkout_root};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SshConnectBackend {
    Ssh,
    Slurm,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct SshConnectReq {
    pub(crate) host: String,
    pub(crate) backend: SshConnectBackend,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(super) enum SshTerminalInput {
    Resize { cols: u16, rows: u16 },
}

pub(super) enum PtyEvent {
    Output(Vec<u8>),
    Eof,
    Exit(std::result::Result<portable_pty::ExitStatus, String>),
}

pub(super) struct PtySession {
    master: Box<dyn MasterPty + Send>,
    input: std::sync::mpsc::Sender<Vec<u8>>,
    events: mpsc::Receiver<PtyEvent>,
    kill: std::sync::mpsc::Sender<()>,
}

pub(super) struct PtyChildGuard {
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

pub(super) fn same_origin(headers: &HeaderMap) -> bool {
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

pub(super) fn ssh_connect_failure(host: &str, error: String) -> SshHostTest {
    SshHostTest {
        host: host.to_string(),
        reachable: false,
        tools_found: false,
        missing_tools: Vec::new(),
        error: Some(error),
        tested_at: now_ms(),
    }
}

pub(super) async fn send_ssh_connect_error(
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
    let target = crate::jobs::ssh::SshTarget::alias(req.host.trim());
    ssh_connect_to_target(headers, ws, req, target).await
}

pub(crate) async fn ssh_connect_to_target(
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    req: SshConnectReq,
    target: crate::jobs::ssh::SshTarget,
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
    target: crate::jobs::ssh::SshTarget,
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

pub(super) const DEFAULT_PTY_SIZE: PtySize = PtySize {
    rows: 24,
    cols: 80,
    pixel_width: 0,
    pixel_height: 0,
};

pub(super) fn start_pty(program: &str, args: Vec<String>) -> Result<PtySession> {
    start_pty_with_env(program, args, &[], DEFAULT_PTY_SIZE, None)
}

pub(super) fn start_pty_with_env(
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
    if let Some(path) = local::shell_env::search_path() {
        command.env("PATH", path);
    }
    local::shell_env::export_to(|key, value| command.env(key, value));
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

pub(super) fn terminal_env() -> Vec<(&'static str, Option<std::ffi::OsString>)> {
    let mut env = local::shell_env::host_gui_env();
    env.extend([
        ("TERM", Some("xterm-256color".into())),
        ("NO_COLOR", None),
        ("FORCE_COLOR", None),
    ]);
    env
}

pub(super) async fn ssh_connect_socket(
    mut socket: WebSocket,
    host: String,
    backend: SshConnectBackend,
    _target: crate::jobs::ssh::SshTarget,
) {
    type Question = (String, tokio::sync::oneshot::Sender<String>);
    let (questions_tx, mut questions) = mpsc::channel::<Question>(1);
    let prompt: crate::engine::transport::Prompt = Arc::new(move |question| {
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

pub(super) async fn send_ws_error(socket: &mut WebSocket, error: String) {
    let _ = socket
        .send(Message::Text(
            json!({ "type": "error", "error": error })
                .to_string()
                .into(),
        ))
        .await;
    close_socket(socket).await;
}

pub(super) async fn ssh_run_socket(
    mut socket: WebSocket,
    host: String,
    target: crate::jobs::ssh::SshTarget,
    command: String,
) {
    let connection = match crate::jobs::ssh::prepare_interactive_connection(
        &target,
        None,
        Some(command),
    )
    .await
    {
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
            if let Some(warning) = crate::jobs::ssh::setup_connection_sharing(&target).await {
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

pub(super) fn apply_resize(size: &mut PtySize, text: &str) -> bool {
    match serde_json::from_str(text) {
        Ok(SshTerminalInput::Resize { cols, rows }) if cols > 0 && rows > 0 => {
            size.rows = rows;
            size.cols = cols;
            true
        }
        _ => false,
    }
}

pub(super) async fn relay_pty(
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
pub(super) struct ProjectTerminalReq {
    session_id: Option<String>,
    terminal_id: Option<String>,
}

pub(super) async fn project_terminal(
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

pub(super) fn project_terminal_root(
    project_id: &str,
    session_id: Option<&str>,
) -> Result<std::path::PathBuf> {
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

pub(crate) async fn openresearch_login(headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    let program = crate::paths::spawnable_exe()
        .map(|exe| exe.to_string_lossy().into_owned())
        .map_err(anyhow::Error::from);
    let mut args = vec!["login".into(), "--non-interactive".into()];
    if signs_in_with_code(&headers) {
        args.push("--device".into());
    }
    command_terminal(&headers, ws, program, args, Vec::new(), false).await
}

pub(super) fn signs_in_with_code(headers: &HeaderMap) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    !up_remote::host_allowed(host, up_remote::Reach::Loopback)
        || crate::remote::detect_ssh_session().is_some()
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

pub(super) fn alphaxiv_error(error: crate::error::Error) -> ApiError {
    let status = if error.is::<crate::alphaxiv::NotConnected>() {
        StatusCode::UNAUTHORIZED
    } else if let Some(failure) = error.downcast_ref::<crate::alphaxiv::HttpFailure>() {
        failure.status
    } else {
        StatusCode::BAD_GATEWAY
    };
    ApiError(status, error.to_string())
}

pub(crate) async fn alphaxiv_folders() -> ApiResult {
    Ok(crate::alphaxiv::folders()
        .await
        .map(Json)
        .map_err(alphaxiv_error)?)
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct AlphaXivPapersQuery {
    folder: Option<String>,
    cursor: Option<String>,
    search: Option<String>,
}

pub(crate) async fn alphaxiv_papers(Query(query): Query<AlphaXivPapersQuery>) -> ApiResult {
    Ok(crate::alphaxiv::papers(
        query.folder.as_deref(),
        query.cursor.as_deref(),
        query.search.as_deref(),
    )
    .await
    .map(Json)
    .map_err(alphaxiv_error)?)
}

pub(super) const SETTINGS_COMMANDS: &[(&str, &[&str])] = &[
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

pub(super) fn settings_command(command: &str) -> Option<&'static [&'static str]> {
    SETTINGS_COMMANDS
        .iter()
        .find(|(text, _)| *text == command)
        .map(|(_, argv)| *argv)
}

#[derive(Deserialize)]
pub(super) struct RunSettingsCommandReq {
    command: String,
}

pub(super) async fn run_settings_command(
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
        if let Some(home) = crate::config::home_dir() {
            candidates.push(home.join("Applications/ZCode.app/Contents/Resources/glm/zcode.cjs"));
        }
        candidates.push(std::path::PathBuf::from(
            "/Applications/ZCode.app/Contents/Resources/glm/zcode.cjs",
        ));
        if let Some(data) = crate::config::data_local_dir() {
            candidates.push(data.join("Programs/ZCode/resources/glm/zcode.cjs"));
        }
        match (
            local::acp::executable_path("node"),
            candidates.into_iter().find(|path| path.is_file()),
        ) {
            (Some(node), Some(cli)) => {
                let home = local::shell_env::var("ZCODE_HOME")
                    .or_else(|| {
                        crate::config::synced_env_var("ZCODE_HOME").map(std::ffi::OsString::from)
                    })
                    .filter(|home| !home.is_empty())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| {
                        crate::config::home_dir().unwrap_or_default().join(".zcode")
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

pub(super) fn zcode_provider_env(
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

pub(super) fn interactive_shell() -> (String, Vec<String>) {
    if cfg!(windows) {
        let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
        (shell, Vec::new())
    } else {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        (shell, vec!["-i".to_string(), "-l".to_string()])
    }
}

pub(super) fn reject_cross_origin(headers: &HeaderMap) -> Option<Response> {
    (!same_origin(headers))
        .then(|| ApiError(StatusCode::FORBIDDEN, "Terminal origin rejected".into()).into_response())
}

pub(super) async fn command_terminal(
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
pub(super) async fn close_socket(socket: &mut WebSocket) {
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

pub(super) async fn continue_in_shell(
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

pub(super) async fn spawn_pty(
    program: String,
    args: Vec<String>,
    env: Vec<(&'static str, std::ffi::OsString)>,
    size: PtySize,
) -> Result<PtySession> {
    tokio::task::spawn_blocking(move || start_pty_with_env(&program, args, &env, size, None))
        .await?
}

pub(super) async fn send_terminal_error(socket: &mut WebSocket, error: anyhow::Error) {
    let _ = socket
        .send(Message::Text(
            json!({ "type": "error", "error": error.to_string() })
                .to_string()
                .into(),
        ))
        .await;
    close_socket(socket).await;
}
