use super::schema::turn_sessions;
use crate::Turns;
use diesel::prelude::*;
use diesel::OptionalExtension;
use serde_json::Value;
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};

impl Turns {
    pub fn start_native(store: &Store, session: &StoredChatSession) -> Result<()> {
        let parent = session
            .side_parent_session_id
            .as_deref()
            .map(|parent| Self::native_state(store, parent))
            .transpose()?
            .flatten();
        let Some(state) = agents::start_native_state(&session.harness, parent)? else {
            return Ok(());
        };
        diesel::update(
            turn_sessions::table
                .filter(turn_sessions::session_id.eq(&session.id))
                .filter(turn_sessions::native_state.is_null()),
        )
        .set((
            turn_sessions::native_state.eq(state),
            turn_sessions::updated_at.eq(system::now_ms()),
        ))
        .execute(&mut *store.conn())?;
        Ok(())
    }

    pub fn ensure_native_state(
        store: &Store,
        chats: &dyn store::ChatTables,
        session_id: &str,
    ) -> Result<Option<Value>> {
        if let Some(state) = Self::native_state(store, session_id)? {
            return Ok(Some(state));
        }
        let Some(session) = chats.get_chat_session(store, session_id)? else {
            return Ok(None);
        };
        if session.native_session_id.is_some() {
            return Err(anyhow!(
                "This chat's saved agent launch configuration is missing"
            ));
        }
        Self::start_native(store, &session)?;
        Self::native_state(store, session_id)
    }

    pub fn native_state(store: &Store, session_id: &str) -> Result<Option<Value>> {
        Ok(turn_sessions::table
            .filter(turn_sessions::session_id.eq(session_id))
            .select(turn_sessions::native_state)
            .first::<Option<Value>>(&mut *store.conn())
            .optional()?
            .flatten())
    }

    pub fn set_native_state(
        store: &Store,
        session_id: &str,
        path: &str,
        value: &Value,
    ) -> Result<bool> {
        let changed = diesel::update(
            turn_sessions::table
                .filter(turn_sessions::session_id.eq(session_id))
                .filter(turn_sessions::native_state.is_not_null()),
        )
        .set((
            turn_sessions::native_state.eq(diesel::dsl::jsonb_set_1::<
                diesel::sql_types::Jsonb,
                diesel::sql_types::Json,
                _,
                _,
                _,
            >(
                turn_sessions::native_state.assume_not_null(),
                path,
                diesel::dsl::json::<diesel::sql_types::Text, _>(value.to_string()),
            )
            .nullable()),
            turn_sessions::updated_at.eq(system::now_ms()),
        ))
        .execute(&mut *store.conn())?;
        Ok(changed == 1)
    }
}

pub fn native_state_at(
    session: store_sql::Fragment<diesel::sql_types::Text>,
    path: &'static str,
) -> store_sql::Fragment<diesel::sql_types::Nullable<diesel::sql_types::Text>> {
    store_sql::fragment(
        turn_sessions::table
            .filter(turn_sessions::session_id.eq(session))
            .select(diesel::sqlite::expression::dsl::json_extract_string(
                turn_sessions::native_state,
                path,
            ))
            .single_value(),
    )
}
