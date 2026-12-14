use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use super::Cx;
use crate::error::{anyhow, Result};
use crate::files::{ArtifactsListing, FilePresentation};
use crate::overleaf::OverleafLinkExt;
use crate::store::{ProjectStoreExt, Store};
use orx_store::api_error::{bad_request, blocking_api, not_found, ApiError};
use orx_system::command::{Command, ErrorBody, FileChanged, IntoErrorBody, Method, StatusCode};

#[derive(Serialize, JsonSchema)]
pub struct Done {
    pub ok: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkingTreeDiff {
    pub branch: Option<String>,
    pub experiment_id: Option<String>,
    pub diff: String,
    pub truncated: bool,
}

pub struct WorkingTree;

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
            let project = crate::resolve::resolve_project(&store, &id)?;
            let repo = std::path::Path::new(&project.repo_path);
            let (branch, payload) = crate::git::working_tree_diff(repo)?;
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
pub struct CodeTreeQuery {
    pub r#ref: Option<String>,
    pub session_id: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "CodeTree")]
pub struct CodeTreeListing {
    pub root: CheckoutRoot,
    pub path: Option<String>,
    pub branch: Option<String>,
    pub entries: Vec<String>,
    pub truncated: bool,
}

pub const CODE_TREE_LIMIT: usize = 20_000;

