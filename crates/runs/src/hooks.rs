use std::collections::BTreeMap;
use std::sync::OnceLock;

use async_trait::async_trait;
use compute::backend::{ByteRange, FileIdent, LogPage};
use serde_json::Value;
use system::error::Result;

#[async_trait]
pub trait Hooks: Send + Sync {
    fn notices_queued(&self, chats: Vec<String>);
    fn flag_changed(&self, run_id: String);
    fn cancel_error(&self, run_id: &str) -> Option<String>;
    async fn run_log(
        &self,
        id: &str,
        range: ByteRange,
        expected: Option<FileIdent>,
    ) -> Result<LogPage>;
    async fn check_compute(
        &self,
        backend: &str,
        host: Option<String>,
        container: Option<String>,
        no_container: bool,
        address: Option<String>,
        caller_python_overrides: &BTreeMap<String, String>,
    ) -> Result<Value>;
}

static HOOKS: OnceLock<&'static dyn Hooks> = OnceLock::new();

pub fn install_hooks(hooks: &'static dyn Hooks) {
    HOOKS.get_or_init(|| hooks);
}

pub(crate) fn hooks() -> &'static dyn Hooks {
    *HOOKS
        .get()
        .expect("orx installs the run hooks before it starts")
}
