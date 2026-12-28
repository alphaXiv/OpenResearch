use agents::transcript::ContextUsage;
use agents::{Harness, HarnessOptions, ModelView};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use system::schema::nullable;

pub enum Background {}

impl schemars::JsonSchema for Background {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ChatBackground".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "count": { "type": "integer" },
                "since": { "type": "integer" },
                "tasks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "name": { "type": "string" },
                            "chat": { "type": "boolean" },
                        },
                        "required": ["id", "name"],
                    },
                },
            },
            "required": ["count", "since"],
        })
    }
}

pub enum QueuedItem {}

impl schemars::JsonSchema for QueuedItem {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "QueuedMessage".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let orx = nullable::<agents::transcript::OrxSource>(generator);
        let harness = generator.subschema_for::<Harness>();
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "text": { "type": "string" },
                "orx": orx,
                "images": { "type": "array", "items": { "type": "string" } },
                "annotations": { "type": "array", "items": { "type": "string" } },
                "target": {
                    "type": ["object", "null"],
                    "properties": {
                        "harness": harness,
                        "profile": { "type": ["string", "null"] },
                        "model": { "type": ["string", "null"] },
                    },
                    "required": ["harness", "profile", "model"],
                },
                "planMode": { "type": ["boolean", "null"] },
                "canSteer": { "type": "boolean" },
                "canEdit": { "type": "boolean" },
                "dispatchState": { "enum": ["queued", "retrying", "blocked", "steering"] },
                "afterTask": { "type": ["string", "null"] },
                "nextRetryAt": { "type": ["integer", "null"] },
                "error": { "type": ["string", "null"] },
            },
            "required": ["id", "text", "dispatchState"],
        })
    }
}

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
    pub id: String,
    pub project_id: String,
    #[schemars(schema_with = "nullable::<PendingProject>")]
    pub pending_project: Option<PendingProject>,
    pub harness: Harness,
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
    #[serde(default)]
    pub paused: bool,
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
    #[serde(default)]
    #[schemars(schema_with = "nullable::<bool>")]
    pub researching: Option<bool>,
}
