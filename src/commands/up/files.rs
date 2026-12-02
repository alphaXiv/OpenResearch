use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/code-tree", get(project_code_tree))
        .route(
            "/api/projects/{id}/file",
            get(project_file)
                .put(write_project_file)
                .patch(manage_project_file),
        )
        .route("/api/projects/{id}/file/raw", get(project_raw_file))
        .route("/api/projects/{id}/file/open", post(open_project_file))
        .route("/api/projects/{id}/file/reveal", post(reveal_project_file))
        .route("/api/files/abs", get(absolute_file))
        .route("/api/files/abs/raw", get(absolute_raw_file))
}

const FILE_READ_LIMIT: u64 = 512 * 1024;

pub(super) fn resolve_checkout_root(
    store: &Store,
    project: &local::model::LocalProject,
    session_id: Option<&str>,
) -> std::result::Result<(std::path::PathBuf, &'static str), ApiError> {
    let session_id = session_id.map(str::trim).filter(|s| !s.is_empty());
    let worktree = match session_id {
        Some(s) => {
            let session = store
                .get_chat_session(s)?
                .filter(|sess| sess.project_id == project.id)
                .ok_or_else(|| not_found("chat session"))?;
            let dir = local::git::existing_session_worktree_path(store, project, &session.id)?;
            match crate::paths::canonicalize(&dir) {
                Ok(p) => Some(p),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(ApiError::from(anyhow!("session worktree unavailable: {e}"))),
            }
        }
        None => None,
    };
    match worktree {
        Some(r) => Ok((r, "worktree")),
        None => Ok((
            crate::paths::canonicalize(&project.repo_path)
                .map_err(|e| ApiError::from(anyhow!("repo clone unavailable: {e}")))?,
            "clone",
        )),
    }
}

