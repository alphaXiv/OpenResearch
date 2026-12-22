use serde::{Deserialize, Serialize};
use serde_json::Value;

use agents::api::ContextUsage;
use agents::{HarnessId, HarnessOptions, ModelView};
use system::schema::nullable;

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingProject {
    pub name: String,
    pub path: String,
    #[schemars(schema_with = "nullable::<String>")]
    pub proposal: Option<String>,
    pub requested_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DelegateLink {
    pub parent_id: String,
    pub depth: u32,
    pub notifies: bool,
    #[schemars(schema_with = "nullable::<String>")]
    pub state: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub answer: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub error: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub asking: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "ChatSession")]
pub struct ChatSessionView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub research_branch: Option<Box<store::ResearchBranch>>,
    pub id: String,
    pub project_id: String,
    #[schemars(schema_with = "nullable::<PendingProject>")]
    pub pending_project: Option<PendingProject>,
    pub harness: HarnessId,
    #[schemars(schema_with = "nullable::<String>")]
    pub profile: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub harness_name: Option<String>,
    #[schemars(schema_with = "nullable::<HarnessOptions>")]
    pub harness_options: Option<HarnessOptions>,
    pub native_configuration: Option<Value>,
    #[schemars(schema_with = "nullable::<Vec<ModelView>>")]
    pub native_models: Option<Value>,
    #[schemars(schema_with = "nullable::<String>")]
    pub title: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub title_source: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub suggested_project_name: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub model: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub service_tier: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub permission_mode: Option<String>,
    pub plan_mode: bool,
    #[schemars(schema_with = "nullable::<String>")]
    pub reasoning_level: Option<String>,
    pub archived: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub busy: bool,
    #[schemars(with = "Option<ContextUsage>")]
    pub context_usage: Option<Value>,
    #[schemars(schema_with = "nullable::<String>")]
    pub active_leaf_id: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub side_parent_session_id: Option<String>,
    #[schemars(schema_with = "nullable::<DelegateLink>")]
    pub delegate: Option<DelegateLink>,
    #[schemars(schema_with = "nullable::<String>")]
    pub swarm_id: Option<String>,
    #[schemars(schema_with = "nullable::<String>")]
    pub goal: Option<String>,
    #[schemars(schema_with = "nullable::<bool>")]
    pub limit_timer_stopped: Option<bool>,
}
