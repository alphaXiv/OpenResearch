use std::path::PathBuf;
use std::time::Duration;

use super::import;
use crate::error::Result;
use crate::workspace_state::{GlobalWorkspaceState, WorkspaceState};
pub(crate) use orx_account::reports::Reports;
use orx_runs::store::LocalRunFiles;
use orx_store::{
    AcpSessionState, EngineRunState, OrphanPass, OverleafLink, Store, StoredChatSession,
    StoredUiState, ORPHAN_PASS_BUDGET,
};

const NATIVE_SESSION_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) trait OverleafLinkExt {
    fn project(&self) -> crate::local::overleaf::Project;
}

impl OverleafLinkExt for OverleafLink {
    fn project(&self) -> crate::local::overleaf::Project {
        crate::local::overleaf::Project {
            id: self.overleaf_project_id.clone(),
            host: self.host.clone(),
        }
    }
}

pub(crate) trait StoreExt: Sized {
    fn open() -> Result<Self>;
    fn open_at(dir: PathBuf) -> Result<Self>;
    fn open_read_only(dir: PathBuf) -> Result<Self>;
    fn ui_state(&self) -> Result<StoredUiState<GlobalWorkspaceState>>;
    fn create_chat_session(&self, s: &StoredChatSession) -> Result<()>;
    fn ensure_acp_session_state(&self, session_id: &str) -> Result<Option<AcpSessionState>>;
    fn cleanup_orphaned_native_sessions(&self) -> Result<bool>;
    fn cleanup_orphaned_run_artifacts(&self) -> Result<OrphanPass>;
    fn delete_local_project_with(
        &self,
        id: &str,
        native_purge: Option<impl FnOnce() -> Result<()>>,
    ) -> Result<()>;
    fn project_workspace_state(&self, id: &str) -> Result<Option<WorkspaceState>>;
    fn set_project_workspace_state(&self, id: &str, workspace: &WorkspaceState) -> Result<bool>;
    fn count_active_runs(&self) -> Result<usize>;
    fn engine_run_state(&self, run_id: &str) -> Result<Option<EngineRunState>>;
    fn admit_flag_wakes(&self, chat: &str, turn: &str, now: i64) -> Result<Vec<String>>;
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

    fn ensure_acp_session_state(&self, session_id: &str) -> Result<Option<AcpSessionState>> {
        self.ensure_acp_session_state_with(session_id, crate::local::acp::registered_definitions)
    }

    fn cleanup_orphaned_native_sessions(&self) -> Result<bool> {
        let Some(_move_hold) = self.hold_off_data_dir_move()? else {
            return Ok(false);
        };
        crate::local::native_store::sweep_isolated_sessions(
            &self.data_dir().join("agents"),
            self.native_ids_outside(&[])?,
            NATIVE_SESSION_SETTLE,
            ORPHAN_PASS_BUDGET,
        )
    }

    fn cleanup_orphaned_run_artifacts(&self) -> Result<OrphanPass> {
        self.cleanup_orphaned_run_artifacts_with(&LocalRunFiles)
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

    fn engine_run_state(&self, run_id: &str) -> Result<Option<EngineRunState>> {
        orx_runs::store::RunStoreExt::engine_run_state(self, run_id)
    }

    fn admit_flag_wakes(&self, chat: &str, turn: &str, now: i64) -> Result<Vec<String>> {
        self.admit_flag_wakes_with(chat, turn, now, |run, body| {
            crate::engine::flags::wake(run, body, true)
        })
    }
}
