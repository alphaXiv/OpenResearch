use super::*;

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
    let presentation = projects::files::presentation_for_path(&type_path);
    match source {
        RawProjectFileSource::Disk(file) => crate::commands::file_serve::disk_response(
            &type_path,
            file,
            presentation,
            &method,
            &headers,
            "no-cache",
        )
        .await
        .map_err(ApiError::from),
        RawProjectFileSource::Git { repo, spec, size } => {
            crate::commands::file_serve::git_response(
                &type_path,
                repo,
                spec,
                size,
                presentation,
                &method,
                &headers,
            )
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
    let (type_path, file) = tokio::task::spawn_blocking(
        move || -> std::result::Result<(String, std::fs::File), ApiError> {
            let (_, abs) = validated_absolute_file_path(&q.path)?;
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
    let presentation = projects::files::presentation_for_path(&type_path);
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

pub(super) async fn serve_artifact(
    Path(id): Path<String>,
    Query(q): Query<ArtifactPathQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let (type_path, file) = tokio::task::spawn_blocking(move || {
        let store = Store::open()?;
        let project = ::runs::resolve::resolve_project(&store, &id)?;
        let path = projects::files::file_path(&project, &q.path).map_err(|_| not_found("file"))?;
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
    let presentation = projects::files::presentation_for_path(&type_path);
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
