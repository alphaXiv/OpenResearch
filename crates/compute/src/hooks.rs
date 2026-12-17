use std::collections::HashMap;
use std::sync::OnceLock;

use crate::backend::StoredRun;
use system::error::{anyhow, Result};

pub trait Hooks: Send + Sync {
    fn saved_run_env(&self, run: &StoredRun) -> Result<HashMap<String, String>>;
    fn run_context_env(
        &self,
        run: &StoredRun,
        saved: &HashMap<String, String>,
    ) -> Vec<(String, String)>;
    fn local_run_env(&self, env: &HashMap<String, String>) -> Option<(String, String)>;
    fn label(&self, key: &str) -> String;
}

static HOOKS: OnceLock<&'static dyn Hooks> = OnceLock::new();

pub fn install_hooks(hooks: &'static dyn Hooks) {
    HOOKS.get_or_init(|| hooks);
}

pub(crate) fn hooks() -> Result<&'static dyn Hooks> {
    HOOKS
        .get()
        .copied()
        .ok_or_else(|| anyhow!("internal: orx used a compute backend before installing its hooks"))
}