pub struct CodeTree;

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
            let project = crate::resolve::resolve_project(&store, &id)?;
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
                    let sha = crate::git::resolve_branch_commit(&root, name)?
                        .ok_or_else(|| not_found("branch"))?;
                    let entries = crate::git::list_tree_files(&root, &sha)?;
                    (CheckoutRoot::Branch, Some(name.to_string()), entries)
                }
                None => {
                    let branch = crate::git::current_branch(&root);
                    let entries = crate::git::list_worktree_files(&root)?;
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

pub struct Get;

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
            let project = crate::resolve::resolve_project(&store, &id)?;
            let presentation = crate::files::presentation_for_path(&rel);
            let ref_name = q.r#ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
            if let Some(name) = ref_name {
                let (root, _) = resolve_checkout_root(&store, &project, None)?;
                let sha = crate::git::resolve_branch_commit(&root, name)?
                    .ok_or_else(|| not_found("branch"))?;
                if !matches!(
                    presentation,
                    FilePresentation::Text | FilePresentation::Unknown
                ) {
                    return if crate::git::file_size_at(&root, &sha, &rel)?.is_some() {
                        Ok(ProjectFileResponse::non_text(
                            rel,
                            CheckoutRoot::Branch,
                            presentation,
                        ))
                    } else {
                        Ok(ProjectFileResponse::missing(
                            rel,
                            CheckoutRoot::Branch,
                            presentation,
                        ))
                    };
                }
                return match crate::git::file_bytes_at_capped(&root, &sha, &rel, FILE_READ_LIMIT)? {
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
                    None => Ok(ProjectFileResponse::missing(
                        rel,
                        CheckoutRoot::Branch,
                        presentation,
                    )),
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
pub struct WriteFileRequest {
    pub path: String,
    pub content: String,
    pub session_id: Option<String>,
    pub expected_version: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    pub ok: bool,
    pub root: CheckoutRoot,
    pub bytes_written: usize,
    pub version: String,
}

pub enum WriteOutcome {
    Saved(SavedFile),
    Conflict {
        current_version: Option<String>,
        exists: bool,
    },
}

pub struct Write;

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
            cx.gates.reject_if_moving()?;
            tokio::task::spawn_blocking(move || {
                let (rel, rel_path) = validated_project_file_path(&req.path)?;
                if touches_git_dir(&rel_path) {
                    return Err(bad_request("cannot edit files under .git"));
                }
                if req.content.len() as u64 > FILE_WRITE_LIMIT {
                    return Err(bad_request("file too large to save"));
                }
                if !matches!(
                    crate::files::presentation_for_path(&rel),
                    FilePresentation::Text | FilePresentation::Unknown
                ) {
                    return Err(bad_request("not an editable text file"));
                }
                let store = Store::open()?;
                let project = crate::resolve::resolve_project(&store, &id)?;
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
                crate::overleaf_live::nudge(&full);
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
pub struct FileActionResult {
    pub ok: bool,
    pub path: String,
}

pub struct Manage;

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
        cx.gates.reject_if_moving()?;
        blocking_api(move || {
            let store = Store::open()?;
            let project = crate::resolve::resolve_project(&store, &id)?;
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

pub struct Open;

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
            orx_system::editors::open_in_default_app(&full)
                .map_err(|e| ApiError::from(anyhow!("could not open file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

pub struct Reveal;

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
                let project = crate::resolve::resolve_project(&store, &id)?;
                resolve_checkout_root(&store, &project, req.session_id.as_deref())?.0
            } else {
                confined_checkout_file(&id, &req, "reveal")?
            };
            orx_system::editors::reveal_in_file_manager(&full)
                .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompileLatexRequest {
    pub path: String,
    pub session_id: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LatexCompileResult {
    pub ok: bool,
    pub pdf_path: Option<String>,
    pub engine: String,
    pub note: Option<String>,
    pub had_errors: bool,
    pub log: String,
}

pub struct CompileLatex;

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
            if let Some(hint) = crate::latex::missing_toolchain(&full) {
                return Err(bad_request(hint));
            }
            let result = crate::latex::compile(&full)?;
            let pdf_path = match result.pdf.as_deref() {
                Some(pdf) => {
                    Some(api_rel_path(pdf.strip_prefix(&root).map_err(|_| {
                        anyhow!("compiled PDF landed outside the checkout")
                    })?))
                }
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
pub struct LatexToolchain {
    pub engine: Option<&'static str>,
    pub hint: Option<String>,
    pub install_command: Option<&'static str>,
}

pub struct LatexEngine;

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
            let engine = crate::latex::find_engine();
            Ok(LatexToolchain {
                engine,
                hint: engine.is_none().then(crate::latex::install_hint),
                install_command: engine
                    .is_none()
                    .then(crate::latex::install_command)
                    .flatten(),
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "OverleafLink")]
pub struct LinkedOverleaf {
    pub project_id: String,
    pub host: String,
    pub url: String,
}

impl LinkedOverleaf {
    pub fn of(link: &crate::store::OverleafLink) -> Self {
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
pub struct OverleafState {
    pub has_token: bool,
    pub has_session: bool,
    pub link: Option<LinkedOverleaf>,
}

impl OverleafState {
    pub fn of(link: Option<&crate::store::OverleafLink>) -> Self {
        Self {
            has_token: crate::overleaf::token().is_some(),
            has_session: crate::overleaf_live::session().is_some(),
            link: link.map(LinkedOverleaf::of),
        }
    }
}

pub struct OverleafLink;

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

pub struct LinkOverleaf;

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
            let token = crate::overleaf::token()
                .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
            let raw = req.project.unwrap_or_default();
            let project = crate::overleaf::parse_project(&raw).map_err(bad_request)?;
            crate::overleaf::probe(&project, &token).map_err(|e| bad_request(e.to_string()))?;
            let store = Store::open()?;
            let link = crate::store::OverleafLink {
                overleaf_project_id: project.id,
                host: project.host,
                head: String::new(),
                baseline: Default::default(),
                root: String::new(),
            };
            store.set_overleaf_link(&id, &rel, &link)?;
            crate::overleaf_live::stop_dir(paper_dir(&full)?);
            Ok(OverleafState::of(Some(&link)))
        })
        .await
    }
}

pub struct UnlinkOverleaf;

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
                crate::overleaf_live::stop_dir(&target.dir);
            }
            let store = Store::open()?;
            store.clear_overleaf_link(&id, &rel)?;
            Ok(OverleafState::of(None))
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
pub struct OverleafSyncResult {
    pub ok: bool,
    pub pulled: Vec<String>,
    pub pushed: Vec<String>,
    pub conflicts: Vec<String>,
    pub note: Option<String>,
}

pub struct SyncOverleaf;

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
            let (rel, root, full) = resolve_project_tex(&id, &req.path, req.session_id.as_deref())?;
            let (token, link) = linked(&id, &rel)?;
            let root = root.to_string_lossy().to_string();
            let baseline = if link.root == root {
                link.baseline.clone()
            } else {
                Default::default()
            };
            let project = link.project();
            let folder = crate::overleaf::folder_of(&rel);
            let mut resolutions = std::collections::BTreeMap::new();
            for (path, how) in &req.resolve {
                let how = match how.as_str() {
                    "take-overleaf" => crate::overleaf::Resolution::TakeOverleaf,
                    "keep-local" => crate::overleaf::Resolution::KeepLocal,
                    other => return Err(bad_request(format!("unknown resolution {other:?}"))),
                };
                if let Some(path) = crate::overleaf::from_checkout(folder.as_deref(), path) {
                    resolutions.insert(path, how);
                }
            }
            let paused = crate::overleaf_live::pause(paper_dir(&full)?);
            let outcome = crate::overleaf::collect(&full).and_then(|payload| {
                crate::overleaf::sync(&payload, &project, &token, &baseline, &resolutions)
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
                pulled: crate::overleaf::to_checkout(folder.as_deref(), &outcome.pulled),
                pushed: crate::overleaf::to_checkout(folder.as_deref(), &outcome.pushed),
                conflicts: crate::overleaf::to_checkout(folder.as_deref(), &outcome.conflicts),
                note: outcome.note,
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafRemote {
    pub remote_changed: bool,
}

pub struct OverleafStatus;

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
            let head = crate::overleaf::remote_head(&link.project(), &token)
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
pub struct OverleafCredentials {
    pub has_token: bool,
    pub has_session: bool,
}

pub struct OverleafSettings;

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
                has_token: crate::overleaf::token().is_some(),
                has_session: crate::overleaf_live::session().is_some(),
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct OverleafTokenRequest {
    pub token: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafToken {
    pub has_token: bool,
}

pub struct SetOverleafToken;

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
            crate::overleaf::set_token(&token)?;
            Ok(OverleafToken { has_token: true })
        })
        .await
    }
}

pub struct DeleteOverleafToken;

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
            crate::overleaf::clear_token()?;
            Ok(OverleafToken { has_token: false })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct OverleafSessionRequest {
    pub session: String,
    #[serde(default)]
    pub host: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OverleafSession {
    pub has_session: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

pub struct SetOverleafSession;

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
            let host = req.host.as_deref().unwrap_or(crate::overleaf::CLOUD_HOST);
            crate::overleaf_live::set_session(host, &req.session).map_err(bad_request)?;
            Ok(OverleafSession {
                has_session: true,
                source: None,
            })
        })
        .await
    }
}

pub struct DeleteOverleafSession;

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
            crate::overleaf_live::clear_session()?;
            Ok(OverleafSession {
                has_session: false,
                source: None,
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ImportOverleafSessionRequest {
    #[serde(default)]
    pub host: Option<String>,
}

pub struct ImportOverleafSession;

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
                .unwrap_or(crate::overleaf::CLOUD_HOST)
                .to_string();
            if !crate::browser_cookies::SUPPORTED {
                return Err(bad_request(
                    "Importing from a browser works on macOS only. Paste the cookie instead.",
                ));
            }
            let imported = crate::browser_cookies::import_session(&host)
                .map_err(bad_request)?
                .ok_or_else(|| {
                    bad_request(
                        "No Overleaf session was found in a browser on this machine. Sign in to Overleaf in your browser, or paste the cookie.",
                    )
                })?;
            crate::overleaf_live::set_session(&host, &imported.cookie).map_err(bad_request)?;
            Ok(OverleafSession {
                has_session: true,
                source: Some(imported.source),
            })
        })
        .await
    }
}

#[derive(Serialize, JsonSchema)]
pub struct OverleafLive {
    pub key: String,
    pub status: Option<crate::overleaf_live::Status>,
}

pub struct StartOverleafLive;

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
            let (host, cookie) = crate::overleaf_live::session()
                .ok_or_else(|| bad_request("Add an Overleaf session cookie in Settings first."))?;
            if host != target.project.live_host() {
                return Err(bad_request(format!(
                    "The saved session cookie is for {host}, but this paper is linked to a project on {}. Add one for that site.",
                    target.project.live_host()
                )));
            }
            let config = crate::overleaf_live::Config {
                project: target.project,
                dir: target.dir,
                cookie,
                scope: target.scope,
            };
            let (key, status) = crate::overleaf_live::start(config, req.retry);
            Ok(OverleafLive {
                key,
                status: Some(status),
            })
        })
        .await
    }
}

