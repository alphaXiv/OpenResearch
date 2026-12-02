use super::pty::{close_socket, command_terminal, reject_cross_origin};
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/settings/openresearch/login", get(openresearch_login))
        .route("/api/settings/alphaxiv/login", get(alphaxiv_login))
        .route("/api/alphaxiv/me", get(alphaxiv_me))
        .route("/api/alphaxiv/folders", get(alphaxiv_folders))
        .route("/api/alphaxiv/papers", get(alphaxiv_papers))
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

fn signs_in_with_code(headers: &HeaderMap) -> bool {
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

fn alphaxiv_error(error: crate::error::Error) -> ApiError {
    let status = if error.is::<crate::alphaxiv::NotConnected>() {
        StatusCode::UNAUTHORIZED
    } else if let Some(failure) = error.downcast_ref::<crate::alphaxiv::HttpFailure>() {
        failure.status
    } else {
        StatusCode::BAD_GATEWAY
    };
    ApiError(status, error.to_string())
}

async fn alphaxiv_me() -> ApiResult {
    crate::alphaxiv::me()
        .await
        .map(Json)
        .map_err(alphaxiv_error)
}

pub(crate) async fn alphaxiv_folders() -> ApiResult {
    crate::alphaxiv::folders()
        .await
        .map(Json)
        .map_err(alphaxiv_error)
}

#[derive(Deserialize)]
pub(crate) struct AlphaXivPapersQuery {
    folder: Option<String>,
    cursor: Option<String>,
    search: Option<String>,
}

pub(crate) async fn alphaxiv_papers(Query(query): Query<AlphaXivPapersQuery>) -> ApiResult {
    crate::alphaxiv::papers(
        query.folder.as_deref(),
        query.cursor.as_deref(),
        query.search.as_deref(),
    )
    .await
    .map(Json)
    .map_err(alphaxiv_error)
}