pub(super) fn session_checkout_root(
    store: &Store,
    project: &local::model::LocalProject,
    session_id: &str,
) -> std::result::Result<std::path::PathBuf, ApiError> {
    match local::git::ensure_session_worktree(store, project, session_id) {
        Ok(dir) => Ok(crate::paths::canonicalize(&dir).unwrap_or(dir)),
        Err(error) => {
            eprintln!("orx up: session worktree unavailable, using the clone: {error}");
            resolve_checkout_root(store, project, Some(session_id)).map(|(root, _)| root)
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeTreeQuery {
    r#ref: Option<String>,
    session_id: Option<String>,
}

const CODE_TREE_LIMIT: usize = 20_000;

async fn project_code_tree(Path(id): Path<String>, Query(q): Query<CodeTreeQuery>) -> ApiResult {
    blocking_api(move || {
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let session_id = q
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if ref_name.is_some() && session_id.is_some() {
            return Err(bad_request("ref and sessionId are mutually exclusive"));
        }
        let (root, root_kind) = resolve_checkout_root(&store, &project, session_id)?;
        let path = ref_name
            .is_none()
            .then(|| root.to_string_lossy().into_owned());
        let (root_kind, branch, mut entries) = match ref_name {
            Some(name) => {
                let sha = local::git::resolve_branch_commit(&root, name)?
                    .ok_or_else(|| not_found("branch"))?;
                let entries = local::git::list_tree_files(&root, &sha)?;
                ("branch", Some(name.to_string()), entries)
            }
            None => {
                let branch = local::git::current_branch(&root);
                let entries = local::git::list_worktree_files(&root)?;
                (root_kind, branch, entries)
            }
        };
        entries.sort();
        // During a merge conflict `ls-files --cached` emits an unmerged path
        // once per stage — collapse to one entry (they'd be duplicate keys).
        entries.dedup();
        let truncated = entries.len() > CODE_TREE_LIMIT;
        entries.truncate(CODE_TREE_LIMIT);
        Ok(Json(json!({
            "root": root_kind,
            "path": path,
            "branch": branch,
            "entries": entries,
            "truncated": truncated,
        })))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectFileQuery {
    path: String,
    session_id: Option<String>,
    r#ref: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectFileResponse {
    path: String,
    content: String,
    truncated: bool,
    binary: bool,
    not_found: bool,
    root: &'static str,
    presentation: local::files::FilePresentation,
    version: Option<String>,
}

impl ProjectFileResponse {
    fn missing(
        path: String,
        root: &'static str,
        presentation: local::files::FilePresentation,
    ) -> Self {
        Self {
            path,
            content: String::new(),
            truncated: false,
            binary: false,
            not_found: true,
            root,
            presentation,
            version: None,
        }
    }

    fn non_text(
        path: String,
        root: &'static str,
        presentation: local::files::FilePresentation,
    ) -> Self {
        Self {
            path,
            content: String::new(),
            truncated: false,
            binary: true,
            not_found: false,
            root,
            presentation,
            version: None,
        }
    }

    fn text(
        path: String,
        root: &'static str,
        content: String,
        truncated: bool,
        binary: bool,
        presentation: local::files::FilePresentation,
        version: Option<String>,
    ) -> Self {
        Self {
            path,
            content,
            truncated,
            binary,
            not_found: false,
            root,
            presentation,
            version,
        }
    }
}

fn file_version(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn file_version_on_disk(path: &std::path::Path) -> std::result::Result<String, ApiError> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| ApiError::from(anyhow!("save failed: {error}")))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)
        .map_err(|error| ApiError::from(anyhow!("save failed: {error}")))?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn validated_project_file_path(
    path: &str,
) -> std::result::Result<(String, std::path::PathBuf), ApiError> {
    let rel = path.trim().trim_start_matches("./").to_string();
    if rel.is_empty() || rel.len() > 1024 {
        return Err(bad_request("invalid path"));
    }
    let rel_path = std::path::PathBuf::from(&rel);
    let traversal = rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)));
    if traversal {
        return Err(bad_request("path must be repo-relative"));
    }
    Ok((rel, rel_path))
}

fn decode_project_file_text(bytes: Vec<u8>, truncated: bool) -> (String, bool) {
    if bytes.contains(&0) {
        return (String::new(), true);
    }
    match String::from_utf8(bytes) {
        Ok(content) => (content, false),
        Err(error) if truncated && error.utf8_error().error_len().is_none() => {
            let valid_up_to = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(valid_up_to);
            (String::from_utf8(bytes).unwrap_or_default(), false)
        }
        Err(_) => (String::new(), true),
    }
}

async fn project_file(
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
) -> std::result::Result<Json<ProjectFileResponse>, ApiError> {
    tokio::task::spawn_blocking(move || {
        use std::io::Read as _;
        let (rel, rel_path) = validated_project_file_path(&q.path)?;

        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let presentation = local::files::presentation_for_path(&rel);
        let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(name) = ref_name {
            let (root, _) = resolve_checkout_root(&store, &project, None)?;
            let sha = local::git::resolve_branch_commit(&root, name)?
                .ok_or_else(|| not_found("branch"))?;
            if !matches!(
                presentation,
                local::files::FilePresentation::Text | local::files::FilePresentation::Unknown
            ) {
                return if local::git::file_size_at(&root, &sha, &rel)?.is_some() {
                    Ok(Json(ProjectFileResponse::non_text(
                        rel,
                        "branch",
                        presentation,
                    )))
                } else {
                    Ok(Json(ProjectFileResponse::missing(
                        rel,
                        "branch",
                        presentation,
                    )))
                };
            }
            return match local::git::file_bytes_at_capped(&root, &sha, &rel, FILE_READ_LIMIT)? {
                Some((bytes, truncated)) => {
                    let (content, binary) = decode_project_file_text(bytes, truncated);
                    let presentation = if binary {
                        local::files::FilePresentation::Download
                    } else {
                        local::files::FilePresentation::Text
                    };
                    Ok(Json(ProjectFileResponse::text(
                        rel,
                        "branch",
                        content,
                        truncated,
                        binary,
                        presentation,
                        None,
                    )))
                }
                None => Ok(Json(ProjectFileResponse::missing(
                    rel,
                    "branch",
                    presentation,
                ))),
            };
        }
        let (root, root_kind) = resolve_checkout_root(&store, &project, q.session_id.as_deref())?;
        let full = match crate::paths::canonicalize(root.join(&rel_path)) {
            Ok(p) => p,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Json(ProjectFileResponse::missing(
                    rel,
                    root_kind,
                    presentation,
                )))
            }
            Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
        };
        if !full.starts_with(&root) {
            return Err(bad_request("path escapes repository"));
        }
        if full.is_dir() {
            return Err(bad_request("path is a directory"));
        }
        if !matches!(
            presentation,
            local::files::FilePresentation::Text | local::files::FilePresentation::Unknown
        ) {
            return Ok(Json(ProjectFileResponse::non_text(
                rel,
                root_kind,
                presentation,
            )));
        }
        let file = match std::fs::File::open(&full) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Json(ProjectFileResponse::missing(
                    rel,
                    root_kind,
                    presentation,
                )))
            }
            Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
        };
        let mut buf = Vec::new();
        std::io::Read::take(file, FILE_READ_LIMIT + 1)
            .read_to_end(&mut buf)
            .map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
        let truncated = buf.len() as u64 > FILE_READ_LIMIT;
        buf.truncate(FILE_READ_LIMIT as usize);
        let (content, binary) = decode_project_file_text(buf, truncated);
        let version = (!truncated && !binary).then(|| file_version(content.as_bytes()));
        let presentation = if binary {
            local::files::FilePresentation::Download
        } else {
            local::files::FilePresentation::Text
        };
        Ok(Json(ProjectFileResponse::text(
            rel,
            root_kind,
            content,
            truncated,
            binary,
            presentation,
            version,
        )))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
}

