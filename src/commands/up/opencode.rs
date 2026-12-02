use super::harnesses::recheck_opencode;
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/local-models",
            get(list_local_models).post(connect_local_model),
        )
        .route("/api/local-models/discover", post(discover_local_models))
        .route("/api/local-models/{id}/check", post(check_local_model))
        .route(
            "/api/local-models/{id}",
            axum::routing::delete(remove_local_model),
        )
        .route(
            "/api/opencode/providers",
            get(list_opencode_providers).post(add_opencode_provider),
        )
        .route(
            "/api/opencode/providers/{id}",
            axum::routing::delete(remove_opencode_provider),
        )
        .route(
            "/api/opencode/found-providers/{id}",
            axum::routing::delete(remove_found_provider),
        )
        .route(
            "/api/opencode/providers/{id}/key",
            axum::routing::put(replace_opencode_key),
        )
        .route(
            "/api/opencode/integrations",
            get(list_opencode_integrations),
        )
        .route("/api/opencode/sign-in", post(start_opencode_signin))
        .route(
            "/api/opencode/sign-in/{attempt}",
            get(opencode_signin_status).delete(cancel_opencode_signin),
        )
        .route(
            "/api/opencode/sign-in/{attempt}/code",
            post(opencode_signin_code),
        )
}

enum OpenCodeError {
    Unlisted(&'static str, String),
    Api(ApiError),
}

impl IntoResponse for OpenCodeError {
    fn into_response(self) -> Response {
        match self {
            Self::Unlisted(code, message) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":message,"code":code})),
            )
                .into_response(),
            Self::Api(error) => error.into_response(),
        }
    }
}

impl From<crate::error::Error> for OpenCodeError {
    fn from(error: crate::error::Error) -> Self {
        Self::Api(error.into())
    }
}

impl From<ApiError> for OpenCodeError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

type OpenCodeResult = std::result::Result<Json<Value>, OpenCodeError>;

async fn require_opencode() -> std::result::Result<local::opencode::ResolvedBinary, OpenCodeError> {
    Ok(local::opencode::resolve_binary().await?)
}

async fn list_local_models() -> OpenCodeResult {
    Ok(Json(local::local_models::list()?))
}

async fn discover_local_models(Json(req): Json<local::local_models::Probe>) -> OpenCodeResult {
    let listing =
        local::local_models::listing(&req)
            .await
            .map_err(
                |e| match e.downcast_ref::<local::local_models::Unlisted>() {
                    Some(unlisted) => {
                        OpenCodeError::Unlisted(unlisted.code(), unlisted.to_string())
                    }
                    None => bad_request(e.to_string()).into(),
                },
            )?;
    Ok(Json(
        json!({"models":listing.models,"ownedBy":listing.owned_by}),
    ))
}

