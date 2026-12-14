use async_trait::async_trait;
use store::{StopContext, StoredRun};
use system::error::Result;

use crate::local::chat::hooks::Hooks;

pub(crate) struct Orx;

#[async_trait]
impl Hooks for Orx {
    fn flag_changed(&self, run_id: String) {
        crate::commands::up::api_v2::flag_changed(run_id);
    }

    async fn cancel_run(
        &self,
        run: &StoredRun,
        reason: &str,
        stop: Option<&StopContext>,
    ) -> Result<()> {
        crate::commands::up::api_v2::cancel_run(run, reason, stop).await
    }

    fn demo_turn_context(&self, project_id: &str) -> Option<&'static str> {
        crate::local::demo::turn_context(project_id)
    }
}