pub(super) const FILE_WRITE_LIMIT: u64 = 8 * 1024 * 1024;

/// True when a repo-relative path steps into the `.git` metadata dir — writing
/// there (`config`, `hooks/*`) is an arbitrary-command vector. Case-insensitive
/// so `.GIT` can't slip past on macOS/Windows.
pub(super) fn touches_git_dir(rel_path: &std::path::Path) -> bool {
    rel_path.components().any(
        |c| matches!(c, std::path::Component::Normal(name) if name.eq_ignore_ascii_case(".git")),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteProjectFileReq {
    path: String,
    content: String,
    session_id: Option<String>,
    expected_version: Option<String>,
}

enum WriteProjectFileOutcome {
    Saved(Value),
    Conflict {
        current_version: Option<String>,
        exists: bool,
    },
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum FileAction {
    Rename,
    Duplicate,
    Delete,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ManageFileReq {
    pub(super) path: String,
    pub(super) action: FileAction,
    pub(super) new_name: Option<String>,
    session_id: Option<String>,
}

fn validated_file_name(name: Option<&str>) -> std::result::Result<&str, ApiError> {
    let name = name.map(str::trim).filter(|name| !name.is_empty());
    match name {
        Some(name)
            if name != "." && name != ".." && name.len() <= 255 && !name.contains(['/', '\\']) =>
        {
            Ok(name)
        }
        _ => Err(bad_request("invalid file name")),
    }
}

fn duplicate_file_name(name: &str, number: usize) -> String {
    let suffix = if number == 1 {
        " copy".to_string()
    } else {
        format!(" copy {number}")
    };
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem}{suffix}.{extension}"),
        _ => format!("{name}{suffix}"),
    }
}

#[cfg(windows)]
pub(super) fn api_rel_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(not(windows))]
pub(super) fn api_rel_path(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(super) fn manage_local_file(
    root: &std::path::Path,
    rel: &str,
    action: FileAction,
    new_name: Option<&str>,
    protect_git_dir: bool,
) -> std::result::Result<String, ApiError> {
    let (rel, rel_path) = validated_project_file_path(rel)?;
    if protect_git_dir && touches_git_dir(&rel_path) {
        return Err(bad_request("cannot manage files under .git"));
    }
    let root = crate::paths::canonicalize(root)
        .map_err(|e| ApiError::from(anyhow!("file root unavailable: {e}")))?;
    let source = root.join(&rel_path);
    let resolved = crate::paths::canonicalize(&source).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => not_found("file"),
        _ => ApiError::from(anyhow!("file unavailable: {e}")),
    })?;
    if !resolved.starts_with(&root) {
        return Err(bad_request("path escapes file root"));
    }
    if protect_git_dir && resolved.strip_prefix(&root).is_ok_and(touches_git_dir) {
        return Err(bad_request("cannot manage files under .git"));
    }
    if resolved.is_dir() {
        return Err(bad_request("path is a directory"));
    }

    let parent = source.parent().ok_or_else(|| bad_request("invalid path"))?;
    let parent = crate::paths::canonicalize(parent)
        .map_err(|e| ApiError::from(anyhow!("parent directory unavailable: {e}")))?;
    if !parent.starts_with(&root) {
        return Err(bad_request("path escapes file root"));
    }
    if matches!(action, FileAction::Delete) {
        std::fs::remove_file(&source).map_err(|e| ApiError::from(anyhow!("delete failed: {e}")))?;
        return Ok(rel);
    }

    if matches!(action, FileAction::Duplicate)
        && std::fs::symlink_metadata(&source)
            .map_err(|e| ApiError::from(anyhow!("file unavailable: {e}")))?
            .file_type()
            .is_symlink()
    {
        return Err(bad_request("cannot duplicate a symbolic link"));
    }
    let old_name = rel_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| bad_request("invalid file name"))?;
    let destination_name = match action {
        FileAction::Rename => validated_file_name(new_name)?.to_string(),
        FileAction::Duplicate => {
            let mut number = 1;
            loop {
                let candidate = duplicate_file_name(old_name, number);
                match std::fs::symlink_metadata(parent.join(&candidate)) {
                    Ok(_) => number += 1,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break candidate,
                    Err(error) => {
                        return Err(ApiError::from(anyhow!(
                            "could not choose a copy name: {error}"
                        )))
                    }
                }
            }
        }
        FileAction::Delete => unreachable!(),
    };
    let destination_rel = rel_path.with_file_name(&destination_name);
    if protect_git_dir && touches_git_dir(&destination_rel) {
        return Err(bad_request("cannot manage files under .git"));
    }
    if destination_rel == rel_path {
        return Ok(rel);
    }
    let destination = parent.join(&destination_name);
    match std::fs::symlink_metadata(&destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(bad_request("a file with that name already exists"));
        }
        Ok(_) => match crate::paths::canonicalize(&destination) {
            Ok(path) if path == resolved => {}
            Ok(_) | Err(_) => return Err(bad_request("a file with that name already exists")),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ApiError::from(anyhow!("destination unavailable: {error}"))),
    }
    match action {
        FileAction::Rename => std::fs::rename(&source, &destination)
            .map_err(|e| ApiError::from(anyhow!("rename failed: {e}")))?,
        FileAction::Duplicate => {
            std::fs::copy(&source, &destination)
                .map_err(|e| ApiError::from(anyhow!("copy failed: {e}")))?;
        }
        FileAction::Delete => unreachable!(),
    }
    Ok(api_rel_path(&destination_rel))
}

