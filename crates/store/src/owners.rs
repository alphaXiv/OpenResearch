use super::{LocalExperiment, Store};
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use store_sql::Fragment;
use system::error::Result;

#[derive(Debug, Clone)]
pub struct StoredChatSession {
    pub profile_id: Option<String>,
    pub id: String,
    pub project_id: String,
    pub harness: agents_contract::Harness,
    pub native_session_id: Option<String>,
    pub native_fork_at: Option<String>,
    pub title: Option<String>,
    pub title_source: Option<String>,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub plan_mode: bool,
    /// Codex must send one `collaborationMode: default` after leaving Plan;
    /// persisted so a restart cannot strand the native thread in Plan.
    pub plan_reset_pending: bool,
    pub reasoning_level: Option<String>,
    pub archived: bool,
    pub context_usage_json: Option<serde_json::Value>,
    pub bootstrap_context: Option<String>,
    pub goal: Option<String>,
    pub active_leaf_id: Option<String>,
    pub side_parent_session_id: Option<String>,
    pub side_parent_leaf_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProjectMove {
    pub name: String,
    pub path: String,
    pub proposal: Option<String>,
    pub requested_at: i64,
    pub scratch: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    pub depth: u32,
    pub parent: Option<String>,
    pub may_delegate: bool,
}

pub type WorkingChat = (
    String,
    Option<String>,
    String,
    Option<String>,
    agents_contract::Harness,
    Option<String>,
);

pub trait ChatTables: Send + Sync {
    fn get_chat_session(&self, store: &Store, id: &str) -> Result<Option<StoredChatSession>>;
    fn list_chat_sessions_by_project(
        &self,
        store: &Store,
        project_id: &str,
    ) -> Result<Vec<StoredChatSession>>;
    fn list_chat_session_project_ids(&self, store: &Store) -> Result<Vec<(String, String)>>;
    fn chat_worktree_owner(&self, store: &Store, id: &str) -> Result<String>;
    fn chat_project_move(&self, store: &Store, session_id: &str)
        -> Result<Option<ChatProjectMove>>;
    fn delegation(&self, store: &Store, id: &str) -> Result<Delegation>;
    fn native_session_ids(
        &self,
        store: &Store,
        harness: &agents_contract::Harness,
    ) -> Result<Vec<String>>;
    fn chat_session_exists(&self, store: &Store, id: &str) -> Result<bool>;
    fn chat_session_harness(
        &self,
        store: &Store,
        id: &str,
    ) -> Result<Option<agents_contract::Harness>>;
    fn chat_session_for_invocation(
        &self,
        store: &Store,
        harness: &agents_contract::Harness,
        session_or_native_id: &str,
    ) -> Result<Option<String>>;
    fn touch_chat_session(&self, store: &Store, id: &str, at: i64) -> Result<()>;
    fn consume_queued_steer(&self, store: &Store, id: &str) -> Result<()>;
    fn steer_receipt_exists(
        &self,
        store: &Store,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<bool>;
    fn swarm_of_member(&self, store: &Store, session_id: &str) -> Result<Option<String>>;
    fn swarm_status(
        &self,
        store: &Store,
        swarm_id: &str,
    ) -> Result<Option<(String, Option<String>)>>;
    fn chat_agents(
        &self,
        store: &Store,
        ids: &[String],
    ) -> Result<HashMap<String, (agents_contract::Harness, Option<String>)>>;
    fn chat_watch_model(&self, store: &Store, id: &str) -> Result<Option<serde_json::Value>>;
    fn working_chats(&self, store: &Store, ids: &[String]) -> Result<Vec<WorkingChat>>;
    fn existing_chats(&self, store: &Store, ids: Vec<String>) -> Result<HashSet<String>>;
    fn chat_exists(&self, session: Fragment<Text>) -> Fragment<Bool>;
    fn open_chat_exists(&self, session: Fragment<Text>) -> Fragment<Bool>;
    fn chat_archived(&self, session: Fragment<Text>) -> Fragment<Nullable<Bool>>;
    fn top_level_chat_count(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>>;
    fn last_chat_update(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>>;
    fn last_message_at(
        &self,
        project: Fragment<Text>,
        conversational: bool,
    ) -> Fragment<Nullable<BigInt>>;
}

pub trait RunTables: Send + Sync {
    fn confirm_flag_wake_delivery(
        &self,
        store: &Store,
        session_id: &str,
        client_turn_id: &str,
        now: i64,
    ) -> Result<()>;
    fn drop_telemetry_reports(&self, store: &Store) -> Result<()>;
    fn experiments(&self, store: &Store, project_id: &str) -> Result<Vec<LocalExperiment>>;
    fn running_experiment_count(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>>;
    fn experiment_count(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>>;
    fn last_experiment_update(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>>;
    fn last_run_update(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>>;
}

pub trait TurnTables: Send + Sync {
    fn suppress_unreported_usage(&self, store: &Store) -> Result<()>;
}

#[derive(Clone, Copy)]
pub struct Owners {
    pub chats: &'static dyn ChatTables,
    pub runs: &'static dyn RunTables,
    pub turns: &'static dyn TurnTables,
}
