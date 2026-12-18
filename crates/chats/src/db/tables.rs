use super::schema::{chat_sessions, chat_steer_receipts, swarm_members, swarms};
use diesel::dsl::{count_star, max};
use diesel::prelude::*;
use diesel::query_dsl::methods::LoadQuery;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use std::collections::{HashMap, HashSet};
use store::{ChatProjectMove, Delegation, Store, StoredChatSession, WorkingChat};
use store_sql::{fragment, Fragment};
use system::error::{anyhow, Context, Result};
use turns::db::TurnState;

#[derive(Queryable, Selectable)]
#[diesel(table_name = chat_sessions, check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct ChatRow {
    profile_id: Option<String>,
    id: String,
    project_id: String,
    harness: agents::Harness,
    title: Option<String>,
    title_source: Option<String>,
    model: Option<String>,
    service_tier: Option<String>,
    permission_mode: Option<String>,
    plan_mode: bool,
    reasoning_level: Option<String>,
    archived: bool,
    goal: Option<String>,
    side_parent_session_id: Option<String>,
    side_parent_leaf_id: Option<String>,
    created_at: i64,
    updated_at: i64,
}

fn stored(row: ChatRow, turn: TurnState) -> StoredChatSession {
    let ChatRow {
        profile_id,
        id,
        project_id,
        harness,
        title,
        title_source,
        model,
        service_tier,
        permission_mode,
        plan_mode,
        reasoning_level,
        archived,
        goal,
        side_parent_session_id,
        side_parent_leaf_id,
        created_at,
        updated_at,
    } = row;
    let TurnState {
        native_session_id,
        native_fork_at,
        plan_reset_pending,
        context_usage_json,
        bootstrap_context,
        active_leaf_id,
    } = turn;
    StoredChatSession {
        profile_id,
        id,
        project_id,
        harness,
        native_session_id,
        native_fork_at,
        title,
        title_source,
        model,
        service_tier,
        permission_mode,
        plan_mode,
        plan_reset_pending,
        reasoning_level,
        archived,
        context_usage_json,
        bootstrap_context,
        goal,
        active_leaf_id,
        side_parent_session_id,
        side_parent_leaf_id,
        created_at,
        updated_at,
    }
}

pub(crate) fn load_sessions<'q, Q>(store: &Store, query: Q) -> Result<Vec<StoredChatSession>>
where
    Q: LoadQuery<'q, SqliteConnection, ChatRow>,
{
    let tx = store.begin_read()?;
    let rows: Vec<ChatRow> = query.load(&mut *store.conn())?;
    let ids = rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>();
    let mut states = turns::db::turn_states(store, &ids)?;
    let sessions = rows
        .into_iter()
        .map(|row| {
            let turn = states
                .remove(&row.id)
                .ok_or_else(|| anyhow!("internal: chat {} has no saved turn state", row.id))?;
            Ok(stored(row, turn))
        })
        .collect::<Result<Vec<_>>>()?;
    tx.commit()?;
    Ok(sessions)
}

