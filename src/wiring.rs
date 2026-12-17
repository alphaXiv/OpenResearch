use std::path::PathBuf;

use system::error::Result;

pub(crate) struct Orx;

pub(crate) fn install() {
    agents::hooks::install_hooks(&Orx);
    account::telemetry::install_hooks(&Orx);
}

impl agents::hooks::Hooks for Orx {
    fn skills_fingerprint(&self, harness: &str) -> Option<u64> {
        projects::skills::fingerprint(harness)
    }

    fn readonly_orx(&self, tokens: &[&str], stage: &str) -> bool {
        crate::commands::plan_gate::readonly_orx(tokens, stage)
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
