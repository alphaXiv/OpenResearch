use std::path::Path;
use std::sync::OnceLock;

use system::error::Result;

pub trait Hooks: Send + Sync {
    fn skills_fingerprint(&self, harness: &str) -> Option<u64>;
    fn hosted_endpoints(&self) -> Vec<crate::local::local_models::HostedEndpoint>;
    fn free_models_offered(&self) -> bool;
    fn readonly_orx(&self, tokens: &[&str], stage: &str) -> bool;
    fn is_tracked(&self, repo: &Path, path: &str) -> bool;
    fn agent_forgotten(&self, key: &str) -> Result<()>;
}

static HOOKS: OnceLock<&'static dyn Hooks> = OnceLock::new();

pub fn install_hooks(hooks: &'static dyn Hooks) {
    HOOKS.get_or_init(|| hooks);
}

pub(crate) fn hooks() -> &'static dyn Hooks {
    *HOOKS
        .get()
        .expect("orx installs the agent hooks before it starts")
}

pub(crate) fn readonly_orx(tokens: &[&str], stage: &str) -> bool {
    hooks().readonly_orx(tokens, stage)
}

pub(crate) fn skills_changed(started: Option<u64>, current: Option<u64>) -> bool {
    current.is_some() && current != started
}
