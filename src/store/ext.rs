use std::path::PathBuf;

use super::import;
use crate::error::Result;
use crate::workspace_state::{GlobalWorkspaceState, WorkspaceState};
pub(crate) use orx_account::reports::Reports;
use orx_runs::store::LocalRunFiles;
use orx_store::{Store, StoredChatSession, StoredUiState};

pub(crate) trait StoreExt: Sized {
    fn open() -> Result<Self>;
    fn open_at(dir: PathBuf) -> Result<Self>;
    fn open_read_only(dir: PathBuf) -> Result<Self>;
    fn ui_state(&self) -> Result<StoredUiState<GlobalWorkspaceState>>;
    fn create_chat_session(&self, s: &StoredChatSession) -> Result<()>;
    fn delete_local_project_with(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()>;
    fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>>;
    fn set_project_workspace_state(&self, id: &str, workspace: &WorkspaceState) -> Result<bool>;
    fn count_active_runs(&self) -> Result<usize>;
}

impl StoreExt for Store {
    fn open() -> Result<Self> {
        Store::open_with(import::prepare)
    }

    fn open_at(dir: PathBuf) -> Result<Self> {
        Store::open_at_with(dir, import::prepare)
    }

    fn open_read_only(dir: PathBuf) -> Result<Self> {
        Store::open_read_only_with(dir, import::prepare)
    }

    fn ui_state(&self) -> Result<StoredUiState<GlobalWorkspaceState>> {
        self.ui_state_as()
    }

    fn create_chat_session(&self, s: &StoredChatSession) -> Result<()> {
        self.create_chat_session_with(s, crate::local::acp::registered_definitions)
    }

    fn delete_local_project_with(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()> {
        self.delete_local_project_with_files(id, native_purge, &LocalRunFiles)
    }

    fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>> {
        Ok(self
            .project_workspace_state_json(id)?
            .and_then(WorkspaceState::from_stored))
    }

    fn set_project_workspace_state(&self, id: &str, workspace: &WorkspaceState) -> Result<bool> {
        workspace.validate()?;
        self.set_project_workspace_state_json(id, serde_json::to_value(workspace)?)
    }

    fn count_active_runs(&self) -> Result<usize> {
        self.count_active_runs_with(&LocalRunFiles)
    }
}
