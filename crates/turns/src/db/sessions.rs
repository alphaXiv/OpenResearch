use super::schema::turn_sessions;
use super::TurnsDb;
use diesel::prelude::*;
use diesel::sql_types::{Nullable, Text};
use std::collections::HashMap;
use store::Store;
use system::error::Result;
use system::now_ms;

#[derive(Debug, Clone, Default, Queryable, Selectable)]
#[diesel(table_name = turn_sessions, check_for_backend(diesel::sqlite::Sqlite))]
pub struct TurnState {
    pub native_session_id: Option<String>,
    pub native_fork_at: Option<String>,
    pub plan_reset_pending: bool,
    pub context_usage_json: Option<serde_json::Value>,
    pub bootstrap_context: Option<String>,
    pub active_leaf_id: Option<String>,
}

pub fn create_turn_session(store: &Store, session_id: &str, state: &TurnState) -> Result<()> {
    diesel::insert_into(turn_sessions::table)
        .values((
            turn_sessions::session_id.eq(session_id),
            turn_sessions::native_session_id.eq(&state.native_session_id),
            turn_sessions::native_fork_at.eq(&state.native_fork_at),
            turn_sessions::plan_reset_pending.eq(state.plan_reset_pending),
            turn_sessions::context_usage_json.eq(&state.context_usage_json),
            turn_sessions::bootstrap_context.eq(&state.bootstrap_context),
            turn_sessions::active_leaf_id.eq(&state.active_leaf_id),
            turn_sessions::updated_at.eq(now_ms()),
        ))
        .execute(&mut *store.conn())?;
    Ok(())
}

pub fn turn_states(store: &Store, session_ids: &[&str]) -> Result<HashMap<String, TurnState>> {
    Ok(turn_sessions::table
        .filter(turn_sessions::session_id.eq_any(session_ids))
        .select((turn_sessions::session_id, TurnState::as_select()))
        .load::<(String, TurnState)>(&mut *store.conn())?
        .into_iter()
        .collect())
}

pub fn set_plan_reset_pending(store: &Store, session_id: &str, pending: bool) -> Result<()> {
    update!(
        store,
        session_id,
        turn_sessions::plan_reset_pending.eq(pending)
    )
}

pub fn native_session_id_of(
    session: store_sql::Fragment<Text>,
) -> store_sql::Fragment<Nullable<Text>> {
    store_sql::fragment(
        turn_sessions::table
            .filter(turn_sessions::session_id.eq(session))
            .select(turn_sessions::native_session_id)
            .single_value(),
    )
}

pub fn active_leaf_of(session: store_sql::Fragment<Text>) -> store_sql::Fragment<Nullable<Text>> {
    store_sql::fragment(
        turn_sessions::table
            .filter(turn_sessions::session_id.eq(session))
            .select(turn_sessions::active_leaf_id)
            .single_value(),
    )
}

pub fn acp_executable_of(
    session: store_sql::Fragment<Text>,
) -> store_sql::Fragment<Nullable<Text>> {
    store_sql::fragment(
        turn_sessions::table
            .filter(turn_sessions::session_id.eq(session))
            .select(diesel::sqlite::expression::dsl::json_extract_string(
                turn_sessions::acp_launch,
                "$.executable",
            ))
            .single_value(),
    )
}

macro_rules! update {
    ($store:expr, $id:expr, $($change:expr),+ $(,)?) => {
        diesel::update($crate::db::schema::turn_sessions::table.find($id))
            .set(($($change,)+ $crate::db::schema::turn_sessions::updated_at.eq(system::now_ms())))
            .execute(&mut *$store.conn())
            .map(drop)
            .map_err(system::error::Error::from)
    };
}
pub(crate) use update;

impl TurnsDb<'_> {
    pub(crate) fn set_chat_session_native_id(
        self,
        owners: store::Owners,
        id: &str,
        native_id: Option<&str>,
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        update!(
            self.0,
            id,
            turn_sessions::native_session_id.eq(native_id),
            turn_sessions::native_fork_at.eq(None::<&str>),
        )?;
        self.touch_chat_session(owners, id)?;
        tx.commit()
    }

    pub(crate) fn set_chat_session_active_leaf(
        self,
        id: &str,
        leaf_id: Option<&str>,
    ) -> Result<()> {
        update!(self.0, id, turn_sessions::active_leaf_id.eq(leaf_id))
    }

    pub(crate) fn set_chat_session_context_usage(
        self,
        id: &str,
        usage: &serde_json::Value,
    ) -> Result<()> {
        update!(self.0, id, turn_sessions::context_usage_json.eq(usage))
    }

    pub(crate) fn clear_chat_session_context_usage(self, id: &str) -> Result<()> {
        update!(
            self.0,
            id,
            turn_sessions::context_usage_json.eq(None::<serde_json::Value>)
        )
    }

    pub(crate) fn set_chat_session_bootstrap_context(
        self,
        id: &str,
        context: Option<&str>,
    ) -> Result<()> {
        update!(self.0, id, turn_sessions::bootstrap_context.eq(context))
    }

    pub(crate) fn clear_chat_session_plan_reset(self, id: &str) -> Result<()> {
        set_plan_reset_pending(self.0, id, false)
    }

    pub(crate) fn touch_chat_session(self, owners: store::Owners, id: &str) -> Result<()> {
        owners.chats.touch_chat_session(self.0, id, now_ms())
    }
}
