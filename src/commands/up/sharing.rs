use super::operations::{run_operation, BackgroundQuery};
use super::projects::project_json;
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/share", post(share_project))
        .route(
            "/api/projects/{id}/publish",
            get(get_project_link).post(publish_project_link),
        )
        .route("/api/shared-projects/{slug}", get(get_published_project))
        .route("/api/projects/import", post(import_shared_project))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareProjectReq {
    #[serde(default)]
    chats: Vec<String>,
    #[serde(default = "default_true")]
    logs: bool,
    #[serde(default = "default_true")]
    artifacts: bool,
}

async fn share_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ShareProjectReq>,
) -> std::result::Result<axum::response::Response, ApiError> {
    reject_if_moving(&state)?;
    let admission = state
        .project_lifecycle
        .admit(&id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    reject_if_moving(&state)?;
    let project = Store::open()?
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    let (name, scratch, out, skipped) = tokio::task::spawn_blocking(move || -> Result<_> {
        let _admission = admission;
        let (scratch, out, manifest) = export_shared_project(&project, req)?;
        Ok((
            local::share::file_name(&project),
            scratch,
            out,
            manifest.skipped,
        ))
    })
    .await
    .map_err(|error| ApiError::from(anyhow!("share task failed: {error}")))?
    .map_err(bad_request)?;
    let file = tokio::fs::File::open(out)
        .await
        .map_err(|error| ApiError::from(anyhow!("Could not read the shared project: {error}")))?;
    let body = futures::StreamExt::map(tokio_util::io::ReaderStream::new(file), move |chunk| {
        let _keep = &scratch;
        chunk
    });
    axum::response::Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", urlencoding::encode(&name)),
        )
        .header(
            "x-orx-share",
            urlencoding::encode(&json!({ "skipped": skipped }).to_string()).into_owned(),
        )
        .body(axum::body::Body::from_stream(body))
        .map_err(|error| ApiError::from(anyhow!("share response failed: {error}")))
}

fn export_shared_project(
    project: &local::model::LocalProject,
    req: ShareProjectReq,
) -> Result<(
    local::git::TemporaryDirectory,
    std::path::PathBuf,
    local::share::Manifest,
)> {
    use local::share::{ChatSelection, ShareOptions};
    let options = ShareOptions {
        chats: if req.chats.is_empty() {
            ChatSelection::None
        } else {
            ChatSelection::Only(req.chats)
        },
        logs: req.logs,
        artifacts: req.artifacts,
    };
    let scratch = local::git::TemporaryDirectory::new("orx-share")?;
    let out = scratch.path().join("project.orx");
    let manifest = local::share::export(&Store::open()?, project, &options, &out)?;
    Ok((scratch, out, manifest))
}

async fn openresearch_credentials() -> std::result::Result<crate::config::Credentials, ApiError> {
    crate::config::load_credentials().await?.ok_or_else(|| {
        ApiError(
            StatusCode::UNAUTHORIZED,
            "Sign in to OpenResearch to publish a link.".into(),
        )
    })
}

async fn publish_project_link(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<BackgroundQuery>,
    Json(req): Json<ShareProjectReq>,
) -> std::result::Result<Response, ApiError> {
    let creds = openresearch_credentials().await?;
    reject_if_moving(&state)?;
    let admission = state
        .project_lifecycle
        .admit(&id)
        .ok_or_else(|| bad_request("project deletion is in progress"))?;
    reject_if_moving(&state)?;
    let project = Store::open()?
        .get_local_project(&id)?
        .ok_or_else(|| not_found("project"))?;
    run_operation(
        &state.operations,
        query.background,
        "preparing",
        move |progress| async move {
            let (_scratch, out, manifest) = tokio::task::spawn_blocking(move || {
                let _admission = admission;
                export_shared_project(&project, req)
            })
            .await
            .map_err(|error| anyhow!("Preparing the project stopped unexpectedly: {error}"))??;
            progress.phase("uploading");
            let reporter = progress.clone();
            let link =
                crate::client::publish_project(&creds, &id, &manifest, &out, move |sent, total| {
                    reporter.bytes(sent, Some(total))
                })
                .await?;
            Ok(json!({ "sharedProject": link, "skipped": manifest.skipped }))
        },
    )
    .await
}

