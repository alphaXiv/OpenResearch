use async_trait::async_trait;
use runs::db::StopContext;
use store::StoredRun;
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
