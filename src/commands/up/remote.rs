use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/remote/sessions",
            get(remote_sessions).post(create_remote_session),
        )
        .route("/api/remote/sessions/{id}", get(remote_session))
        .route(
            "/api/remote/sessions/{id}/reconnect",
            post(reconnect_remote_session),
        )
        .route(
            "/api/remote/sessions/{id}/update",
            post(update_remote_session),
        )
        .route(
            "/api/remote/sessions/{id}/disconnect",
            post(disconnect_remote_session),
        )
        .route("/_orx/runtime", get(local_runtime))
        .route(
            "/_orx/workspaces/{id}/{*path}",
            axum::routing::any(remote_workspace),
        )
}

async fn remote_sessions(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "sessions": state.remote_sessions.list().await }))
}

async fn remote_workspace(
    State(state): State<AppState>,
    Path((id, _)): Path<(String, String)>,
    request: axum::extract::Request,
) -> axum::response::Response {
    state.remote_sessions.serve_workspace(&id, request).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateRemoteSessionReq {
    host: String,
    #[serde(default)]
    ui_preferences: crate::commands::up_remote::RemoteUiPreferences,
}

async fn create_remote_session(
    State(state): State<AppState>,
    Json(req): Json<CreateRemoteSessionReq>,
) -> std::result::Result<Response, ApiError> {
    let host = req.host.trim().to_string();
    if host.is_empty() {
        return Err(bad_request("host is required"));
    }
    require_saved_remote(&host).await?;
    let (created, session) = state
        .remote_sessions
        .create(host, req.ui_preferences, None)
        .await?;
    Ok((
        if created {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(json!(session)),
    )
        .into_response())
}

async fn remote_session(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let session = state
        .remote_sessions
        .get(&id)
        .await
        .ok_or_else(|| not_found("remote session"))?;
    Ok(Json(json!(session)))
}

async fn reconnect_remote_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult {
    Ok(Json(json!(state.remote_sessions.reconnect(&id).await?)))
}

async fn update_remote_session(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let session = state
        .remote_sessions
        .update(&id)
        .await
        .map_err(bad_request)?;
    Ok(Json(json!(session)))
}

async fn disconnect_remote_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult {
    Ok(Json(json!(state.remote_sessions.disconnect(&id).await?)))
}

async fn local_runtime() -> Json<Value> {
    Json(json!({
        "kind": "local",
        "version": env!("CARGO_PKG_VERSION"),
        "buildChannel": crate::telemetry::build_channel(),
    }))
}
