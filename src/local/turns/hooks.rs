use std::sync::OnceLock;

use system::error::{anyhow, Result};

pub trait Hooks: Send + Sync {
    fn ensure_offered(&self, model: &str) -> Result<()>;
}

static HOOKS: OnceLock<&'static dyn Hooks> = OnceLock::new();

pub fn install_hooks(hooks: &'static dyn Hooks) {
    HOOKS.get_or_init(|| hooks);
}

pub(crate) fn hooks() -> Result<&'static dyn Hooks> {
    HOOKS
        .get()
        .copied()
        .ok_or_else(|| anyhow!("internal: orx started a turn before installing the turn hooks"))
}
