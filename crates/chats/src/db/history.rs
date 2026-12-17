use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text};
use store::schema;
use system::error::Result;
use system::now_ms;
use turns::db::{StoredChatMessage, StoredChatTurn};

#[derive(Debug, Clone, QueryableByName)]
#[diesel(table_name = schema::chat_queued_messages, check_for_backend(diesel::sqlite::Sqlite))]
pub struct StoredQueuedChatMessage {
    pub id: String,
    pub session_id: String,
    pub client_turn_id: String,
    pub request_hash: String,
    pub payload_json: serde_json::Value,
    pub created_at: i64,
}

impl ChatsDb<'_> {
    pub fn get_chat_turn(self, session_id: &str, turn_id: &str) -> Result<Option<StoredChatTurn>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .find(turn_id)
            .filter(chat_turns::session_id.eq(session_id))
            .select(StoredChatTurn::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn chat_native_thread_has_named_model(
        self,
        session_id: &str,
        native_session_id: &str,
    ) -> Result<bool> {
        use diesel::dsl::sql;
        use schema::{chat_messages, chat_turns};
        Ok(diesel::select(diesel::dsl::exists(
            chat_turns::table
                .inner_join(
                    chat_messages::table.on(chat_messages::id.eq(chat_turns::assistant_message_id)),
                )
                .filter(chat_turns::session_id.eq(session_id))
                .filter(chat_messages::result_native_session_id.eq(native_session_id))
                .filter(sql::<Bool>(
                    "json_extract(chat_turns.settings_json, '$.model') IS NOT NULL",
                )),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn mark_chat_turn_recovered(self, id: &str, recovered_by: &str) -> Result<bool> {
        use schema::chat_turns;
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::recovered_by_turn_id.is_null())
                .filter(chat_turns::state.eq_any(["failed", "interrupted"])),
        )
        .set((
            chat_turns::recovered_by_turn_id.eq(recovered_by),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn reset_chat_turn_for_retry(self, id: &str, started_at: i64) -> Result<bool> {
        use schema::{chat_messages, chat_turns};
        let transaction = self.begin_immediate()?;
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq("failed"))
                .filter(chat_turns::recovery_action.eq("retry"))
                .filter(chat_turns::recovered_by_turn_id.is_null()),
        )
        .set((
            chat_turns::state.eq("preparing"),
            chat_turns::delivery_state.eq("not_sent"),
            chat_turns::attempt_count.eq(0),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::error_kind.eq(None::<String>),
            chat_turns::error_message.eq(None::<String>),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::updated_at.eq(started_at),
        ))
        .execute(&mut *self.conn())?;
        if changed > 0 {
            diesel::update(
                chat_messages::table.filter(
                    chat_messages::id.nullable().eq(chat_turns::table
                        .find(id)
                        .select(chat_turns::assistant_message_id)
                        .single_value()),
                ),
            )
            .set((
                chat_messages::completed_at.eq(None::<i64>),
                chat_messages::created_at.eq(started_at),
            ))
            .execute(&mut *self.conn())?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    pub fn set_chat_turn_settings(self, id: &str, settings: &serde_json::Value) -> Result<()> {
        use schema::chat_turns;
        diesel::update(chat_turns::table.find(id))
            .set((
                chat_turns::settings_json.eq(settings),
                chat_turns::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn unconfirmed_chat_replies(
        self,
        session_id: &str,
    ) -> Result<std::collections::HashSet<String>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .filter(chat_turns::session_id.eq(session_id))
            .filter(chat_turns::state.ne("completed"))
            .filter(chat_turns::delivery_state.ne("accepted"))
            .select(chat_turns::assistant_message_id)
            .load::<String>(&mut *self.conn())?
            .into_iter()
            .collect())
    }

    pub fn chat_turn_running_from(self, chat: &str, at: i64) -> Result<bool> {
        use schema::chat_turns;
        Ok(diesel::select(diesel::dsl::exists(
            chat_turns::table
                .filter(chat_turns::session_id.eq(chat))
                .filter(chat_turns::created_at.le(at))
                .filter(chat_turns::state.eq_any(["preparing", "retrying", "running"])),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn get_chat_turn_by_client_id(
        self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .filter(chat_turns::session_id.eq(session_id))
            .filter(chat_turns::client_turn_id.eq(client_turn_id))
            .select(StoredChatTurn::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn recent_chat_turns(self, session_id: &str, limit: usize) -> Result<Vec<StoredChatTurn>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_turns WHERE session_id = ?1
             ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(limit as i64)
        .load::<StoredChatTurn>(&mut *self.conn())?)
    }

    pub fn latest_chat_turn(self, session_id: &str) -> Result<Option<StoredChatTurn>> {
        Ok(self.recent_chat_turns(session_id, 1)?.pop())
    }

    pub fn list_chat_messages(self, session_id: &str) -> Result<Vec<StoredChatMessage>> {
        self.list_chat_messages_since(session_id, i64::MIN)
    }

    pub fn list_chat_messages_since(
        self,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<StoredChatMessage>> {
        Ok(diesel::sql_query(
            // rowid tiebreak: a user message and its reply can share a millisecond.
            "SELECT * FROM chat_messages
             WHERE session_id = ?1 AND created_at >= ?2 ORDER BY created_at ASC, rowid ASC",
        )
        .bind::<diesel::sql_types::Text, _>(session_id)
        .bind::<diesel::sql_types::BigInt, _>(since)
        .load::<StoredChatMessage>(&mut *self.conn())?)
    }

    pub fn get_chat_message(self, id: &str) -> Result<Option<StoredChatMessage>> {
        use schema::chat_messages;
        Ok(chat_messages::table
            .find(id)
            .select(StoredChatMessage::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }
}
