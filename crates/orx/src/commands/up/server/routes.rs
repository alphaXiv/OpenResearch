use super::super::*;

pub(in crate::commands::up) fn router(
    state: Server,
    api: Arc<api_v2::Api>,
    remote_auth: Option<RemoteAuth>,
    reach: up_remote::Reach,
) -> Router {
    let app = Router::new()
        .route("/api/projects/{id}/share", post(publish::share_project))
        .route(
            "/api/projects/{id}/publish",
            post(publish::publish_project_link),
        )
        .route("/api/projects/import", post(publish::import_shared_project))
        .route(
            "/api/projects/{id}/file/raw",
            get(raw_files::project_raw_file),
        )
        .route(
            "/api/projects/{id}/view/{root}/{*path}",
            get(raw_files::project_view_file),
        )
        .route(
            "/api/projects/{id}/file/overleaf/upload",
            get(raw_files::overleaf_upload),
        )
        .route("/api/files/abs/raw", get(raw_files::absolute_raw_file))
        .route(
            "/api/files/abs/view/{*path}",
            get(raw_files::absolute_view_file),
        )
        .route(
            "/api/projects/{id}/files/file",
            get(raw_files::serve_artifact),
        )
        .route(
            "/api/projects/{id}/terminal",
            get(project_terminal::project_terminal),
        )
        .route("/api/events", get(event_stream::events))
        .route("/api/events/ws", get(event_socket::events))
        .route(
            "/api/pictures/{machine}/{name}/{content}",
            get(pictures::picture),
        )
        .route("/api/uploads/{token}", post(uploads::receive))
        .route("/api/settings/ssh/connect", get(ssh_connect))
        .route("/_orx/runtime", get(local_runtime))
        .merge(workspaces())
        .route(
            "/api/settings/openresearch/login",
            get(sign_in::openresearch_login),
        )
        .route("/api/settings/alphaxiv/login", get(sign_in::alphaxiv_login))
        .route("/api/settings/commands/run", get(run_settings_command))
        .route("/api/harnesses/setup", get(harness_setup::connect))
        .route("/api/internal/permissions", post(bridge_permission))
        .route("/api/internal/mcp", post(agent_tools::agent_tools))
        .route("/api/chat/attachments", post(upload_chat_attachment))
        .route("/api/chat/attachments/{*name}", get(chat_attachment));
    #[cfg(unix)]
    let app = app.route("/api/headless/hand-off", post(headless_hand_off));
    let app = command::mount(app)
        .fallback(spa)
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state);
    server_router(app.merge(api_v2::routes(api)), remote_auth, reach)
}

pub(in crate::commands::up) type ApiResult = std::result::Result<Json<Value>, ApiError>;

pub(in crate::commands::up) struct Health;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(in crate::commands::up) struct HealthOutput {
    pub(in crate::commands::up) ok: bool,
    pub(in crate::commands::up) version: &'static str,
    pub(in crate::commands::up) dashboard_protocol: u32,
    pub(in crate::commands::up) instance_id: Option<String>,
}

impl command::Command for Health {
    const NAME: &'static str = "health";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/health";
    type Path = ();
    type Input = ();
    type Output = HealthOutput;
    type Error = ApiError;
    type Cx = command::Cx;

    async fn handle(
        cx: command::Cx,
        (): (),
        (): (),
    ) -> std::result::Result<HealthOutput, ApiError> {
        Ok(HealthOutput {
            ok: true,
            version: env!("CARGO_PKG_VERSION"),
            dashboard_protocol: remote::gateway::DASHBOARD_PROTOCOL,
            instance_id: cx.state.mode.remote_instance_id,
        })
    }
}

pub(in crate::commands::up) fn project_json(p: &store::LocalProject) -> Value {
    serde_json::to_value(ProjectView::of(p.clone())).expect("ProjectView serializes")
}

#[cfg(unix)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::commands::up) struct HeadlessHandOffReq {
    pub(in crate::commands::up) version: Option<String>,
    pub(in crate::commands::up) build_id: Option<String>,
}

#[cfg(unix)]
pub(in crate::commands::up) async fn headless_hand_off(
    State(state): State<Server>,
    headers: HeaderMap,
    body: Option<Json<HeadlessHandOffReq>>,
) -> std::result::Result<StatusCode, ApiError> {
    if !state.mode.headless {
        return Err(not_found("route"));
    }
    let provided = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "Unauthorized".into()))?;
    let expected = state.agent_env.auth_token();
    if expected.is_empty() || provided != expected {
        return Err(ApiError(StatusCode::UNAUTHORIZED, "Unauthorized".into()));
    }
    let our_version = account::updates::current_version();
    let our_build = account::updates::current_build_id();
    let incoming_older = match body.as_ref().and_then(|req| req.version.as_deref()) {
        Some(version) => account::updates::build_is_newer(
            (&our_version, our_build),
            version,
            body.as_ref().and_then(|req| req.build_id.as_deref()),
        ),
        None => true,
    };
    if incoming_older {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "A newer OpenResearch server ({our_build}) is already running on this computer. \
                 Update OpenResearch before connecting."
            ),
        ));
    }
    if let Err(error) = begin_hand_off(&state, Duration::from_secs(3), || Ok(())).await {
        return Err(ApiError(StatusCode::CONFLICT, error));
    }
    crate::commands::remote_host::HAND_OFF.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

