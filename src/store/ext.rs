use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::import;
use crate::error::Result;
use crate::workspace_state::{GlobalWorkspaceState, WorkspaceState};
pub(crate) use orx_account::reports::Reports;
use orx_store::{
    AcpSessionState, Cost, EngineRunState, OrphanPass, OverleafLink, RunFiles, Store,
    StoredChatSession, StoredChatTurn, StoredUiState, TokenUsage, ORPHAN_PASS_BUDGET,
};

const NATIVE_SESSION_SETTLE: Duration = Duration::from_secs(24 * 60 * 60);

struct LocalRunFiles;

impl RunFiles for LocalRunFiles {
    fn job_is_running(&self, dir: &Path) -> Result<bool> {
        crate::jobs::localbox::orphaned_job_is_running(dir)
    }

    fn source_digest(&self, backend_json: &Value) -> Result<Option<String>> {
        crate::jobs::BackendDescriptor::from_value(backend_json)
            .map(|descriptor| descriptor.source_digest)
    }
}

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
    fn delete_local_experiment(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()>;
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
    fn update_chat_turn_progress(
        &self,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<()>;
    fn reconcile_unfinished_chat_turns(&self) -> Result<Vec<StoredChatTurn>>;
    fn reconcile_expired_unfinished_chat_turns(
        &self,
        held: &[String],
    ) -> Result<Vec<StoredChatTurn>>;
    fn replace_native_usage_aggregate(
        &self,
        execution_id: &str,
        prefix: &str,
        harness: &str,
        native_scope: &str,
        samples: &[(String, Option<String>, TokenUsage, Option<Cost>)],
    ) -> Result<()>;
    fn begin_usage_execution(&self, execution_id: &str, turn_id: &str, harness: &str)
        -> Result<()>;
    fn finalize_usage_turns(&self, turn_prefix: &str, outcome: &str) -> Result<()>;
    fn finalize_turn_usage(&self, turn_id: &str, outcome: &str) -> Result<()>;
    fn record_acp_prompt_usage(
        &self,
        execution_id: &str,
        harness: &str,
        samples: &[(Option<String>, TokenUsage, bool)],
    ) -> Result<()>;
    fn record_acp_cost(
        &self,
        execution_id: &str,
        harness: &str,
        native_session: &str,
        total: &Cost,
        restored: bool,
    ) -> Result<()>;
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

    fn delete_local_experiment(
        &self,
        id: &str,
        before_rows: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.delete_local_experiment_with(id, before_rows, &LocalRunFiles)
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
        self.engine_run_state_with(run_id, |launch| {
            serde_json::from_value::<orx_compute::api::LaunchSpec>(launch.clone())?;
            Ok(())
        })
    }

    fn admit_flag_wakes(&self, chat: &str, turn: &str, now: i64) -> Result<Vec<String>> {
        self.admit_flag_wakes_with(chat, turn, now, |run, body| {
            crate::engine::flags::wake(run, body, true)
        })
    }

    fn update_chat_turn_progress(
        &self,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<()> {
        if self.update_chat_turn_progress_raw(
            id,
            state,
            delivery_state,
            attempt_count,
            next_retry_at,
        )? {
            crate::commands::up::api_v2::flag_turn_changed(self, id);
        }
        Ok(())
    }

    fn reconcile_unfinished_chat_turns(&self) -> Result<Vec<StoredChatTurn>> {
        self.reconcile_unfinished_chat_turns_with(&Reports)
    }

    fn reconcile_expired_unfinished_chat_turns(
        &self,
        held: &[String],
    ) -> Result<Vec<StoredChatTurn>> {
        self.reconcile_expired_unfinished_chat_turns_with(held, &Reports)
    }

    fn replace_native_usage_aggregate(
        &self,
        execution_id: &str,
        prefix: &str,
        harness: &str,
        native_scope: &str,
        samples: &[(String, Option<String>, TokenUsage, Option<Cost>)],
    ) -> Result<()> {
        self.replace_native_usage_aggregate_with(
            execution_id,
            prefix,
            harness,
            native_scope,
            samples,
            &Reports,
        )
    }

    fn begin_usage_execution(
        &self,
        execution_id: &str,
        turn_id: &str,
        harness: &str,
    ) -> Result<()> {
        self.begin_usage_execution_with(execution_id, turn_id, harness, &Reports)
    }

    fn finalize_usage_turns(&self, turn_prefix: &str, outcome: &str) -> Result<()> {
        self.finalize_usage_turns_with(turn_prefix, outcome, &Reports)
    }

    fn finalize_turn_usage(&self, turn_id: &str, outcome: &str) -> Result<()> {
        self.finalize_turn_usage_with(turn_id, outcome, &Reports)
    }

    fn record_acp_prompt_usage(
        &self,
        execution_id: &str,
        harness: &str,
        samples: &[(Option<String>, TokenUsage, bool)],
    ) -> Result<()> {
        self.record_acp_prompt_usage_with(execution_id, harness, samples, &Reports)
    }

    fn record_acp_cost(
        &self,
        execution_id: &str,
        harness: &str,
        native_session: &str,
        total: &Cost,
        restored: bool,
    ) -> Result<()> {
        self.record_acp_cost_with(
            execution_id,
            harness,
            native_session,
            total,
            restored,
            &Reports,
        )
    }
}
