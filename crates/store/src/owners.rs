use super::{ChatProjectMove, Delegation, LocalExperiment, Store, StoredChatSession};
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;
use store_sql::Fragment;
use system::error::{anyhow, Result};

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
    fn count_active_runs(
        &self,
        store: &Store,
        processes_alive: &dyn Fn(&Path) -> Result<bool>,
    ) -> Result<usize>;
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

pub struct Owners {
    pub chats: &'static dyn ChatTables,
    pub runs: &'static dyn RunTables,
    pub turns: &'static dyn TurnTables,
}

static OWNERS: OnceLock<Owners> = OnceLock::new();

pub fn register(owners: Owners) {
    OWNERS.get_or_init(|| owners);
}

pub fn owners() -> Result<&'static Owners> {
    OWNERS.get().ok_or_else(|| {
        anyhow!("internal: this orx build opened its store before registering the crates that own its tables")
    })
}

impl Store {
    pub fn get_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        owners()?.chats.get_chat_session(self, id)
    }

    pub fn list_chat_sessions_by_project(
        &self,
        project_id: &str,
    ) -> Result<Vec<StoredChatSession>> {
        owners()?
            .chats
            .list_chat_sessions_by_project(self, project_id)
    }

    pub fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>> {
        owners()?.chats.list_chat_session_project_ids(self)
    }

    pub fn chat_worktree_owner(&self, id: &str) -> Result<String> {
        owners()?.chats.chat_worktree_owner(self, id)
    }

    pub fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>> {
        owners()?.chats.chat_project_move(self, session_id)
    }

    pub fn delegation(&self, id: &str) -> Result<Delegation> {
        owners()?.chats.delegation(self, id)
    }

    pub fn native_session_ids(&self, harness: &agents_contract::Harness) -> Result<Vec<String>> {
        owners()?.chats.native_session_ids(self, harness)
    }

    pub fn count_active_runs(
        &self,
        processes_alive: impl Fn(&Path) -> Result<bool>,
    ) -> Result<usize> {
        owners()?.runs.count_active_runs(self, &processes_alive)
    }
}
