use super::schema::{chat_sessions, swarm_members, swarms};
use super::{schema, Store};
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use system::error::{Context, Result};

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = schema::chat_sessions, check_for_backend(diesel::sqlite::Sqlite))]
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

#[diesel::dsl::auto_type]
pub fn top_level_chat() -> _ {
    let members: diesel::dsl::Select<swarm_members::table, swarm_members::session_id> =
        swarm_members::table.select(swarm_members::session_id);
    let companions: diesel::dsl::Select<
        diesel::dsl::Filter<swarms::table, diesel::dsl::IsNotNull<swarms::companion_session_id>>,
        swarms::companion_session_id,
    > = swarms::table
        .filter(swarms::companion_session_id.is_not_null())
        .select(swarms::companion_session_id);
    chat_sessions::side_parent_session_id
        .is_null()
        .and(chat_sessions::delegate_parent_id.is_null())
        .and(chat_sessions::id.ne_all(members))
        .and(chat_sessions::id.nullable().ne_all(companions))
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

impl Store {
    pub fn update_chat_session<'a, V>(&self, id: &'a str, changes: V) -> Result<()>
    where
        V: AsChangeset<Target = schema::chat_sessions::table>,
        diesel::dsl::Update<diesel::dsl::Find<schema::chat_sessions::table, &'a str>, V>:
            diesel::query_builder::AsQuery
                + diesel::query_dsl::methods::ExecuteDsl<SqliteConnection>,
    {
        diesel::update(schema::chat_sessions::table.find(id))
            .set(changes)
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn get_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        Ok(chat_sessions::table
            .find(id)
            .select(StoredChatSession::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn list_chat_sessions_by_project(
        &self,
        project_id: &str,
    ) -> Result<Vec<StoredChatSession>> {
        Ok(chat_sessions::table
            .filter(chat_sessions::project_id.eq(project_id))
            .order(chat_sessions::updated_at.desc())
            .select(StoredChatSession::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn chat_worktree_owner(&self, id: &str) -> Result<String> {
        store_sql::ancestors(
            chat_sessions::id,
            chat_sessions::side_parent_session_id,
            id,
            true,
        )
        .load::<(String, i64)>(&mut *self.conn())?
        .into_iter()
        .max_by_key(|(_, depth)| *depth)
        .map(|(id, _)| id)
        .ok_or_else(|| diesel::result::Error::NotFound.into())
    }

    pub fn native_session_ids(&self, harness: &agents_contract::Harness) -> Result<Vec<String>> {
        use schema::{chat_messages, chat_sessions};
        let mut ids: Vec<String> = chat_sessions::table
            .filter(chat_sessions::harness.eq(harness))
            .select(chat_sessions::native_session_id)
            .load::<Option<String>>(&mut *self.conn())?
            .into_iter()
            .flatten()
            .collect();
        let messages: Vec<(Option<String>, Option<String>)> = chat_messages::table
            .inner_join(chat_sessions::table)
            .filter(chat_sessions::harness.eq(harness))
            .select((
                chat_messages::base_native_session_id,
                chat_messages::result_native_session_id,
            ))
            .load(&mut *self.conn())?;
        for (base, result) in messages {
            ids.extend(base);
            ids.extend(result);
        }
        Ok(ids)
    }

    pub fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>> {
        Ok(chat_sessions::table
            .select((chat_sessions::id, chat_sessions::project_id))
            .load(&mut *self.conn())?)
    }

    pub fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>> {
        chat_sessions::table
            .find(session_id)
            .select(chat_sessions::project_move)
            .first::<Option<serde_json::Value>>(&mut *self.conn())
            .optional()?
            .flatten()
            .map(serde_json::from_value)
            .transpose()
            .context("internal: a chat's pending project move in the store is malformed")
    }

    pub fn delegation(&self, id: &str) -> Result<Delegation> {
        let mut conn = self.conn();
        let (depth, row) = conn.transaction(|conn| {
            let depth = store_sql::ancestors(
                chat_sessions::id,
                chat_sessions::delegate_parent_id,
                id,
                false,
            )
            .load::<(String, i64)>(conn)?
            .into_iter()
            .map(|(_, depth)| depth)
            .max();
            let row = chat_sessions::table
                .find(id)
                .select((
                    chat_sessions::delegate_parent_id,
                    chat_sessions::may_delegate,
                ))
                .first::<(Option<String>, Option<bool>)>(conn)
                .optional()?;
            diesel::QueryResult::Ok((depth, row))
        })?;
        let parent = row.as_ref().and_then(|(parent, _)| parent.clone());
        let may_delegate = match &row {
            Some((Some(_), may_delegate)) => may_delegate.unwrap_or(true),
            _ => true,
        };
        Ok(Delegation {
            depth: u32::try_from(depth.unwrap_or(0))?,
            parent,
            may_delegate,
        })
    }
}
