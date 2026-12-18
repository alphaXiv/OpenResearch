use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use portable_pty::PtySize;
use serde_json::json;

use super::{admit_session, bad_request, Server};
use crate::telemetry::harness::SetupAttempt;
use agents::setup::{self, Action, Ran, SetupRequest, TerminalScreen};
use system::holds::{PendingSession, SessionKind};

pub(super) async fn connect(
    State(state): State<Server>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    Query(request): Query<SetupRequest>,
) -> Response {
    if let Some(rejected) = super::reject_cross_origin(&headers) {
        return rejected;
    }
    if let Some(refusal) = request.refusal() {
        return bad_request(refusal).into_response();
    }
    let session = PendingSession::new(SessionKind::AgentSetup, request.harness.to_string());
    let held = match admit_session(session).await {
        Ok(held) => held,
        Err(unavailable) => return unavailable.into_response(),
    };
    ws.on_upgrade(move |socket| async move {
        let _held = held;
        let attempt = SetupAttempt::new(
            &request.harness,
            request.action.label(),
            request.trigger.label(),
        );
        let mut terminal = Terminal {
            socket,
            size: super::DEFAULT_PTY_SIZE,
            follow_up: None,
        };
        let setup = setup::Setup {
            catalog: &state.harnesses,
            browser_elsewhere: state.mode.remote_instance_id.is_some()
                || std::env::var_os("SSH_CONNECTION").is_some(),
            log: &attempt,
        };
        let message = match setup::run(&request, setup, &mut terminal).await {
            Ok(_) => {
                if matches!(request.action, Action::Login) {
                    state.events.emit(super::UiEvent::UsageChanged {});
                }
                json!({ "type": "complete" })
            }
            Err(error) => json!({ "type": "error", "error": error }),
        };
        let Terminal {
            mut socket,
            mut size,
            follow_up,
        } = terminal;
        if socket
            .send(Message::Text(message.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
        match follow_up {
            Some(env) if request.shell => {
                super::continue_in_shell(&mut socket, &mut size, env).await
            }
            _ => super::close_socket(&mut socket).await,
        }
    })
}

struct Terminal {
    socket: WebSocket,
    size: PtySize,
    follow_up: Option<Vec<(&'static str, std::ffi::OsString)>>,
}

#[async_trait::async_trait]
impl setup::SetupTerminal for Terminal {
    async fn write(&mut self, text: &str) -> bool {
        self.socket
            .send(Message::Binary(text.as_bytes().to_vec().into()))
            .await
            .is_ok()
    }

    async fn queue(&mut self, waiting: bool) -> bool {
        let frame = json!({ "type": "queue", "waiting": waiting });
        self.socket
            .send(Message::Text(frame.to_string().into()))
            .await
            .is_ok()
    }

    async fn progress(&mut self, received: u64, total: Option<u64>) -> bool {
        let frame = json!({ "type": "progress", "received": received, "total": total });
        self.socket
            .send(Message::Text(frame.to_string().into()))
            .await
            .is_ok()
    }

    async fn closed(&mut self) {
        while !matches!(
            self.socket.recv().await,
            None | Some(Err(_)) | Some(Ok(Message::Close(_)))
        ) {}
    }

    async fn run(
        &mut self,
        program: String,
        args: Vec<String>,
        env: Vec<(&'static str, std::ffi::OsString)>,
        screen: &mut TerminalScreen,
    ) -> Ran {
        let pty_size = self.size;
        let shell_env = env.clone();
        let session = match tokio::task::spawn_blocking(move || {
            super::start_pty_with_env(&program, args, &env, pty_size, None)
        })
        .await
        .map_err(|error| error.to_string())
        .and_then(|result| result.map_err(|error| error.to_string()))
        {
            Ok(session) => session,
            Err(error) => return Ran::NotStarted(error),
        };
        self.follow_up = Some(shell_env);
        let mut output = String::new();
        match super::relay_pty(
            &mut self.socket,
            session,
            Some(&mut output),
            &mut self.size,
            Some(screen),
        )
        .await
        {
            Some(Ok(status)) => Ran::Exited {
                success: status.success(),
                exit_code: status.exit_code(),
                output,
            },
            Some(Err(error)) => Ran::Broke { error, output },
            None => Ran::Disconnected,
        }
    }
}

pub(super) fn append_output(output: &mut String, bytes: &[u8]) {
    output.push_str(&String::from_utf8_lossy(bytes));
    if output.len() > 65536 {
        let cut = output.ceil_char_boundary(output.len() - 65536);
        output.drain(..cut);
    }
}
