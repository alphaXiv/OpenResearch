use super::TurnsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::Sqlite;
use diesel::OptionalExtension;
use serde::{Deserialize, Serialize};
use store::rows::Lossy;
use store::schema::{swarm_members, swarms};
use system::error::Result;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwarmAgentConfig {
    #[schemars(with = "system::settings::HarnessId")]
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_level: Option<String>,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwarmConfig {
    #[serde(default)]
    pub agents: Vec<SwarmAgentConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent_runs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_spend_limit_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit_ms: Option<i64>,
    #[serde(default = "default_true")]
    pub auto_post_runs: bool,
    #[serde(default = "default_true")]
    pub assign_reviewers: bool,
    #[serde(default)]
    pub allow_model_swap: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kickoff_notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkin_interval_ms: Option<i64>,
}

fn default_true() -> bool {
    true
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            agents: Vec::new(),
            compute_backend: None,
            max_concurrent_runs: None,
            spend_limit_usd: None,
            compute_spend_limit_usd: None,
            time_limit_ms: None,
            auto_post_runs: true,
            assign_reviewers: true,
            allow_model_swap: false,
            kickoff_notes: None,
            checkin_interval_ms: None,
        }
    }
}

impl From<Lossy<Self>> for SwarmConfig {
    fn from(json: Lossy<Self>) -> Self {
        json.0
    }
}

#[derive(schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SwarmStatus {
    Running,
    Paused,
    Stopped,
    Completed,
}

const OPEN_OPERATOR_QUESTIONS: &str = "(SELECT COUNT(*) FROM swarm_questions q \
     WHERE q.swarm_id = swarms.id AND q.status = 'open' AND q.audience = 'operator')";

#[derive(
    Debug, Clone, Serialize, Deserialize, PartialEq, Queryable, Selectable, schemars::JsonSchema,
)]
#[diesel(table_name = swarms, check_for_backend(Sqlite))]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarm {
    pub id: String,
    pub project_id: String,
    pub session_id: String,
    pub title: String,
    pub goal: String,
    #[schemars(with = "SwarmStatus")]
    pub status: String,
    #[diesel(column_name = config_json, deserialize_as = Lossy<SwarmConfig>)]
    pub config: SwarmConfig,
    pub user_last_read_post_id: i64,
    pub started_at: i64,
    #[schemars(schema_with = "system::schema::nullable::<i64>")]
    pub ends_at: Option<i64>,
    #[schemars(schema_with = "system::schema::nullable::<i64>")]
    pub ended_at: Option<i64>,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub stop_reason: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion_session_id: Option<String>,
    #[serde(default)]
    pub companion_last_read_post_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkin_interval_ms: Option<i64>,
    #[serde(default)]
    pub checkin_paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_checkin_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checkin_at: Option<i64>,
    #[serde(default)]
    #[diesel(select_expression = diesel::dsl::sql::<BigInt>(OPEN_OPERATOR_QUESTIONS))]
    #[diesel(select_expression_type = diesel::expression::SqlLiteral<BigInt>)]
    pub open_operator_questions: i64,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Eq,
    QueryableByName,
    Insertable,
    schemars::JsonSchema,
)]
#[diesel(table_name = swarm_members, check_for_backend(Sqlite))]
#[diesel(treat_none_as_default_value = false)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarmMember {
    pub id: String,
    pub swarm_id: String,
    pub session_id: String,
    pub name: String,
    pub shape: String,
    pub tone: String,
    #[schemars(with = "system::settings::HarnessId")]
    pub harness: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub profile_id: Option<String>,
    pub model: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub reasoning_level: Option<String>,
    pub status_line: String,
    pub last_read_post_id: i64,
    pub last_woken_post_id: i64,
    pub review_count: i64,
    #[schemars(schema_with = "system::schema::nullable::<i64>")]
    pub last_reviewed_at: Option<i64>,
    pub created_at: i64,
}

pub const SWARM_MEMBER_COLS: &str = "m.id, m.swarm_id, m.session_id, m.name, m.shape, m.tone, \
    COALESCE(s.harness, m.harness) AS harness, \
    CASE WHEN s.id IS NULL THEN m.profile_id ELSE s.profile_id END AS profile_id, \
    COALESCE(s.model, m.model) AS model, \
    CASE WHEN s.id IS NULL THEN m.reasoning_level ELSE s.reasoning_level END AS reasoning_level, \
    m.status_line, m.last_read_post_id, m.last_woken_post_id, m.review_count, \
    m.last_reviewed_at, m.created_at";

pub const SWARM_MEMBER_FROM: &str =
    "swarm_members m LEFT JOIN chat_sessions s ON s.id = m.session_id";

impl TurnsDb<'_> {
    pub fn get_swarm(self, swarm_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .find(swarm_id)
            .select(StoredSwarm::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn get_swarm_member_by_session(
        self,
        session_id: &str,
    ) -> Result<Option<StoredSwarmMember>> {
        Ok(diesel::sql_query(format!(
            "SELECT {SWARM_MEMBER_COLS} FROM {SWARM_MEMBER_FROM} WHERE m.session_id = ?1"
        ))
        .bind::<Text, _>(session_id)
        .get_result(&mut *self.conn())
        .optional()?)
    }
}
