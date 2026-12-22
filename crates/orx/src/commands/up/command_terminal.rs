use super::*;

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
    let Some(command) = agents::setup::settings_command(req.command.trim()) else {
        return bad_request("command is not runnable from settings").into_response();
    };
    let (program, args, env) = match command {
        Ok((program, args, env)) => (Ok(program), args, env),
        Err(error) => (Err(error), Vec::new(), Vec::new()),
    };
    let session = PendingSession::new(SessionKind::Command, req.command.trim().to_string());
    command_terminal(&headers, ws, program, args, env, true, session).await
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
    session: PendingSession,
) -> Response {
    if let Some(rejected) = reject_cross_origin(headers) {
        return rejected;
    }
    let held = match admit_session(session).await {
        Ok(held) => held,
        Err(unavailable) => return unavailable.into_response(),
    };
    ws.on_upgrade(move |mut socket| async move {
        let _held = held;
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

async fn spawn_pty(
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
