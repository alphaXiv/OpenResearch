use super::rows::IdRow;
use super::{schema, Store};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use serde::{Deserialize, Serialize};
use system::error::{Context, Result};
use system::now_ms;

#[derive(Debug, Clone, Queryable, QueryableByName, Selectable)]
#[diesel(table_name = schema::chat_sessions, check_for_backend(diesel::sqlite::Sqlite))]
pub struct StoredChatSession {
    pub profile_id: Option<String>,
    pub id: String,
    pub project_id: String,
    pub harness: String,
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

pub const TOP_LEVEL_CHATS: &str = "side_parent_session_id IS NULL
     AND delegate_parent_id IS NULL
     AND id NOT IN (SELECT session_id FROM swarm_members)
     AND id NOT IN (SELECT companion_session_id FROM swarms WHERE companion_session_id IS NOT NULL)";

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
        use schema::chat_sessions;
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
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .filter(chat_sessions::project_id.eq(project_id))
            .order(chat_sessions::updated_at.desc())
            .select(StoredChatSession::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn chat_worktree_owner(&self, id: &str) -> Result<String> {
        Ok(diesel::sql_query(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT parent.id, chain.depth + 1 FROM chain
                 JOIN chat_sessions side ON side.id = chain.id
                 JOIN chat_sessions parent ON parent.id = side.side_parent_session_id
             )
             SELECT id FROM chain ORDER BY depth DESC LIMIT 1",
        )
        .bind::<Text, _>(id)
        .get_result::<IdRow>(&mut *self.conn())?
        .id)
    }

    pub fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>> {
        use schema::chat_sessions;
        Ok(chat_sessions::table
            .select((chat_sessions::id, chat_sessions::project_id))
            .load(&mut *self.conn())?)
    }

    pub fn set_chat_project_move(
        &self,
        session_id: &str,
        name: &str,
        path: &str,
        proposal: Option<&str>,
        scratch: Option<bool>,
    ) -> Result<i64> {
        use std::sync::atomic::{AtomicI64, Ordering};
        static LAST: AtomicI64 = AtomicI64::new(0);
        let requested_at = loop {
            let last = LAST.load(Ordering::SeqCst);
            let next = now_ms().max(last + 1);
            if LAST
                .compare_exchange(last, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break next;
            }
        };
        self.update_chat_session(
            session_id,
            schema::chat_sessions::project_move.eq(serde_json::to_value(ChatProjectMove {
                name: name.to_string(),
                path: path.to_string(),
                proposal: proposal.map(str::to_string),
                requested_at,
                scratch,
            })?),
        )?;
        Ok(requested_at)
    }

    pub fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>> {
        use schema::chat_sessions;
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
        #[derive(QueryableByName)]
        struct Chain {
            #[diesel(sql_type = BigInt)]
            depth: i64,
            #[diesel(sql_type = Nullable<Text>)]
            parent: Option<String>,
            #[diesel(sql_type = Bool)]
            may_delegate: bool,
        }
        let chain = diesel::sql_query(
            "WITH RECURSIVE chain(id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT d.delegate_parent_id, chain.depth + 1 FROM chain
                 JOIN chat_sessions d ON d.id = chain.id AND d.delegate_parent_id IS NOT NULL
             )
             SELECT (SELECT MAX(depth) FROM chain) AS depth, d.delegate_parent_id AS parent,
                    CASE WHEN d.delegate_parent_id IS NULL THEN 1
                         ELSE COALESCE(d.may_delegate, 1) END AS may_delegate
             FROM (SELECT 1) LEFT JOIN chat_sessions d ON d.id = ?1",
        )
        .bind::<Text, _>(id)
        .get_result::<Chain>(&mut *self.conn())?;
        Ok(Delegation {
            depth: u32::try_from(chain.depth)?,
            parent: chain.parent,
            may_delegate: chain.may_delegate,
        })
    }
}
