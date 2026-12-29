use super::*;

pub struct ProjectWorkingTree;

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkingTree {
    branch: Option<String>,
    experiment_id: Option<String>,
    diff: String,
    truncated: bool,
}

impl Command for ProjectWorkingTree {
    const NAME: &'static str = "projects.workingTree";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/working-tree";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = WorkingTree;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<WorkingTree, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let store = Store::open()?;
            let project = crate::get(&store, &id)?;
            let repo = Repo::open(&project.repo_path);
            let branch = repo.current_branch();
            let payload = repo.diff(crate::git::Diff::WorkingTree { base: None })?;
            let experiment_id = match &branch {
                Some(b) => owners
                    .runs
                    .experiments(&store, &project.id)?
                    .into_iter()
                    .find(|e| &e.branch_name == b)
                    .map(|e| e.id),
                None => None,
            };
            Ok(WorkingTree {
                branch,
                experiment_id,
                diff: payload.diff,
                truncated: payload.truncated,
            })
        })
        .await
    }
}

pub const FILE_READ_LIMIT: u64 = 512 * 1024;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodeTreeQuery {
    r#ref: Option<String>,
    session_id: Option<String>,
}

pub const CODE_TREE_LIMIT: usize = 20_000;

pub struct ProjectCodeTree;

#[derive(Serialize, schemars::JsonSchema)]
pub struct CodeTree {
    #[schemars(extend("enum" = ["worktree", "clone", "branch"]))]
    root: &'static str,
    path: Option<String>,
    branch: Option<String>,
    entries: Vec<String>,
    truncated: bool,
}

impl Command for ProjectCodeTree {
    const NAME: &'static str = "projects.codeTree";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/code-tree";
    type Path = ProjectIdPath;
    type Input = CodeTreeQuery;
    type Output = CodeTree;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: CodeTreeQuery,
    ) -> std::result::Result<CodeTree, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let store = Store::open()?;
            let project = crate::get(&store, &id)?;
            let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let session_id = q
                .session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if ref_name.is_some() && session_id.is_some() {
                return Err(bad_request("ref and sessionId are mutually exclusive"));
            }
            let crate::Checkout { root, kind } =
                crate::checkout(&store, owners, &project, session_id, crate::Create::No)?;
            let root_kind = kind.as_str();
            let path = ref_name
                .is_none()
                .then(|| root.to_string_lossy().into_owned());
            let (root_kind, branch, mut entries) = match ref_name {
                Some(name) => {
                    let sha = Repo::open(&root)
                        .branch_commit(name)?
                        .ok_or_else(|| not_found("branch"))?;
                    let entries = crate::git::list_tree_files(&root, &sha)?;
                    ("branch", Some(name.to_string()), entries)
                }
                None => {
                    let branch = Repo::open(&root).current_branch();
                    let entries = Repo::open(&root).files()?;
                    (root_kind, branch, entries)
                }
            };
            entries.sort();
            // During a merge conflict `ls-files --cached` emits an unmerged path
            // once per stage — collapse to one entry (they'd be duplicate keys).
            entries.dedup();
            let truncated = entries.len() > CODE_TREE_LIMIT;
            entries.truncate(CODE_TREE_LIMIT);
            Ok(CodeTree {
                root: root_kind,
                path,
                branch,
                entries,
                truncated,
            })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileQuery {
    pub path: String,
    pub session_id: Option<String>,
    pub r#ref: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileResponse {
    path: String,
    content: String,
    truncated: bool,
    binary: bool,
    not_found: bool,
    #[schemars(extend("enum" = ["worktree", "clone", "branch", "abs"]))]
    root: &'static str,
    presentation: api::mime::FilePresentation,
    version: Option<String>,
}

