use super::*;
use crate::commands::file_serve::{self, Serve};

pub(super) async fn overleaf_upload(
    Path(id): Path<String>,
    Query(q): Query<OverleafFileQ>,
) -> Response {
    let built = tokio::task::spawn_blocking(move || {
        let (_, _, full) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())
            .map_err(|e| anyhow!("{}", e.1))?;
        let payload = projects::overleaf::collect(&full)?;
        projects::overleaf::upload_form_html(&payload)
    })
    .await;
    match built {
        Ok(Ok(html)) => Html(html).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Html(format!(
                "<!doctype html><meta charset=\"utf-8\"><p>{}</p>",
                projects::overleaf::escape(&e.to_string())
            )),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Html(format!("<!doctype html><meta charset=\"utf-8\"><p>{e}</p>")),
        )
            .into_response(),
    }
}

enum RawProjectFileSource {
    Disk(std::fs::File),
    Git {
        repo: std::path::PathBuf,
        spec: String,
        size: u64,
    },
}

pub(super) async fn project_raw_file(
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    project_file(id, q, Serve::Raw, &method, &headers).await
}

pub(super) async fn project_view_file(
    Path((id, root, path)): Path<(String, String, String)>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    if root == "artifacts" {
        return artifact_file(id, path, Serve::Frame, &method, &headers).await;
    }
    let (session_id, r#ref) = match root.split_once(':') {
        None if root == "checkout" => (None, None),
        Some(("session", session_id)) => (Some(session_id.to_owned()), None),
        Some(("ref", name)) => (None, Some(name.to_owned())),
        _ => return Err(not_found("file root")),
    };
    let query = ProjectFileQuery {
        path,
        session_id,
        r#ref,
    };
    project_file(id, query, Serve::Frame, &method, &headers).await
}

async fn project_file(
    id: String,
    q: ProjectFileQuery,
    serve: Serve,
    method: &Method,
    headers: &HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let source = tokio::task::spawn_blocking(move || {
        let (rel, rel_path) = validated_project_file_path(&q.path)?;
        let store = Store::open()?;
        let project = ::runs::resolve::resolve_project(&store, &id)?;
        let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(name) = ref_name {
            let (root, _) = resolve_checkout_root(&store, &project, None)?;
            let sha = projects::git::resolve_branch_commit(&root, name)?
                .ok_or_else(|| not_found("branch"))?;
            let size =
                projects::git::file_size_at(&root, &sha, &rel)?.ok_or_else(|| not_found("file"))?;
            return Ok((
                rel.clone(),
                RawProjectFileSource::Git {
                    repo: root,
                    spec: format!("{sha}:{rel}"),
                    size,
                },
            ));
        }

        let (root, _) = resolve_checkout_root(&store, &project, q.session_id.as_deref())?;
        let full = system::paths::canonicalize(root.join(rel_path)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                not_found("file")
            } else {
                ApiError::from(anyhow!("read failed: {e}"))
            }
        })?;
        if !full.starts_with(&root) {
            return Err(bad_request("path escapes repository"));
        }
        if full.is_dir() {
            return Err(bad_request("path is a directory"));
        }
        let file =
            std::fs::File::open(&full).map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
        // The resolved path, not `rel`: an in-repo symlink named `logo.png` must
        // not make `.env`'s bytes an image.
        Ok((
            full.to_string_lossy().into_owned(),
            RawProjectFileSource::Disk(file),
        ))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))??;

    let (type_path, source) = source;
    match source {
        RawProjectFileSource::Disk(file) => {
            file_serve::disk_response(&type_path, file, serve, method, headers, "no-cache")
                .await
                .map_err(ApiError::from)
        }
        RawProjectFileSource::Git { repo, spec, size } => {
            file_serve::git_response(&type_path, repo, spec, size, serve, method, headers)
                .await
                .map_err(ApiError::from)
        }
    }
}

pub(super) async fn absolute_raw_file(
    Query(q): Query<AbsoluteFileQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    absolute_file(q.path, Serve::Raw, &method, &headers).await
}

pub(super) async fn absolute_view_file(
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    absolute_file(path, Serve::Frame, &method, &headers).await
}

async fn absolute_file(
    path: String,
    serve: Serve,
    method: &Method,
    headers: &HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let (type_path, file) = tokio::task::spawn_blocking(
        move || -> std::result::Result<(String, std::fs::File), ApiError> {
            let (_, abs) = validated_absolute_file_path(&path)?;
            let full = system::paths::canonicalize(&abs).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    not_found("file")
                } else {
                    ApiError::from(anyhow!("read failed: {e}"))
                }
            })?;
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            let file = std::fs::File::open(&full)
                .map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
            Ok((full.to_string_lossy().into_owned(), file))
        },
    )
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))??;
    file_serve::disk_response(&type_path, file, serve, method, headers, "no-cache")
        .await
        .map_err(ApiError::from)
}

pub(super) async fn serve_artifact(
    Path(id): Path<String>,
    Query(q): Query<ArtifactPathQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    artifact_file(id, q.path, Serve::Raw, &method, &headers).await
}

async fn artifact_file(
    id: String,
    path: String,
    serve: Serve,
    method: &Method,
    headers: &HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let compute_version = *method == Method::GET;
    let (type_path, file, version) = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let project = ::runs::resolve::resolve_project(&store, &id)?;
        let path = projects::files::file_path(&project, &path).map_err(|_| not_found("file"))?;
        let mut file = std::fs::File::open(&path).map_err(|_| not_found("file"))?;
        let metadata = file
            .metadata()
            .map_err(|e| ApiError::from(anyhow!("stat failed: {e}")))?;
        if !metadata.is_file() {
            return Err(not_found("file"));
        }
        let type_path = path.to_string_lossy().into_owned();
        let editable = matches!(
            projects::files::presentation_for_path(&type_path),
            projects::files::FilePresentation::Text | projects::files::FilePresentation::Unknown
        );
        let version = if compute_version
            && editable
            && metadata.len() <= projects::commands::files::FILE_READ_LIMIT
        {
            let mut hasher = Sha256::new();
            std::io::copy(&mut file, &mut hasher)
                .and_then(|_| std::io::Seek::rewind(&mut file))
                .map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
            Some(format!("{:x}", hasher.finalize()))
        } else {
            None
        };
        Ok((type_path, file, version))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))??;

    let mut response =
        file_serve::disk_response(&type_path, file, serve, method, headers, "no-cache")
            .await
            .map_err(ApiError::from)?;
    if let Some(version) = version.and_then(|v| header::HeaderValue::from_str(&v).ok()) {
        response
            .headers_mut()
            .insert("x-openresearch-version", version);
    }
    Ok(response)
}
