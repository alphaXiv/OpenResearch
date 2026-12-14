use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use store::{Cost, Store, StoredRun, TokenUsage};
use system::error::Result;
use system::settings::AcpDefinition;

pub(crate) struct Orx;

impl store::Hooks for Orx {
    fn import(&self, dir: &Path) -> Result<()> {
        crate::store_import::prepare(dir)
    }

    fn acp_definitions(&self) -> Vec<AcpDefinition> {
        crate::local::acp::registered_definitions()
    }

    fn run_processes_alive(&self, dir: &Path) -> Result<bool> {
        compute::jobs::localbox::orphaned_job_is_running(dir)
    }

    fn run_held(&self, run_id: &str) -> bool {
        crate::engine::locks::held(run_id)
    }

    fn run_source_digest(&self, backend: &Value) -> Result<Option<String>> {
        Ok(compute::jobs::BackendDescriptor::from_value(backend)?.source_digest)
    }

    fn chat_attachment_path(&self, dir: &Path, name: &str) -> Option<PathBuf> {
        crate::local::chat::attachments::is_attachment_name(name)
            .then(|| crate::local::chat::attachments::attachment_path(dir, name))
    }

    fn sweep_native_sessions(
        &self,
        agents: &Path,
        referenced: HashSet<String>,
        settle: Duration,
        budget: Duration,
    ) -> Result<bool> {
        crate::local::native_store::sweep_isolated_sessions(agents, referenced, settle, budget)
    }

    fn flag_wake(&self, run: &StoredRun, flag: &Value) -> String {
        crate::engine::flags::wake(run, flag, true)
    }

    fn run_display_status(&self, store: &Store, run: &StoredRun) -> Result<(String, bool)> {
        let view = crate::plane::Run::from_store(store, run)?;
        Ok((
            view.display_status().into_owned(),
            view.cancel_unconfirmed.is_some(),
        ))
    }

    fn flag_turn_accepted(&self, store: &Store, turn_id: &str) {
        crate::commands::up::api_v2::flag_turn_changed(store, turn_id);
    }

    fn global_workspace(&self, stored: Value) -> Result<Option<Value>> {
        Ok(
            crate::workspace_state::GlobalWorkspaceState::from_stored(stored)
                .map(serde_json::to_value)
                .transpose()?,
        )
    }

    fn accounting_reports_enabled(&self) -> bool {
        account::telemetry::accounting_reports_enabled()
    }

    fn chat_ref(&self, chat_id: &str) -> Option<String> {
        account::telemetry::chat_ref(chat_id)
    }

    fn telemetry_event(&self, event: &str, properties: Value) -> Option<(String, Value)> {
        account::telemetry::pending_event_payload(event, properties)
    }

    fn price(
        &self,
        harness: &str,
        model: &str,
        provider: Option<&str>,
        usage: &TokenUsage,
        one_request: bool,
    ) -> Option<Cost> {
        crate::local::prices::current()
            .and_then(|list| list.price(harness, model, provider, usage, one_request))
    }
}