pub struct StopOverleafLive;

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
            crate::overleaf_live::stop(&key);
            Ok(OverleafLive { key, status: None })
        })
        .await
    }
}

pub struct Absolute;

impl Command for Absolute {
    const NAME: &'static str = "files.absolute";
    const METHOD: Method = Method::Get;
    const PATH: &'static str = "/api/files/abs";
    type Cx = Cx;
    type Path = ();
    type Input = AbsoluteFileQuery;
    type Output = ProjectFileResponse;
    type Error = ApiError;

    async fn handle(_: Cx, (): (), q: AbsoluteFileQuery) -> Result<ProjectFileResponse, ApiError> {
        tokio::task::spawn_blocking(move || {
            use std::io::Read as _;
            let (display, abs) = validated_absolute_file_path(&q.path)?;
            let presentation = crate::files::presentation_for_path(&display);
            let full = match crate::paths::canonicalize(&abs) {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(
                        display,
                        CheckoutRoot::Abs,
                        presentation,
                    ))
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
                return Ok(ProjectFileResponse::non_text(
                    display,
                    CheckoutRoot::Abs,
                    presentation,
                ));
            }
            let file = match std::fs::File::open(&full) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(ProjectFileResponse::missing(
                        display,
                        CheckoutRoot::Abs,
                        presentation,
                    ))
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

pub struct ListArtifacts;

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
            let _admission = cx.gates.admit_project(&id)?;
            let store = Store::open()?;
            let project = crate::resolve::resolve_project(&store, &id)?;
            Ok(crate::files::list(&project)?)
        })
        .await
    }
}

