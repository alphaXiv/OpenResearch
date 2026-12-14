use std::path::PathBuf;

use crate::error::Result;
use crate::local::model::LocalProject;
use crate::store::Store;

pub use orx_projects::git::*;

pub fn ensure_session_worktree(
    store: &Store,
    project: &LocalProject,
    session_id: &str,
) -> Result<PathBuf> {
    orx_projects::git::ensure_session_worktree(store, project, session_id, |owner| {
        super::demo::session_start_ref(&project.github_owner, &project.github_repo, owner)
    })
}
