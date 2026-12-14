use crate::store::{OverleafLinkExt, StoreExt};
use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Command, Cx, ErrorBody, FileChanged, IntoErrorBody, Method};
use crate::commands::up::{
    api_rel_path, bad_request, blocking_api, CheckoutRoot, confined_checkout_file, decode_project_file_text,
    file_version, file_version_on_disk, linked, manage_local_file, not_found, overleaf_live_target,
    paper_dir, reject_if_moving, resolve_checkout_root, resolve_project_tex, touches_git_dir,
    validated_absolute_file_path, validated_project_file_path, AbsoluteFileQuery, ApiError,
    ArtifactPathQuery, ManageFileReq, OpenProjectFileReq, OverleafFileQ, OverleafFileReq, ProjectFileQuery,
    ProjectFileResponse, FILE_READ_LIMIT, FILE_WRITE_LIMIT,
};
use crate::error::{anyhow, Result};
use crate::local;
use crate::local::files::{ArtifactsListing, FilePresentation};
use crate::store::Store;

commands!(
    WorkingTree,
    CodeTree,
    Get,
    Write,
    Manage,
    Open,
    Reveal,
    CompileLatex,
    LatexEngine,
    OverleafLink,
    LinkOverleaf,
    UnlinkOverleaf,
    SyncOverleaf,
    OverleafStatus,
    OverleafSettings,
    SetOverleafToken,
    DeleteOverleafToken,
    SetOverleafSession,
    DeleteOverleafSession,
    ImportOverleafSession,
    StartOverleafLive,
    StopOverleafLive,
    Absolute,
    ListArtifacts,
    ManageArtifact,
    DeleteArtifact,
    RevealArtifact,
    CloseTerminal,
);