pub struct ManageArtifact;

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
            let _admission = cx.gates.admit_project(&id)?;
            let store = Store::open()?;
            let project = crate::resolve::resolve_project(&store, &id)?;
            let root = crate::files::ensure_dir(&project)?;
            let path =
                manage_local_file(&root, &req.path, req.action, req.new_name.as_deref(), false)?;
            Ok(FileActionResult { ok: true, path })
        })
        .await
    }
}

pub struct DeleteArtifact;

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
            let _admission = cx.gates.admit_project(&id)?;
            let store = Store::open()?;
            let project = crate::resolve::resolve_project(&store, &id)?;
            crate::files::delete_entry(&project, &q.path)?;
            Ok(Done { ok: true })
        })
        .await
    }
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct ArtifactRevealRequest {
    pub path: String,
}

pub struct RevealArtifact;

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
            let _admission = cx.gates.admit_project(&id)?;
            let store = Store::open()?;
            let project = crate::resolve::resolve_project(&store, &id)?;
            let full = crate::files::file_path(&project, &req.path)
                .map_err(|e| ApiError::from(anyhow!("could not resolve artifact: {e}")))?;
            orx_system::editors::reveal_in_file_manager(&full)
                .map_err(|e| ApiError::from(anyhow!("could not reveal file: {e}")))?;
            Ok(Done { ok: true })
        })
        .await
    }
}