pub(crate) fn load_session<'q, Q>(store: &Store, query: Q) -> Result<Option<StoredChatSession>>
where
    Q: LoadQuery<'q, SqliteConnection, ChatRow>,
{
    Ok(load_sessions(store, query)?.into_iter().next())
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

pub struct ChatTables;

impl store::ChatTables for ChatTables {
    fn get_chat_session(&self, store: &Store, id: &str) -> Result<Option<StoredChatSession>> {
        store.get_chat_session(id)
    }

    fn list_chat_sessions_by_project(
        &self,
        store: &Store,
        project_id: &str,
    ) -> Result<Vec<StoredChatSession>> {
        store.list_chat_sessions_by_project(project_id)
    }

    fn list_chat_session_project_ids(&self, store: &Store) -> Result<Vec<(String, String)>> {
        store.list_chat_session_project_ids()
    }

    fn chat_worktree_owner(&self, store: &Store, id: &str) -> Result<String> {
        store.chat_worktree_owner(id)
    }

    fn chat_project_move(
        &self,
        store: &Store,
        session_id: &str,
    ) -> Result<Option<ChatProjectMove>> {
        store.chat_project_move(session_id)
    }

    fn delegation(&self, store: &Store, id: &str) -> Result<Delegation> {
        store.delegation(id)
    }

    fn native_session_ids(&self, store: &Store, harness: &agents::Harness) -> Result<Vec<String>> {
        store.native_session_ids(harness)
    }

    fn chat_session_exists(&self, store: &Store, id: &str) -> Result<bool> {
        Ok(
            diesel::select(diesel::dsl::exists(chat_sessions::table.find(id)))
                .get_result(&mut *store.conn())?,
        )
    }

    fn chat_session_harness(&self, store: &Store, id: &str) -> Result<Option<agents::Harness>> {
        Ok(chat_sessions::table
            .find(id)
            .select(chat_sessions::harness)
            .first(&mut *store.conn())
            .optional()?)
    }

    fn chat_session_for_invocation(
        &self,
        store: &Store,
        harness: &agents::Harness,
        session_or_native_id: &str,
    ) -> Result<Option<String>> {
        Ok(chat_sessions::table
            .filter(chat_sessions::harness.eq(harness))
            .filter(
                chat_sessions::id
                    .eq(session_or_native_id)
                    .or(turns::db::native_session_id_of(fragment(chat_sessions::id))
                        .eq(session_or_native_id)),
            )
            .select(chat_sessions::id)
            .first(&mut *store.conn())
            .optional()?)
    }

    fn touch_chat_session(&self, store: &Store, id: &str, at: i64) -> Result<()> {
        diesel::update(chat_sessions::table.find(id))
            .set(chat_sessions::updated_at.eq(at))
            .execute(&mut *store.conn())?;
        Ok(())
    }

    fn steer_receipt_exists(
        &self,
        store: &Store,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            chat_steer_receipts::table.find((session_id, client_turn_id)),
        ))
        .get_result(&mut *store.conn())?)
    }

    fn swarm_of_member(&self, store: &Store, session_id: &str) -> Result<Option<String>> {
        Ok(swarm_members::table
            .filter(swarm_members::session_id.eq(session_id))
            .select(swarm_members::swarm_id)
            .first::<String>(&mut *store.conn())
            .optional()?)
    }

    fn swarm_status(
        &self,
        store: &Store,
        swarm_id: &str,
    ) -> Result<Option<(String, Option<String>)>> {
        Ok(swarms::table
            .find(swarm_id)
            .select((swarms::status, swarms::companion_session_id))
            .first(&mut *store.conn())
            .optional()?)
    }

    fn chat_watch_model(&self, store: &Store, id: &str) -> Result<Option<serde_json::Value>> {
        Ok(chat_sessions::table
            .find(id)
            .select(chat_sessions::watch_model)
            .first::<Option<serde_json::Value>>(&mut *store.conn())
            .optional()?
            .flatten())
    }

    fn working_chats(&self, store: &Store, ids: &[String]) -> Result<Vec<WorkingChat>> {
        Ok(chat_sessions::table
            .filter(chat_sessions::id.eq_any(ids))
            .order(chat_sessions::updated_at.desc())
            .select((
                chat_sessions::project_id,
                ::projects::project_name(fragment(chat_sessions::project_id)),
                chat_sessions::id,
                chat_sessions::side_parent_session_id,
                chat_sessions::harness,
                chat_sessions::title,
            ))
            .load(&mut *store.conn())?)
    }

    fn existing_chats(&self, store: &Store, ids: Vec<String>) -> Result<HashSet<String>> {
        Ok(chat_sessions::table
            .filter(chat_sessions::id.eq_any(ids))
            .select(chat_sessions::id)
            .load::<String>(&mut *store.conn())?
            .into_iter()
            .collect())
    }

    fn chat_agents(
        &self,
        store: &Store,
        ids: &[String],
    ) -> Result<HashMap<String, (agents::Harness, Option<String>)>> {
        Ok(chat_sessions::table
            .filter(chat_sessions::id.eq_any(ids))
            .select((
                chat_sessions::id,
                chat_sessions::harness,
                chat_sessions::profile_id,
            ))
            .load::<(String, agents::Harness, Option<String>)>(&mut *store.conn())?
            .into_iter()
            .map(|(id, harness, profile)| (id, (harness, profile)))
            .collect())
    }

    fn chat_exists(&self, session: Fragment<Text>) -> Fragment<Bool> {
        fragment(diesel::dsl::exists(
            chat_sessions::table.filter(chat_sessions::id.eq(session)),
        ))
    }

    fn open_chat_exists(&self, session: Fragment<Text>) -> Fragment<Bool> {
        fragment(diesel::dsl::exists(
            chat_sessions::table
                .filter(chat_sessions::id.eq(session))
                .filter(chat_sessions::archived.eq(false)),
        ))
    }

    fn chat_archived(&self, session: Fragment<Text>) -> Fragment<Nullable<Bool>> {
        fragment(
            chat_sessions::table
                .filter(chat_sessions::id.eq(session))
                .select(chat_sessions::archived)
                .single_value(),
        )
    }

    fn top_level_chat_count(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>> {
        fragment(
            chat_sessions::table
                .filter(chat_sessions::project_id.eq(project))
                .filter(top_level_chat())
                .select(count_star())
                .single_value(),
        )
    }

    fn last_chat_update(&self, project: Fragment<Text>) -> Fragment<Nullable<BigInt>> {
        fragment(
            chat_sessions::table
                .filter(chat_sessions::project_id.eq(project))
                .select(max(chat_sessions::updated_at))
                .single_value(),
        )
    }

    fn last_message_at(
        &self,
        project: Fragment<Text>,
        conversational: bool,
    ) -> Fragment<Nullable<BigInt>> {
        fragment(
            chat_sessions::table
                .filter(chat_sessions::project_id.eq(project))
                .select(max(turns::db::last_message_at(
                    fragment(chat_sessions::id),
                    conversational,
                )))
                .single_value(),
        )
    }
}

