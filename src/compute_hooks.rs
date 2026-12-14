use std::collections::HashMap;

use store::StoredRun;
use system::error::Result;

pub(crate) struct Orx;

impl crate::compute::Hooks for Orx {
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
        crate::plane::LABELS[key].clone()
    }
}