pub const FILE_READ_LIMIT: u64 = 512 * 1024;

#[derive(Clone, Copy, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CheckoutRoot {
    Worktree,
    Clone,
    Branch,
    Abs,
}

pub fn resolve_checkout_root(
    store: &Store,
    project: &crate::model::LocalProject,
    session_id: Option<&str>,
) -> std::result::Result<(std::path::PathBuf, CheckoutRoot), ApiError> {
    let session_id = session_id.map(str::trim).filter(|s| !s.is_empty());
    let worktree = match session_id {
        Some(s) => {
            let session = store
                .get_chat_session(s)?
                .filter(|sess| sess.project_id == project.id)
                .ok_or_else(|| not_found("chat session"))?;
            let dir = crate::git::existing_session_worktree_path(store, project, &session.id)?;
            match crate::paths::canonicalize(&dir) {
                Ok(p) => Some(p),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(ApiError::from(anyhow!("session worktree unavailable: {e}"))),
            }
        }
        None => None,
    };
    match worktree {
        Some(r) => Ok((r, CheckoutRoot::Worktree)),
        None => Ok((
            crate::paths::canonicalize(&project.repo_path)
                .map_err(|e| ApiError::from(anyhow!("repo clone unavailable: {e}")))?,
            CheckoutRoot::Clone,
        )),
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
#[schemars(rename = "ProjectFile")]
pub struct ProjectFileResponse {
    pub path: String,
    pub content: String,
    pub truncated: bool,
    pub binary: bool,
    pub not_found: bool,
    pub root: CheckoutRoot,
    pub presentation: crate::files::FilePresentation,
    pub version: Option<String>,
}

impl ProjectFileResponse {
    pub fn missing(
        path: String,
        root: CheckoutRoot,
        presentation: crate::files::FilePresentation,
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

    pub fn non_text(
        path: String,
        root: CheckoutRoot,
        presentation: crate::files::FilePresentation,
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

    pub fn text(
        path: String,
        root: CheckoutRoot,
        content: String,
        truncated: bool,
        binary: bool,
        presentation: crate::files::FilePresentation,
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
    format!("{:x}", sha2::Sha256::digest(bytes))
}

pub fn file_version_on_disk(path: &std::path::Path) -> std::result::Result<String, ApiError> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| ApiError::from(anyhow!("save failed: {error}")))?;
    let mut hasher = sha2::Sha256::new();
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

pub const FILE_WRITE_LIMIT: u64 = 8 * 1024 * 1024;

/// True when a repo-relative path steps into the `.git` metadata dir — writing
/// there (`config`, `hooks/*`) is an arbitrary-command vector. Case-insensitive
/// so `.GIT` can't slip past on macOS/Windows.
pub fn touches_git_dir(rel_path: &std::path::Path) -> bool {
    rel_path.components().any(
        |c| matches!(c, std::path::Component::Normal(name) if name.eq_ignore_ascii_case(".git")),
    )
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(rename = "FileActionKind")]
pub enum FileAction {
    Rename,
    Duplicate,
    Delete,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "FileActionRequest")]
pub struct ManageFileReq {
    pub path: String,
    pub action: FileAction,
    pub new_name: Option<String>,
    pub session_id: Option<String>,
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

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "CheckoutFile")]
pub struct OpenProjectFileReq {
    pub path: String,
    pub session_id: Option<String>,
}

pub fn confined_checkout_file(
    id: &str,
    req: &OpenProjectFileReq,
    verb: &str,
) -> Result<std::path::PathBuf, ApiError> {
    let (_, rel_path) = validated_project_file_path(&req.path)?;
    if touches_git_dir(&rel_path) {
        return Err(bad_request(format!("cannot {verb} files under .git")));
    }
    let store = Store::open()?;
    let project = crate::resolve::resolve_project(&store, id)?;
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

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "OverleafFileQuery")]
pub struct OverleafFileQ {
    pub path: String,
    pub session_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "OverleafFileRequest")]
