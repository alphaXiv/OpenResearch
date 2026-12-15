use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};
use diesel::sqlite::Sqlite;
use diesel::OptionalExtension;
use serde::{Deserialize, Serialize};

use super::rows::{IdRow, Lossy};
use super::schema::{
    chat_sessions, chat_turns, swarm_members, swarm_mentions, swarm_posts,
    swarm_question_subscribers, swarm_questions, swarm_run_posts, swarms,
};
use super::{Cost, Store};
use system::error::{Context, Result};
use system::now_ms;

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

#[derive(schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SwarmQuestionStatus {
    Open,
    Answered,
    Dismissed,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwarmPostMeta {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experiment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_name: Option<String>,
    #[serde(default)]
    pub cross_lab: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub frontier: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<SwarmProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwarmQuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarmQuestion {
    pub id: String,
    pub swarm_id: String,
    pub asker_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker_member_id: Option<String>,
    pub audience: String,
    #[schemars(with = "SwarmQuestionStatus")]
    pub status: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SwarmQuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub director_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_post_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subscriber_member_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answer_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_delivered_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(
    Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct SwarmProvider {
    #[schemars(with = "system::settings::HarnessId")]
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarmPost {
    pub id: i64,
    pub swarm_id: String,
    pub author_kind: String,
    pub author_member_id: Option<String>,
    pub reply_to_post_id: Option<i64>,
    pub body: String,
    pub meta: Option<SwarmPostMeta>,
    pub mentions: Vec<String>,
    pub created_at: i64,
}

pub fn parse_mentions(body: &str, member_names: &[String]) -> Vec<String> {
    let known: std::collections::HashSet<String> = member_names
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let boundary = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b'-');
            if boundary {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || bytes[end] == b'_'
                        || bytes[end] == b'-')
                {
                    end += 1;
                }
                if end > start {
                    let token = body[start..end].to_ascii_lowercase();
                    if (token == "all" || token == "operator" || known.contains(&token))
                        && seen.insert(token.clone())
                    {
                        found.push(token);
                    }
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    found
}

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = swarm_posts, check_for_backend(Sqlite))]
struct PostRow {
    id: i64,
    swarm_id: String,
    author_kind: String,
    author_member_id: Option<String>,
    reply_to_post_id: Option<i64>,
    body: String,
    meta_json: Lossy<Option<SwarmPostMeta>>,
    created_at: i64,
}

impl From<PostRow> for StoredSwarmPost {
    fn from(row: PostRow) -> Self {
        Self {
            id: row.id,
            swarm_id: row.swarm_id,
            author_kind: row.author_kind,
            author_member_id: row.author_member_id,
            reply_to_post_id: row.reply_to_post_id,
            body: row.body,
            meta: row.meta_json.0,
            mentions: Vec::new(),
            created_at: row.created_at,
        }
    }
}

#[derive(QueryableByName)]
struct ProviderCost {
    #[diesel(sql_type = Text)]
    harness: String,
    #[diesel(sql_type = Nullable<Text>)]
    profile: Option<String>,
    #[diesel(sql_type = Text)]
    cost_currency: String,
    #[diesel(sql_type = BigInt)]
    micros: i64,
}

const SWARM_MEMBER_COLS: &str = "m.id, m.swarm_id, m.session_id, m.name, m.shape, m.tone, \
    COALESCE(s.harness, m.harness) AS harness, \
    CASE WHEN s.id IS NULL THEN m.profile_id ELSE s.profile_id END AS profile_id, \
    COALESCE(s.model, m.model) AS model, \
    CASE WHEN s.id IS NULL THEN m.reasoning_level ELSE s.reasoning_level END AS reasoning_level, \
    m.status_line, m.last_read_post_id, m.last_woken_post_id, m.review_count, \
    m.last_reviewed_at, m.created_at";

const SWARM_MEMBER_FROM: &str = "swarm_members m LEFT JOIN chat_sessions s ON s.id = m.session_id";

impl Store {
    pub fn create_swarm(&self, swarm: &StoredSwarm, members: &[StoredSwarmMember]) -> Result<()> {
        let tx = self.begin_immediate()?;
        diesel::insert_into(swarms::table)
            .values((
                swarms::id.eq(&swarm.id),
                swarms::project_id.eq(&swarm.project_id),
                swarms::session_id.eq(&swarm.session_id),
                swarms::title.eq(&swarm.title),
                swarms::goal.eq(&swarm.goal),
                swarms::status.eq(&swarm.status),
                swarms::config_json.eq(serde_json::to_value(&swarm.config)?),
                swarms::user_last_read_post_id.eq(swarm.user_last_read_post_id),
                swarms::started_at.eq(swarm.started_at),
                swarms::ends_at.eq(swarm.ends_at),
                swarms::ended_at.eq(swarm.ended_at),
                swarms::stop_reason.eq(&swarm.stop_reason),
                swarms::created_at.eq(swarm.created_at),
                swarms::updated_at.eq(swarm.updated_at),
                swarms::companion_session_id.eq(&swarm.companion_session_id),
                swarms::companion_last_read_post_id.eq(swarm.companion_last_read_post_id),
                swarms::checkin_interval_ms.eq(swarm.checkin_interval_ms),
                swarms::checkin_paused.eq(swarm.checkin_paused),
                swarms::next_checkin_at.eq(swarm.next_checkin_at),
                swarms::last_checkin_at.eq(swarm.last_checkin_at),
            ))
            .execute(&mut *self.conn())?;
        diesel::insert_into(swarm_members::table)
            .values(members)
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_swarm(&self, swarm_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .find(swarm_id)
            .select(StoredSwarm::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn get_swarm_by_session(&self, session_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::session_id.eq(session_id))
            .select(StoredSwarm::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn get_swarm_by_companion_session(&self, session_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::companion_session_id.eq(session_id))
            .select(StoredSwarm::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn set_swarm_companion_session(&self, swarm_id: &str, session_id: &str) -> Result<()> {
        diesel::update(swarms::table.find(swarm_id))
            .set((
                swarms::companion_session_id.eq(session_id),
                swarms::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn mark_swarm_companion_read(&self, swarm_id: &str, post_id: i64) -> Result<()> {
        diesel::update(
            swarms::table
                .find(swarm_id)
                .filter(swarms::companion_last_read_post_id.lt(post_id)),
        )
        .set(swarms::companion_last_read_post_id.eq(post_id))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn update_swarm_checkin(
        &self,
        swarm_id: &str,
        interval_ms: Option<i64>,
        paused: bool,
        next_checkin_at: Option<i64>,
        last_checkin_at: Option<i64>,
    ) -> Result<()> {
        diesel::sql_query(
            "UPDATE swarms
             SET checkin_interval_ms = ?1,
                 checkin_paused = ?2,
                 next_checkin_at = ?3,
                 last_checkin_at = COALESCE(?4, last_checkin_at),
                 updated_at = ?5
             WHERE id = ?6",
        )
        .bind::<Nullable<BigInt>, _>(interval_ms)
        .bind::<Bool, _>(paused)
        .bind::<Nullable<BigInt>, _>(next_checkin_at)
        .bind::<Nullable<BigInt>, _>(last_checkin_at)
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(swarm_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn pull_swarm_checkin_earlier(
        &self,
        swarm_id: &str,
        interval_ms: i64,
        desired_at: i64,
    ) -> Result<bool> {
        let changed = diesel::sql_query(
            "UPDATE swarms
             SET checkin_interval_ms = COALESCE(checkin_interval_ms, ?1),
                 next_checkin_at = ?2,
                 updated_at = ?3
             WHERE id = ?4
               AND status = 'running'
               AND checkin_paused = 0
               AND (next_checkin_at IS NULL OR ?2 < next_checkin_at)",
        )
        .bind::<BigInt, _>(interval_ms)
        .bind::<BigInt, _>(desired_at)
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(swarm_id)
        .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn list_project_swarms(&self, project_id: &str) -> Result<Vec<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::project_id.eq(project_id))
            .order(swarms::updated_at.desc())
            .select(StoredSwarm::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_active_swarms(&self) -> Result<Vec<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::status.eq("running"))
            .order(swarms::created_at.asc())
            .select(StoredSwarm::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_ended_swarms_since(&self, since_ms: i64) -> Result<Vec<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::status.ne("running"))
            .filter(
                diesel::dsl::sql::<Bool>("COALESCE(ended_at, updated_at) >= ")
                    .bind::<BigInt, _>(since_ms),
            )
            .order(swarms::updated_at.desc())
            .select(StoredSwarm::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_ended_swarms_with_undelivered_director_answers(&self) -> Result<Vec<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::status.ne("running"))
            .filter(
                diesel::dsl::sql::<Bool>(
                    "EXISTS (
                        SELECT 1 FROM swarm_questions q
                        WHERE q.swarm_id = swarms.id
                          AND q.status = 'answered'
                          AND (
                              (q.asker_kind = 'director' AND q.answer_delivered_at IS NULL)
                              OR EXISTS (
                                  SELECT 1 FROM swarm_question_subscribers s
                                  WHERE s.question_id = q.id
                                    AND s.member_id = ",
                )
                .bind::<Text, _>(DIRECTOR_SUBSCRIBER_ID)
                .sql(
                    "
                                    AND s.delivered_at IS NULL
                              )
                          )
                    )",
                ),
            )
            .order(swarms::updated_at.desc())
            .select(StoredSwarm::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_swarm_members(&self, swarm_id: &str) -> Result<Vec<StoredSwarmMember>> {
        Ok(diesel::sql_query(format!(
            "SELECT {SWARM_MEMBER_COLS} FROM {SWARM_MEMBER_FROM} WHERE m.swarm_id = ?1 ORDER BY m.created_at ASC, m.name ASC"
        ))
        .bind::<Text, _>(swarm_id)
        .load(&mut *self.conn())?)
    }

    pub fn get_swarm_member_by_session(
        &self,
        session_id: &str,
    ) -> Result<Option<StoredSwarmMember>> {
        Ok(diesel::sql_query(format!(
            "SELECT {SWARM_MEMBER_COLS} FROM {SWARM_MEMBER_FROM} WHERE m.session_id = ?1"
        ))
        .bind::<Text, _>(session_id)
        .get_result(&mut *self.conn())
        .optional()?)
    }

    pub fn swarm_id_of_session(&self, session_id: &str) -> Result<Option<String>> {
        Ok(diesel::sql_query(
            "SELECT swarm_id AS id FROM swarm_members WHERE session_id = ?1
             UNION ALL SELECT id FROM swarms WHERE companion_session_id = ?1
             LIMIT 1",
        )
        .bind::<Text, _>(session_id)
        .get_result::<IdRow>(&mut *self.conn())
        .optional()?
        .map(|row| row.id))
    }

    pub fn update_swarm_status(
        &self,
        swarm_id: &str,
        status: &str,
        stop_reason: Option<&str>,
    ) -> Result<bool> {
        let now = now_ms();
        let changed = if status == "running" {
            diesel::update(swarms::table.find(swarm_id))
                .set((
                    swarms::status.eq("running"),
                    swarms::ended_at.eq(None::<i64>),
                    swarms::stop_reason.eq(None::<String>),
                    swarms::updated_at.eq(now),
                ))
                .execute(&mut *self.conn())?
        } else {
            let ended_at = matches!(status, "stopped" | "completed").then_some(now);
            diesel::sql_query(
                "UPDATE swarms
                 SET status = ?2,
                     ended_at = COALESCE(?3, ended_at),
                     stop_reason = COALESCE(?4, stop_reason),
                     updated_at = ?5
                 WHERE id = ?1",
            )
            .bind::<Text, _>(swarm_id)
            .bind::<Text, _>(status)
            .bind::<Nullable<BigInt>, _>(ended_at)
            .bind::<Nullable<Text>, _>(stop_reason)
            .bind::<BigInt, _>(now)
            .execute(&mut *self.conn())?
        };
        Ok(changed > 0)
    }

    pub fn update_swarm_ends_at(&self, swarm_id: &str, ends_at: Option<i64>) -> Result<bool> {
        let changed = diesel::update(swarms::table.find(swarm_id))
            .set((swarms::ends_at.eq(ends_at), swarms::updated_at.eq(now_ms())))
            .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn update_swarm_config(&self, swarm_id: &str, config: &SwarmConfig) -> Result<bool> {
        let changed = diesel::update(swarms::table.find(swarm_id))
            .set((
                swarms::config_json.eq(serde_json::to_value(config)?),
                swarms::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn mark_swarm_user_read(&self, swarm_id: &str, post_id: i64) -> Result<()> {
        diesel::update(
            swarms::table
                .find(swarm_id)
                .filter(swarms::user_last_read_post_id.lt(post_id)),
        )
        .set(swarms::user_last_read_post_id.eq(post_id))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn create_swarm_post(
        &self,
        swarm_id: &str,
        author_kind: &str,
        author_member_id: Option<&str>,
        reply_to_post_id: Option<i64>,
        body: &str,
        meta: Option<&SwarmPostMeta>,
    ) -> Result<StoredSwarmPost> {
        let member_names: Vec<String> = self
            .list_swarm_members(swarm_id)?
            .into_iter()
            .map(|member| member.name)
            .collect();
        let mentions = parse_mentions(body, &member_names);
        let now = now_ms();
        let meta_json = meta.map(serde_json::to_value).transpose()?;
        let tx = self.begin_immediate()?;
        let post_id: i64 = diesel::insert_into(swarm_posts::table)
            .values((
                swarm_posts::swarm_id.eq(swarm_id),
                swarm_posts::author_kind.eq(author_kind),
                swarm_posts::author_member_id.eq(author_member_id),
                swarm_posts::reply_to_post_id.eq(reply_to_post_id),
                swarm_posts::body.eq(body),
                swarm_posts::meta_json.eq(meta_json),
                swarm_posts::created_at.eq(now),
            ))
            .returning(swarm_posts::id)
            .get_result(&mut *self.conn())?;
        for target in &mentions {
            diesel::insert_into(swarm_mentions::table)
                .values((
                    swarm_mentions::post_id.eq(post_id),
                    swarm_mentions::target.eq(target),
                ))
                .on_conflict_do_nothing()
                .execute(&mut *self.conn())?;
        }
        if let Some(member_id) = author_member_id {
            diesel::sql_query(
                "UPDATE swarm_members SET last_read_post_id = ?2
                 WHERE id = ?1 AND last_read_post_id >= (
                     SELECT COALESCE(MAX(id), 0) FROM swarm_posts WHERE swarm_id = ?3 AND id < ?2
                 )",
            )
            .bind::<Text, _>(member_id)
            .bind::<BigInt, _>(post_id)
            .bind::<Text, _>(swarm_id)
            .execute(&mut *self.conn())?;
        } else if author_kind == "user" {
            self.mark_swarm_user_read(swarm_id, post_id)?;
        }
        diesel::update(swarms::table.find(swarm_id))
            .set(swarms::updated_at.eq(now))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(StoredSwarmPost {
            id: post_id,
            swarm_id: swarm_id.to_string(),
            author_kind: author_kind.to_string(),
            author_member_id: author_member_id.map(str::to_string),
            reply_to_post_id,
            body: body.to_string(),
            meta: meta.cloned(),
            mentions,
            created_at: now,
        })
    }

    pub fn list_swarm_posts(
        &self,
        swarm_id: &str,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<StoredSwarmPost>> {
        let rows = swarm_posts::table
            .filter(swarm_posts::swarm_id.eq(swarm_id))
            .filter(swarm_posts::id.gt(after_id))
            .order(swarm_posts::id.asc())
            .limit(limit as i64)
            .select(PostRow::as_select())
            .load(&mut *self.conn())?;
        let mut posts: Vec<_> = rows.into_iter().map(StoredSwarmPost::from).collect();
        self.attach_swarm_mentions(swarm_id, &mut posts)?;
        Ok(posts)
    }

    pub fn list_recent_swarm_posts(
        &self,
        swarm_id: &str,
        limit: usize,
    ) -> Result<Vec<StoredSwarmPost>> {
        let rows = swarm_posts::table
            .filter(swarm_posts::swarm_id.eq(swarm_id))
            .order(swarm_posts::id.desc())
            .limit(limit as i64)
            .select(PostRow::as_select())
            .load(&mut *self.conn())?;
        let mut posts: Vec<_> = rows.into_iter().map(StoredSwarmPost::from).collect();
        posts.reverse();
        self.attach_swarm_mentions(swarm_id, &mut posts)?;
        Ok(posts)
    }

    fn attach_swarm_mentions(&self, swarm_id: &str, posts: &mut [StoredSwarmPost]) -> Result<()> {
        let (Some(first), Some(last)) = (posts.first(), posts.last()) else {
            return Ok(());
        };
        let mention_rows: Vec<(i64, String)> = swarm_mentions::table
            .inner_join(swarm_posts::table)
            .filter(swarm_posts::swarm_id.eq(swarm_id))
            .filter(swarm_mentions::post_id.ge(first.id))
            .filter(swarm_mentions::post_id.le(last.id))
            .order((swarm_mentions::post_id.asc(), swarm_mentions::target.asc()))
            .select((swarm_mentions::post_id, swarm_mentions::target))
            .load(&mut *self.conn())?;
        let mut by_post: std::collections::HashMap<i64, Vec<String>> =
            std::collections::HashMap::new();
        for (post_id, target) in mention_rows {
            by_post.entry(post_id).or_default().push(target);
        }
        for post in posts {
            if let Some(targets) = by_post.remove(&post.id) {
                post.mentions = targets;
            }
        }
        Ok(())
    }

    pub fn get_swarm_post(&self, swarm_id: &str, post_id: i64) -> Result<Option<StoredSwarmPost>> {
        let post = swarm_posts::table
            .filter(swarm_posts::swarm_id.eq(swarm_id))
            .filter(swarm_posts::id.eq(post_id))
            .select(PostRow::as_select())
            .first(&mut *self.conn())
            .optional()?;
        let Some(post) = post else {
            return Ok(None);
        };
        let mut post = StoredSwarmPost::from(post);
        post.mentions = swarm_mentions::table
            .filter(swarm_mentions::post_id.eq(post.id))
            .order(swarm_mentions::target.asc())
            .select(swarm_mentions::target)
            .load(&mut *self.conn())?;
        Ok(Some(post))
    }

    pub fn mark_member_read(&self, member_id: &str, post_id: i64) -> Result<()> {
        diesel::update(
            swarm_members::table
                .find(member_id)
                .filter(swarm_members::last_read_post_id.lt(post_id)),
        )
        .set(swarm_members::last_read_post_id.eq(post_id))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn mark_member_woken(&self, member_id: &str, post_id: i64) -> Result<()> {
        diesel::update(
            swarm_members::table
                .find(member_id)
                .filter(swarm_members::last_woken_post_id.lt(post_id)),
        )
        .set(swarm_members::last_woken_post_id.eq(post_id))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn list_swarm_notices(
        &self,
        swarm_id: &str,
        kind: &str,
        member_id: Option<&str>,
    ) -> Result<Vec<StoredSwarmPost>> {
        let rows = diesel::sql_query(
            "SELECT id, swarm_id, author_kind, author_member_id, reply_to_post_id, body, meta_json, created_at
             FROM swarm_posts
             WHERE swarm_id = ?1 AND author_kind = 'system'
               AND json_extract(meta_json, '$.kind') = ?2
               AND (?3 IS NULL OR json_extract(meta_json, '$.ownerMemberId') = ?3)
             ORDER BY id ASC",
        )
        .bind::<Text, _>(swarm_id)
        .bind::<Text, _>(kind)
        .bind::<Nullable<Text>, _>(member_id)
        .load::<PostRow>(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredSwarmPost::from).collect())
    }

    pub fn provider_served_turn_since(&self, provider: &SwarmProvider, since: i64) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            chat_turns::table
                .inner_join(chat_sessions::table.on(chat_sessions::id.eq(chat_turns::session_id)))
                .filter(chat_sessions::harness.eq(&provider.harness))
                .filter(chat_sessions::profile_id.is(&provider.profile))
                .filter(chat_turns::state.eq("completed"))
                .filter(chat_turns::updated_at.gt(since)),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn update_member_status(&self, member_id: &str, status_line: &str) -> Result<()> {
        diesel::update(swarm_members::table.find(member_id))
            .set(swarm_members::status_line.eq(status_line))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn record_member_review_assignment(&self, member_id: &str) -> Result<()> {
        diesel::update(swarm_members::table.find(member_id))
            .set((
                swarm_members::review_count.eq(swarm_members::review_count + 1),
                swarm_members::last_reviewed_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn pending_member_mentions(
        &self,
        swarm_id: &str,
        member: &StoredSwarmMember,
    ) -> Result<Vec<StoredSwarmPost>> {
        let watermark = member.last_read_post_id.max(member.last_woken_post_id);
        let name_lower = member.name.to_ascii_lowercase();
        let rows = diesel::sql_query(
            "SELECT DISTINCT p.id, p.swarm_id, p.author_kind, p.author_member_id,
                    p.reply_to_post_id, p.body, p.meta_json, p.created_at
             FROM swarm_posts p
             JOIN swarm_mentions m ON m.post_id = p.id
             WHERE p.swarm_id = ?1
               AND p.id > ?2
               AND m.target IN (?3, 'all')
               AND (p.author_member_id IS NULL OR p.author_member_id != ?4)
             ORDER BY p.id ASC",
        )
        .bind::<Text, _>(swarm_id)
        .bind::<BigInt, _>(watermark)
        .bind::<Text, _>(name_lower)
        .bind::<Text, _>(&member.id)
        .load::<PostRow>(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredSwarmPost::from).collect())
    }

    pub fn has_swarm_run_post(&self, swarm_id: &str, run_id: &str, phase: &str) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            swarm_run_posts::table.find((swarm_id, run_id, phase)),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn record_swarm_run_post(
        &self,
        swarm_id: &str,
        run_id: &str,
        phase: &str,
        post_id: i64,
    ) -> Result<bool> {
        let inserted = diesel::sql_query(
            "INSERT INTO swarm_run_posts (swarm_id, run_id, phase, post_id)
             SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM swarms WHERE id = ?1)
             ON CONFLICT DO NOTHING",
        )
        .bind::<Text, _>(swarm_id)
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(phase)
        .bind::<BigInt, _>(post_id)
        .execute(&mut *self.conn())?;
        Ok(inserted > 0)
    }

    pub fn swarm_chat_costs(
        &self,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<(SwarmProvider, Cost)>> {
        let late = format!("codex-late:{session_id}:");
        let after_late = format!("codex-late:{session_id};");
        let rows = diesel::sql_query(
            "SELECT s.harness AS harness, CASE WHEN c.harness = s.harness THEN c.profile_id END AS profile,
                    s.cost_currency AS cost_currency, SUM(s.cost_micros) AS micros
             FROM (
                 SELECT s.harness, s.cost_currency, s.cost_micros FROM chat_turns t
                 JOIN chat_usage_executions u ON u.turn_id = t.id
                 JOIN chat_usage_samples s ON s.execution_id = u.execution_id
                 WHERE t.session_id = ?1 AND t.created_at >= ?2
                 UNION ALL
                 SELECT s.harness, s.cost_currency, s.cost_micros FROM chat_usage_executions u
                 JOIN chat_usage_samples s ON s.execution_id = u.execution_id
                 WHERE u.turn_id >= ?3 AND u.turn_id < ?4 AND s.recorded_at >= ?2
             ) s
             JOIN chat_sessions c ON c.id = ?1
             WHERE s.cost_micros IS NOT NULL
             GROUP BY 1, 2, 3",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(since)
        .bind::<Text, _>(late)
        .bind::<Text, _>(after_late)
        .load::<ProviderCost>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    SwarmProvider {
                        harness: row.harness,
                        profile: row.profile,
                    },
                    Cost {
                        currency: row.cost_currency,
                        micros: row.micros as u64,
                    },
                )
            })
            .collect())
    }

    pub fn create_swarm_question(
        &self,
        question: &StoredSwarmQuestion,
        board_post_asker_name: Option<String>,
    ) -> Result<(String, String, Vec<StoredSwarmQuestion>)> {
        let options_json = (!question.options.is_empty())
            .then(|| serde_json::to_value(&question.options))
            .transpose()?;
        let tx = self.begin_immediate()?;
        let swarm: Option<(String, bool)> = swarms::table
            .find(&question.swarm_id)
            .select((swarms::status, swarms::checkin_paused))
            .first(&mut *self.conn())
            .optional()?;
        let checkin_paused = match swarm {
            Some((status, paused)) if status == "running" => paused,
            Some((status, _)) => {
                system::error::bail!("Cannot queue a swarm question while this swarm is {status}.");
            }
            None => {
                system::error::bail!("Swarm was not found.");
            }
        };
        let audience = if question.asker_kind == "member" && !checkin_paused {
            "director"
        } else {
            "operator"
        };
        let existing_open = self.questions(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(&question.swarm_id))
                .filter(swarm_questions::status.eq("open"))
                .into_boxed(),
        )?;
        let next_num: i64 = diesel::select(diesel::dsl::sql::<BigInt>(
            "(SELECT COALESCE(MAX(CAST(SUBSTR(id, 2) AS INTEGER)), 0) + 1
              FROM swarm_questions
              WHERE id GLOB 'q[0-9]*')",
        ))
        .get_result(&mut *self.conn())?;
        let id = format!("q{next_num}");
        let board_post_id = if audience == "operator" {
            Some(self.insert_question_post(
                &question.swarm_id,
                &id,
                &question.title,
                question.asker_member_id.clone(),
                board_post_asker_name,
                question.created_at,
            )?)
        } else {
            None
        };
        diesel::insert_into(swarm_questions::table)
            .values((
                swarm_questions::id.eq(&id),
                swarm_questions::swarm_id.eq(&question.swarm_id),
                swarm_questions::asker_kind.eq(&question.asker_kind),
                swarm_questions::asker_member_id.eq(&question.asker_member_id),
                swarm_questions::audience.eq(audience),
                swarm_questions::status.eq("open"),
                swarm_questions::title.eq(&question.title),
                swarm_questions::body.eq(&question.body),
                swarm_questions::options_json.eq(options_json),
                swarm_questions::multi_select.eq(question.multi_select),
                swarm_questions::fallback_action.eq(&question.fallback_action),
                swarm_questions::board_post_id.eq(board_post_id),
                swarm_questions::created_at.eq(question.created_at),
                swarm_questions::updated_at.eq(question.updated_at),
            ))
            .execute(&mut *self.conn())?;
        self.touch_swarm(&question.swarm_id, question.updated_at)?;
        tx.commit()?;
        Ok((id, audience.to_string(), existing_open))
    }

    pub fn get_swarm_question(
        &self,
        swarm_id: &str,
        question_id: &str,
    ) -> Result<Option<StoredSwarmQuestion>> {
        let mut question = self.question(swarm_id, question_id)?;
        if let Some(ref mut item) = question {
            self.attach_swarm_question_subscribers(swarm_id, std::slice::from_mut(item))?;
        }
        Ok(question)
    }

    pub fn list_swarm_questions(&self, swarm_id: &str) -> Result<Vec<StoredSwarmQuestion>> {
        let mut questions = self.questions(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(swarm_id))
                .into_boxed(),
        )?;
        self.attach_swarm_question_subscribers(swarm_id, &mut questions)?;
        Ok(questions)
    }

    pub fn list_open_swarm_questions(
        &self,
        swarm_id: &str,
        audience: Option<&str>,
    ) -> Result<Vec<StoredSwarmQuestion>> {
        let mut query = swarm_questions::table
            .filter(swarm_questions::swarm_id.eq(swarm_id))
            .filter(swarm_questions::status.eq("open"))
            .into_boxed();
        if let Some(audience) = audience {
            query = query.filter(swarm_questions::audience.eq(audience));
        }
        let mut questions = self.questions(query)?;
        self.attach_swarm_question_subscribers(swarm_id, &mut questions)?;
        Ok(questions)
    }

    pub fn answer_swarm_question(
        &self,
        swarm_id: &str,
        question_id: &str,
        expected_audience: &str,
        answer_options: &[String],
        answer_text: Option<&str>,
        answered_by: &str,
    ) -> Result<bool> {
        let now = now_ms();
        let options_json = (!answer_options.is_empty())
            .then(|| serde_json::to_value(answer_options))
            .transpose()?;
        let tx = self.begin_immediate()?;
        let status: Option<String> = swarms::table
            .find(swarm_id)
            .select(swarms::status)
            .first(&mut *self.conn())
            .optional()?;
        if status.as_deref() != Some("running") {
            tx.commit()?;
            return Ok(false);
        }
        let changed = diesel::update(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(swarm_id))
                .filter(swarm_questions::id.eq(question_id))
                .filter(swarm_questions::status.eq("open"))
                .filter(swarm_questions::audience.eq(expected_audience)),
        )
        .set((
            swarm_questions::status.eq("answered"),
            swarm_questions::answer_options_json.eq(options_json),
            swarm_questions::answer_text.eq(answer_text),
            swarm_questions::answered_by.eq(answered_by),
            swarm_questions::answered_at.eq(now),
            swarm_questions::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        if changed > 0 {
            self.touch_swarm(swarm_id, now)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn dismiss_swarm_question(
        &self,
        swarm_id: &str,
        question_id: &str,
        note: Option<&str>,
        dismissed_by: &str,
        asker_already_knows: bool,
    ) -> Result<bool> {
        let now = now_ms();
        let tx = self.begin_immediate()?;
        let changed = diesel::sql_query(
            "UPDATE swarm_questions
             SET status = 'dismissed',
                 answer_text = COALESCE(?3, answer_text),
                 answered_by = ?4,
                 answered_at = ?5,
                 answer_delivered_at = ?6,
                 updated_at = ?5
             WHERE swarm_id = ?1 AND id = ?2 AND status = 'open'",
        )
        .bind::<Text, _>(swarm_id)
        .bind::<Text, _>(question_id)
        .bind::<Nullable<Text>, _>(note)
        .bind::<Text, _>(dismissed_by)
        .bind::<BigInt, _>(now)
        .bind::<Nullable<BigInt>, _>(asker_already_knows.then_some(now))
        .execute(&mut *self.conn())?;
        if changed > 0 {
            self.touch_swarm(swarm_id, now)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn end_swarm_and_dismiss_questions(
        &self,
        swarm_id: &str,
        next_status: &str,
        reason: &str,
    ) -> Result<bool> {
        let now = now_ms();
        let tx = self.begin_immediate()?;
        let changed = diesel::update(
            swarms::table
                .find(swarm_id)
                .filter(swarms::status.eq_any(["running", "paused"])),
        )
        .set((
            swarms::status.eq(next_status),
            swarms::ended_at.eq(now),
            swarms::stop_reason.eq(reason),
            swarms::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        if changed == 0 {
            tx.commit()?;
            return Ok(false);
        }
        diesel::sql_query(
            "UPDATE swarm_questions
             SET status = 'dismissed',
                 answer_text = COALESCE(answer_text, ?2),
                 answered_by = 'system',
                 answered_at = ?3,
                 answer_delivered_at = ?3,
                 updated_at = ?3
             WHERE swarm_id = ?1 AND status = 'open'",
        )
        .bind::<Text, _>(swarm_id)
        .bind::<Text, _>(reason)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        let meta = SwarmPostMeta {
            kind: "lifecycle".into(),
            status: Some(next_status.into()),
            summary: Some(reason.into()),
            ..Default::default()
        };
        diesel::insert_into(swarm_posts::table)
            .values((
                swarm_posts::swarm_id.eq(swarm_id),
                swarm_posts::author_kind.eq("system"),
                swarm_posts::body.eq(reason),
                swarm_posts::meta_json.eq(serde_json::to_value(&meta)?),
                swarm_posts::created_at.eq(now),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(true)
    }

    pub fn escalate_swarm_question(
        &self,
        swarm_id: &str,
        question_id: &str,
        director_note: Option<&str>,
        options: Option<&[SwarmQuestionOption]>,
        multi_select: Option<bool>,
        asker_name: Option<String>,
    ) -> Result<bool> {
        let now = now_ms();
        let options_json = options
            .map(|items| {
                (!items.is_empty())
                    .then(|| serde_json::to_value(items))
                    .transpose()
            })
            .transpose()?;
        let tx = self.begin_immediate()?;
        let Some(existing) = self
            .question(swarm_id, question_id)?
            .filter(|question| question.status == "open" && question.audience == "director")
        else {
            tx.commit()?;
            return Ok(false);
        };
        let board_post_id = match existing.board_post_id {
            Some(post) => post,
            None => self.insert_question_post(
                swarm_id,
                &existing.id,
                &existing.title,
                existing.asker_member_id.clone(),
                asker_name,
                now,
            )?,
        };
        let changed = diesel::sql_query(
            "UPDATE swarm_questions
             SET audience = 'operator',
                 director_note = COALESCE(?3, director_note),
                 options_json = CASE WHEN ?4 THEN ?5 ELSE options_json END,
                 multi_select = COALESCE(?6, multi_select),
                 board_post_id = COALESCE(board_post_id, ?7),
                 updated_at = ?8
             WHERE swarm_id = ?1 AND id = ?2 AND status = 'open' AND audience = 'director'",
        )
        .bind::<Text, _>(swarm_id)
        .bind::<Text, _>(question_id)
        .bind::<Nullable<Text>, _>(director_note)
        .bind::<Bool, _>(options_json.is_some())
        .bind::<Nullable<Jsonb>, _>(options_json.flatten())
        .bind::<Nullable<Bool>, _>(multi_select)
        .bind::<BigInt, _>(board_post_id)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        if changed > 0 {
            self.touch_swarm(swarm_id, now)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn dedupe_swarm_question(
        &self,
        swarm_id: &str,
        duplicate_id: &str,
        existing_id: &str,
        caller_member_id: Option<&str>,
    ) -> Result<StoredSwarmQuestion> {
        let now = now_ms();
        let tx = self.begin_immediate()?;
        let dup = self.question(swarm_id, duplicate_id)?.ok_or_else(|| {
            system::error::anyhow!("Question `{duplicate_id}` was not found in this swarm.")
        })?;
        if dup.status != "open" {
            system::error::bail!("Question `{duplicate_id}` is already {}.", dup.status);
        }
        if let Some(member_id) = caller_member_id {
            if dup.asker_member_id.as_deref() != Some(member_id) {
                system::error::bail!(
                    "Only the member who asked `{duplicate_id}` or the Director can dedupe it."
                );
            }
        }
        let mut canonical = self.question(swarm_id, existing_id)?.ok_or_else(|| {
            system::error::anyhow!("Question `{existing_id}` was not found in this swarm.")
        })?;
        for _ in 0..8 {
            let Some(next_id) = canonical.merged_into_id.clone() else {
                break;
            };
            match self.question(swarm_id, &next_id)? {
                Some(next) => canonical = next,
                None => break,
            }
        }
        if canonical.id == dup.id {
            system::error::bail!("Cannot merge a question into itself.");
        }
        if canonical.status == "dismissed" {
            system::error::bail!("Existing question `{}` was dismissed.", canonical.id);
        }

        let dup_subs: Vec<String> = swarm_question_subscribers::table
            .filter(swarm_question_subscribers::question_id.eq(&dup.id))
            .order((
                swarm_question_subscribers::created_at.asc(),
                swarm_question_subscribers::member_id.asc(),
            ))
            .select(swarm_question_subscribers::member_id)
            .load(&mut *self.conn())?;

        diesel::update(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(swarm_id))
                .filter(swarm_questions::id.eq(&dup.id))
                .filter(swarm_questions::status.eq("open")),
        )
        .set((
            swarm_questions::status.eq("dismissed"),
            swarm_questions::merged_into_id.eq(&canonical.id),
            swarm_questions::answer_delivered_at.eq(now),
            swarm_questions::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        diesel::delete(
            swarm_question_subscribers::table
                .filter(swarm_question_subscribers::question_id.eq(&dup.id)),
        )
        .execute(&mut *self.conn())?;

        let mut to_subscribe = dup_subs;
        if dup.asker_kind == "director" {
            to_subscribe.push(DIRECTOR_SUBSCRIBER_ID.to_string());
        } else if let Some(asker_id) = dup.asker_member_id {
            to_subscribe.push(asker_id);
        }
        if let Some(sub_id) = caller_member_id {
            to_subscribe.push(sub_id.to_string());
        }
        let caller_id = caller_member_id.unwrap_or(DIRECTOR_SUBSCRIBER_ID);
        for recipient_id in to_subscribe {
            let delivered_at =
                (canonical.status == "answered" && recipient_id == caller_id).then_some(now);
            if recipient_id == DIRECTOR_SUBSCRIBER_ID && canonical.asker_kind == "director" {
                continue;
            }
            if canonical.asker_member_id.as_deref() == Some(recipient_id.as_str()) {
                continue;
            }
            diesel::insert_into(swarm_question_subscribers::table)
                .values((
                    swarm_question_subscribers::question_id.eq(&canonical.id),
                    swarm_question_subscribers::swarm_id.eq(swarm_id),
                    swarm_question_subscribers::member_id.eq(&recipient_id),
                    swarm_question_subscribers::delivered_at.eq(delivered_at),
                    swarm_question_subscribers::created_at.eq(now),
                ))
                .on_conflict_do_nothing()
                .execute(&mut *self.conn())?;
        }
        self.touch_swarm(swarm_id, now)?;
        tx.commit()?;
        Ok(canonical)
    }

    pub fn list_undelivered_answered_questions(
        &self,
        swarm_id: &str,
    ) -> Result<Vec<StoredSwarmQuestion>> {
        let rows: Vec<QuestionRow> = diesel::sql_query(
            "SELECT * FROM swarm_questions q
             WHERE q.swarm_id = ?1
               AND (q.status = 'answered' OR (q.status = 'dismissed' AND q.merged_into_id IS NULL))
               AND (
                   q.answer_delivered_at IS NULL
                   OR EXISTS (
                       SELECT 1 FROM swarm_question_subscribers s
                       WHERE s.question_id = q.id AND s.delivered_at IS NULL
                   )
               )
             ORDER BY q.answered_at ASC, q.id ASC",
        )
        .bind::<Text, _>(swarm_id)
        .load(&mut *self.conn())?;
        let mut questions = rows
            .into_iter()
            .map(QuestionRow::into_question)
            .collect::<Result<Vec<_>>>()?;
        self.attach_swarm_question_subscribers(swarm_id, &mut questions)?;
        Ok(questions)
    }

    pub fn list_undelivered_question_subscribers(
        &self,
        swarm_id: &str,
        question_id: &str,
    ) -> Result<Vec<String>> {
        Ok(swarm_question_subscribers::table
            .filter(swarm_question_subscribers::swarm_id.eq(swarm_id))
            .filter(swarm_question_subscribers::question_id.eq(question_id))
            .filter(swarm_question_subscribers::delivered_at.is_null())
            .order((
                swarm_question_subscribers::created_at.asc(),
                swarm_question_subscribers::member_id.asc(),
            ))
            .select(swarm_question_subscribers::member_id)
            .load(&mut *self.conn())?)
    }

    pub fn mark_question_answer_delivered(&self, swarm_id: &str, question_id: &str) -> Result<()> {
        diesel::update(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(swarm_id))
                .filter(swarm_questions::id.eq(question_id))
                .filter(swarm_questions::status.ne("open"))
                .filter(swarm_questions::answer_delivered_at.is_null()),
        )
        .set(swarm_questions::answer_delivered_at.eq(now_ms()))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn mark_question_subscriber_delivered(
        &self,
        swarm_id: &str,
        question_id: &str,
        member_id: &str,
    ) -> Result<()> {
        diesel::update(
            swarm_question_subscribers::table
                .filter(swarm_question_subscribers::swarm_id.eq(swarm_id))
                .filter(swarm_question_subscribers::question_id.eq(question_id))
                .filter(swarm_question_subscribers::member_id.eq(member_id))
                .filter(swarm_question_subscribers::delivered_at.is_null()),
        )
        .set(swarm_question_subscribers::delivered_at.eq(now_ms()))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    fn attach_swarm_question_subscribers(
        &self,
        swarm_id: &str,
        questions: &mut [StoredSwarmQuestion],
    ) -> Result<()> {
        if questions.is_empty() {
            return Ok(());
        }
        let rows: Vec<(String, String)> = swarm_question_subscribers::table
            .filter(swarm_question_subscribers::swarm_id.eq(swarm_id))
            .filter(swarm_question_subscribers::member_id.ne(DIRECTOR_SUBSCRIBER_ID))
            .order((
                swarm_question_subscribers::created_at.asc(),
                swarm_question_subscribers::member_id.asc(),
            ))
            .select((
                swarm_question_subscribers::question_id,
                swarm_question_subscribers::member_id,
            ))
            .load(&mut *self.conn())?;
        let mut by_q: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for (qid, mid) in rows {
            by_q.entry(qid).or_default().push(mid);
        }
        for q in questions {
            if let Some(subs) = by_q.remove(&q.id) {
                q.subscriber_member_ids = subs;
            }
        }
        Ok(())
    }

    fn question(&self, swarm_id: &str, question_id: &str) -> Result<Option<StoredSwarmQuestion>> {
        swarm_questions::table
            .filter(swarm_questions::swarm_id.eq(swarm_id))
            .filter(swarm_questions::id.eq(question_id))
            .select(QuestionRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(QuestionRow::into_question)
            .transpose()
    }

    fn questions(
        &self,
        query: swarm_questions::BoxedQuery<'_, Sqlite>,
    ) -> Result<Vec<StoredSwarmQuestion>> {
        query
            .order((swarm_questions::created_at.asc(), swarm_questions::id.asc()))
            .select(QuestionRow::as_select())
            .load(&mut *self.conn())?
            .into_iter()
            .map(QuestionRow::into_question)
            .collect()
    }

    fn insert_question_post(
        &self,
        swarm_id: &str,
        question_id: &str,
        title: &str,
        owner_member_id: Option<String>,
        owner_name: Option<String>,
        created_at: i64,
    ) -> Result<i64> {
        let meta = SwarmPostMeta {
            kind: "question".into(),
            summary: Some(title.to_owned()),
            owner_member_id,
            owner_name,
            question_id: Some(question_id.to_owned()),
            ..Default::default()
        };
        Ok(diesel::insert_into(swarm_posts::table)
            .values((
                swarm_posts::swarm_id.eq(swarm_id),
                swarm_posts::author_kind.eq("system"),
                swarm_posts::body.eq(format!("[QUESTION] {title}")),
                swarm_posts::meta_json.eq(serde_json::to_value(&meta)?),
                swarm_posts::created_at.eq(created_at),
            ))
            .returning(swarm_posts::id)
            .get_result(&mut *self.conn())?)
    }

    fn touch_swarm(&self, swarm_id: &str, now: i64) -> Result<()> {
        diesel::update(swarms::table.find(swarm_id))
            .set(swarms::updated_at.eq(now))
            .execute(&mut *self.conn())?;
        Ok(())
    }
}

pub const DIRECTOR_SUBSCRIBER_ID: &str = "__director__";

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = swarm_questions, check_for_backend(Sqlite))]
struct QuestionRow {
    id: String,
    swarm_id: String,
    asker_kind: String,
    asker_member_id: Option<String>,
    audience: String,
    status: String,
    title: String,
    body: String,
    options_json: Option<serde_json::Value>,
    multi_select: bool,
    fallback_action: Option<String>,
    director_note: Option<String>,
    board_post_id: Option<i64>,
    merged_into_id: Option<String>,
    answer_options_json: Option<serde_json::Value>,
    answer_text: Option<String>,
    answered_by: Option<String>,
    answered_at: Option<i64>,
    answer_delivered_at: Option<i64>,
    created_at: i64,
    updated_at: i64,
}

impl QuestionRow {
    fn into_question(self) -> Result<StoredSwarmQuestion> {
        let id = self.id;
        let options = self
            .options_json
            .map(serde_json::from_value)
            .transpose()
            .with_context(|| format!("Swarm question `{id}` has unreadable options_json"))?
            .unwrap_or_default();
        let answer_options = self
            .answer_options_json
            .map(serde_json::from_value)
            .transpose()
            .with_context(|| format!("Swarm question `{id}` has unreadable answer_options_json"))?
            .unwrap_or_default();
        Ok(StoredSwarmQuestion {
            id,
            swarm_id: self.swarm_id,
            asker_kind: self.asker_kind,
            asker_member_id: self.asker_member_id,
            audience: self.audience,
            status: self.status,
            title: self.title,
            body: self.body,
            options,
            multi_select: self.multi_select,
            fallback_action: self.fallback_action,
            director_note: self.director_note,
            board_post_id: self.board_post_id,
            merged_into_id: self.merged_into_id,
            subscriber_member_ids: Vec::new(),
            answer_options,
            answer_text: self.answer_text,
            answered_by: self.answered_by,
            answered_at: self.answered_at,
            answer_delivered_at: self.answer_delivered_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}
