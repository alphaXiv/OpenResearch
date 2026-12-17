use std::path::Path;

use crate::db::AppDb;
use agents::hooks::Hooks;
use agents::hooks::{HostedEndpoint, HostedModel};
use system::error::Result;

pub(crate) struct Orx;

impl Hooks for Orx {
    fn skills_fingerprint(&self, harness: &str) -> Option<u64> {
        projects::skills::fingerprint(harness)
    }

    fn hosted_endpoints(&self) -> Vec<HostedEndpoint> {
        crate::commands::up::model_feed::hosted_endpoints()
            .into_iter()
            .map(|endpoint| HostedEndpoint {
                id: endpoint.id,
                base_url: endpoint.base_url,
                key: endpoint.key,
                models: endpoint
                    .models
                    .into_iter()
                    .map(|model| HostedModel {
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
            AppDb(&store).update_ui_state(&crate::db::UiStateChanges {
                hidden_agents: Some(serde_json::to_value(hidden)?),
                ..Default::default()
            })?;
        }
        Ok(())
    }
}
