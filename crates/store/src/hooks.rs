use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;
use system::error::{anyhow, Result};
use system::settings::AcpDefinition;

use super::{Cost, Store, StoredRun, TokenUsage};

pub trait Hooks: Send + Sync {
    fn import(&self, dir: &Path) -> Result<()>;
    fn acp_definitions(&self) -> Vec<AcpDefinition>;
    fn run_processes_alive(&self, dir: &Path) -> Result<bool>;
    fn run_held(&self, run_id: &str) -> bool;
    fn run_source_digest(&self, backend: &Value) -> Result<Option<String>>;
    fn chat_attachment_path(&self, dir: &Path, name: &str) -> Option<PathBuf>;
    fn sweep_native_sessions(
        &self,
        agents: &Path,
        referenced: HashSet<String>,
        settle: Duration,
        budget: Duration,
    ) -> Result<bool>;
    fn flag_wake(&self, run: &StoredRun, flag: &Value) -> String;
    fn run_display_status(&self, store: &Store, run: &StoredRun) -> Result<(String, bool)>;
    fn flag_turn_accepted(&self, store: &Store, turn_id: &str);
    fn global_workspace(&self, stored: Value) -> Result<Option<Value>>;
    fn accounting_reports_enabled(&self) -> bool;
    fn chat_ref(&self, chat_id: &str) -> Option<String>;
    fn telemetry_event(&self, event: &str, properties: Value) -> Option<(String, Value)>;
    fn price(
        &self,
        harness: &str,
        model: &str,
        provider: Option<&str>,
        usage: &TokenUsage,
        one_request: bool,
    ) -> Option<Cost>;
}

static HOOKS: OnceLock<&'static dyn Hooks> = OnceLock::new();

pub fn install_hooks(hooks: &'static dyn Hooks) {
    HOOKS.get_or_init(|| hooks);
}

pub(super) fn hooks() -> Result<&'static dyn Hooks> {
    HOOKS
        .get()
        .copied()
        .ok_or_else(|| anyhow!("internal: orx opened the store before installing its hooks"))
}
