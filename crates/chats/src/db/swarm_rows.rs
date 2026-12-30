use super::schema::{chat_sessions, swarm_members, swarm_questions, swarms};
use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::Sqlite;
use diesel::OptionalExtension;
use serde::{Deserialize, Serialize};
use store::rows::Lossy;
use system::error::Result;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwarmAgentConfig {
    pub harness: agents::Harness,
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

type OpenOperatorCount = diesel::dsl::SingleValue<
    diesel::dsl::Select<
        diesel::dsl::Filter<
            diesel::dsl::Filter<
                diesel::dsl::Filter<
                    swarm_questions::table,
                    diesel::dsl::Eq<swarm_questions::swarm_id, swarms::id>,
                >,
                diesel::dsl::Eq<swarm_questions::status, &'static str>,
            >,
            diesel::dsl::Eq<swarm_questions::audience, &'static str>,
        >,
        diesel::dsl::count_star,
    >,
>;

type OpenOperatorQuestions =
    store_sql::coalesce<BigInt, OpenOperatorCount, diesel::dsl::AsExprOf<i64, BigInt>>;

fn open_operator_questions() -> OpenOperatorQuestions {
    store_sql::coalesce(
        swarm_questions::table
            .filter(swarm_questions::swarm_id.eq(swarms::id))
            .filter(swarm_questions::status.eq("open"))
            .filter(swarm_questions::audience.eq("operator"))
            .select(diesel::dsl::count_star())
            .single_value(),
        0_i64.into_sql::<BigInt>(),
    )
}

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
    #[diesel(select_expression = open_operator_questions())]
    #[diesel(select_expression_type = OpenOperatorQuestions)]
    pub open_operator_questions: i64,
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Eq,
    Queryable,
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
    pub harness: agents::Harness,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub profile_id: Option<String>,
    pub model: String,
    #[schemars(schema_with = "system::schema::nullable::<String>")]
    pub reasoning_level: Option<String>,
    #[diesel(skip_insertion, sql_type = diesel::sql_types::Nullable<Text>)]
    #[serde(default)]
    pub service_tier: Option<String>,
    pub status_line: String,
    pub last_read_post_id: i64,
    pub last_woken_post_id: i64,
    pub review_count: i64,
    #[schemars(schema_with = "system::schema::nullable::<i64>")]
    pub last_reviewed_at: Option<i64>,
    pub created_at: i64,
}

#[diesel::dsl::auto_type]
pub(super) fn swarm_member_rows() -> _ {
    let joined: diesel::dsl::LeftJoinOn<
        swarm_members::table,
        chat_sessions::table,
        diesel::dsl::Eq<chat_sessions::id, swarm_members::session_id>,
    > = swarm_members::table
        .left_join(chat_sessions::table.on(chat_sessions::id.eq(swarm_members::session_id)));
    let session_id: diesel::helper_types::Nullable<chat_sessions::id> =
        chat_sessions::id.nullable();
    let harness: store_sql::coalesce<
        Text,
        diesel::helper_types::Nullable<chat_sessions::harness>,
        swarm_members::harness,
    > = store_sql::coalesce(chat_sessions::harness.nullable(), swarm_members::harness);
    let model: store_sql::coalesce<
        Text,
        diesel::helper_types::Nullable<chat_sessions::model>,
        swarm_members::model,
    > = store_sql::coalesce(chat_sessions::model.nullable(), swarm_members::model);
    let profile_id: diesel::helper_types::Nullable<chat_sessions::profile_id> =
        chat_sessions::profile_id.nullable();
    let reasoning_level: diesel::helper_types::Nullable<chat_sessions::reasoning_level> =
        chat_sessions::reasoning_level.nullable();
    let service_tier: diesel::helper_types::Nullable<chat_sessions::service_tier> =
        chat_sessions::service_tier.nullable();
    joined.select((
        swarm_members::id,
        swarm_members::swarm_id,
        swarm_members::session_id,
        swarm_members::name,
        swarm_members::shape,
        swarm_members::tone,
        harness,
        diesel::dsl::case_when(session_id.is_null(), swarm_members::profile_id)
            .otherwise(profile_id),
        model,
        diesel::dsl::case_when(session_id.is_null(), swarm_members::reasoning_level)
            .otherwise(reasoning_level),
        service_tier,
        swarm_members::status_line,
        swarm_members::last_read_post_id,
        swarm_members::last_woken_post_id,
        swarm_members::review_count,
        swarm_members::last_reviewed_at,
        swarm_members::created_at,
    ))
}

impl ChatsDb<'_> {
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
        Ok(swarm_member_rows()
            .filter(swarm_members::session_id.eq(session_id))
            .first(&mut *self.conn())
            .optional()?)
    }
}
