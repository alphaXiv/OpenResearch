use api::{not_found, ApiError};
use serde::{Deserialize, Serialize};
use store::Store;
use system::error::anyhow;

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectView {
    #[serde(flatten)]
    pub project: store::LocalProject,
    artifacts_dir: String,
    files_dir: String,
    path: String,
    github_enabled: bool,
    scratch: bool,
    unnamed: bool,
    github_url: Option<String>,
}

impl ProjectView {
    pub fn of(project: store::LocalProject) -> Self {
        let dir = crate::files::files_dir_display(&project);
        Self {
            artifacts_dir: dir.clone(),
            files_dir: dir,
            path: project.repo_path.clone(),
            github_enabled: project.github_enabled(),
            scratch: project.is_scratch(),
            unnamed: project.is_unnamed_scratch(),
            github_url: project.github_url(),
            project,
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffView {
    diff: String,
    truncated: bool,
    bytes_read: usize,
    byte_limit: usize,
}

pub fn diff_view(d: crate::git::DiffPayload) -> DiffView {
    DiffView {
        diff: d.diff,
        truncated: d.truncated,
        bytes_read: d.bytes_read,
        byte_limit: crate::git::MAX_DIFF_BYTES,
    }
}

pub fn resolve_checkout_root(
    store: &Store,
    project: &store::LocalProject,
    session_id: Option<&str>,
) -> std::result::Result<(std::path::PathBuf, &'static str), ApiError> {
    let session_id = session_id.map(str::trim).filter(|s| !s.is_empty());
    let worktree = match session_id {
        Some(s) => {
            let session = store
                .get_chat_session(s)?
                .filter(|sess| sess.project_id == project.id)
                .ok_or_else(|| not_found("chat session"))?;
            let dir = crate::git::existing_session_worktree_path(store, project, &session.id)?;
            match system::paths::canonicalize(&dir) {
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
            system::paths::canonicalize(&project.repo_path)
                .map_err(|e| ApiError::from(anyhow!("repo clone unavailable: {e}")))?,
            "clone",
        )),
    }
}

pub fn session_checkout_root(
    store: &Store,
    project: &store::LocalProject,
    session_id: &str,
) -> std::result::Result<std::path::PathBuf, ApiError> {
    match crate::git::ensure_session_worktree(store, project, session_id) {
        Ok(dir) => Ok(system::paths::canonicalize(&dir).unwrap_or(dir)),
        Err(error) => {
            eprintln!("orx up: session worktree unavailable, using the clone: {error}");
            resolve_checkout_root(store, project, Some(session_id)).map(|(root, _)| root)
        }
    }
}
