use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectTerminalReq {
    session_id: Option<String>,
    terminal_id: Option<String>,
}

pub(super) async fn project_terminal(
    State(state): State<Server>,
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
    let held = match admit_session(PendingSession::in_project(SessionKind::Terminal, &id)).await {
        Ok(held) => held,
        Err(unavailable) => return unavailable.into_response(),
    };
    ws.on_upgrade(move |mut socket| async move {
        let _held = held;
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

pub(super) struct CloseProjectTerminal;

#[derive(Deserialize, schemars::JsonSchema)]
pub(super) struct TerminalPath {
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

pub(super) fn project_terminal_root(
    project_id: &str,
    session_id: Option<&str>,
) -> Result<std::path::PathBuf> {
    let store = Store::open()?;
    let project = ::runs::resolve::resolve_project(&store, project_id)?;
    let session_id = session_id.map(str::trim).filter(|s| !s.is_empty());
    let root = match session_id {
        Some(session_id) => {
            let session = crate::OWNERS
                .chats
                .get_chat_session(&store, session_id)?
                .filter(|session| session.project_id == project.id)
                .ok_or_else(|| anyhow!("chat session not found"))?;
            projects::checkout(
                &store,
                crate::OWNERS,
                &project,
                Some(&session.id),
                projects::Create::Yes,
            )
            .map(|checkout| system::paths::canonicalize(&checkout.root).unwrap_or(checkout.root))
            .or_else(|error| {
                eprintln!("orx up: session worktree unavailable, using the clone: {error}");
                projects::checkout(
                    &store,
                    crate::OWNERS,
                    &project,
                    Some(&session.id),
                    projects::Create::No,
                )
                .map(|checkout| checkout.root)
            })
        }
        None => projects::checkout(&store, crate::OWNERS, &project, None, projects::Create::No)
            .map(|checkout| checkout.root),
    };
    root.map_err(|error| anyhow!(ApiError::from(error).1))
}
