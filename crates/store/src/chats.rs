use serde::{Deserialize, Serialize};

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