impl ProjectFileResponse {
    fn missing(
        path: String,
        root: &'static str,
        presentation: api::mime::FilePresentation,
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
        presentation: api::mime::FilePresentation,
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
        presentation: api::mime::FilePresentation,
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

pub fn file_version(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn file_version_on_disk(path: &std::path::Path) -> std::result::Result<String, ApiError> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| ApiError::from(anyhow!("save failed: {error}")))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)
        .map_err(|error| ApiError::from(anyhow!("save failed: {error}")))?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn validated_project_file_path(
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

pub fn decode_project_file_text(bytes: Vec<u8>, truncated: bool) -> (String, bool) {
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

pub struct GetProjectFile;

impl Command for GetProjectFile {
    const NAME: &'static str = "files.get";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/file";
    type Path = ProjectIdPath;
    type Input = ProjectFileQuery;
    type Output = ProjectFileResponse;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: ProjectFileQuery,
    ) -> std::result::Result<ProjectFileResponse, ApiError> {
        let owners = cx.wiring.owners;
        tokio::task::spawn_blocking(move || {
            use std::io::Read as _;
            let (rel, rel_path) = validated_project_file_path(&q.path)?;

            let store = Store::open()?;
            let project = crate::get(&store, &id)?;
            let presentation = api::mime::presentation_for_path(&rel);
            let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
            if let Some(name) = ref_name {
                let root = crate::checkout(&store, owners, &project, None, crate::Create::No)?.root;
                let sha = Repo::open(&root)
                    .branch_commit(name)?
                    .ok_or_else(|| not_found("branch"))?;
                if !matches!(
                    presentation,
                    api::mime::FilePresentation::Text | api::mime::FilePresentation::Unknown
                ) {
                    return if Repo::open(&root).file_size_at(&sha, &rel)?.is_some() {
                        Ok(ProjectFileResponse::non_text(rel, "branch", presentation))
                    } else {
                        Ok(ProjectFileResponse::missing(rel, "branch", presentation))
                    };
                }
                return match Repo::open(&root).file_at(&sha, &rel, FILE_READ_LIMIT)? {
                    Some((bytes, truncated)) => {
                        let (content, binary) = decode_project_file_text(bytes, truncated);
                        let presentation = if binary {
                            api::mime::FilePresentation::Download
                        } else {
                            api::mime::FilePresentation::Text
                        };
                        Ok(ProjectFileResponse::text(
                            rel,
                            "branch",
                            content,
                            truncated,
                            binary,
                            presentation,
                            None,
                        ))
                    }
                    None => Ok(ProjectFileResponse::missing(rel, "branch", presentation)),
                };
            }
            let crate::Checkout { root, kind } = crate::checkout(
                &store,
                owners,
                &project,
                q.session_id.as_deref(),
                crate::Create::No,
            )?;
            let root_kind = kind.as_str();
            let full = match system::paths::canonicalize(root.join(&rel_path)) {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(rel, root_kind, presentation))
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
                api::mime::FilePresentation::Text | api::mime::FilePresentation::Unknown
            ) {
                return Ok(ProjectFileResponse::non_text(rel, root_kind, presentation));
            }
            let file = match std::fs::File::open(&full) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(rel, root_kind, presentation))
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
                api::mime::FilePresentation::Download
            } else {
                api::mime::FilePresentation::Text
            };
            Ok(ProjectFileResponse::text(
                rel,
                root_kind,
                content,
                truncated,
                binary,
                presentation,
                version,
            ))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
    }
}

pub const FILE_WRITE_LIMIT: u64 = 8 * 1024 * 1024;

/// True when a repo-relative path steps into the `.git` metadata dir — writing
/// there (`config`, `hooks/*`) is an arbitrary-command vector. Case-insensitive
/// so `.GIT` can't slip past on macOS/Windows.
pub fn touches_git_dir(rel_path: &std::path::Path) -> bool {
    rel_path.components().any(
        |c| matches!(c, std::path::Component::Normal(name) if name.eq_ignore_ascii_case(".git")),
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WriteProjectFileReq {
    path: String,
    content: String,
    session_id: Option<String>,
    expected_version: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SavedProjectFile {
    ok: bool,
    root: &'static str,
    bytes_written: usize,
    version: String,
}

pub enum SaveFileError {
    Api(ApiError),
    Changed {
        error: &'static str,
        current_version: Option<String>,
        exists: bool,
    },
}

impl From<ApiError> for SaveFileError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl ErrorBody for SaveFileError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Api(error) => error.status(),
            Self::Changed { .. } => StatusCode::CONFLICT,
        }
    }

    fn detail(self) -> ErrorDetail {
        match self {
            Self::Api(error) => error.detail(),
            Self::Changed {
                error,
                current_version,
                exists,
            } => ErrorDetail::FileChanged {
                error: error.into(),
                code: FileChangedCode::FileChanged,
                current_version,
                exists,
            },
        }
    }
}

impl schemars::JsonSchema for SaveFileError {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SaveFileError".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        generator.subschema_for::<ErrorDetail>()
    }
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FileAction {
    Rename,
    Duplicate,
    Delete,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManageFileReq {
    path: String,
    action: FileAction,
    new_name: Option<String>,
    session_id: Option<String>,
}

pub fn validated_file_name(name: Option<&str>) -> std::result::Result<&str, ApiError> {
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

pub fn duplicate_file_name(name: &str, number: usize) -> String {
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
pub fn api_rel_path(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(not(windows))]
pub fn api_rel_path(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn manage_local_file(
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
    let root = system::paths::canonicalize(root)
        .map_err(|e| ApiError::from(anyhow!("file root unavailable: {e}")))?;
    let source = root.join(&rel_path);
    let resolved = system::paths::canonicalize(&source).map_err(|e| match e.kind() {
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
    let parent = system::paths::canonicalize(parent)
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
        Ok(_) => match system::paths::canonicalize(&destination) {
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

pub struct ManageProjectFile;

#[derive(Serialize, schemars::JsonSchema)]
pub struct ManagedFile {
    ok: bool,
    path: String,
}

impl Command for ManageProjectFile {
    const NAME: &'static str = "files.manage";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/projects/{id}/file";
    type Path = ProjectIdPath;
    type Input = ManageFileReq;
    type Output = ManagedFile;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: ManageFileReq,
    ) -> std::result::Result<ManagedFile, ApiError> {
        let owners = cx.wiring.owners;
        cx.host.admit(Admit::DataDir)?;
        blocking_api(move || {
            let store = Store::open()?;
            let project = crate::get(&store, &id)?;
            let crate::Checkout { root, kind } = crate::checkout(
                &store,
                owners,
                &project,
                req.session_id.as_deref(),
                crate::Create::No,
            )?;
            if req.session_id.is_some() && kind == crate::CheckoutKind::Clone {
                return Err(bad_request(
                    "this session's worktree is no longer available — reload the files",
                ));
            }
            let path =
                manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), true)?;
            Ok(ManagedFile { ok: true, path })
        })
        .await
    }
}

pub struct WriteProjectFile;

impl Command for WriteProjectFile {
    const NAME: &'static str = "files.write";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/projects/{id}/file";
    type Path = ProjectIdPath;
    type Input = WriteProjectFileReq;
    type Output = SavedProjectFile;
    type Error = SaveFileError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: WriteProjectFileReq,
    ) -> std::result::Result<SavedProjectFile, SaveFileError> {
        let owners = cx.wiring.owners;
        cx.host.admit(Admit::DataDir)?;
        tokio::task::spawn_blocking(move || {
            let (rel, rel_path) = validated_project_file_path(&req.path)?;
            if touches_git_dir(&rel_path) {
                return Err(bad_request("cannot edit files under .git").into());
            }
            if req.content.len() as u64 > FILE_WRITE_LIMIT {
                return Err(bad_request("file too large to save").into());
            }
            if !matches!(
                api::mime::presentation_for_path(&rel),
                api::mime::FilePresentation::Text | api::mime::FilePresentation::Unknown
            ) {
                return Err(bad_request("not an editable text file").into());
            }
            let store = Store::open().map_err(ApiError::from)?;
            let project = crate::get(&store, &id).map_err(ApiError::from)?;
            let crate::Checkout { root, kind } = crate::checkout(
                &store,
                owners,
                &project,
                req.session_id.as_deref(),
                crate::Create::No,
            )
            .map_err(ApiError::from)?;
            if req.session_id.is_some() && kind == crate::CheckoutKind::Clone {
                return Err(bad_request(
                    "this session's worktree is no longer available — reload the file",
                )
                .into());
            }
            let full = match system::paths::canonicalize(root.join(&rel_path)) {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if req.expected_version.is_some() {
                        return Err(SaveFileError::Changed {
                            error: "file changed on disk",
                            current_version: None,
                            exists: false,
                        });
                    }
                    return Err(not_found("file").into());
                }
                Err(e) => return Err(ApiError::from(anyhow!("save failed: {e}")).into()),
            };
            if !full.starts_with(&root) {
                return Err(bad_request("path escapes repository").into());
            }
            if full.is_dir() {
                return Err(bad_request("path is a directory").into());
            }
            if let Some(expected) = req.expected_version.as_deref() {
                let current = file_version_on_disk(&full)?;
                if current != expected {
                    return Err(SaveFileError::Changed {
                        error: "file changed on disk",
                        current_version: Some(current),
                        exists: true,
                    });
                }
            }
            std::fs::write(&full, req.content.as_bytes())
                .map_err(|e| ApiError::from(anyhow!("save failed: {e}")))?;
            crate::paper::live::nudge(&full);
            Ok(SavedProjectFile {
                ok: true,
                root: kind.as_str(),
                bytes_written: req.content.len(),
                version: file_version(req.content.as_bytes()),
            })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenProjectFileReq {
    path: String,
    session_id: Option<String>,
}

pub fn confined_checkout_file(
    owners: store::Owners,
    id: &str,
    req: &OpenProjectFileReq,
    verb: &str,
) -> Result<std::path::PathBuf, ApiError> {
    let (_, rel_path) = validated_project_file_path(&req.path)?;
    if touches_git_dir(&rel_path) {
        return Err(bad_request(format!("cannot {verb} files under .git")));
    }
    let store = Store::open()?;
    let project = crate::get(&store, id)?;
    let root = crate::checkout(
        &store,
        owners,
        &project,
        req.session_id.as_deref(),
        crate::Create::No,
    )?
    .root;
    let full = match system::paths::canonicalize(root.join(&rel_path)) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found("file")),
        Err(e) => return Err(ApiError::from(anyhow!("{verb} failed: {e}"))),
    };
    if !full.starts_with(&root) {
        return Err(bad_request("path escapes repository"));
    }
    Ok(full)
}

pub struct OpenProjectFile;
pub struct RevealProjectFile;

impl Command for OpenProjectFile {
    const NAME: &'static str = "files.open";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/open";
    type Path = ProjectIdPath;
    type Input = OpenProjectFileReq;
    type Output = Done;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OpenProjectFileReq,
    ) -> std::result::Result<Done, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let full = confined_checkout_file(owners, &id, &req, "open")?;
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            system::process::open_in_default_app(&full)
                .map_err(|e| ApiError::from(anyhow!("could not open file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

impl Command for RevealProjectFile {
    const NAME: &'static str = "files.reveal";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/file/reveal";
    type Path = ProjectIdPath;
    type Input = OpenProjectFileReq;
    type Output = Done;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: OpenProjectFileReq,
    ) -> std::result::Result<Done, ApiError> {
        let owners = cx.wiring.owners;
        blocking_api(move || {
            let full = if req.path == "." {
                let store = Store::open()?;
                let project = crate::get(&store, &id)?;
                crate::checkout(
                    &store,
                    owners,
                    &project,
                    req.session_id.as_deref(),
                    crate::Create::No,
                )?
                .root
            } else {
                confined_checkout_file(owners, &id, &req, "reveal")?
            };
            system::process::reveal_in_file_manager(&full)
                .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct AbsoluteFileQuery {
    pub path: String,
}

pub fn validated_absolute_file_path(
    path: &str,
) -> std::result::Result<(String, std::path::PathBuf), ApiError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Err(bad_request("invalid path"));
    }
    let resolved = match trimmed.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => system::paths::home_dir()
            .ok_or_else(|| bad_request("no home directory"))?
            .join(rest.trim_start_matches('/')),
        _ => std::path::PathBuf::from(trimmed),
    };
    if !resolved.is_absolute() {
        return Err(bad_request("path must be absolute"));
    }
    Ok((trimmed.to_string(), resolved))
}

pub struct GetAbsoluteFile;

impl Command for GetAbsoluteFile {
    const NAME: &'static str = "files.absolute";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/files/abs";
    type Path = ();
    type Input = AbsoluteFileQuery;
    type Output = ProjectFileResponse;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        _: Cx,
        (): (),
        q: AbsoluteFileQuery,
    ) -> std::result::Result<ProjectFileResponse, ApiError> {
        tokio::task::spawn_blocking(move || {
            use std::io::Read as _;
            let (display, abs) = validated_absolute_file_path(&q.path)?;
            let presentation = api::mime::presentation_for_path(&display);
            let full = match system::paths::canonicalize(&abs) {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(display, "abs", presentation))
                }
                Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
            };
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            if !matches!(
                presentation,
                api::mime::FilePresentation::Text | api::mime::FilePresentation::Unknown
            ) {
                return Ok(ProjectFileResponse::non_text(display, "abs", presentation));
            }
            let file = match std::fs::File::open(&full) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(display, "abs", presentation))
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
                api::mime::FilePresentation::Download
            } else {
                api::mime::FilePresentation::Text
            };
            Ok(ProjectFileResponse::text(
                display,
                "abs",
                content,
                truncated,
                binary,
                presentation,
                None,
            ))
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
    }
}

pub struct ListArtifacts;
pub struct ManageArtifactFile;
pub struct RevealArtifactFile;
pub struct DeleteArtifact;
pub struct WriteArtifactFile;

impl Command for ListArtifacts {
    const NAME: &'static str = "artifacts.list";
    const METHOD: Option<Method> = Some(Method::GET);
    const PATH: &'static str = "/api/projects/{id}/files";
    type Path = ProjectIdPath;
    type Input = ();
    type Output = crate::artifacts::ArtifactsListing;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        (): (),
    ) -> std::result::Result<crate::artifacts::ArtifactsListing, ApiError> {
        blocking_api(move || {
            let _admission = cx.host.admit(Admit::Project(&id))?;
            let store = Store::open()?;
            let project = crate::get(&store, &id)?;
            crate::artifacts::list(&project).map_err(ApiError::from)
        })
        .await
    }
}

impl Command for ManageArtifactFile {
    const NAME: &'static str = "artifacts.manage";
    const METHOD: Option<Method> = Some(Method::PATCH);
    const PATH: &'static str = "/api/projects/{id}/files";
    type Path = ProjectIdPath;
    type Input = ManageFileReq;
    type Output = ManagedFile;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: ManageFileReq,
    ) -> std::result::Result<ManagedFile, ApiError> {
        blocking_api(move || {
            let _admission = cx.host.admit(Admit::Project(&id))?;
            let store = Store::open()?;
            let project = crate::get(&store, &id)?;
            let root = crate::artifacts::ensure_dir(&project)?;
            let path =
                manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), false)?;
            Ok(ManagedFile { ok: true, path })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ArtifactPathQuery {
    pub path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ArtifactRevealReq {
    path: String,
}

impl Command for RevealArtifactFile {
    const NAME: &'static str = "artifacts.reveal";
    const METHOD: Option<Method> = Some(Method::POST);
    const PATH: &'static str = "/api/projects/{id}/files/reveal";
    type Path = ProjectIdPath;
    type Input = ArtifactRevealReq;
    type Output = Done;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: ArtifactRevealReq,
    ) -> std::result::Result<Done, ApiError> {
        blocking_api(move || {
            let _admission = cx.host.admit(Admit::Project(&id))?;
            let store = Store::open()?;
            let project = crate::get(&store, &id)?;
            let full = crate::artifacts::resolve(&crate::artifacts::dir(&project), &req.path)
                .map_err(|e| ApiError::from(anyhow!("could not resolve artifact: {e}")))?;
            system::process::reveal_in_file_manager(&full)
                .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

impl Command for DeleteArtifact {
    const NAME: &'static str = "artifacts.delete";
    const METHOD: Option<Method> = Some(Method::DELETE);
    const PATH: &'static str = "/api/projects/{id}/files";
    type Path = ProjectIdPath;
    type Input = ArtifactPathQuery;
    type Output = Done;
    type Error = ApiError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        q: ArtifactPathQuery,
    ) -> std::result::Result<Done, ApiError> {
        blocking_api(move || {
            let _admission = cx.host.admit(Admit::Project(&id))?;
            let store = Store::open()?;
            let project = crate::get(&store, &id)?;
            crate::artifacts::delete(&project, &q.path)?;
            Ok(Done { ok: true })
        })
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WriteArtifactFileReq {
    path: String,
    content: String,
    expected_version: Option<String>,
}

impl Command for WriteArtifactFile {
    const NAME: &'static str = "artifacts.write";
    const METHOD: Option<Method> = Some(Method::PUT);
    const PATH: &'static str = "/api/projects/{id}/files";
    type Path = ProjectIdPath;
    type Input = WriteArtifactFileReq;
    type Output = SavedProjectFile;
    type Error = SaveFileError;
    type Cx = Cx;

    async fn handle(
        cx: Cx,
        ProjectIdPath { id }: ProjectIdPath,
        req: WriteArtifactFileReq,
    ) -> std::result::Result<SavedProjectFile, SaveFileError> {
        cx.host.admit(Admit::DataDir)?;
        tokio::task::spawn_blocking(move || {
            let _admission = cx.host.admit(Admit::Project(&id))?;
            if !crate::artifacts::is_safe_rel_path(&req.path) {
                return Err(bad_request("invalid path").into());
            }
            if req.content.len() as u64 > FILE_WRITE_LIMIT {
                return Err(bad_request("file too large to save").into());
            }
            if !matches!(
                api::mime::presentation_for_path(&req.path),
                api::mime::FilePresentation::Text | api::mime::FilePresentation::Unknown
            ) {
                return Err(bad_request("not an editable text file").into());
            }
            let store = Store::open().map_err(ApiError::from)?;
            let project = crate::get(&store, &id).map_err(ApiError::from)?;
            let full = match crate::artifacts::resolve(&crate::artifacts::dir(&project), &req.path)
            {
                Ok(path) => path,
                Err(error) => {
                    let io_kind = error
                        .chain()
                        .find_map(|cause| cause.downcast_ref::<std::io::Error>())
                        .map(std::io::Error::kind);
                    return Err(match io_kind {
                        Some(std::io::ErrorKind::PermissionDenied) => {
                            bad_request("path escapes the artifacts directory").into()
                        }
                        Some(std::io::ErrorKind::NotFound) if req.expected_version.is_some() => {
                            SaveFileError::Changed {
                                error: "file changed on disk",
                                current_version: None,
                                exists: false,
                            }
                        }
                        Some(std::io::ErrorKind::NotFound) => not_found("file").into(),
                        _ => ApiError::from(anyhow!("save failed: {error:#}")).into(),
                    });
                }
            };
            if full.is_dir() {
                return Err(bad_request("path is a directory").into());
            }
            if let Some(expected) = req.expected_version.as_deref() {
                let current = file_version_on_disk(&full)?;
                if current != expected {
                    return Err(SaveFileError::Changed {
                        error: "file changed on disk",
                        current_version: Some(current),
                        exists: true,
                    });
                }
            }
            std::fs::write(&full, req.content.as_bytes())
                .map_err(|e| ApiError::from(anyhow!("save failed: {e}")))?;
            Ok(SavedProjectFile {
                ok: true,
                root: "artifacts",
                bytes_written: req.content.len(),
                version: file_version(req.content.as_bytes()),
            })
        })
        .await
        .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
    }
}
