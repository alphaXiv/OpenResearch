use super::*;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SshConnectBackend {
    Ssh,
    Slurm,
}

#[derive(Deserialize)]
pub(super) struct SshConnectReq {
    host: String,
    backend: SshConnectBackend,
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

pub(super) struct PtySession {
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
        remote::ssh::record_host_test(&ssh_connect_failure(host, error.clone())).await;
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

pub(super) async fn ssh_connect(
    State(state): State<Server>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    Query(req): Query<SshConnectReq>,
) -> Response {
    if !same_origin(&headers) {
        return ApiError(StatusCode::FORBIDDEN, "SSH terminal origin rejected".into())
            .into_response();
    }
    let host = req.host.trim().to_string();
    if host.is_empty() {
        return bad_request("host is required").into_response();
    }
    let held = match admit_session(PendingSession::new(SessionKind::Ssh, host.clone())).await {
        Ok(held) => held,
        Err(unavailable) => return unavailable.into_response(),
    };
    ws.on_upgrade(move |socket| async move {
        let _held = held;
        ssh_connect_socket(&state.runs.runs, socket, host, req.backend).await
    })
}

pub(crate) async fn ssh_run_to_target(
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    session: Arc<remote::gateway::RemoteSession>,
    command: Option<String>,
) -> Response {
    if !same_origin(&headers) {
        return ApiError(StatusCode::FORBIDDEN, "SSH terminal origin rejected".into())
            .into_response();
    }
    let host = session.info.read().await.host.clone();
    let held = match admit_session(PendingSession::new(SessionKind::Ssh, host.clone())).await {
        Ok(held) => held,
        Err(unavailable) => return unavailable.into_response(),
    };
    ws.on_upgrade(move |mut socket| async move {
        let _held = held;
        let ran = tokio::select! {
            ran = ssh_run_socket(&mut socket, &host, &session.target, command) => ran,
            () = session.closed() => Ok(()),
        };
        if let Err(error) = ran {
            send_ws_error(&mut socket, format!("{error:#}")).await;
        }
    })
}

pub(super) const DEFAULT_PTY_SIZE: PtySize = PtySize {
    rows: 24,
    cols: 80,
    pixel_width: 0,
    pixel_height: 0,
};

pub(super) fn start_pty_with_env(
    program: &str,
    args: Vec<String>,
    env: &[(&str, std::ffi::OsString)],
    size: PtySize,
    cwd: Option<&std::path::Path>,
) -> Result<PtySession> {
    use std::io::{Read as _, Write as _};

    let pair = native_pty_system().openpty(size)?;
    let mut command = if cfg!(unix) && program == "ssh" {
        let mut shell = CommandBuilder::new("/bin/sh");
        shell.args(["-c", "set -m; ssh \"$@\"; exit $?", program]);
        shell
    } else {
        CommandBuilder::new(program)
    };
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
        #[cfg(unix)]
        hide_typing(&*pair.master)?;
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
    let ssh_input = (program == "ssh").then(|| input_tx.clone());
    std::thread::spawn(move || {
        let ended = loop {
            match child.try_wait() {
                Ok(None) => {}
                ended => break ended,
            }
            match kill_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break Ok(None),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        let status = match ended {
            Ok(Some(status)) => Ok(status),
            Ok(None) => {
                #[cfg(windows)]
                if ssh_input.is_some() {
                    system::process::kill_shell_group(child.process_id());
                }
                child.kill().and_then(|_| child.wait())
            }
            Err(error) => Err(error),
        };
        drop(ssh_input);
        let _ = event_tx.blocking_send(PtyEvent::Exit(status.map_err(|error| error.to_string())));
    });

    Ok(PtySession {
        master: pair.master,
        input: input_tx,
        events: event_rx,
        kill: kill_tx,
    })
}

#[cfg(unix)]
fn hide_typing(master: &(dyn MasterPty + Send)) -> Result<()> {
    use rustix::termios::{tcgetattr, tcsetattr, LocalModes, OptionalActions};
    use std::os::unix::fs::OpenOptionsExt as _;

    let path = master
        .tty_name()
        .context("The SSH terminal has no device")?;
    let terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(&path)
        .with_context(|| format!("Could not open the SSH terminal {}", path.display()))?;

    let mut settings =
        tcgetattr(&terminal).context("Could not read the settings of the SSH terminal")?;
    settings.local_modes.remove(LocalModes::ECHO);
    tcsetattr(&terminal, OptionalActions::Now, &settings)
        .context("Could not hide typing in the SSH terminal")
}

pub(super) fn terminal_env() -> Vec<(&'static str, Option<std::ffi::OsString>)> {
    let mut env = system::shell_env::host_gui_env();
    env.extend([
        ("TERM", Some("xterm-256color".into())),
        ("NO_COLOR", None),
        ("FORCE_COLOR", None),
    ]);
    env
}

async fn ssh_connect_socket(
    runs: &::runs::Runs,
    mut socket: WebSocket,
    host: String,
    backend: SshConnectBackend,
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
    let connect = runs.compute(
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

pub(crate) async fn send_ws_error(socket: &mut WebSocket, error: String) {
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
    socket: &mut WebSocket,
    host: &str,
    target: &remote::ssh::SshTarget,
    command: Option<String>,
) -> Result<()> {
    let mut size = DEFAULT_PTY_SIZE;
    let preparing = remote::ssh::prepare_interactive_connection(target, command);
    tokio::pin!(preparing);
    let connection = loop {
        tokio::select! {
            prepared = &mut preparing => break prepared?,
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    apply_resize(&mut size, &text);
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Ok(()),
                Some(Ok(_)) => {}
            },
        }
    };

    let (args, env) = (connection.args.clone(), connection.env.clone());
    let start = move || start_pty_with_env("ssh", args, &env, size, None);
    let session = tokio::task::spawn_blocking(start)
        .await
        .context("SSH terminal task failed")??;
    let Some(status) = relay_pty(socket, session, None, &mut size, None).await else {
        return Ok(());
    };
    let status = status.map_err(|error| anyhow!(error))?;
    if !status.success() {
        return Err(anyhow!(
            "ssh {host} exited with code {}",
            status.exit_code()
        ));
    }

    if let Err(error) = connection.remember_sign_in(target).await {
        eprintln!("orx up: could not record the sign-in to {host}: {error:#}");
    }
    if let Some(warning) = remote::ssh::setup_connection_sharing(target).await {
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
        close_socket(socket).await;
    }
    Ok(())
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
    mut screen: Option<&mut agents::setup::TerminalScreen>,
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
