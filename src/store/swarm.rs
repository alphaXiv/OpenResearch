use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use diesel::OptionalExtension;
use serde_json::Value;

use super::schema::{
    chat_sessions, chat_turns, swarm_members, swarm_mentions, swarm_posts, swarm_run_posts,
    swarms,
};
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmAgentConfig {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_level: Option<String>,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarm {
    pub id: String,
    pub project_id: String,
    pub session_id: String,
    pub title: String,
    pub goal: String,
    pub status: String,
    pub config: SwarmConfig,
    pub user_last_read_post_id: i64,
    pub started_at: i64,
    pub ends_at: Option<i64>,
    pub ended_at: Option<i64>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredSwarmMember {
    pub id: String,
    pub swarm_id: String,
    pub session_id: String,
    pub name: String,
    pub shape: String,
    pub tone: String,
    pub harness: String,
    pub profile_id: Option<String>,
    pub model: String,
    pub reasoning_level: Option<String>,
    pub status_line: String,
    pub last_read_post_id: i64,
    pub last_woken_post_id: i64,
    pub review_count: i64,
    pub last_reviewed_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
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
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct SwarmProvider {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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

#[derive(Queryable, Selectable)]
#[diesel(table_name = swarms, check_for_backend(diesel::sqlite::Sqlite))]
struct SwarmRow {
    id: String,
    project_id: String,
    session_id: String,
    title: String,
    goal: String,
    status: String,
    config_json: Value,
    user_last_read_post_id: i64,
    started_at: i64,
    ends_at: Option<i64>,
    ended_at: Option<i64>,
    stop_reason: Option<String>,
    created_at: i64,
    updated_at: i64,
    companion_session_id: Option<String>,
    companion_last_read_post_id: i64,
    checkin_interval_ms: Option<i64>,
    checkin_paused: bool,
    next_checkin_at: Option<i64>,
    last_checkin_at: Option<i64>,
}

impl From<SwarmRow> for StoredSwarm {
    fn from(row: SwarmRow) -> Self {
        Self {
            id: row.id,
            project_id: row.project_id,
            session_id: row.session_id,
            title: row.title,
            goal: row.goal,
            status: row.status,
            config: serde_json::from_value(row.config_json).unwrap_or_default(),
            user_last_read_post_id: row.user_last_read_post_id,
            started_at: row.started_at,
            ends_at: row.ends_at,
            ended_at: row.ended_at,
            stop_reason: row.stop_reason,
            created_at: row.created_at,
            updated_at: row.updated_at,
            companion_session_id: row.companion_session_id,
            companion_last_read_post_id: row.companion_last_read_post_id,
            checkin_interval_ms: row.checkin_interval_ms,
            checkin_paused: row.checkin_paused,
            next_checkin_at: row.next_checkin_at,
            last_checkin_at: row.last_checkin_at,
        }
    }
}

#[derive(QueryableByName)]
struct MemberRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    swarm_id: String,
    #[diesel(sql_type = Text)]
    session_id: String,
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Text)]
    shape: String,
    #[diesel(sql_type = Text)]
    tone: String,
    #[diesel(sql_type = Text)]
    harness: String,
    #[diesel(sql_type = Nullable<Text>)]
    profile_id: Option<String>,
    #[diesel(sql_type = Text)]
    model: String,
    #[diesel(sql_type = Nullable<Text>)]
    reasoning_level: Option<String>,
    #[diesel(sql_type = Text)]
    status_line: String,
    #[diesel(sql_type = BigInt)]
    last_read_post_id: i64,
    #[diesel(sql_type = BigInt)]
    last_woken_post_id: i64,
    #[diesel(sql_type = BigInt)]
    review_count: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    last_reviewed_at: Option<i64>,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
}

impl From<MemberRow> for StoredSwarmMember {
    fn from(row: MemberRow) -> Self {
        Self {
            id: row.id,
            swarm_id: row.swarm_id,
            session_id: row.session_id,
            name: row.name,
            shape: row.shape,
            tone: row.tone,
            harness: row.harness,
            profile_id: row.profile_id,
            model: row.model,
            reasoning_level: row.reasoning_level,
            status_line: row.status_line,
            last_read_post_id: row.last_read_post_id,
            last_woken_post_id: row.last_woken_post_id,
            review_count: row.review_count,
            last_reviewed_at: row.last_reviewed_at,
            created_at: row.created_at,
        }
    }
}

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = swarm_posts, check_for_backend(diesel::sqlite::Sqlite))]
struct PostRow {
    id: i64,
    swarm_id: String,
    author_kind: String,
    author_member_id: Option<String>,
    reply_to_post_id: Option<i64>,
    body: String,
    meta_json: Option<Value>,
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
            meta: row
                .meta_json
                .and_then(|raw| serde_json::from_value::<SwarmPostMeta>(raw).ok()),
            mentions: Vec::new(),
            created_at: row.created_at,
        }
    }
}

