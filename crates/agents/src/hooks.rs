use std::path::Path;
use std::sync::OnceLock;

use system::error::Result;

pub trait Hooks: Send + Sync {
    fn skills_fingerprint(&self, harness: &str) -> Option<u64>;
    fn hosted_endpoints(&self) -> Vec<HostedEndpoint>;
    fn free_models_offered(&self) -> bool;
    fn readonly_orx(&self, tokens: &[&str], stage: &str) -> bool;
    fn is_tracked(&self, repo: &Path, path: &str) -> bool;
    fn agent_forgotten(&self, key: &str) -> Result<()>;
}

static HOOKS: OnceLock<&'static dyn Hooks> = OnceLock::new();

pub(crate) fn install_hooks(hooks: &'static dyn Hooks) {
    HOOKS.get_or_init(|| hooks);
}

pub fn hooks() -> &'static dyn Hooks {
    *HOOKS
        .get()
        .expect("orx installs the agent hooks before it starts")
}

pub fn readonly_orx(tokens: &[&str], stage: &str) -> bool {
    hooks().readonly_orx(tokens, stage)
}

pub fn skills_changed(started: Option<u64>, current: Option<u64>) -> bool {
    current.is_some() && current != started
}

pub struct HostedEndpoint {
    pub id: String,
    pub base_url: reqwest::Url,
    pub key: String,
    pub models: Vec<HostedModel>,
}

pub struct HostedModel {
    pub id: String,
    pub name: String,
    pub context: u64,
    pub output: u64,
}