pub(crate) trait ChatStore {
    fn get_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>>;

    fn list_chat_sessions_by_project(&self, project_id: &str) -> Result<Vec<StoredChatSession>>;

    fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>>;

    fn chat_worktree_owner(&self, id: &str) -> Result<String>;

    fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>>;

    fn delegation(&self, id: &str) -> Result<Delegation>;

    fn native_session_ids(&self, harness: &agents::Harness) -> Result<Vec<String>>;
}

impl ChatStore for Store {
    fn get_chat_session(&self, id: &str) -> Result<Option<StoredChatSession>> {
        load_session(
            self,
            chat_sessions::table.find(id).select(ChatRow::as_select()),
        )
    }

    fn list_chat_sessions_by_project(&self, project_id: &str) -> Result<Vec<StoredChatSession>> {
        load_sessions(
            self,
            chat_sessions::table
                .filter(chat_sessions::project_id.eq(project_id))
                .order(chat_sessions::updated_at.desc())
                .select(ChatRow::as_select()),
        )
    }

    fn list_chat_session_project_ids(&self) -> Result<Vec<(String, String)>> {
        Ok(chat_sessions::table
            .select((chat_sessions::id, chat_sessions::project_id))
            .load(&mut *self.conn())?)
    }

    fn chat_worktree_owner(&self, id: &str) -> Result<String> {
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

    fn chat_project_move(&self, session_id: &str) -> Result<Option<ChatProjectMove>> {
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

    fn delegation(&self, id: &str) -> Result<Delegation> {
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

    fn native_session_ids(&self, harness: &agents::Harness) -> Result<Vec<String>> {
        let sessions = || {
            chat_sessions::table
                .filter(chat_sessions::harness.eq(harness.clone()))
                .select(chat_sessions::id)
        };
        let mut ids: Vec<String> = chat_sessions::table
            .filter(chat_sessions::harness.eq(harness))
            .select(turns::db::native_session_id_of(fragment(chat_sessions::id)))
            .load::<Option<String>>(&mut *self.conn())?
            .into_iter()
            .flatten()
            .collect();
        for (base, result) in
            turns::db::message_native_ids(self, |session| fragment(session.eq_any(sessions())))?
        {
            ids.extend(base);
            ids.extend(result);
        }
        Ok(ids)
    }
}