#[derive(QueryableByName)]
struct SwarmId {
    #[diesel(sql_type = Text)]
    swarm_id: String,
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

fn bump(sql: &str, id: &str, post_id: i64, conn: &mut SqliteConnection) -> Result<()> {
    diesel::sql_query(sql)
        .bind::<Text, _>(id)
        .bind::<BigInt, _>(post_id)
        .execute(conn)?;
    Ok(())
}

impl Store {
    pub fn create_swarm(&self, swarm: &StoredSwarm, members: &[StoredSwarmMember]) -> Result<()> {
        let tx = self.begin()?;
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
        for member in members {
            diesel::insert_into(swarm_members::table)
                .values((
                    swarm_members::id.eq(&member.id),
                    swarm_members::swarm_id.eq(&member.swarm_id),
                    swarm_members::session_id.eq(&member.session_id),
                    swarm_members::name.eq(&member.name),
                    swarm_members::shape.eq(&member.shape),
                    swarm_members::tone.eq(&member.tone),
                    swarm_members::harness.eq(&member.harness),
                    swarm_members::profile_id.eq(&member.profile_id),
                    swarm_members::model.eq(&member.model),
                    swarm_members::reasoning_level.eq(&member.reasoning_level),
                    swarm_members::status_line.eq(&member.status_line),
                    swarm_members::last_read_post_id.eq(member.last_read_post_id),
                    swarm_members::last_woken_post_id.eq(member.last_woken_post_id),
                    swarm_members::review_count.eq(member.review_count),
                    swarm_members::last_reviewed_at.eq(member.last_reviewed_at),
                    swarm_members::created_at.eq(member.created_at),
                ))
                .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn get_swarm(&self, swarm_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::id.eq(swarm_id))
            .select(SwarmRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(StoredSwarm::from))
    }

    pub fn get_swarm_by_session(&self, session_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::session_id.eq(session_id))
            .select(SwarmRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(StoredSwarm::from))
    }

    pub fn get_swarm_by_companion_session(&self, session_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::companion_session_id.eq(session_id))
            .select(SwarmRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(StoredSwarm::from))
    }

    pub fn set_swarm_companion_session(&self, swarm_id: &str, session_id: &str) -> Result<()> {
        diesel::update(swarms::table.filter(swarms::id.eq(swarm_id)))
            .set((
                swarms::companion_session_id.eq(session_id),
                swarms::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn mark_swarm_companion_read(&self, swarm_id: &str, post_id: i64) -> Result<()> {
        bump(
            "UPDATE swarms SET companion_last_read_post_id = MAX(companion_last_read_post_id, ?2) WHERE id = ?1",
            swarm_id,
            post_id,
            &mut self.conn(),
        )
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
        let rows = swarms::table
            .filter(swarms::project_id.eq(project_id))
            .order(swarms::updated_at.desc())
            .select(SwarmRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredSwarm::from).collect())
    }

    pub fn list_active_swarms(&self) -> Result<Vec<StoredSwarm>> {
        let rows = swarms::table
            .filter(swarms::status.eq("running"))
            .order(swarms::created_at.asc())
            .select(SwarmRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredSwarm::from).collect())
    }

    pub fn list_ended_swarms_since(&self, since_ms: i64) -> Result<Vec<StoredSwarm>> {
        let rows = swarms::table
            .filter(swarms::status.ne("running"))
            .filter(
                diesel::dsl::sql::<Bool>("COALESCE(ended_at, updated_at) >= ")
                    .bind::<BigInt, _>(since_ms),
            )
            .order(swarms::updated_at.desc())
            .select(SwarmRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredSwarm::from).collect())
    }

