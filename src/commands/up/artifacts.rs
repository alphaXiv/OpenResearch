use super::files::{manage_local_file, ManageFileReq};
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/projects/{id}/files",
            get(list_artifacts)
                .patch(manage_artifact_file)
                .delete(delete_artifact),
        )
        .route("/api/projects/{id}/files/file", get(serve_artifact))
        .route(
            "/api/projects/{id}/files/reveal",
            post(reveal_artifact_file),
        )
}

async fn list_artifacts(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    blocking_api(move || {
        let _admission = state
            .project_lifecycle
            .admit(&id)
            .ok_or_else(|| bad_request("project deletion is in progress"))?;
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let listing = local::files::list(&project)?;
        Ok(Json(json!(listing)))
    })
    .await
}

async fn manage_artifact_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ManageFileReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    blocking_api(move || {
        let _admission = state
            .project_lifecycle
            .admit(&id)
            .ok_or_else(|| bad_request("project deletion is in progress"))?;
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let root = local::files::ensure_dir(&project)?;
        let path = manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), false)?;
        Ok(Json(json!({ "ok": true, "path": path })))
    })
    .await
}

#[derive(Deserialize)]
struct ArtifactPathQuery {
    path: String,
}

#[derive(Deserialize)]
struct ArtifactRevealReq {
    path: String,
}

async fn reveal_artifact_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ArtifactRevealReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    blocking_api(move || {
        let _admission = state
            .project_lifecycle
            .admit(&id)
            .ok_or_else(|| bad_request("project deletion is in progress"))?;
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let full = local::files::file_path(&project, &req.path)
            .map_err(|e| ApiError::from(anyhow!("could not resolve artifact: {e}")))?;
        crate::editors::reveal_in_file_manager(&full)
            .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

async fn delete_artifact(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<ArtifactPathQuery>,
) -> ApiResult {
    reject_if_moving(&state)?;
    blocking_api(move || {
        let _admission = state
            .project_lifecycle
            .admit(&id)
            .ok_or_else(|| bad_request("project deletion is in progress"))?;
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        local::files::delete_entry(&project, &q.path)?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

async fn serve_artifact(
    Path(id): Path<String>,
    Query(q): Query<ArtifactPathQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let (type_path, file) = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let path = local::files::file_path(&project, &q.path).map_err(|_| not_found("file"))?;
        let file = std::fs::File::open(&path).map_err(|_| not_found("file"))?;
        let metadata = file
            .metadata()
            .map_err(|e| ApiError::from(anyhow!("stat failed: {e}")))?;
        if !metadata.is_file() {
            return Err(not_found("file"));
        }
        Ok((path.to_string_lossy().into_owned(), file))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))??;
    let presentation = local::files::presentation_for_path(&type_path);
    crate::commands::file_serve::disk_response(
        &type_path,
        file,
        presentation,
        &method,
        &headers,
        "no-cache",
    )
    .await
    .map_err(ApiError::from)
}
