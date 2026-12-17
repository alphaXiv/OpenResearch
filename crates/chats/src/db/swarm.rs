use super::swarm_rows::{swarm_member_rows, StoredSwarm, StoredSwarmMember, SwarmConfig};
use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use diesel::sqlite::Sqlite;
use diesel::OptionalExtension;
use serde::{Deserialize, Serialize};
use store::rows::Lossy;
use store::schema::{
    chat_sessions, chat_turns, swarm_members, swarm_mentions, swarm_posts,
    swarm_question_subscribers, swarm_questions, swarm_run_posts, swarms,
};
use system::error::{Context, Result};
use system::now_ms;
use system::usage::Cost;

#[derive(schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SwarmQuestionStatus {
    Open,
    Answered,
    Dismissed,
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

impl ChatsDb<'_> {
    pub fn create_swarm(self, swarm: &StoredSwarm, members: &[StoredSwarmMember]) -> Result<()> {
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

    pub fn get_swarm_by_session(self, session_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::session_id.eq(session_id))
            .select(StoredSwarm::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn get_swarm_by_companion_session(self, session_id: &str) -> Result<Option<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::companion_session_id.eq(session_id))
            .select(StoredSwarm::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn set_swarm_companion_session(self, swarm_id: &str, session_id: &str) -> Result<()> {
        diesel::update(swarms::table.find(swarm_id))
            .set((
                swarms::companion_session_id.eq(session_id),
                swarms::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn mark_swarm_companion_read(self, swarm_id: &str, post_id: i64) -> Result<()> {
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
        self,
        swarm_id: &str,
        interval_ms: Option<i64>,
        paused: bool,
        next_checkin_at: Option<i64>,
        last_checkin_at: Option<i64>,
    ) -> Result<()> {
        diesel::update(swarms::table.find(swarm_id))
            .set((
                swarms::checkin_interval_ms.eq(interval_ms),
                swarms::checkin_paused.eq(paused),
                swarms::next_checkin_at.eq(next_checkin_at),
                last_checkin_at.map(|at| swarms::last_checkin_at.eq(at)),
                swarms::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn pull_swarm_checkin_earlier(
        self,
        swarm_id: &str,
        interval_ms: i64,
        desired_at: i64,
    ) -> Result<bool> {
        let changed = diesel::update(
            swarms::table
                .find(swarm_id)
                .filter(swarms::status.eq("running"))
                .filter(swarms::checkin_paused.eq(false))
                .filter(
                    swarms::next_checkin_at
                        .is_null()
                        .or(swarms::next_checkin_at.gt(desired_at)),
                ),
        )
        .set((
            swarms::checkin_interval_ms.eq(store_sql::coalesce(
                swarms::checkin_interval_ms,
                interval_ms,
            )
            .nullable()),
            swarms::next_checkin_at.eq(desired_at),
            swarms::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn list_project_swarms(self, project_id: &str) -> Result<Vec<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::project_id.eq(project_id))
            .order(swarms::updated_at.desc())
            .select(StoredSwarm::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_active_swarms(self) -> Result<Vec<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::status.eq("running"))
            .order(swarms::created_at.asc())
            .select(StoredSwarm::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_ended_swarms_since(self, since_ms: i64) -> Result<Vec<StoredSwarm>> {
        Ok(swarms::table
            .filter(swarms::status.ne("running"))
            .filter(store_sql::coalesce(swarms::ended_at, swarms::updated_at).ge(since_ms))
            .order(swarms::updated_at.desc())
            .select(StoredSwarm::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_ended_swarms_with_undelivered_director_answers(self) -> Result<Vec<StoredSwarm>> {
        use diesel::dsl::exists;
        use swarm_question_subscribers as s;
        use swarm_questions as q;
        Ok(swarms::table
            .filter(swarms::status.ne("running"))
            .filter(exists(
                q::table
                    .filter(q::swarm_id.eq(swarms::id))
                    .filter(q::status.eq("answered"))
                    .filter(
                        q::asker_kind
                            .eq("director")
                            .and(q::answer_delivered_at.is_null())
                            .or(exists(
                                s::table
                                    .filter(s::question_id.eq(q::id))
                                    .filter(s::member_id.eq(DIRECTOR_SUBSCRIBER_ID))
                                    .filter(s::delivered_at.is_null()),
                            )),
                    ),
            ))
            .order(swarms::updated_at.desc())
            .select(StoredSwarm::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn list_swarm_members(self, swarm_id: &str) -> Result<Vec<StoredSwarmMember>> {
        Ok(swarm_member_rows()
            .filter(swarm_members::swarm_id.eq(swarm_id))
            .order((swarm_members::created_at.asc(), swarm_members::name.asc()))
            .load(&mut *self.conn())?)
    }

    pub fn swarm_id_of_session(self, session_id: &str) -> Result<Option<String>> {
        if let Some(id) = swarm_members::table
            .filter(swarm_members::session_id.eq(session_id))
            .select(swarm_members::swarm_id)
            .first(&mut *self.conn())
            .optional()?
        {
            return Ok(Some(id));
        }
        Ok(swarms::table
            .filter(swarms::companion_session_id.eq(session_id))
            .select(swarms::id)
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn update_swarm_status(
        self,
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
            diesel::update(swarms::table.find(swarm_id))
                .set((
                    swarms::status.eq(status),
                    ended_at.map(|at| swarms::ended_at.eq(at)),
                    stop_reason.map(|reason| swarms::stop_reason.eq(reason)),
                    swarms::updated_at.eq(now),
                ))
                .execute(&mut *self.conn())?
        };
        Ok(changed > 0)
    }

    pub fn update_swarm_ends_at(self, swarm_id: &str, ends_at: Option<i64>) -> Result<bool> {
        let changed = diesel::update(swarms::table.find(swarm_id))
            .set((swarms::ends_at.eq(ends_at), swarms::updated_at.eq(now_ms())))
            .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn update_swarm_config(self, swarm_id: &str, config: &SwarmConfig) -> Result<bool> {
        let changed = diesel::update(swarms::table.find(swarm_id))
            .set((
                swarms::config_json.eq(serde_json::to_value(config)?),
                swarms::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn mark_swarm_user_read(self, swarm_id: &str, post_id: i64) -> Result<()> {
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
        self,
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
            let previous = swarm_posts::table
                .filter(swarm_posts::swarm_id.eq(swarm_id))
                .filter(swarm_posts::id.lt(post_id))
                .select(diesel::dsl::max(swarm_posts::id))
                .single_value();
            diesel::update(
                swarm_members::table
                    .find(member_id)
                    .filter(swarm_members::last_read_post_id.ge(store_sql::coalesce(previous, 0))),
            )
            .set(swarm_members::last_read_post_id.eq(post_id))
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
        self,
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
        self,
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

    fn attach_swarm_mentions(self, swarm_id: &str, posts: &mut [StoredSwarmPost]) -> Result<()> {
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

    pub fn get_swarm_post(self, swarm_id: &str, post_id: i64) -> Result<Option<StoredSwarmPost>> {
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

    pub fn mark_member_read(self, member_id: &str, post_id: i64) -> Result<()> {
        diesel::update(
            swarm_members::table
                .find(member_id)
                .filter(swarm_members::last_read_post_id.lt(post_id)),
        )
        .set(swarm_members::last_read_post_id.eq(post_id))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn mark_member_woken(self, member_id: &str, post_id: i64) -> Result<()> {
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
        self,
        swarm_id: &str,
        kind: &str,
        member_id: Option<&str>,
    ) -> Result<Vec<StoredSwarmPost>> {
        use diesel::sqlite::expression::dsl::json_extract_string;
        let mut query = swarm_posts::table
            .filter(swarm_posts::swarm_id.eq(swarm_id))
            .filter(swarm_posts::author_kind.eq("system"))
            .filter(json_extract_string(swarm_posts::meta_json, "$.kind").eq(kind))
            .select(PostRow::as_select())
            .into_boxed();
        if let Some(member_id) = member_id {
            query = query.filter(
                json_extract_string(swarm_posts::meta_json, "$.ownerMemberId").eq(member_id),
            );
        }
        let rows = query.order(swarm_posts::id.asc()).load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredSwarmPost::from).collect())
    }

    pub fn provider_served_turn_since(self, provider: &SwarmProvider, since: i64) -> Result<bool> {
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

    pub fn update_member_status(self, member_id: &str, status_line: &str) -> Result<()> {
        diesel::update(swarm_members::table.find(member_id))
            .set(swarm_members::status_line.eq(status_line))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn record_member_review_assignment(self, member_id: &str) -> Result<()> {
        diesel::update(swarm_members::table.find(member_id))
            .set((
                swarm_members::review_count.eq(swarm_members::review_count + 1),
                swarm_members::last_reviewed_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn pending_member_mentions(
        self,
        swarm_id: &str,
        member: &StoredSwarmMember,
    ) -> Result<Vec<StoredSwarmPost>> {
        let watermark = member.last_read_post_id.max(member.last_woken_post_id);
        let name_lower = member.name.to_ascii_lowercase();
        let rows = swarm_posts::table
            .inner_join(swarm_mentions::table)
            .filter(swarm_posts::swarm_id.eq(swarm_id))
            .filter(swarm_posts::id.gt(watermark))
            .filter(swarm_mentions::target.eq_any([name_lower.as_str(), "all"]))
            .filter(
                swarm_posts::author_member_id
                    .is_null()
                    .or(swarm_posts::author_member_id.ne(&member.id)),
            )
            .select(PostRow::as_select())
            .distinct()
            .order(swarm_posts::id.asc())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredSwarmPost::from).collect())
    }

    pub fn has_swarm_run_post(self, swarm_id: &str, run_id: &str, phase: &str) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            swarm_run_posts::table.find((swarm_id, run_id, phase)),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn record_swarm_run_post(
        self,
        swarm_id: &str,
        run_id: &str,
        phase: &str,
        post_id: i64,
    ) -> Result<bool> {
        let inserted = diesel::insert_into(swarm_run_posts::table)
            .values(swarms::table.filter(swarms::id.eq(swarm_id)).select((
                swarms::id,
                run_id.into_sql::<Text>(),
                phase.into_sql::<Text>(),
                post_id.into_sql::<BigInt>(),
            )))
            .into_columns((
                swarm_run_posts::swarm_id,
                swarm_run_posts::run_id,
                swarm_run_posts::phase,
                swarm_run_posts::post_id,
            ))
            .on_conflict_do_nothing()
            .execute(&mut *self.conn())?;
        Ok(inserted > 0)
    }

    pub fn swarm_chat_costs(
        self,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<(SwarmProvider, Cost)>> {
        use store::schema::{chat_usage_executions as u, chat_usage_samples as s};
        let late = format!("codex-late:{session_id}:");
        let after_late = format!("codex-late:{session_id};");
        let Some((chat_harness, chat_profile)) = chat_sessions::table
            .find(session_id)
            .select((chat_sessions::harness, chat_sessions::profile_id))
            .first::<(String, Option<String>)>(&mut *self.conn())
            .optional()?
        else {
            return Ok(Vec::new());
        };
        let mut samples: Vec<(String, Option<String>, Option<i64>)> = chat_turns::table
            .inner_join(u::table.on(u::turn_id.eq(chat_turns::id)))
            .inner_join(s::table.on(s::execution_id.eq(u::execution_id)))
            .filter(chat_turns::session_id.eq(session_id))
            .filter(chat_turns::created_at.ge(since))
            .filter(s::cost_micros.is_not_null())
            .select((s::harness, s::cost_currency, s::cost_micros))
            .load(&mut *self.conn())?;
        samples.extend(
            u::table
                .inner_join(s::table.on(s::execution_id.eq(u::execution_id)))
                .filter(u::turn_id.ge(&late))
                .filter(u::turn_id.lt(&after_late))
                .filter(s::recorded_at.ge(since))
                .filter(s::cost_micros.is_not_null())
                .select((s::harness, s::cost_currency, s::cost_micros))
                .load::<(String, Option<String>, Option<i64>)>(&mut *self.conn())?,
        );
        let mut totals =
            std::collections::BTreeMap::<(String, Option<String>, Option<String>), i64>::new();
        for (harness, currency, micros) in samples {
            let profile = (harness == chat_harness)
                .then(|| chat_profile.clone())
                .flatten();
            let total = totals.entry((harness, profile, currency)).or_default();
            *total = total
                .checked_add(micros.unwrap_or_default())
                .context("Swarm spend overflowed while adding usage costs.")?;
        }
        totals
            .into_iter()
            .map(|((harness, profile, currency), micros)| {
                let currency = currency.with_context(|| {
                    format!("A {harness} usage sample in chat {session_id} has a cost without a currency.")
                })?;
                Ok((
                    SwarmProvider { harness, profile },
                    Cost {
                        currency,
                        micros: micros as u64,
                    },
                ))
            })
            .collect()
    }

    pub fn create_swarm_question(
        self,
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
        let next_num: i64 = swarm_questions::table
            .filter(store_sql::glob("q[0-9]*", swarm_questions::id))
            .select(
                store_sql::coalesce(
                    diesel::dsl::max(
                        store_sql::substr_from(swarm_questions::id, 2).fallible_cast::<BigInt>(),
                    ),
                    0,
                ) + 1,
            )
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
        self,
        swarm_id: &str,
        question_id: &str,
    ) -> Result<Option<StoredSwarmQuestion>> {
        let mut question = self.question(swarm_id, question_id)?;
        if let Some(ref mut item) = question {
            self.attach_swarm_question_subscribers(swarm_id, std::slice::from_mut(item))?;
        }
        Ok(question)
    }

    pub fn list_swarm_questions(self, swarm_id: &str) -> Result<Vec<StoredSwarmQuestion>> {
        let mut questions = self.questions(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(swarm_id))
                .into_boxed(),
        )?;
        self.attach_swarm_question_subscribers(swarm_id, &mut questions)?;
        Ok(questions)
    }

    pub fn list_open_swarm_questions(
        self,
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
        self,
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
        self,
        swarm_id: &str,
        question_id: &str,
        note: Option<&str>,
        dismissed_by: &str,
        asker_already_knows: bool,
    ) -> Result<bool> {
        let now = now_ms();
        let tx = self.begin_immediate()?;
        let changed = diesel::update(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(swarm_id))
                .filter(swarm_questions::id.eq(question_id))
                .filter(swarm_questions::status.eq("open")),
        )
        .set((
            swarm_questions::status.eq("dismissed"),
            note.map(|note| swarm_questions::answer_text.eq(note)),
            swarm_questions::answered_by.eq(dismissed_by),
            swarm_questions::answered_at.eq(now),
            swarm_questions::answer_delivered_at.eq(asker_already_knows.then_some(now)),
            swarm_questions::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        if changed > 0 {
            self.touch_swarm(swarm_id, now)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn end_swarm_and_dismiss_questions(
        self,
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
        diesel::update(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(swarm_id))
                .filter(swarm_questions::status.eq("open")),
        )
        .set((
            swarm_questions::status.eq("dismissed"),
            swarm_questions::answer_text.eq(store_sql::coalesce(
                swarm_questions::answer_text,
                reason,
            )
            .nullable()),
            swarm_questions::answered_by.eq("system"),
            swarm_questions::answered_at.eq(now),
            swarm_questions::answer_delivered_at.eq(now),
            swarm_questions::updated_at.eq(now),
        ))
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
        self,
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
        let changed = diesel::update(
            swarm_questions::table
                .filter(swarm_questions::swarm_id.eq(swarm_id))
                .filter(swarm_questions::id.eq(question_id))
                .filter(swarm_questions::status.eq("open"))
                .filter(swarm_questions::audience.eq("director")),
        )
        .set((
            swarm_questions::audience.eq("operator"),
            director_note.map(|note| swarm_questions::director_note.eq(note)),
            options_json.map(|options| swarm_questions::options_json.eq(options)),
            multi_select.map(|multi| swarm_questions::multi_select.eq(multi)),
            swarm_questions::board_post_id.eq(store_sql::coalesce(
                swarm_questions::board_post_id,
                board_post_id,
            )
            .nullable()),
            swarm_questions::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        if changed > 0 {
            self.touch_swarm(swarm_id, now)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn dedupe_swarm_question(
        self,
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
        self,
        swarm_id: &str,
    ) -> Result<Vec<StoredSwarmQuestion>> {
        use swarm_question_subscribers as s;
        use swarm_questions as q;
        let rows: Vec<QuestionRow> = q::table
            .filter(q::swarm_id.eq(swarm_id))
            .filter(
                q::status
                    .eq("answered")
                    .or(q::status.eq("dismissed").and(q::merged_into_id.is_null())),
            )
            .filter(
                q::answer_delivered_at.is_null().or(diesel::dsl::exists(
                    s::table
                        .filter(s::question_id.eq(q::id))
                        .filter(s::delivered_at.is_null()),
                )),
            )
            .order((q::answered_at.asc(), q::id.asc()))
            .select(QuestionRow::as_select())
            .load(&mut *self.conn())?;
        let mut questions = rows
            .into_iter()
            .map(QuestionRow::into_question)
            .collect::<Result<Vec<_>>>()?;
        self.attach_swarm_question_subscribers(swarm_id, &mut questions)?;
        Ok(questions)
    }

    pub fn list_undelivered_question_subscribers(
        self,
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

    pub fn mark_question_answer_delivered(self, swarm_id: &str, question_id: &str) -> Result<()> {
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
        self,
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
        self,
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

    fn question(self, swarm_id: &str, question_id: &str) -> Result<Option<StoredSwarmQuestion>> {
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
        self,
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
        self,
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

    fn touch_swarm(self, swarm_id: &str, now: i64) -> Result<()> {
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
