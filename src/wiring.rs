use std::collections::HashMap;
use std::path::{Path, PathBuf};

use store::StoredRun;
use system::error::Result;

pub(crate) struct Orx;

pub(crate) fn install() {
    agents::hooks::install_hooks(&Orx);
    account::telemetry::install_hooks(&Orx);
    compute::install_hooks(&Orx);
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
            crate::db::AppDb(&store).update_ui_state(&crate::db::UiStateChanges {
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
