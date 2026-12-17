use std::collections::BTreeMap;

use async_trait::async_trait;
use compute::backend::{ByteRange, FileIdent, LogPage};
use serde_json::Value;
use system::error::Result;

use runs::Hooks;

pub(crate) struct Orx;

#[async_trait]
impl Hooks for Orx {
    fn notices_queued(&self, chats: Vec<String>) {
        crate::commands::up::api_v2::notices_queued(chats);
    }

    fn flag_changed(&self, run_id: String) {
        crate::commands::up::api_v2::flag_changed(run_id);
    }

    fn cancel_error(&self, run_id: &str) -> Option<String> {
        crate::commands::up::api_v2::cancel_error(run_id)
    }

    async fn run_log(
        &self,
        id: &str,
        range: ByteRange,
        expected: Option<FileIdent>,
    ) -> Result<LogPage> {
        crate::commands::up::api_v2::run_log(id, range, expected).await
    }

    async fn check_compute(
        &self,
        backend: &str,
        host: Option<String>,
        container: Option<String>,
        no_container: bool,
        address: Option<String>,
        caller_python_overrides: &BTreeMap<String, String>,
    ) -> Result<Value> {
        compute::commands::check(
            &(std::sync::Arc::new(crate::commands::up::command::ComputeApp::default())
                as std::sync::Arc<dyn compute::commands::App>),
            backend,
            host,
            container,
            no_container,
            address,
            caller_python_overrides,
        )
        .await
    }
}