async fn manage_project_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ManageFileReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    blocking_api(move || {
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let (root, root_kind) = resolve_checkout_root(&store, &project, req.session_id.as_deref())?;
        if req.session_id.is_some() && root_kind == "clone" {
            return Err(bad_request(
                "this session's worktree is no longer available — reload the files",
            ));
        }
        let path = manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), true)?;
        Ok(Json(json!({ "ok": true, "path": path })))
    })
    .await
}

async fn write_project_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<WriteProjectFileReq>,
) -> std::result::Result<Response, ApiError> {
    reject_if_moving(&state)?;
    let outcome = tokio::task::spawn_blocking(move || {
        let (rel, rel_path) = validated_project_file_path(&req.path)?;
        if touches_git_dir(&rel_path) {
            return Err(bad_request("cannot edit files under .git"));
        }
        if req.content.len() as u64 > FILE_WRITE_LIMIT {
            return Err(bad_request("file too large to save"));
        }
        if !matches!(
            local::files::presentation_for_path(&rel),
            local::files::FilePresentation::Text | local::files::FilePresentation::Unknown
        ) {
            return Err(bad_request("not an editable text file"));
        }
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let (root, root_kind) = resolve_checkout_root(&store, &project, req.session_id.as_deref())?;
        if req.session_id.is_some() && root_kind == "clone" {
            return Err(bad_request(
                "this session's worktree is no longer available — reload the file",
            ));
        }
        let full = match crate::paths::canonicalize(root.join(&rel_path)) {
            Ok(p) => p,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if req.expected_version.is_some() {
                    return Ok(WriteProjectFileOutcome::Conflict {
                        current_version: None,
                        exists: false,
                    });
                }
                return Err(not_found("file"));
            }
            Err(e) => return Err(ApiError::from(anyhow!("save failed: {e}"))),
        };
        if !full.starts_with(&root) {
            return Err(bad_request("path escapes repository"));
        }
        if full.is_dir() {
            return Err(bad_request("path is a directory"));
        }
        if let Some(expected) = req.expected_version.as_deref() {
            let current = file_version_on_disk(&full)?;
            if current != expected {
                return Ok(WriteProjectFileOutcome::Conflict {
                    current_version: Some(current),
                    exists: true,
                });
            }
        }
        std::fs::write(&full, req.content.as_bytes())
            .map_err(|e| ApiError::from(anyhow!("save failed: {e}")))?;
        local::overleaf_live::nudge(&full);
        Ok(WriteProjectFileOutcome::Saved(json!({
            "ok": true,
            "root": root_kind,
            "bytesWritten": req.content.len(),
            "version": file_version(req.content.as_bytes()),
        })))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))??;

    Ok(match outcome {
        WriteProjectFileOutcome::Saved(value) => Json(value).into_response(),
        WriteProjectFileOutcome::Conflict {
            current_version,
            exists,
        } => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "file changed on disk",
                "code": "fileChanged",
                "currentVersion": current_version,
                "exists": exists,
            })),
        )
            .into_response(),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenProjectFileReq {
    path: String,
    session_id: Option<String>,
}