async fn check_local_model(Path(id): Path<String>) -> OpenCodeResult {
    let connection = local::local_models::read()?
        .remove(&id)
        .ok_or_else(|| not_found("model connection"))?;
    let models = local::local_models::discover(&local::local_models::Probe {
        base_url: connection.base_url,
        api_key: connection.api_key,
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(json!({"models":models})))
}

async fn connect_local_model(
    State(state): State<AppState>,
    Json(req): Json<local::local_models::Connect>,
) -> OpenCodeResult {
    let (model, created) = local::local_models::connect(req)
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    recheck_opencode(&state).await;
    Ok(Json(json!({"model":model,"created":created})))
}

#[derive(Deserialize)]
struct RemoveLocalModelQuery {
    model: Option<String>,
}

async fn remove_local_model(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<RemoveLocalModelQuery>,
) -> OpenCodeResult {
    local::local_models::remove(&id, query.model.as_deref())?;
    recheck_opencode(&state).await;
    Ok(Json(json!({"ok":true})))
}

async fn list_opencode_providers() -> OpenCodeResult {
    Ok(Json(local::local_models::provider_list()?))
}

async fn add_opencode_provider(
    State(state): State<AppState>,
    Json(req): Json<local::local_models::AddProvider>,
) -> OpenCodeResult {
    let binary = local::opencode::resolve_binary().await.ok();
    let id = local::local_models::add_provider(binary.as_ref(), req)
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    recheck_opencode(&state).await;
    Ok(Json(json!({"id":id})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveOpenCodeKeyReq {
    api_key: String,
}

async fn replace_opencode_key(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SaveOpenCodeKeyReq>,
) -> OpenCodeResult {
    if !local::local_models::providers()?.contains_key(&id) {
        return Err(not_found("provider").into());
    }
    local::local_models::replace_key(&id, &req.api_key).map_err(|e| bad_request(e.to_string()))?;
    recheck_opencode(&state).await;
    Ok(Json(json!({"ok":true})))
}

async fn remove_found_provider(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    reject_if_moving(&state)?;
    if !local::harness::opencode::is_found_provider_id(&id) {
        return Err(bad_request("Choose a provider your OpenCode has."));
    }
    if local::local_models::providers()?.contains_key(&id)
        || local::local_models::read()?.contains_key(&id)
    {
        return Err(bad_request(
            "OpenResearch added this provider. Remove it from its own row in Settings → Agents.",
        ));
    }

    let env_key = state
        .harnesses
        .lock()
        .await
        .as_ref()
        .and_then(|(_, payload)| {
            let opencode = payload["harnesses"]
                .as_array()?
                .iter()
                .find(|h| h["id"] == "opencode")?;
            let found = opencode["foundProviders"]
                .as_array()?
                .iter()
                .find(|found| found["id"] == id.as_str())?;
            let from_env = found["sources"]
                .as_array()?
                .iter()
                .any(|source| source == "env");
            from_env.then(|| found["env"][0].as_str().map(str::to_owned))?
        });
    if let Some(var) = env_key {
        return Err(bad_request(format!(
            "`{var}` in your environment provides {id}. Remove it there, or turn this provider off."
        )));
    }

    let key = format!("opencode:{id}");
    tokio::task::spawn_blocking(move || {
        local::harness::opencode::delete_found_provider(&id)?;
        local::agent_profiles::forget(&key)
    })
    .await
    .map_err(|e| anyhow!("Provider removal failed: {e}"))?
    .map_err(|error| {
        let status = if error
            .downcast_ref::<local::harness::opencode::FoundProviderGone>()
            .is_some()
        {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::BAD_REQUEST
        };
        ApiError(status, error.to_string())
    })?;
    recheck_opencode(&state).await;
    Ok(Json(json!({"ok": true})))
}

async fn remove_opencode_provider(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> OpenCodeResult {
    state.opencode_signins.cancel_integration(&id).await;
    if let Some(record) = local::local_models::providers()?.get(&id) {
        if matches!(
            record.credential,
            local::local_models::ProviderCredential::Oauth
        ) {
            local::opencode_signin::sign_out(&require_opencode().await?, &id).await?;
        }
    }
    local::local_models::remove_provider(&id)?;
    recheck_opencode(&state).await;
    Ok(Json(json!({"ok":true})))
}

async fn list_opencode_integrations() -> OpenCodeResult {
    let binary = require_opencode().await?;
    Ok(Json(local::opencode_signin::integrations(&binary).await?))
}

async fn start_opencode_signin(
    State(state): State<AppState>,
    Json(req): Json<local::opencode_signin::SignIn>,
) -> OpenCodeResult {
    let binary = require_opencode().await?;
    Ok(Json(
        state
            .opencode_signins
            .start(&binary, req)
            .await
            .map_err(|e| bad_request(e.to_string()))?,
    ))
}

async fn opencode_signin_status(
    State(state): State<AppState>,
    Path(attempt): Path<String>,
) -> OpenCodeResult {
    let status = state
        .opencode_signins
        .status(&attempt)
        .ok_or_else(|| not_found("sign-in"))?;
    if status["status"] == "complete" {
        recheck_opencode(&state).await;
    }
    Ok(Json(status))
}

#[derive(Deserialize)]
struct OpenCodeSignInCode {
    code: String,
}

async fn opencode_signin_code(
    State(state): State<AppState>,
    Path(attempt): Path<String>,
    Json(req): Json<OpenCodeSignInCode>,
) -> OpenCodeResult {
    if state.opencode_signins.status(&attempt).is_none() {
        return Err(not_found("sign-in").into());
    }
    state
        .opencode_signins
        .code(&attempt, req.code)
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(json!({"ok":true})))
}

async fn cancel_opencode_signin(
    State(state): State<AppState>,
    Path(attempt): Path<String>,
) -> OpenCodeResult {
    state.opencode_signins.cancel(&attempt).await;
    Ok(Json(json!({"ok":true})))
}
