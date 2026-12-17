use super::*;

pub(crate) async fn openresearch_login(headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    let program = system::paths::spawnable_exe()
        .map(|exe| exe.to_string_lossy().into_owned())
        .map_err(anyhow::Error::from);
    let mut args = vec!["login".into(), "--non-interactive".into()];
    if signs_in_with_code(&headers) {
        args.push("--device".into());
    }
    let session = PendingSession::new(SessionKind::SignIn, "OpenResearch".to_string());
    command_terminal(&headers, ws, program, args, Vec::new(), false, session).await
}

fn signs_in_with_code(headers: &HeaderMap) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    !up_remote::host_allowed(host, up_remote::Reach::Loopback)
        || system::ssh_session::detect_ssh_session().is_some()
}

pub(crate) async fn alphaxiv_login(headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    if let Some(rejected) = reject_cross_origin(&headers) {
        return rejected;
    }
    let device = signs_in_with_code(&headers);
    let session = PendingSession::new(SessionKind::SignIn, "alphaXiv".to_string());
    let held = match admit_session(session).await {
        Ok(held) => held,
        Err(unavailable) => return unavailable.into_response(),
    };
    ws.on_upgrade(move |mut socket| async move {
        let _held = held;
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