fn confined_checkout_file(
    id: &str,
    req: &OpenProjectFileReq,
    verb: &str,
) -> Result<std::path::PathBuf, ApiError> {
    let (_, rel_path) = validated_project_file_path(&req.path)?;
    if touches_git_dir(&rel_path) {
        return Err(bad_request(format!("cannot {verb} files under .git")));
    }
    let store = Store::open()?;
    let project = store
        .get_local_project(id)?
        .ok_or_else(|| not_found("project"))?;
    let (root, _) = resolve_checkout_root(&store, &project, req.session_id.as_deref())?;
    let full = match crate::paths::canonicalize(root.join(&rel_path)) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found("file")),
        Err(e) => return Err(ApiError::from(anyhow!("{verb} failed: {e}"))),
    };
    if !full.starts_with(&root) {
        return Err(bad_request("path escapes repository"));
    }
    Ok(full)
}

async fn open_project_file(
    Path(id): Path<String>,
    Json(req): Json<OpenProjectFileReq>,
) -> ApiResult {
    blocking_api(move || {
        let full = confined_checkout_file(&id, &req, "open")?;
        if full.is_dir() {
            return Err(bad_request("path is a directory"));
        }
        crate::editors::open_in_default_app(&full)
            .map_err(|e| ApiError::from(anyhow!("could not open file: {e}")))?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

async fn reveal_project_file(
    Path(id): Path<String>,
    Json(req): Json<OpenProjectFileReq>,
) -> ApiResult {
    blocking_api(move || {
        let full = if req.path == "." {
            let store = Store::open()?;
            let project = store
                .get_local_project(&id)?
                .ok_or_else(|| not_found("project"))?;
            resolve_checkout_root(&store, &project, req.session_id.as_deref())?.0
        } else {
            confined_checkout_file(&id, &req, "reveal")?
        };
        crate::editors::reveal_in_file_manager(&full)
            .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
        Ok(Json(json!({ "ok": true })))
    })
    .await
}

enum RawProjectFileSource {
    Disk(std::fs::File),
    Git {
        repo: std::path::PathBuf,
        spec: String,
        size: u64,
    },
}

async fn project_raw_file(
    Path(id): Path<String>,
    Query(q): Query<ProjectFileQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let source = tokio::task::spawn_blocking(move || {
        let (rel, rel_path) = validated_project_file_path(&q.path)?;
        let store = Store::open()?;
        let project = store
            .get_local_project(&id)?
            .ok_or_else(|| not_found("project"))?;
        let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(name) = ref_name {
            let (root, _) = resolve_checkout_root(&store, &project, None)?;
            let sha = local::git::resolve_branch_commit(&root, name)?
                .ok_or_else(|| not_found("branch"))?;
            let size =
                local::git::file_size_at(&root, &sha, &rel)?.ok_or_else(|| not_found("file"))?;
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
        let full = crate::paths::canonicalize(root.join(rel_path)).map_err(|e| {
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
    let presentation = local::files::presentation_for_path(&type_path);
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

#[derive(Deserialize)]
struct AbsoluteFileQuery {
    path: String,
}

fn validated_absolute_file_path(
    path: &str,
) -> std::result::Result<(String, std::path::PathBuf), ApiError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Err(bad_request("invalid path"));
    }
    let resolved = match trimmed.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => crate::config::home_dir()
            .ok_or_else(|| bad_request("no home directory"))?
            .join(rest.trim_start_matches('/')),
        _ => std::path::PathBuf::from(trimmed),
    };
    if !resolved.is_absolute() {
        return Err(bad_request("path must be absolute"));
    }
    Ok((trimmed.to_string(), resolved))
}

async fn absolute_file(
    Query(q): Query<AbsoluteFileQuery>,
) -> std::result::Result<Json<ProjectFileResponse>, ApiError> {
    tokio::task::spawn_blocking(move || {
        use std::io::Read as _;
        let (display, abs) = validated_absolute_file_path(&q.path)?;
        let presentation = local::files::presentation_for_path(&display);
        let full = match crate::paths::canonicalize(&abs) {
            Ok(p) => p,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Json(ProjectFileResponse::missing(
                    display,
                    "abs",
                    presentation,
                )))
            }
            Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
        };
        if full.is_dir() {
            return Err(bad_request("path is a directory"));
        }
        if !matches!(
            presentation,
            local::files::FilePresentation::Text | local::files::FilePresentation::Unknown
        ) {
            return Ok(Json(ProjectFileResponse::non_text(
                display,
                "abs",
                presentation,
            )));
        }
        let file = match std::fs::File::open(&full) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Json(ProjectFileResponse::missing(
                    display,
                    "abs",
                    presentation,
                )))
            }
            Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
        };
        let mut buf = Vec::new();
        std::io::Read::take(file, FILE_READ_LIMIT + 1)
            .read_to_end(&mut buf)
            .map_err(|e| ApiError::from(anyhow!("read failed: {e}")))?;
        let truncated = buf.len() as u64 > FILE_READ_LIMIT;
        buf.truncate(FILE_READ_LIMIT as usize);
        let (content, binary) = decode_project_file_text(buf, truncated);
        let presentation = if binary {
            local::files::FilePresentation::Download
        } else {
            local::files::FilePresentation::Text
        };
        Ok(Json(ProjectFileResponse::text(
            display,
            "abs",
            content,
            truncated,
            binary,
            presentation,
            None,
        )))
    })
    .await
    .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
}

async fn absolute_raw_file(
    Query(q): Query<AbsoluteFileQuery>,
    method: Method,
    headers: HeaderMap,
) -> std::result::Result<Response, ApiError> {
    let (type_path, file) = tokio::task::spawn_blocking(
        move || -> std::result::Result<(String, std::fs::File), ApiError> {
            let (_, abs) = validated_absolute_file_path(&q.path)?;
            let full = crate::paths::canonicalize(&abs).map_err(|e| {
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