#[derive(Serialize, JsonSchema)]
pub(crate) struct Done {
    pub(crate) ok: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkingTreeDiff {
    pub(crate) branch: Option<String>,
    pub(crate) experiment_id: Option<String>,
    pub(crate) diff: String,
    pub(crate) truncated: bool,
}

pub(crate) struct WorkingTree;

impl Command for WorkingTree {
    const NAME: &'static str = "files.workingTree";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/working-tree";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = WorkingTreeDiff;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, (): ()) -> Result<WorkingTreeDiff, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let repo = std::path::Path::new(&project.repo_path);
            let (branch, payload) = local::git::working_tree_diff(repo)?;
            let experiment_id = match &branch {
                Some(b) => store
                    .list_experiments_by_project(&project.id)?
                    .into_iter()
                    .find(|e| &e.branch_name == b)
                    .map(|e| e.id),
                None => None,
            };
            Ok(WorkingTreeDiff {
                branch,
                experiment_id,
                diff: payload.diff,
                truncated: payload.truncated,
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodeTreeQuery {
    pub(crate) r#ref: Option<String>,
    pub(crate) session_id: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "CodeTree")]
pub(crate) struct CodeTreeListing {
    pub(crate) root: CheckoutRoot,
    pub(crate) path: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) entries: Vec<String>,
    pub(crate) truncated: bool,
}

const CODE_TREE_LIMIT: usize = 20_000;

pub(crate) struct CodeTree;

impl Command for CodeTree {
    const NAME: &'static str = "files.codeTree";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/code-tree";
    type Cx = Cx;
    type Path = String;
    type Input = CodeTreeQuery;
    type Output = CodeTreeListing;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, q: CodeTreeQuery) -> Result<CodeTreeListing, ApiError> {
        blocking_api(move || {
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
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
                    (CheckoutRoot::Branch, Some(name.to_string()), entries)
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
            Ok(CodeTreeListing {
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

pub(crate) struct Get;

impl Command for Get {
    const NAME: &'static str = "files.get";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/file";
    type Cx = Cx;
    type Path = String;
    type Input = ProjectFileQuery;
    type Output = ProjectFileResponse;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        id: String,
        q: ProjectFileQuery,
    ) -> Result<ProjectFileResponse, ApiError> {
        tokio::task::spawn_blocking(move || {
            use std::io::Read as _;
            let (rel, rel_path) = validated_project_file_path(&q.path)?;

            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let presentation = local::files::presentation_for_path(&rel);
            let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
            if let Some(name) = ref_name {
                let (root, _) = resolve_checkout_root(&store, &project, None)?;
                let sha = local::git::resolve_branch_commit(&root, name)?
                    .ok_or_else(|| not_found("branch"))?;
                if !matches!(
                    presentation,
                    FilePresentation::Text | FilePresentation::Unknown
                ) {
                    return if local::git::file_size_at(&root, &sha, &rel)?.is_some() {
                        Ok(ProjectFileResponse::non_text(rel, CheckoutRoot::Branch, presentation))
                    } else {
                        Ok(ProjectFileResponse::missing(rel, CheckoutRoot::Branch, presentation))
                    };
                }
                return match local::git::file_bytes_at_capped(&root, &sha, &rel, FILE_READ_LIMIT)?
                {
                    Some((bytes, truncated)) => {
                        let (content, binary) = decode_project_file_text(bytes, truncated);
                        let presentation = if binary {
                            FilePresentation::Download
                        } else {
                            FilePresentation::Text
                        };
                        Ok(ProjectFileResponse::text(
                            rel,
                            CheckoutRoot::Branch,
                            content,
                            truncated,
                            binary,
                            presentation,
                            None,
                        ))
                    }
                    None => Ok(ProjectFileResponse::missing(rel, CheckoutRoot::Branch, presentation)),
                };
            }
            let (root, root_kind) =
                resolve_checkout_root(&store, &project, q.session_id.as_deref())?;
            let full = match crate::paths::canonicalize(root.join(&rel_path)) {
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
                FilePresentation::Text | FilePresentation::Unknown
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
                FilePresentation::Download
            } else {
                FilePresentation::Text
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

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WriteFileRequest {
    pub(crate) path: String,
    pub(crate) content: String,
    pub(crate) session_id: Option<String>,
    pub(crate) expected_version: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedFile {
    pub(crate) ok: bool,
    pub(crate) root: CheckoutRoot,
    pub(crate) bytes_written: usize,
    pub(crate) version: String,
}

enum WriteOutcome {
    Saved(SavedFile),
    Conflict {
        current_version: Option<String>,
        exists: bool,
    },
}

pub(crate) struct Write;

impl Command for Write {
    const NAME: &'static str = "files.write";
    const METHOD: Method = Method::Put;
    const PATH: &'static str = "/api/projects/{id}/file";
    type Cx = Cx;
    type Path = String;
    type Input = WriteFileRequest;
    type Output = SavedFile;
    type Error = (StatusCode, ErrorBody);

    async fn handle(
        cx: Cx,
        id: String,
        req: WriteFileRequest,
    ) -> Result<SavedFile, (StatusCode, ErrorBody)> {
        let written = async {
            reject_if_moving(cx.app())?;
            tokio::task::spawn_blocking(move || {
                let (rel, rel_path) = validated_project_file_path(&req.path)?;
                if touches_git_dir(&rel_path) {
                    return Err(bad_request("cannot edit files under .git"));
                }
                if req.content.len() as u64 > FILE_WRITE_LIMIT {
                    return Err(bad_request("file too large to save"));
                }
                if !matches!(
                    local::files::presentation_for_path(&rel),
                    FilePresentation::Text | FilePresentation::Unknown
                ) {
                    return Err(bad_request("not an editable text file"));
                }
                let store = Store::open()?;
                let project = local::resolve::resolve_project(&store, &id)?;
                let (root, root_kind) =
                    resolve_checkout_root(&store, &project, req.session_id.as_deref())?;
                if req.session_id.is_some() && root_kind == CheckoutRoot::Clone {
                    return Err(bad_request(
                        "this session's worktree is no longer available — reload the file",
                    ));
                }
                let full = match crate::paths::canonicalize(root.join(&rel_path)) {
                    Ok(p) => p,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if req.expected_version.is_some() {
                            return Ok(WriteOutcome::Conflict {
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
                        return Ok(WriteOutcome::Conflict {
                            current_version: Some(current),
                            exists: true,
                        });
                    }
                }
                std::fs::write(&full, req.content.as_bytes())
                    .map_err(|e| ApiError::from(anyhow!("save failed: {e}")))?;
                local::overleaf_live::nudge(&full);
                Ok(WriteOutcome::Saved(SavedFile {
                    ok: true,
                    root: root_kind,
                    bytes_written: req.content.len(),
                    version: file_version(req.content.as_bytes()),
                }))
            })
            .await
            .map_err(|e| ApiError::from(anyhow!("file task failed: {e}")))?
        };
        match written.await.map_err(ApiError::into_error_body)? {
            WriteOutcome::Saved(saved) => Ok(saved),
            WriteOutcome::Conflict {
                current_version,
                exists,
            } => Err((
                StatusCode::CONFLICT,
                ErrorBody::FileChanged(FileChanged {
                    error: "file changed on disk".into(),
                    code: "fileChanged",
                    current_version,
                    exists,
                }),
            )),
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct FileActionResult {
    pub(crate) ok: bool,
    pub(crate) path: String,
}

pub(crate) struct Manage;

impl Command for Manage {
    const NAME: &'static str = "files.manage";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/projects/{id}/file";
    type Cx = Cx;
    type Path = String;
    type Input = ManageFileReq;
    type Output = FileActionResult;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ManageFileReq) -> Result<FileActionResult, ApiError> {
        reject_if_moving(cx.app())?;
        blocking_api(move || {
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let (root, root_kind) =
                resolve_checkout_root(&store, &project, req.session_id.as_deref())?;
            if req.session_id.is_some() && root_kind == CheckoutRoot::Clone {
                return Err(bad_request(
                    "this session's worktree is no longer available — reload the files",
                ));
            }
            let path =
                manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), true)?;
            Ok(FileActionResult { ok: true, path })
        })
        .await
    }
}

pub(crate) struct Open;

impl Command for Open {
    const NAME: &'static str = "files.open";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/file/open";
    type Cx = Cx;
    type Path = String;
    type Input = OpenProjectFileReq;
    type Output = Done;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, req: OpenProjectFileReq) -> Result<Done, ApiError> {
        blocking_api(move || {
            let full = confined_checkout_file(&id, &req, "open")?;
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            crate::editors::open_in_default_app(&full)
                .map_err(|e| ApiError::from(anyhow!("could not open file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

pub(crate) struct Reveal;

impl Command for Reveal {
    const NAME: &'static str = "files.reveal";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/file/reveal";
    type Cx = Cx;
    type Path = String;
    type Input = OpenProjectFileReq;
    type Output = Done;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, req: OpenProjectFileReq) -> Result<Done, ApiError> {
        blocking_api(move || {
            let full = if req.path == "." {
                let store = Store::open()?;
                let project = local::resolve::resolve_project(&store, &id)?;
                resolve_checkout_root(&store, &project, req.session_id.as_deref())?.0
            } else {
                confined_checkout_file(&id, &req, "reveal")?
            };
            crate::editors::reveal_in_file_manager(&full)
                .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompileLatexRequest {
    pub(crate) path: String,
    pub(crate) session_id: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LatexCompileResult {
    pub(crate) ok: bool,
    pub(crate) pdf_path: Option<String>,
    pub(crate) engine: String,
    pub(crate) note: Option<String>,
    pub(crate) had_errors: bool,
    pub(crate) log: String,
}

pub(crate) struct CompileLatex;

impl Command for CompileLatex {
    const NAME: &'static str = "files.compileLatex";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/file/latex";
    type Cx = Cx;
    type Path = String;
    type Input = CompileLatexRequest;
    type Output = LatexCompileResult;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        id: String,
        req: CompileLatexRequest,
    ) -> Result<LatexCompileResult, ApiError> {
        blocking_api(move || {
            let (_, root, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
            if let Some(hint) = local::latex::missing_toolchain(&full) {
                return Err(bad_request(hint));
            }
            let result = local::latex::compile(&full)?;
            let pdf_path = match result.pdf.as_deref() {
                Some(pdf) => Some(api_rel_path(pdf.strip_prefix(&root).map_err(|_| {
                    anyhow!("compiled PDF landed outside the checkout")
                })?)),
                None => None,
            };
            Ok(LatexCompileResult {
                ok: pdf_path.is_some(),
                pdf_path,
                engine: result.engine,
                note: result.note,
                had_errors: result.had_errors,
                log: result.log,
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "LatexEngine")]
pub(crate) struct LatexToolchain {
    pub(crate) engine: Option<&'static str>,
    pub(crate) hint: Option<String>,
    pub(crate) install_command: Option<&'static str>,
}

pub(crate) struct LatexEngine;

impl Command for LatexEngine {
    const NAME: &'static str = "latex.engine";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/latex/engine";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = LatexToolchain;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<LatexToolchain, ApiError> {
        blocking_api(move || {
            let engine = local::latex::find_engine();
            Ok(LatexToolchain {
                engine,
                hint: engine.is_none().then(local::latex::install_hint),
                install_command: engine
                    .is_none()
                    .then(local::latex::install_command)
                    .flatten(),
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "OverleafLink")]
pub(crate) struct LinkedOverleaf {
    pub(crate) project_id: String,
    pub(crate) host: String,
    pub(crate) url: String,
}

impl LinkedOverleaf {
    fn of(link: &crate::store::OverleafLink) -> Self {
        let project = link.project();
        Self {
            host: project.live_host(),
            url: project.web_url(),
            project_id: project.id,
        }
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverleafState {
    pub(crate) has_token: bool,
    pub(crate) has_session: bool,
    pub(crate) link: Option<LinkedOverleaf>,
}

impl OverleafState {
    fn of(link: Option<&crate::store::OverleafLink>) -> Self {
        Self {
            has_token: local::overleaf::token().is_some(),
            has_session: local::overleaf_live::session().is_some(),
            link: link.map(LinkedOverleaf::of),
        }
    }
}

pub(crate) struct OverleafLink;

impl Command for OverleafLink {
    const NAME: &'static str = "overleaf.link";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Cx = Cx;
    type Path = String;
    type Input = OverleafFileQ;
    type Output = OverleafState;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, q: OverleafFileQ) -> Result<OverleafState, ApiError> {
        blocking_api(move || {
            let (rel, ..) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())?;
            let store = Store::open()?;
            let link = store.overleaf_link(&id, &rel)?;
            Ok(OverleafState::of(link.as_ref()))
        })
        .await
    }
}

pub(crate) struct LinkOverleaf;

impl Command for LinkOverleaf {
    const NAME: &'static str = "overleaf.connect";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Cx = Cx;
    type Path = String;
    type Input = OverleafFileReq;
    type Output = OverleafState;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, req: OverleafFileReq) -> Result<OverleafState, ApiError> {
        blocking_api(move || {
            let (rel, _, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
            let token = local::overleaf::token()
                .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
            let raw = req.project.unwrap_or_default();
            let project = local::overleaf::parse_project(&raw).map_err(bad_request)?;
            local::overleaf::probe(&project, &token).map_err(|e| bad_request(e.to_string()))?;
            let store = Store::open()?;
            let link = crate::store::OverleafLink {
                overleaf_project_id: project.id,
                host: project.host,
                head: String::new(),
                baseline: Default::default(),
                root: String::new(),
            };
            store.set_overleaf_link(&id, &rel, &link)?;
            local::overleaf_live::stop_dir(paper_dir(&full)?);
            Ok(OverleafState::of(Some(&link)))
        })
        .await
    }
}

pub(crate) struct UnlinkOverleaf;

impl Command for UnlinkOverleaf {
    const NAME: &'static str = "overleaf.unlink";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/projects/{id}/file/overleaf";
    type Cx = Cx;
    type Path = String;
    type Input = OverleafFileQ;
    type Output = OverleafState;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, q: OverleafFileQ) -> Result<OverleafState, ApiError> {
        blocking_api(move || {
            let (rel, _) = validated_project_file_path(&q.path)?;
            if let Ok(target) = overleaf_live_target(&id, &rel, q.session_id.as_deref()) {
                local::overleaf_live::stop_dir(&target.dir);
            }
            let store = Store::open()?;
            store.clear_overleaf_link(&id, &rel)?;
            Ok(OverleafState::of(None))
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct OverleafSyncResult {
    pub(crate) ok: bool,
    pub(crate) pulled: Vec<String>,
    pub(crate) pushed: Vec<String>,
    pub(crate) conflicts: Vec<String>,
    pub(crate) note: Option<String>,
}

pub(crate) struct SyncOverleaf;

impl Command for SyncOverleaf {
    const NAME: &'static str = "overleaf.sync";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/sync";
    type Cx = Cx;
    type Path = String;
    type Input = OverleafFileReq;
    type Output = OverleafSyncResult;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        id: String,
        req: OverleafFileReq,
    ) -> Result<OverleafSyncResult, ApiError> {
        blocking_api(move || {
            let (rel, root, full) =
                resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
            let (token, link) = linked(&id, &rel)?;
            let root = root.to_string_lossy().to_string();
            let baseline = if link.root == root {
                link.baseline.clone()
            } else {
                Default::default()
            };
            let project = link.project();
            let folder = local::overleaf::folder_of(&rel);
            let mut resolutions = std::collections::BTreeMap::new();
            for (path, how) in &req.resolve {
                let how = match how.as_str() {
                    "take-overleaf" => local::overleaf::Resolution::TakeOverleaf,
                    "keep-local" => local::overleaf::Resolution::KeepLocal,
                    other => return Err(bad_request(format!("unknown resolution {other:?}"))),
                };
                if let Some(path) = local::overleaf::from_checkout(folder.as_deref(), path) {
                    resolutions.insert(path, how);
                }
            }
            let paused = local::overleaf_live::pause(paper_dir(&full)?);
            let outcome = local::overleaf::collect(&full).and_then(|payload| {
                local::overleaf::sync(&payload, &project, &token, &baseline, &resolutions)
            });
            if let Ok(outcome) = &outcome {
                paused.synced(&outcome.baseline);
            }
            drop(paused);
            let outcome = outcome.map_err(|e| bad_request(e.to_string()))?;
            let store = Store::open()?;
            store.set_overleaf_link(
                &id,
                &rel,
                &crate::store::OverleafLink {
                    head: outcome.head.clone(),
                    baseline: outcome.baseline.clone(),
                    root,
                    ..link
                },
            )?;
            Ok(OverleafSyncResult {
                ok: true,
                pulled: local::overleaf::to_checkout(folder.as_deref(), &outcome.pulled),
                pushed: local::overleaf::to_checkout(folder.as_deref(), &outcome.pushed),
                conflicts: local::overleaf::to_checkout(folder.as_deref(), &outcome.conflicts),
                note: outcome.note,
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverleafRemote {
    pub(crate) remote_changed: bool,
}

pub(crate) struct OverleafStatus;

impl Command for OverleafStatus {
    const NAME: &'static str = "overleaf.status";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/status";
    type Cx = Cx;
    type Path = String;
    type Input = OverleafFileQ;
    type Output = OverleafRemote;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, q: OverleafFileQ) -> Result<OverleafRemote, ApiError> {
        blocking_api(move || {
            let (rel, ..) = resolve_project_tex(&id, &q.path, q.session_id.as_deref())?;
            let (token, link) = linked(&id, &rel)?;
            let head = local::overleaf::remote_head(&link.project(), &token)
                .map_err(|e| bad_request(e.to_string()))?;
            Ok(OverleafRemote {
                remote_changed: head != link.head,
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "OverleafSettings")]
pub(crate) struct OverleafCredentials {
    pub(crate) has_token: bool,
    pub(crate) has_session: bool,
}

pub(crate) struct OverleafSettings;

impl Command for OverleafSettings {
    const NAME: &'static str = "overleaf.settings";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/overleaf/settings";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = OverleafCredentials;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<OverleafCredentials, ApiError> {
        blocking_api(move || {
            Ok(OverleafCredentials {
                has_token: local::overleaf::token().is_some(),
                has_session: local::overleaf_live::session().is_some(),
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct OverleafTokenRequest {
    pub(crate) token: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverleafToken {
    pub(crate) has_token: bool,
}

pub(crate) struct SetOverleafToken;

impl Command for SetOverleafToken {
    const NAME: &'static str = "overleaf.setToken";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/overleaf/token";
    type Cx = Cx;
    type Path = ();
    type Input = OverleafTokenRequest;
    type Output = OverleafToken;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), req: OverleafTokenRequest) -> Result<OverleafToken, ApiError> {
        blocking_api(move || {
            let token = req.token.trim().to_string();
            if token.is_empty() {
                return Err(bad_request("token is required"));
            }
            // A newline would add a second field to the credential line the helper
            // feeds git.
            if token
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii())
            {
                return Err(bad_request(
                    "That does not look like an Overleaf token — it has spaces, line breaks, or characters a token does not contain. Copy it again from Overleaf's Account Settings.",
                ));
            }
            local::overleaf::set_token(&token)?;
            Ok(OverleafToken { has_token: true })
        })
        .await
    }
}

pub(crate) struct DeleteOverleafToken;

impl Command for DeleteOverleafToken {
    const NAME: &'static str = "overleaf.deleteToken";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/overleaf/token";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = OverleafToken;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<OverleafToken, ApiError> {
        blocking_api(move || {
            local::overleaf::clear_token()?;
            Ok(OverleafToken { has_token: false })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct OverleafSessionRequest {
    pub(crate) session: String,
    #[serde(default)]
    pub(crate) host: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverleafSession {
    pub(crate) has_session: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
}

pub(crate) struct SetOverleafSession;

impl Command for SetOverleafSession {
    const NAME: &'static str = "overleaf.setSession";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/overleaf/session";
    type Cx = Cx;
    type Path = ();
    type Input = OverleafSessionRequest;
    type Output = OverleafSession;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        req: OverleafSessionRequest,
    ) -> Result<OverleafSession, ApiError> {
        blocking_api(move || {
            let host = req.host.as_deref().unwrap_or(local::overleaf::CLOUD_HOST);
            local::overleaf_live::set_session(host, &req.session).map_err(bad_request)?;
            Ok(OverleafSession {
                has_session: true,
                source: None,
            })
        })
        .await
    }
}

pub(crate) struct DeleteOverleafSession;

impl Command for DeleteOverleafSession {
    const NAME: &'static str = "overleaf.deleteSession";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/overleaf/session";
    type Cx = Cx;
    type Path = ();
    type Input = ();
    type Output = OverleafSession;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), (): ()) -> Result<OverleafSession, ApiError> {
        blocking_api(move || {
            local::overleaf_live::clear_session()?;
            Ok(OverleafSession {
                has_session: false,
                source: None,
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ImportOverleafSessionRequest {
    #[serde(default)]
    pub(crate) host: Option<String>,
}

pub(crate) struct ImportOverleafSession;

impl Command for ImportOverleafSession {
    const NAME: &'static str = "overleaf.importSession";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/overleaf/session/import";
    type Cx = Cx;
    type Path = ();
    type Input = ImportOverleafSessionRequest;
    type Output = OverleafSession;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        req: ImportOverleafSessionRequest,
    ) -> Result<OverleafSession, ApiError> {
        blocking_api(move || {
            let host = req
                .host
                .as_deref()
                .unwrap_or(local::overleaf::CLOUD_HOST)
                .to_string();
            if !local::browser_cookies::SUPPORTED {
                return Err(bad_request(
                    "Importing from a browser works on macOS only. Paste the cookie instead.",
                ));
            }
            let imported = local::browser_cookies::import_session(&host)
                .map_err(bad_request)?
                .ok_or_else(|| {
                    bad_request(
                        "No Overleaf session was found in a browser on this machine. Sign in to Overleaf in your browser, or paste the cookie.",
                    )
                })?;
            local::overleaf_live::set_session(&host, &imported.cookie).map_err(bad_request)?;
            Ok(OverleafSession {
                has_session: true,
                source: Some(imported.source),
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct OverleafLive {
    pub(crate) key: String,
    pub(crate) status: Option<local::overleaf_live::Status>,
}

pub(crate) struct StartOverleafLive;

impl Command for StartOverleafLive {
    const NAME: &'static str = "overleaf.startLive";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/live";
    type Cx = Cx;
    type Path = String;
    type Input = OverleafFileReq;
    type Output = OverleafLive;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, req: OverleafFileReq) -> Result<OverleafLive, ApiError> {
        blocking_api(move || {
            let target = overleaf_live_target(&id, &req.path, req.session_id.as_deref())?;
            let (host, cookie) = local::overleaf_live::session()
                .ok_or_else(|| bad_request("Add an Overleaf session cookie in Settings first."))?;
            if host != target.project.live_host() {
                return Err(bad_request(format!(
                    "The saved session cookie is for {host}, but this paper is linked to a project on {}. Add one for that site.",
                    target.project.live_host()
                )));
            }
            let config = local::overleaf_live::Config {
                project: target.project,
                dir: target.dir,
                cookie,
                scope: target.scope,
            };
            let (key, status) = local::overleaf_live::start(config, req.retry);
            Ok(OverleafLive {
                key,
                status: Some(status),
            })
        })
        .await
    }
}

pub(crate) struct StopOverleafLive;

impl Command for StopOverleafLive {
    const NAME: &'static str = "overleaf.stopLive";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/projects/{id}/file/overleaf/live";
    type Cx = Cx;
    type Path = String;
    type Input = OverleafFileQ;
    type Output = OverleafLive;
    type Error = ApiError;

    async fn handle(_: Cx, id: String, q: OverleafFileQ) -> Result<OverleafLive, ApiError> {
        blocking_api(move || {
            let key = overleaf_live_target(&id, &q.path, q.session_id.as_deref())?.key();
            local::overleaf_live::stop(&key);
            Ok(OverleafLive { key, status: None })
        })
        .await
    }
}

pub(crate) struct Absolute;

impl Command for Absolute {
    const NAME: &'static str = "files.absolute";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/files/abs";
    type Cx = Cx;
    type Path = ();
    type Input = AbsoluteFileQuery;
    type Output = ProjectFileResponse;
    type Error = ApiError;

    async fn handle(
        _: Cx,
        (): (),
        q: AbsoluteFileQuery,
    ) -> Result<ProjectFileResponse, ApiError> {
        tokio::task::spawn_blocking(move || {
            use std::io::Read as _;
            let (display, abs) = validated_absolute_file_path(&q.path)?;
            let presentation = local::files::presentation_for_path(&display);
            let full = match crate::paths::canonicalize(&abs) {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(display, CheckoutRoot::Abs, presentation))
                }
                Err(e) => return Err(ApiError::from(anyhow!("read failed: {e}"))),
            };
            if full.is_dir() {
                return Err(bad_request("path is a directory"));
            }
            if !matches!(
                presentation,
                FilePresentation::Text | FilePresentation::Unknown
            ) {
                return Ok(ProjectFileResponse::non_text(display, CheckoutRoot::Abs, presentation));
            }
            let file = match std::fs::File::open(&full) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(display, CheckoutRoot::Abs, presentation))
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
                FilePresentation::Download
            } else {
                FilePresentation::Text
            };
            Ok(ProjectFileResponse::text(
                display,
                CheckoutRoot::Abs,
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

pub(crate) struct ListArtifacts;

impl Command for ListArtifacts {
    const NAME: &'static str = "artifacts.list";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/projects/{id}/files";
    type Cx = Cx;
    type Path = String;
    type Input = ();
    type Output = ArtifactsListing;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, (): ()) -> Result<ArtifactsListing, ApiError> {
        blocking_api(move || {
            let _admission = cx.app().admit_project(&id)?;
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            Ok(local::files::list(&project)?)
        })
        .await
    }
}

pub(crate) struct ManageArtifact;

impl Command for ManageArtifact {
    const NAME: &'static str = "artifacts.manage";
    const METHOD: Method = Method::Patch;
    const PATH: &'static str = "/api/projects/{id}/files";
    type Cx = Cx;
    type Path = String;
    type Input = ManageFileReq;
    type Output = FileActionResult;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ManageFileReq) -> Result<FileActionResult, ApiError> {
        blocking_api(move || {
            let _admission = cx.app().admit_project(&id)?;
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let root = local::files::ensure_dir(&project)?;
            let path =
                manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), false)?;
            Ok(FileActionResult { ok: true, path })
        })
        .await
    }
}

pub(crate) struct DeleteArtifact;

impl Command for DeleteArtifact {
    const NAME: &'static str = "artifacts.delete";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/projects/{id}/files";
    type Cx = Cx;
    type Path = String;
    type Input = ArtifactPathQuery;
    type Output = Done;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, q: ArtifactPathQuery) -> Result<Done, ApiError> {
        blocking_api(move || {
            let _admission = cx.app().admit_project(&id)?;
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            local::files::delete_entry(&project, &q.path)?;
            Ok(Done { ok: true })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub(crate) struct ArtifactRevealRequest {
    pub(crate) path: String,
}

pub(crate) struct RevealArtifact;

impl Command for RevealArtifact {
    const NAME: &'static str = "artifacts.reveal";
    const METHOD: Method = Method::Post;
    const PATH: &'static str = "/api/projects/{id}/files/reveal";
    type Cx = Cx;
    type Path = String;
    type Input = ArtifactRevealRequest;
    type Output = Done;
    type Error = ApiError;

    async fn handle(cx: Cx, id: String, req: ArtifactRevealRequest) -> Result<Done, ApiError> {
        blocking_api(move || {
            let _admission = cx.app().admit_project(&id)?;
            let store = Store::open()?;
            let project = local::resolve::resolve_project(&store, &id)?;
            let full = local::files::file_path(&project, &req.path)
                .map_err(|e| ApiError::from(anyhow!("could not resolve artifact: {e}")))?;
            crate::editors::reveal_in_file_manager(&full)
                .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

pub(crate) struct CloseTerminal;

impl Command for CloseTerminal {
    const NAME: &'static str = "terminals.close";
    const METHOD: Method = Method::Delete;
    const PATH: &'static str = "/api/projects/{id}/terminals/{terminal_id}";
    type Cx = Cx;
    type Path = (String, String);
    type Input = ();
    type Output = Done;
    type Error = ApiError;

    async fn handle(
        cx: Cx,
        (project_id, terminal_id): (String, String),
        (): (),
    ) -> Result<Done, ApiError> {
        if !cx.app().terminals.close(&project_id, &terminal_id).await {
            return Err(not_found("terminal"));
        }
        Ok(Done { ok: true })
    }
}