pub struct OverleafFileReq {
    pub path: String,
    pub session_id: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub resolve: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub retry: bool,
}

pub struct LiveTarget {
    pub project: crate::overleaf::Project,
    pub dir: std::path::PathBuf,
    pub scope: crate::overleaf_live::Scope,
}

impl LiveTarget {
    pub fn key(&self) -> String {
        crate::overleaf_live::key_for(&self.project, &self.dir, &self.scope)
    }
}

pub fn paper_dir(full: &std::path::Path) -> std::result::Result<&std::path::Path, ApiError> {
    full.parent()
        .ok_or_else(|| ApiError::from(anyhow!("{} has no parent directory", full.display())))
}

pub fn overleaf_live_target(
    id: &str,
    path: &str,
    session_id: Option<&str>,
) -> std::result::Result<LiveTarget, ApiError> {
    let (rel, _, full) = resolve_project_tex(id, path, session_id)?;
    let link = Store::open()?
        .overleaf_link(id, &rel)?
        .ok_or_else(|| bad_request("This paper is not linked to an Overleaf project yet."))?;
    let dir = paper_dir(&full)?.to_path_buf();
    Ok(LiveTarget {
        project: link.project(),
        dir,
        scope: crate::overleaf_live::Scope {
            project_id: id.to_string(),
            session_id: session_id.map(str::to_string),
            folder: crate::overleaf::folder_of(&rel),
        },
    })
}

pub fn linked(
    id: &str,
    path: &str,
) -> std::result::Result<(String, crate::store::OverleafLink), ApiError> {
    let token = crate::overleaf::token()
        .ok_or_else(|| bad_request("Add an Overleaf Git authentication token first."))?;
    let link = Store::open()?
        .overleaf_link(id, path)?
        .ok_or_else(|| bad_request("This paper is not linked to an Overleaf project yet."))?;
    Ok((token, link))
}

pub fn resolve_project_tex(
    id: &str,
    path: &str,
    session_id: Option<&str>,
) -> std::result::Result<(String, std::path::PathBuf, std::path::PathBuf), ApiError> {
    let (rel, rel_path) = validated_project_file_path(path)?;
    if touches_git_dir(&rel_path) {
        return Err(bad_request("cannot read files under .git"));
    }
    if !rel.to_ascii_lowercase().ends_with(".tex") {
        return Err(bad_request("not a .tex file"));
    }
    let store = Store::open()?;
    let project = crate::resolve::resolve_project(&store, id)?;
    let (root, root_kind) = resolve_checkout_root(&store, &project, session_id)?;
    if session_id.is_some() && root_kind == CheckoutRoot::Clone {
        return Err(bad_request(
            "this session's worktree is no longer available — reload the file",
        ));
    }
    let full = match crate::paths::canonicalize(root.join(&rel_path)) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(not_found("file")),
        Err(e) => return Err(ApiError::from(anyhow!("could not read the file: {e}"))),
    };
    if !full.starts_with(&root) {
        return Err(bad_request("path escapes repository"));
    }
    if full.is_dir() {
        return Err(bad_request("path is a directory"));
    }
    Ok((rel, root, full))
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

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ArtifactPathQuery {
    pub path: String,
}

pub fn session_checkout_root(
    store: &Store,
    project: &crate::model::LocalProject,
    session_id: &str,
) -> std::result::Result<std::path::PathBuf, ApiError> {
    match crate::git::ensure_session_worktree(store, project, session_id) {
        Ok(dir) => Ok(crate::paths::canonicalize(&dir).unwrap_or(dir)),
        Err(error) => {
            eprintln!("orx up: session worktree unavailable, using the clone: {error}");
            resolve_checkout_root(store, project, Some(session_id)).map(|(root, _)| root)
        }
    }
}
