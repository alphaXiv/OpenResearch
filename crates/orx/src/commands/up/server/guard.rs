use super::super::*;

pub(in crate::commands::up) fn server_router(
    app: Router,
    remote_auth: Option<RemoteAuth>,
    reach: up_remote::Reach,
) -> Router {
    let forwarded_alphaxiv = axum::routing::put(keep_forwarded_alphaxiv)
        .delete(forget_forwarded_alphaxiv)
        .layer(DefaultBodyLimit::max(16 * 1024));
    let app = match remote_auth {
        Some(_) => app.route("/_orx/alphaxiv", forwarded_alphaxiv),
        None => app,
    };
    let app = Router::new().fallback_service(tower::Layer::layer(
        &middleware::from_fn(caller::resolve_current_project),
        app,
    ));
    let app = app
        .layer(middleware::from_fn(caller::refuse_other_versions))
        .layer(middleware::from_fn(track_active))
        .layer(middleware::from_fn_with_state(
            reach,
            up_remote::dashboard_guard,
        ));
    match remote_auth {
        Some(auth) => app.layer(middleware::from_fn_with_state(auth, require_remote_auth)),
        None => app,
    }
}

pub(in crate::commands::up) async fn require_remote_auth(
    State(auth): State<RemoteAuth>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if remote_route_forbidden(path) {
        return ApiError(
            StatusCode::FORBIDDEN,
            "This action is unavailable in an SSH workspace.".into(),
        )
        .into_response();
    }
    if path.starts_with("/api/v2/")
        || path == "/api/internal/permissions"
        || path == "/api/internal/mcp"
    {
        return next.run(request).await;
    }
    let provided = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|value| Sha256::digest(value.as_bytes()));
    let attachment = provided
        .as_ref()
        .is_some_and(|digest| auth.matches_attachment(digest));
    if attachment && path.starts_with("/api/") && path != "/api/health" {
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .map(|value| value.to_str().unwrap_or_default())
        };
        let protocol = header(remote_app::gateway::PROTOCOL_HEADER);
        if let Some(refusal) = laptop_mismatch(protocol, header(remote_app::gateway::BUILD_HEADER))
        {
            return ApiError(StatusCode::CONFLICT, refusal).into_response();
        }
    }
    let session = attachment
        || provided
            .as_ref()
            .is_some_and(|digest| auth.matches_callback(digest));
    if session {
        next.run(request).await
    } else {
        (
            [(header::WWW_AUTHENTICATE, "Bearer")],
            ApiError(
                StatusCode::UNAUTHORIZED,
                "Remote session authentication required.".into(),
            ),
        )
            .into_response()
    }
}

pub(in crate::commands::up) fn laptop_mismatch(
    protocol: Option<&str>,
    build: Option<&str>,
) -> Option<String> {
    let ours = account::updates::current_build_id();
    match (protocol.map(str::parse::<u32>), build) {
        (Some(Ok(protocol)), _) if protocol == remote_app::gateway::DASHBOARD_PROTOCOL => None,
        (Some(Ok(protocol)), _) if protocol < remote_app::gateway::DASHBOARD_PROTOCOL => Some(format!(
            "This machine runs OpenResearch {ours}, too new for the computer opening it. Update OpenResearch on that computer, then reconnect."
        )),
        (Some(_), _) => Some(format!(
            "This machine runs OpenResearch {ours}, too old for the computer opening it. Reconnect to it from that computer to update it."
        )),
        (None, Some(laptop)) if laptop == ours => None,
        (None, Some(laptop)) => Some(format!(
            "This machine runs OpenResearch {ours}, but the computer opening it runs {laptop}, and they must match. Reconnect to it from that computer to bring them to the same version."
        )),
        (None, None) => Some(format!(
            "This machine runs OpenResearch {ours}, newer than the computer opening it. Update OpenResearch on that computer, then reconnect."
        )),
    }
}

pub(in crate::commands::up) async fn keep_forwarded_alphaxiv(
    body: axum::body::Bytes,
) -> Result<StatusCode, ApiError> {
    account::alphaxiv::keep_forwarded(&body).map_err(|error| match error
        .downcast_ref::<account::alphaxiv::HttpFailure>(
    ) {
        Some(failure) => ApiError(failure.status, failure.message.clone()),
        None => error.into(),
    })?;
    Ok(StatusCode::NO_CONTENT)
}

pub(in crate::commands::up) async fn forget_forwarded_alphaxiv() -> Result<StatusCode, ApiError> {
    account::alphaxiv::forget_forwarded()?;
    Ok(StatusCode::NO_CONTENT)
}

