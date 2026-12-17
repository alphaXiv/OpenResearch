use super::*;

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
    let program = if argv[0] == "zcode"
        && agents::acp::executable_path("zcode", agents::managed::product).is_none()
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
            agents::acp::executable_path("node", agents::managed::product),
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
        agents::acp::executable_path(argv[0], agents::managed::product)
            .map(|path| path.to_string_lossy().into_owned())
            .ok_or_else(|| anyhow!("{} is not installed", argv[0]))
    };
    let session = PendingSession::new(SessionKind::Command, req.command.trim().to_string());
    command_terminal(&headers, ws, program, args, env, true, session).await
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