pub(in crate::commands::up) fn workspaces() -> Router<Server> {
    Router::new().route(
        "/_orx/workspaces/{id}/{*path}",
        axum::routing::any(remote_workspace),
    )
}

async fn remote_workspace(
    State(state): State<Server>,
    Path((id, _)): Path<(String, String)>,
    request: axum::extract::Request,
) -> axum::response::Response {
    state.remote_sessions.serve_workspace(&id, request).await
}

pub(in crate::commands::up) async fn local_runtime() -> Json<Value> {
    Json(json!({
        "kind": "local",
        "version": env!("CARGO_PKG_VERSION"),
        "buildChannel": account::telemetry::build_channel(),
    }))
}

pub(in crate::commands::up) fn lit_sources(mut names: Vec<String>) -> Result<Vec<String>> {
    if let Some(unknown) = names.iter().find(|name| {
        !<crate::LitSource as clap::ValueEnum>::value_variants()
            .iter()
            .any(|source| source.as_str() == name.as_str())
    }) {
        return Err(anyhow!("Unknown literature source '{unknown}'."));
    }
    names.sort();
    names.dedup();
    Ok(names)
}

pub(in crate::commands::up) async fn selected_chat_model(
    state: &Server,
    harness: &agents::Harness,
    profile: Option<&str>,
    model: Option<&str>,
) -> Result<Option<String>> {
    let payload = state.harnesses.payload(&HarnessQuery::default()).await;
    agents::selected_model(&payload, harness, profile, model)
}

#[derive(Deserialize)]
pub(in crate::commands::up) struct UploadAttachmentQuery {
    pub(in crate::commands::up) name: Option<String>,
}

pub(in crate::commands::up) struct StagedFileGuard(Option<std::path::PathBuf>);

impl Drop for StagedFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(in crate::commands::up) async fn upload_chat_attachment(
    State(state): State<Server>,
    Query(query): Query<UploadAttachmentQuery>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> std::result::Result<Json<chats::wire::UploadedAttachment>, ApiError> {
    state.lifecycle.reject_if_stopping()?;
    state.lifecycle.reject_if_moving()?;
    let media_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("application/octet-stream")
        .to_string();
    let name = query.name;
    let staged = tokio::task::spawn_blocking(move || {
        chats::wire::prepare_upload(&media_type, name.as_deref())
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("attachment upload task failed: {error}")))??;
    let mut guard = StagedFileGuard(Some(staged.staging_path.clone()));
    let mut out = tokio::fs::File::create(&staged.staging_path)
        .await
        .map_err(|error| ApiError::from(anyhow!("Could not stage the attachment: {error}")))?;
    let mut stream = body.into_data_stream();
    let mut size: u64 = 0;
    while let Some(chunk) = futures::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|error| bad_request(format!("Upload failed: {error}")))?;
        size += chunk.len() as u64;
        tokio::io::AsyncWriteExt::write_all(&mut out, &chunk)
            .await
            .map_err(|error| ApiError::from(anyhow!("Could not write the attachment: {error}")))?;
    }
    tokio::io::AsyncWriteExt::flush(&mut out)
        .await
        .map_err(|error| ApiError::from(anyhow!("Could not finish the attachment: {error}")))?;
    drop(out);
    state.lifecycle.reject_if_moving()?;
    let folder = staged.folder;
    let staging_path = staged.staging_path;
    let final_path = staged.final_path;
    tokio::task::spawn_blocking(move || -> Result<()> {
        std::fs::create_dir(&folder)
            .map_err(|e| anyhow!("Could not create {}: {}", folder.display(), e))?;
        if let Err(e) = std::fs::rename(&staging_path, &final_path) {
            let _ = std::fs::remove_dir(&folder);
            return Err(anyhow!("Could not save {}: {}", final_path.display(), e));
        }
        Ok(())
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("attachment finalize task failed: {error}")))??;
    guard.0 = None;
    Ok(Json(chats::wire::UploadedAttachment {
        file_name: staged.file_name,
        display_name: staged.display_name,
        size,
    }))
}

