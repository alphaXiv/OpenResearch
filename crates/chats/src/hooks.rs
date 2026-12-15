use std::sync::OnceLock;

use async_trait::async_trait;
use store::{StopContext, StoredRun};
use system::error::Result;

#[async_trait]
pub trait Hooks: Send + Sync {
    fn flag_changed(&self, run_id: String);
    async fn cancel_run(
        &self,
        run: &StoredRun,
        reason: &str,
        stop: Option<&StopContext>,
    ) -> Result<()>;
    fn demo_turn_context(&self, project_id: &str) -> Option<&'static str>;
}

static HOOKS: OnceLock<&'static dyn Hooks> = OnceLock::new();

pub fn install_hooks(hooks: &'static dyn Hooks) {
    HOOKS.get_or_init(|| hooks);
}

pub(crate) fn hooks() -> &'static dyn Hooks {
    *HOOKS
        .get()
        .expect("orx installs the chat hooks before it starts")
}