pub(in crate::commands::up) fn remote_route_forbidden(path: &str) -> bool {
    matches!(
        path,
        "/api/project-path/pick"
            | "/api/git/install"
            | "/api/update"
            | "/api/update/apply"
            | "/api/update/restart"
            | "/api/app-window"
            | "/api/app-window/quit"
            | "/api/headless/hand-off"
            | "/api/update/auto"
            | "/api/update/channel"
            | "/api/update/install-cli"
            | "/api/settings/data-dir"
            | "/api/settings/data-dir/move"
            | "/api/settings/openresearch/ssh-key"
            | "/api/settings/openresearch/login"
            | "/api/settings/openresearch/logout"
            | "/api/settings/alphaxiv/login"
            | "/api/alphaxiv/me"
            | "/api/alphaxiv/folders"
            | "/api/alphaxiv/papers"
            | "/api/settings/commands/run"
    ) || path.starts_with("/api/remote/")
        || (path.starts_with("/api/projects/")
            && (path.ends_with("/file/open")
                || path.ends_with("/file/reveal")
                || path.ends_with("/files/reveal")))
}

pub(in crate::commands::up) static DRAINING: AtomicBool = AtomicBool::new(false);
pub(in crate::commands::up) static IDLE_EXIT: AtomicBool = AtomicBool::new(false);

pub(in crate::commands::up) async fn stop_admitting_if_idle(api: &api_v2::Api) -> Result<bool> {
    IDLE_EXIT.store(true, Ordering::SeqCst);
    let idle = api
        .busy()
        .await
        .map(|busy| !busy && system::holds::is_empty());
    if !matches!(idle, Ok(true)) {
        IDLE_EXIT.store(false, Ordering::SeqCst);
    }
    idle
}

// Count first, then check: paired with the drain's set-then-count, one side always sees the other.
async fn admit(hold: impl Fn() -> Hold, drains: bool) -> Option<Hold> {
    loop {
        let held = hold();
        if IDLE_EXIT.load(Ordering::SeqCst) {
            return None;
        }
        if !drains || !DRAINING.load(Ordering::SeqCst) {
            return Some(held);
        }
        drop(held);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(in crate::commands::up) async fn admit_session(
    session: PendingSession,
) -> std::result::Result<Hold, StatusCode> {
    admit(|| Hold::session(session.clone()), true)
        .await
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)
}

pub(crate) async fn track_active(request: axum::extract::Request, next: Next) -> Response {
    if IDLE_EXIT.load(Ordering::SeqCst) {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let path = request.uri().path();
    let path = path
        .strip_prefix("/_orx/workspaces/")
        .and_then(|rest| rest.find('/').map(|slash| &rest[slash..]))
        .unwrap_or(path);
    if matches!(
        path,
        "/api/events"
            | "/api/events/ws"
            | "/__notes/events"
            | "/api/run-events"
            | "/api/v2/hello"
            | "/api/internal/permissions"
            | "/api/headless/stop-if-idle"
            | "/api/headless/hand-off"
    ) || path.starts_with("/api/uploads/")
    {
        return next.run(request).await;
    }
    let restarts = path == <self_update::RestartAfterUpdate as command::Command>::PATH;
    let mut write = (!request.method().is_safe() && !restarts).then(|| PendingWrite {
        request: format!("{} {}", request.method(), request.uri().path()),
        session_id: request
            .headers()
            .get(caller::CHAT_HEADER)
            .and_then(|chat| chat.to_str().ok())
            .map(str::to_owned),
    });
    let request = if request.uri().path() == "/api/internal/mcp" {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, 2 * 1024 * 1024).await else {
            return ApiError(
                axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                "The agent's tool call is too large or was cut off.".into(),
            )
            .into_response();
        };
        let call = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
        let request = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
        let tool = call["params"]["name"].as_str();
        if call["method"] == "tools/call" && matches!(tool, Some("wait" | "request_env")) {
            return next.run(request).await;
        }
        if let Some(write) = &mut write {
            write.session_id = call["sessionId"].as_str().map(str::to_owned);
            if let Some(tool) = tool {
                write.request = format!("{} {tool}", write.request);
            }
        }
        request
    } else {
        request
    };
    let drains = write.is_some();
    let Some(held) = admit(|| Hold::request(write.clone()), drains).await else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    next.run(request)
        .await
        .map(|body| axum::body::Body::new(HeldBody { body, _held: held }))
}

pub(in crate::commands::up) struct HeldBody {
    pub(in crate::commands::up) body: axum::body::Body,
    pub(in crate::commands::up) _held: Hold,
}

impl axum::body::HttpBody for HeldBody {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<std::result::Result<hyper::body::Frame<Self::Data>, Self::Error>>>
    {
        std::pin::Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.size_hint()
    }
}