pub(in crate::commands::up) async fn chat_attachment(
    Path(name): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    if !chats::wire::stays_in_attachments_dir(&name) {
        return Err(bad_request("invalid attachment name"));
    }
    let (type_path, file) = tokio::task::spawn_blocking(move || {
        let path = chats::wire::attachment_path(&chats::wire::attachments_dir()?, &name);
        let file = std::fs::File::open(&path).map_err(|_| not_found("attachment"))?;
        let metadata = file.metadata().map_err(|_| not_found("attachment"))?;
        if !metadata.is_file() {
            return Err(not_found("attachment"));
        }
        let resolved = system::paths::canonicalize(&path).map_err(|_| not_found("attachment"))?;
        Ok((resolved.to_string_lossy().into_owned(), file))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("attachment task failed: {e}")))??;
    crate::commands::file_serve::disk_response(
        &type_path,
        file,
        crate::commands::file_serve::Serve::Raw,
        &method,
        &headers,
        "max-age=31536000, immutable",
    )
    .await
    .map_err(ApiError::from)
}

pub(in crate::commands::up) async fn bridge_permission(
    State(state): State<Server>,
    Json(req): Json<BridgePermissionReq>,
) -> ApiResult {
    let decision = state
        .turns
        .permissions()
        .request_permission(
            &req.session_id,
            &req.token,
            &req.tool_name,
            req.tool_input,
            req.tool_use_id.as_deref(),
        )
        .await
        .map_err(bad_request)?;
    Ok(Json(serde_json::to_value(decision).map_err(bad_request)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::commands::up) struct BridgePermissionReq {
    pub(in crate::commands::up) session_id: String,
    pub(in crate::commands::up) token: String,
    pub(in crate::commands::up) tool_name: String,
    #[serde(default)]
    pub(in crate::commands::up) tool_input: Value,
    #[serde(default)]
    pub(in crate::commands::up) tool_use_id: Option<String>,
}

include!(concat!(env!("OUT_DIR"), "/ui_dist.rs"));

#[cfg(not(debug_assertions))]
const _: () = assert!(
    !include_str!("../../../../../../ui/dist/index.html").is_empty(),
    "Run pnpm build in ui/ before a release build"
);

pub(in crate::commands::up) const NOT_BUILT_PAGE: &str = "<!doctype html><html><head><title>orx up</title></head>\
<body style=\"font-family:system-ui;background:#111;color:#ddd;display:grid;place-items:center;height:100vh;margin:0\">\
<div><h1>UI not built</h1><p>Run <code>pnpm build</code> in <code>ui/</code>, then rebuild orx.</p>\
<p>The API is live at <code>/api/health</code>.</p></div></body></html>";

pub(in crate::commands::up) fn mime_for(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        Some("json") | Some("map") => "application/json",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub(in crate::commands::up) fn asset_response(
    path: &str,
    file: rust_embed::EmbeddedFile,
) -> Response {
    // index.html must revalidate every load or browsers heuristically cache it
    // and keep loading a stale (hashed) bundle; the hashed assets themselves
    // are immutable by name. favicon.svg is likewise served under a fixed name.
    let cache = if path == "index.html" || path == "favicon.svg" {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };
    (
        [
            (header::CONTENT_TYPE, mime_for(path)),
            (header::CACHE_CONTROL, cache),
        ],
        axum::body::Body::from(file.data),
    )
        .into_response()
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|coding| {
            let (name, weight) = coding.split_once(';').unwrap_or((coding, "q=1"));
            name.trim().eq_ignore_ascii_case("gzip")
                && weight.trim().split_once('=').is_some_and(|(key, value)| {
                    key.eq_ignore_ascii_case("q")
                        && value.parse::<f32>().is_ok_and(|q| q > 0.0 && q <= 1.0)
                })
        })
}

pub(crate) async fn spa(request: axum::extract::Request) -> Response {
    let path = request.uri().path().trim_start_matches('/');
    if path.starts_with("api/") || path == "api" {
        return not_found("route").into_response();
    }
    let candidate = if path.is_empty() { "index.html" } else { path };
    let varies = candidate.starts_with("assets/")
        && (candidate.ends_with(".js") || candidate.ends_with(".css"));
    let gzip = if varies && accepts_gzip(request.headers()) {
        UiDist::get(&format!("{candidate}.gz"))
    } else {
        None
    };
    let encoded = gzip.is_some();
    if let Some(file) = gzip.or_else(|| UiDist::get(candidate)) {
        let mut response = asset_response(candidate, file);
        if varies {
            response.headers_mut().insert(
                header::VARY,
                header::HeaderValue::from_static("Accept-Encoding"),
            );
        }
        if encoded {
            response.headers_mut().insert(
                header::CONTENT_ENCODING,
                header::HeaderValue::from_static("gzip"),
            );
        }
        return response;
    }
    match UiDist::get("index.html") {
        Some(file) => asset_response("index.html", file),
        None => Html(NOT_BUILT_PAGE).into_response(),
    }
}
