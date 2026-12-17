use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use store::{Cost, Store, StoredRun, TokenUsage};
use system::error::Result;
use system::settings::AcpDefinition;

pub(crate) struct Orx;

pub(crate) fn install() {
    store::install_hooks(&Orx);
    agents::hooks::install_hooks(&Orx);
    account::telemetry::install_hooks(&Orx);
    compute::install_hooks(&Orx);
}

impl store::Hooks for Orx {
    fn import(&self, dir: &Path) -> Result<()> {
        crate::store_import::prepare(dir)
    }

    fn acp_definitions(&self) -> Vec<AcpDefinition> {
        agents::acp::registered_definitions()
    }

    fn run_processes_alive(&self, dir: &Path) -> Result<bool> {
        compute::jobs::localbox::orphaned_job_is_running(dir)
    }

    fn run_held(&self, run_id: &str) -> bool {
        runs::locks::held(run_id)
    }

    fn run_source_digest(&self, backend: &Value) -> Result<Option<String>> {
        Ok(compute::jobs::BackendDescriptor::from_value(backend)?.source_digest)
    }

    fn chat_attachment_path(&self, dir: &Path, name: &str) -> Option<PathBuf> {
        chats::wire::is_attachment_name(name).then(|| chats::wire::attachment_path(dir, name))
    }

    fn sweep_native_sessions(
        &self,
        agents: &Path,
        referenced: HashSet<String>,
        settle: Duration,
        budget: Duration,
    ) -> Result<bool> {
        agents::sweep_isolated_sessions(agents, referenced, settle, budget)
    }

    fn flag_wake(&self, run: &StoredRun, flag: &Value) -> String {
        runs::flags::wake(run, flag, true)
    }

    fn run_display_status(&self, store: &Store, run: &StoredRun) -> Result<(String, bool)> {
        let view = runs::run::Run::from_store(store, run)?;
        Ok((
            view.display_status().into_owned(),
            view.cancel_unconfirmed.is_some(),
        ))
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
        agents::models::prices::current()
            .and_then(|list| list.price(harness, model, provider, usage, one_request))
    }
}

impl agents::hooks::Hooks for Orx {
    fn skills_fingerprint(&self, harness: &str) -> Option<u64> {
        projects::skills::fingerprint(harness)
    }

    fn hosted_endpoints(&self) -> Vec<agents::hooks::HostedEndpoint> {
        crate::commands::up::model_feed::hosted_endpoints()
            .into_iter()
            .map(|endpoint| agents::hooks::HostedEndpoint {
                id: endpoint.id,
                base_url: endpoint.base_url,
                key: endpoint.key,
                models: endpoint
                    .models
                    .into_iter()
                    .map(|model| agents::hooks::HostedModel {
                        id: model.id,
                        name: model.name,
                        context: model.context,
                        output: model.output,
                    })
                    .collect(),
            })
            .collect()
    }

    fn free_models_offered(&self) -> bool {
        crate::commands::up::model_feed::free_models_offered()
    }

    fn readonly_orx(&self, tokens: &[&str], stage: &str) -> bool {
        crate::commands::plan_gate::readonly_orx(tokens, stage)
    }

    fn is_tracked(&self, repo: &Path, path: &str) -> bool {
        projects::git::Repo::open(repo).is_tracked(path)
    }

    fn agent_forgotten(&self, key: &str) -> Result<()> {
        let store = store::Store::open()?;
        let mut hidden = store.ui_state()?.hidden_agents;
        let before = hidden.len();
        hidden.retain(|hidden| hidden != key);
        if hidden.len() != before {
            store.update_ui_state(&store::UiStateChanges {
                hidden_agents: Some(serde_json::to_value(hidden)?),
                ..Default::default()
            })?;
        }
        Ok(())
    }
}

impl account::telemetry::Hooks for Orx {
    fn harness_wire_id(&self, id: &str) -> Option<&'static str> {
        crate::telemetry::harness::wire_id(id)
    }

    fn app_bundle_install(&self) -> bool {
        matches!(
            crate::updates::current_channel(),
            Ok(crate::updates::InstallChannel::AppBundle(_))
        )
    }

    fn portable_install_dir(&self) -> Option<PathBuf> {
        match crate::updates::current_channel().ok()? {
            crate::updates::InstallChannel::Portable(dir) => Some(dir.clone()),
            _ => None,
        }
    }
}

impl compute::Hooks for Orx {
    fn saved_run_env(&self, run: &StoredRun) -> Result<HashMap<String, String>> {
        crate::config::saved_run_env(run)
    }

    fn run_context_env(
        &self,
        run: &StoredRun,
        saved: &HashMap<String, String>,
    ) -> Vec<(String, String)> {
        crate::config::run_context_env(run, saved)
    }

    fn local_run_env(&self, env: &HashMap<String, String>) -> Option<(String, String)> {
        crate::local::trackio::local_run_env(env)
    }

    fn label(&self, key: &str) -> String {
        runs::LABELS[key].clone()
    }
}