async fn get_project_link(Path(id): Path<String>) -> ApiResult {
    let Some(creds) = crate::config::load_credentials().await? else {
        return Ok(Json(json!({ "signedIn": false, "sharedProject": null })));
    };
    match crate::client::find_published_project(&creds, &id).await {
        Err(error)
            if error
                .downcast_ref::<crate::client::Unauthorized>()
                .is_some() =>
        {
            Ok(Json(json!({ "signedIn": false, "sharedProject": null })))
        }
        link => Ok(Json(
            json!({ "signedIn": true, "sharedProject": link.unwrap_or(None) }),
        )),
    }
}

async fn get_published_project(Path(slug): Path<String>) -> ApiResult {
    let slug =
        crate::client::published_project_slug(&slug).ok_or_else(|| not_found("project link"))?;
    let project =
        crate::client::get_public_project(&crate::config::openresearch_api_url().await, slug)
            .await
            .map_err(bad_request)?;
    Ok(Json(json!({ "sharedProject": project })))
}

const SHARED_PROJECT_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Deserialize)]
struct ImportSharedProjectQuery {
    path: String,
    file: Option<String>,
    shared: Option<String>,
}

async fn import_shared_project(
    State(state): State<AppState>,
    Query(query): Query<ImportSharedProjectQuery>,
    Query(BackgroundQuery { background }): Query<BackgroundQuery>,
    body: axum::body::Body,
) -> std::result::Result<Response, ApiError> {
    use futures::StreamExt;
    reject_if_moving(&state)?;
    let admission = state
        .project_lifecycle
        .admit("__project_create__")
        .ok_or_else(|| bad_request("project creation is unavailable"))?;
    reject_if_moving(&state)?;
    let (file, slug, staged) = match (query.file, query.shared) {
        (Some(file), _) => (
            local::projects::expand_path(&file).map_err(bad_request)?,
            None,
            None,
        ),
        (None, Some(shared)) => {
            let slug = crate::client::published_project_slug(&shared)
                .ok_or_else(|| bad_request("That is not an OpenResearch project link."))?
                .to_owned();
            let download = local::git::TemporaryDirectory::new("orx-import")?;
            (
                download.path().join("download.orx"),
                Some(slug),
                Some(download),
            )
        }
        (None, None) => {
            let upload = local::git::TemporaryDirectory::new("orx-import")?;
            let path = upload.path().join("upload.orx");
            let mut out = tokio::fs::File::create(&path)
                .await
                .map_err(|error| ApiError::from(anyhow!("Could not stage the upload: {error}")))?;
            let mut stream = body.into_data_stream();
            let mut received: u64 = 0;
            while let Some(chunk) = stream.next().await {
                let chunk =
                    chunk.map_err(|error| bad_request(format!("Upload failed: {error}")))?;
                received += chunk.len() as u64;
                if received > SHARED_PROJECT_UPLOAD_BYTES {
                    return Err(bad_request("This project file is too large to open."));
                }
                tokio::io::AsyncWriteExt::write_all(&mut out, &chunk)
                    .await
                    .map_err(|error| {
                        ApiError::from(anyhow!("Could not stage the upload: {error}"))
                    })?;
            }
            // tokio writes in the background; the import must read the whole file.
            tokio::io::AsyncWriteExt::flush(&mut out)
                .await
                .map_err(|error| ApiError::from(anyhow!("Could not stage the upload: {error}")))?;
            drop(out);
            (path, None, Some(upload))
        }
    };
    let creation_lock = state.project_creation_lock.clone();
    let target = query.path;
    let phase = if slug.is_some() {
        "downloading"
    } else {
        "unpacking"
    };
    run_operation(
        &state.operations,
        background,
        phase,
        move |progress| async move {
            if let Some(slug) = &slug {
                crate::client::download_public_project(
                    &crate::config::openresearch_api_url().await,
                    slug,
                    &file,
                    |received, total| progress.bytes(received, total),
                )
                .await?;
                progress.phase("unpacking");
            }
            let creation_guard = creation_lock.lock_owned().await;
            tokio::task::spawn_blocking(move || -> Result<Value> {
                let (_creation_guard, _admission, _staged) = (creation_guard, admission, staged);
                let target = local::projects::expand_path(&target)?;
                let mut on_progress = |step| match step {
                    local::share::ImportProgress::Unpacking { done, total } => {
                        progress.bytes(done, Some(total))
                    }
                    local::share::ImportProgress::Opening => progress.phase("opening"),
                };
                let imported =
                    local::share::import(&Store::open()?, &file, &target, &mut on_progress)?;
                Ok(json!({
                    "project": project_json(&imported.project),
                    "missingBranches": imported.missing_branches,
                }))
            })
            .await
            .map_err(|error| anyhow!("Opening the project stopped unexpectedly: {error}"))?
        },
    )
    .await
}