    pub fn list_swarm_members(&self, swarm_id: &str) -> Result<Vec<StoredSwarmMember>> {
        let rows = diesel::sql_query(format!(
            "SELECT {SWARM_MEMBER_COLS} FROM {SWARM_MEMBER_FROM} WHERE m.swarm_id = ?1 ORDER BY m.created_at ASC, m.name ASC"
        ))
        .bind::<Text, _>(swarm_id)
        .load::<MemberRow>(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredSwarmMember::from).collect())
    }

    pub fn get_swarm_member_by_session(
        &self,
        session_id: &str,
    ) -> Result<Option<StoredSwarmMember>> {
        Ok(diesel::sql_query(format!(
            "SELECT {SWARM_MEMBER_COLS} FROM {SWARM_MEMBER_FROM} WHERE m.session_id = ?1"
        ))
        .bind::<Text, _>(session_id)
        .get_result::<MemberRow>(&mut *self.conn())
        .optional()?
        .map(StoredSwarmMember::from))
    }

    pub fn swarm_id_of_session(&self, session_id: &str) -> Result<Option<String>> {
        Ok(diesel::sql_query(
            "SELECT swarm_id FROM swarm_members WHERE session_id = ?1
             UNION ALL SELECT id FROM swarms WHERE companion_session_id = ?1
             LIMIT 1",
        )
        .bind::<Text, _>(session_id)
        .get_result::<SwarmId>(&mut *self.conn())
        .optional()?
        .map(|row| row.swarm_id))
    }

    pub fn update_swarm_status(
        &self,
        swarm_id: &str,
        status: &str,
        stop_reason: Option<&str>,
    ) -> Result<bool> {
        let now = now_ms();
        let changed = if status == "running" {
            diesel::update(swarms::table.filter(swarms::id.eq(swarm_id)))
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
        let changed = diesel::update(swarms::table.filter(swarms::id.eq(swarm_id)))
            .set((swarms::ends_at.eq(ends_at), swarms::updated_at.eq(now_ms())))
            .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn update_swarm_config(&self, swarm_id: &str, config: &SwarmConfig) -> Result<bool> {
        let changed = diesel::update(swarms::table.filter(swarms::id.eq(swarm_id)))
            .set((
                swarms::config_json.eq(serde_json::to_value(config)?),
                swarms::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn mark_swarm_user_read(&self, swarm_id: &str, post_id: i64) -> Result<()> {
        bump(
            "UPDATE swarms SET user_last_read_post_id = MAX(user_last_read_post_id, ?2) WHERE id = ?1",
            swarm_id,
            post_id,
            &mut self.conn(),
        )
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
        let tx = self.begin()?;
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
                    swarm_mentions::swarm_id.eq(swarm_id),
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
            bump(
                "UPDATE swarms SET user_last_read_post_id = MAX(user_last_read_post_id, ?2) WHERE id = ?1",
                swarm_id,
                post_id,
                &mut self.conn(),
            )?;
        }
        diesel::update(swarms::table.filter(swarms::id.eq(swarm_id)))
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
            .filter(swarm_mentions::swarm_id.eq(swarm_id))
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
        bump(
            "UPDATE swarm_members SET last_read_post_id = MAX(last_read_post_id, ?2) WHERE id = ?1",
            member_id,
            post_id,
            &mut self.conn(),
        )
    }

    pub fn mark_member_woken(&self, member_id: &str, post_id: i64) -> Result<()> {
        bump(
            "UPDATE swarm_members SET last_woken_post_id = MAX(last_woken_post_id, ?2) WHERE id = ?1",
            member_id,
            post_id,
            &mut self.conn(),
        )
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
        diesel::update(swarm_members::table.filter(swarm_members::id.eq(member_id)))
            .set(swarm_members::status_line.eq(status_line))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn record_member_review_assignment(&self, member_id: &str) -> Result<()> {
        diesel::update(swarm_members::table.filter(swarm_members::id.eq(member_id)))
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
            swarm_run_posts::table
                .filter(swarm_run_posts::swarm_id.eq(swarm_id))
                .filter(swarm_run_posts::run_id.eq(run_id))
                .filter(swarm_run_posts::phase.eq(phase)),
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
}
