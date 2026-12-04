use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};

use super::rows::ChatIdRow;
use super::{now_ms, schema, Store};
use crate::error::{anyhow, Result};

const RECOVERY_ACTION_SQL: &str =
    "CASE WHEN delivery_state IN ('not_sent', 'rejected') THEN 'retry' ELSE 'continue' END";

pub(crate) const QUIT_ERROR_KIND: &str = "server_quit";

const RESTART_RETRY_SQL: &str =
    "delivery_state IN ('not_sent', 'rejected') AND restart_retried = 0";

const UNFINISHED_TURN_STATES: [&str; 3] = ["preparing", "retrying", "running"];

#[derive(Debug, Clone, Queryable, QueryableByName, Selectable)]
#[diesel(table_name = schema::chat_messages, check_for_backend(diesel::sqlite::Sqlite))]
pub struct StoredChatMessage {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub parts_json: serde_json::Value,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub parent_id: Option<String>,
    pub base_native_session_id: Option<String>,
    pub result_native_session_id: Option<String>,
    pub result_native_message_id: Option<String>,
    pub native_harness: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTurnCheckpoint {
    pub keep_id: String,
    pub offset: u64,
    pub state_json: serde_json::Value,
}

pub enum TurnCheckpointWrite<'a> {
    Keep,
    Set {
        turn_id: &'a str,
        keep_id: &'a str,
        offset: u64,
        state_json: &'a serde_json::Value,
    },
    Clear {
        turn_id: &'a str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Queryable, QueryableByName, Selectable)]
#[diesel(table_name = schema::chat_turns, check_for_backend(diesel::sqlite::Sqlite))]
pub struct StoredChatTurn {
    pub id: String,
    pub session_id: String,
    pub user_message_id: Option<String>,
    pub assistant_message_id: String,
    pub client_turn_id: String,
    pub request_hash: String,
    pub prepared_input: String,
    pub flag_input: Option<String>,
    pub settings_json: serde_json::Value,
    pub state: String,
    pub delivery_state: String,
    pub attempt_count: i64,
    pub next_retry_at: Option<i64>,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
    pub recovery_action: Option<String>,
    pub recovered_by_turn_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTurnAdmission {
    Inserted,
    Existing(Box<StoredChatTurn>),
    Conflict,
}

impl Store {
    pub fn write_chat_turn_checkpoint(&self, checkpoint: TurnCheckpointWrite<'_>) -> Result<()> {
        write_turn_checkpoint(&mut self.conn(), checkpoint)
    }

    pub fn chat_turn_checkpoint(&self, turn_id: &str) -> Result<Option<StoredTurnCheckpoint>> {
        use schema::chat_turns;
        let checkpoint = chat_turns::table
            .find(turn_id)
            .select((
                chat_turns::checkpoint_keep_id,
                chat_turns::checkpoint_offset,
                chat_turns::checkpoint_state,
            ))
            .first::<(Option<String>, Option<i64>, Option<serde_json::Value>)>(&mut *self.conn())
            .optional()?;
        Ok(match checkpoint {
            Some((Some(keep_id), Some(offset), Some(state))) => Some(StoredTurnCheckpoint {
                keep_id,
                offset: offset as u64,
                state_json: state,
            }),
            _ => None,
        })
    }

    pub fn upsert_chat_message(&self, m: &StoredChatMessage) -> Result<()> {
        upsert_chat_message_with(&mut self.conn(), m)
    }

    pub fn upsert_chat_message_on_branch(&self, m: &StoredChatMessage) -> Result<Option<String>> {
        self.upsert_chat_message_with_checkpoint(m, TurnCheckpointWrite::Keep)
    }

    pub fn upsert_chat_message_with_checkpoint(
        &self,
        m: &StoredChatMessage,
        checkpoint: TurnCheckpointWrite<'_>,
    ) -> Result<Option<String>> {
        use schema::{chat_messages, chat_sessions};
        let tx = self.begin_immediate()?;
        write_turn_checkpoint(&mut self.conn(), checkpoint)?;
        let known: Option<Option<String>> = chat_messages::table
            .find(&m.id)
            .select(chat_messages::parent_id)
            .first(&mut *self.conn())
            .optional()?;
        let parent = match &known {
            Some(parent) => parent.clone(),
            None => chat_sessions::table
                .find(&m.session_id)
                .select(chat_sessions::active_leaf_id)
                .first::<Option<String>>(&mut *self.conn())
                .optional()?
                .flatten(),
        };
        upsert_chat_message_with(
            &mut self.conn(),
            &StoredChatMessage {
                parent_id: parent.clone(),
                ..m.clone()
            },
        )?;
        if known.is_none() {
            self.set_chat_session_active_leaf(&m.session_id, Some(&m.id))?;
        }
        tx.commit()?;
        Ok(parent)
    }

    pub fn reattach_root_recovery_cards(&self) -> Result<()> {
        diesel::sql_query(
            "UPDATE chat_messages AS m SET parent_id = (
                   SELECT p.id FROM chat_messages p
                   WHERE p.session_id = m.session_id
                     AND (p.created_at, p.rowid) < (m.created_at, m.rowid)
                   ORDER BY p.created_at DESC, p.rowid DESC LIMIT 1
               )
               WHERE m.parent_id IS NULL AND m.role = 'assistant'
                 AND EXISTS (SELECT 1 FROM json_each(m.parts_json)
                     WHERE value ->> '$.id' = 'turn-recovery')",
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn upsert_chat_recovery_message_if_actionable(
        &self,
        turn_id: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        use schema::{chat_messages, chat_turns};
        let transaction = self.begin_immediate()?;
        let actionable: bool = diesel::select(diesel::dsl::exists(
            chat_turns::table
                .find(turn_id)
                .filter(chat_turns::state.eq("failed"))
                .filter(chat_turns::recovery_action.is_not_null())
                .filter(chat_turns::recovered_by_turn_id.is_null()),
        ))
        .get_result(&mut *self.conn())?;
        if actionable {
            let exists: bool =
                diesel::select(diesel::dsl::exists(chat_messages::table.find(&message.id)))
                    .get_result(&mut *self.conn())?;
            upsert_chat_message_with(&mut self.conn(), message)?;
            if !exists {
                self.set_chat_session_active_leaf(&message.session_id, Some(&message.id))?;
            }
        }
        transaction.commit()?;
        Ok(actionable)
    }

    pub(crate) fn append_chat_turn(
        &self,
        user_message: Option<&StoredChatMessage>,
        turn: &StoredChatTurn,
    ) -> Result<ChatTurnAdmission> {
        use schema::{chat_sessions, chat_steer_receipts, chat_turns};
        let session_exists: bool = diesel::select(diesel::dsl::exists(
            chat_sessions::table.find(&turn.session_id),
        ))
        .get_result(&mut *self.conn())?;
        if !session_exists {
            return Err(anyhow!("chat session not found"));
        }
        if let Some(existing) =
            self.get_chat_turn_by_client_id(&turn.session_id, &turn.client_turn_id)?
        {
            return Ok(if existing.request_hash == turn.request_hash {
                ChatTurnAdmission::Existing(Box::new(existing))
            } else {
                ChatTurnAdmission::Conflict
            });
        }
        let steer_exists: bool = diesel::select(diesel::dsl::exists(
            chat_steer_receipts::table.find((&turn.session_id, &turn.client_turn_id)),
        ))
        .get_result(&mut *self.conn())?;
        if steer_exists {
            return Ok(ChatTurnAdmission::Conflict);
        }
        if let Some(message) = user_message {
            insert_chat_message(&mut self.conn(), message)?;
            self.set_chat_session_active_leaf(&message.session_id, Some(&message.id))?;
        }
        diesel::insert_into(chat_turns::table)
            .values((
                chat_turns::id.eq(&turn.id),
                chat_turns::session_id.eq(&turn.session_id),
                chat_turns::user_message_id.eq(turn.user_message_id.as_deref()),
                chat_turns::assistant_message_id.eq(&turn.assistant_message_id),
                chat_turns::client_turn_id.eq(&turn.client_turn_id),
                chat_turns::request_hash.eq(&turn.request_hash),
                chat_turns::prepared_input.eq(&turn.prepared_input),
                chat_turns::settings_json.eq(&turn.settings_json),
                chat_turns::state.eq(&turn.state),
                chat_turns::delivery_state.eq(&turn.delivery_state),
                chat_turns::attempt_count.eq(turn.attempt_count),
                chat_turns::next_retry_at.eq(turn.next_retry_at),
                chat_turns::error_kind.eq(turn.error_kind.as_deref()),
                chat_turns::error_message.eq(turn.error_message.as_deref()),
                chat_turns::recovery_action.eq(turn.recovery_action.as_deref()),
                chat_turns::recovered_by_turn_id.eq(turn.recovered_by_turn_id.as_deref()),
                chat_turns::created_at.eq(turn.created_at),
                chat_turns::updated_at.eq(turn.updated_at),
                chat_turns::flag_input.eq(turn.flag_input.as_deref()),
            ))
            .execute(&mut *self.conn())?;
        Ok(ChatTurnAdmission::Inserted)
    }

    pub fn get_chat_turn(&self, session_id: &str, turn_id: &str) -> Result<Option<StoredChatTurn>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .find(turn_id)
            .filter(chat_turns::session_id.eq(session_id))
            .select(StoredChatTurn::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn chat_turn_for_user_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_turns
             WHERE session_id = ?1 AND user_message_id = ?2
             ORDER BY created_at, rowid LIMIT 1",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(message_id)
        .get_result::<StoredChatTurn>(&mut *self.conn())
        .optional()?)
    }

    pub fn recent_chat_turns(&self, session_id: &str, limit: usize) -> Result<Vec<StoredChatTurn>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_turns WHERE session_id = ?1
             ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(limit as i64)
        .load::<StoredChatTurn>(&mut *self.conn())?)
    }

    pub fn latest_chat_turn(&self, session_id: &str) -> Result<Option<StoredChatTurn>> {
        Ok(self.recent_chat_turns(session_id, 1)?.pop())
    }

    pub(crate) fn steer_receipt(
        &self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<(String, bool)>> {
        use schema::chat_steer_receipts;
        Ok(chat_steer_receipts::table
            .find((session_id, client_turn_id))
            .select((
                chat_steer_receipts::request_hash,
                chat_steer_receipts::delivered,
            ))
            .first(&mut *self.conn())
            .optional()?)
    }

    pub(crate) fn claim_steer(
        &self,
        session_id: &str,
        client_turn_id: &str,
        request_hash: &str,
    ) -> Result<bool> {
        Ok(diesel::sql_query(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             AND NOT EXISTS (SELECT 1 FROM chat_turns WHERE session_id = ?1 AND client_turn_id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_queued_messages WHERE session_id = ?1 AND client_turn_id = ?2)",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(client_turn_id)
        .bind::<Text, _>(request_hash)
        .execute(&mut *self.conn())?
            == 1)
    }

    pub(crate) fn finish_steer(&self, session_id: &str, client_turn_id: &str) -> Result<()> {
        use schema::chat_steer_receipts;
        diesel::update(chat_steer_receipts::table.find((session_id, client_turn_id)))
            .set(chat_steer_receipts::delivered.eq(true))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn discard_steer(&self, session_id: &str, client_turn_id: &str) -> Result<()> {
        use schema::chat_steer_receipts;
        diesel::delete(
            chat_steer_receipts::table
                .find((session_id, client_turn_id))
                .filter(chat_steer_receipts::delivered.eq(false)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn get_chat_turn_by_client_id(
        &self,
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

    pub fn has_chat_submission(&self, session_id: &str, client_turn_id: &str) -> Result<bool> {
        use diesel::dsl::exists;
        use schema::{chat_queued_messages, chat_steer_receipts, chat_turns};
        Ok(diesel::select(
            exists(
                chat_queued_messages::table
                    .filter(chat_queued_messages::session_id.eq(session_id))
                    .filter(chat_queued_messages::client_turn_id.eq(client_turn_id)),
            )
            .or(exists(
                chat_turns::table
                    .filter(chat_turns::session_id.eq(session_id))
                    .filter(chat_turns::client_turn_id.eq(client_turn_id)),
            ))
            .or(exists(
                chat_steer_receipts::table
                    .find((session_id, client_turn_id))
                    .filter(chat_steer_receipts::delivered.eq(true)),
            )),
        )
        .get_result(&mut *self.conn())?)
    }

    pub fn chat_native_thread_has_named_model(
        &self,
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

    pub fn insert_queued_chat_message(&self, message: &StoredQueuedChatMessage) -> Result<()> {
        let changed = diesel::sql_query(
            "INSERT INTO chat_queued_messages
             (id, session_id, client_turn_id, request_hash, payload_json, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_steer_receipts WHERE session_id = ?2 AND client_turn_id = ?3)",
        )
        .bind::<Text, _>(&message.id)
        .bind::<Text, _>(&message.session_id)
        .bind::<Text, _>(&message.client_turn_id)
        .bind::<Text, _>(&message.request_hash)
        .bind::<Jsonb, _>(&message.payload_json)
        .bind::<BigInt, _>(message.created_at)
        .execute(&mut *self.conn())?;
        if changed == 0 {
            return Err(anyhow!(
                "chat session not found or message already admitted as steering"
            ));
        }
        Ok(())
    }

    pub fn update_queued_chat_message(&self, id: &str, payload: &serde_json::Value) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::update(chat_queued_messages::table.find(id))
            .set(chat_queued_messages::payload_json.eq(payload))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn delete_queued_chat_message(&self, id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::delete(chat_queued_messages::table.find(id)).execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn consume_queued_steer_message(&self, id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash, delivered)
             SELECT session_id, client_turn_id, request_hash, 1
             FROM chat_queued_messages
             WHERE id = ?1",
        )
        .bind::<diesel::sql_types::Text, _>(id)
        .execute(&mut *self.conn())?;
        diesel::delete(chat_queued_messages::table.find(id)).execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_queued_chat_messages_for_session(&self, session_id: &str) -> Result<()> {
        use schema::chat_queued_messages;
        diesel::delete(
            chat_queued_messages::table.filter(chat_queued_messages::session_id.eq(session_id)),
        )
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn list_queued_chat_messages(&self) -> Result<Vec<StoredQueuedChatMessage>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_queued_messages ORDER BY created_at ASC, rowid ASC",
        )
        .load(&mut *self.conn())?)
    }

    pub fn list_queued_chat_messages_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<StoredQueuedChatMessage>> {
        Ok(diesel::sql_query(
            "SELECT * FROM chat_queued_messages WHERE session_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )
        .bind::<diesel::sql_types::Text, _>(session_id)
        .load(&mut *self.conn())?)
    }

    pub fn update_chat_turn_progress(
        &self,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<()> {
        use schema::chat_turns;
        let tx = self.begin_immediate()?;
        let now = now_ms();
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq_any(UNFINISHED_TURN_STATES)),
        )
        .set((
            chat_turns::state.eq(state),
            chat_turns::delivery_state.eq(delivery_state),
            chat_turns::attempt_count.eq(attempt_count),
            chat_turns::next_retry_at.eq(next_retry_at),
            chat_turns::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        let accepted = changed != 0 && state == "running" && delivery_state == "accepted";
        if accepted {
            self.confirm_flag_wake_delivery(id, now)?;
        }
        tx.commit()?;
        if accepted {
            crate::commands::up::api_v2::flag_turn_changed(self, id);
        }
        Ok(())
    }

    pub fn complete_chat_turn(&self, id: &str) -> Result<bool> {
        use schema::chat_turns;
        let tx = self.begin_immediate()?;
        let now = now_ms();
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq_any(UNFINISHED_TURN_STATES)),
        )
        .set((
            chat_turns::state.eq("completed"),
            chat_turns::delivery_state.eq("accepted"),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::error_kind.eq(None::<String>),
            chat_turns::error_message.eq(None::<String>),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::updated_at.eq(now),
        ))
        .execute(&mut *self.conn())?;
        if changed != 0 {
            self.confirm_flag_wake_delivery(id, now)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn fail_chat_turn(
        &self,
        id: &str,
        delivery_state: &str,
        error_kind: &str,
        error_message: &str,
        recovery_action: Option<&str>,
    ) -> Result<bool> {
        use schema::chat_turns;
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq_any(UNFINISHED_TURN_STATES)),
        )
        .set((
            chat_turns::state.eq("failed"),
            chat_turns::delivery_state.eq(delivery_state),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::error_kind.eq(error_kind),
            chat_turns::error_message.eq(error_message),
            chat_turns::recovery_action.eq(recovery_action),
            chat_turns::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn interrupt_chat_turn(&self, id: &str) -> Result<()> {
        use schema::chat_turns;
        diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::state.eq_any(["preparing", "retrying", "running", "failed"]))
                .filter(chat_turns::recovered_by_turn_id.is_null()),
        )
        .set((
            chat_turns::state.eq("interrupted"),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::error_kind.eq("cancelled"),
            chat_turns::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn mark_chat_turn_recovered(&self, id: &str, recovered_by: &str) -> Result<bool> {
        use schema::chat_turns;
        let changed = diesel::update(
            chat_turns::table
                .find(id)
                .filter(chat_turns::recovered_by_turn_id.is_null())
                .filter(chat_turns::state.eq("failed")),
        )
        .set((
            chat_turns::recovered_by_turn_id.eq(recovered_by),
            chat_turns::recovery_action.eq(None::<String>),
            chat_turns::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(changed > 0)
    }

    pub fn mark_chat_turn_recovered_with_message(
        &self,
        id: &str,
        recovered_by: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        let transaction = self.begin_immediate()?;
        let changed = self.mark_chat_turn_recovered(id, recovered_by)?;
        if changed {
            upsert_chat_message_with(&mut self.conn(), message)?;
        }
        transaction.commit()?;
        Ok(changed)
    }

    pub fn reset_chat_turn_for_retry(&self, id: &str, started_at: i64) -> Result<bool> {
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

    pub fn set_chat_turn_settings(&self, id: &str, settings: &serde_json::Value) -> Result<()> {
        use schema::chat_turns;
        diesel::update(chat_turns::table.find(id))
            .set((
                chat_turns::settings_json.eq(settings),
                chat_turns::updated_at.eq(now_ms()),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn fail_chat_turn_for_quit(&self, turn_id: &str) -> Result<()> {
        diesel::sql_query(format!(
            "UPDATE chat_turns
             SET state = 'failed', error_kind = '{QUIT_ERROR_KIND}',
                 error_message = 'OpenResearch quit before this turn finished.',
                 recovery_action = {RECOVERY_ACTION_SQL},
                 next_retry_at = NULL, updated_at = ?1
             WHERE state IN ('preparing', 'retrying', 'running')
               AND id = ?2"
        ))
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(turn_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn chat_turns_to_resume(&self) -> Result<Vec<StoredChatTurn>> {
        Ok(diesel::sql_query(format!(
            "SELECT * FROM chat_turns
             WHERE state = 'failed' AND error_kind = '{QUIT_ERROR_KIND}'
               AND recovery_action IS NOT NULL AND recovered_by_turn_id IS NULL
               AND NOT EXISTS (
                 SELECT 1 FROM chat_turns later
                 WHERE later.session_id = chat_turns.session_id
                   AND (later.created_at, later.rowid) > (chat_turns.created_at, chat_turns.rowid)
               )
             ORDER BY created_at ASC"
        ))
        .load::<StoredChatTurn>(&mut *self.conn())?)
    }

    pub fn reconcile_unfinished_chat_turns(&self) -> Result<Vec<StoredChatTurn>> {
        self.finalize_usage_turns("codex-late:", "cancelled")?;
        self.reconcile_unfinished_chat_turns_inner(true, &[])
    }

    pub fn reconcile_expired_unfinished_chat_turns(
        &self,
        held: &[String],
    ) -> Result<Vec<StoredChatTurn>> {
        self.reconcile_unfinished_chat_turns_inner(false, held)
    }

    fn reconcile_unfinished_chat_turns_inner(
        &self,
        include_existing_failures: bool,
        held: &[String],
    ) -> Result<Vec<StoredChatTurn>> {
        use schema::chat_turns;
        let transaction = self.begin_immediate()?;
        let leased = self.leased_chats(held)?;
        let newly_reconciled: std::collections::HashSet<String> = diesel::sql_query(format!(
            "UPDATE chat_turns
             SET state = 'failed',
                 error_kind = CASE WHEN {RESTART_RETRY_SQL}
                     THEN 'server_quit' ELSE 'server_restarted' END,
                 restart_retried = restart_retried OR ({RESTART_RETRY_SQL}),
                 error_message = 'OpenResearch restarted before this turn finished.',
                 recovery_action = {RECOVERY_ACTION_SQL},
                 next_retry_at = NULL, updated_at = ?1
             WHERE state IN ('preparing', 'retrying', 'running')
               AND session_id NOT IN (SELECT value FROM json_each(?2))
             RETURNING id"
        ))
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(serde_json::to_string(&leased)?)
        .load::<ChatIdRow>(&mut *self.conn())?
        .into_iter()
        .map(|row| row.id)
        .collect();
        transaction.commit()?;
        self.recover_terminal_usage(held)?;
        let failed = chat_turns::table
            .filter(chat_turns::state.eq("failed"))
            .filter(chat_turns::recovery_action.is_not_null())
            .filter(chat_turns::recovered_by_turn_id.is_null())
            .order(chat_turns::created_at.asc())
            .select(StoredChatTurn::as_select())
            .load(&mut *self.conn())?
            .into_iter();
        if include_existing_failures {
            Ok(failed.collect())
        } else {
            Ok(failed
                .filter(|turn| newly_reconciled.contains(&turn.id))
                .collect())
        }
    }

    pub fn list_chat_messages(&self, session_id: &str) -> Result<Vec<StoredChatMessage>> {
        self.list_chat_messages_since(session_id, i64::MIN)
    }

    pub fn unconfirmed_chat_replies(
        &self,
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

    pub fn list_chat_messages_since(
        &self,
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

    pub fn has_chat_messages(&self, session_id: &str) -> Result<bool> {
        use schema::chat_messages;
        Ok(diesel::select(diesel::dsl::exists(
            chat_messages::table.filter(chat_messages::session_id.eq(session_id)),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn chat_message_ids_with_prefix(&self, hex: &str) -> Result<Vec<String>> {
        use schema::chat_messages;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Vec::new());
        }
        Ok(chat_messages::table
            .filter(diesel::dsl::sql::<Bool>("id GLOB ").bind::<Text, _>(format!("msg_{hex}*")))
            .select(chat_messages::id)
            .limit(2)
            .load(&mut *self.conn())?)
    }

    pub fn get_chat_message(&self, id: &str) -> Result<Option<StoredChatMessage>> {
        use schema::chat_messages;
        Ok(chat_messages::table
            .find(id)
            .select(StoredChatMessage::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub(crate) fn active_chat_turn(&self, chat: &str) -> Result<Option<String>> {
        use schema::chat_turns as t;
        Ok(t::table
            .filter(t::session_id.eq(chat))
            .filter(t::state.eq_any(UNFINISHED_TURN_STATES))
            .order(t::created_at.desc())
            .select(t::id)
            .first(&mut *self.conn())
            .optional()?)
    }
}

fn write_turn_checkpoint(
    conn: &mut SqliteConnection,
    checkpoint: TurnCheckpointWrite<'_>,
) -> Result<()> {
    use schema::chat_turns;
    let (turn_id, keep_id, offset, state) = match checkpoint {
        TurnCheckpointWrite::Keep => return Ok(()),
        TurnCheckpointWrite::Set {
            turn_id,
            keep_id,
            offset,
            state_json,
        } => (
            turn_id,
            Some(keep_id),
            Some(offset as i64),
            Some(state_json),
        ),
        TurnCheckpointWrite::Clear { turn_id } => (turn_id, None, None, None),
    };
    diesel::update(chat_turns::table.find(turn_id))
        .set((
            chat_turns::checkpoint_keep_id.eq(keep_id),
            chat_turns::checkpoint_offset.eq(offset),
            chat_turns::checkpoint_state.eq(state),
        ))
        .execute(conn)?;
    Ok(())
}

pub(super) fn insert_chat_message(
    conn: &mut SqliteConnection,
    m: &StoredChatMessage,
) -> Result<()> {
    diesel::sql_query(
        "INSERT INTO chat_messages
         (id, session_id, role, parts_json, created_at, parent_id,
          base_native_session_id, result_native_session_id, completed_at, native_harness)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                 COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                     AND (?7 IS NOT NULL OR ?8 IS NOT NULL))))",
    )
    .bind::<Text, _>(&m.id)
    .bind::<Text, _>(&m.session_id)
    .bind::<Text, _>(&m.role)
    .bind::<Jsonb, _>(&m.parts_json)
    .bind::<BigInt, _>(m.created_at)
    .bind::<Nullable<Text>, _>(m.parent_id.as_deref())
    .bind::<Nullable<Text>, _>(m.base_native_session_id.as_deref())
    .bind::<Nullable<Text>, _>(m.result_native_session_id.as_deref())
    .bind::<Nullable<BigInt>, _>(m.completed_at)
    .bind::<Nullable<Text>, _>(m.native_harness.as_deref())
    .execute(conn)?;
    Ok(())
}

pub(super) fn upsert_chat_message_with(
    conn: &mut SqliteConnection,
    m: &StoredChatMessage,
) -> Result<()> {
    diesel::sql_query(
        "INSERT INTO chat_messages
                 (id, session_id, role, parts_json, created_at, parent_id,
                  base_native_session_id, result_native_session_id, completed_at, native_harness,
                  result_native_message_id)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                     COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                         AND (?7 IS NOT NULL OR ?8 IS NOT NULL))), ?11
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(id) DO UPDATE SET
                 parts_json = excluded.parts_json,
                 completed_at = COALESCE(excluded.completed_at, completed_at),
                 result_native_session_id = COALESCE(
                     excluded.result_native_session_id, result_native_session_id),
                 result_native_message_id = COALESCE(
                     excluded.result_native_message_id, result_native_message_id),
                 native_harness = COALESCE(excluded.native_harness, native_harness)",
    )
    .bind::<Text, _>(&m.id)
    .bind::<Text, _>(&m.session_id)
    .bind::<Text, _>(&m.role)
    .bind::<Jsonb, _>(&m.parts_json)
    .bind::<BigInt, _>(m.created_at)
    .bind::<Nullable<Text>, _>(m.parent_id.as_deref())
    .bind::<Nullable<Text>, _>(m.base_native_session_id.as_deref())
    .bind::<Nullable<Text>, _>(m.result_native_session_id.as_deref())
    .bind::<Nullable<BigInt>, _>(m.completed_at)
    .bind::<Nullable<Text>, _>(m.native_harness.as_deref())
    .bind::<Nullable<Text>, _>(m.result_native_message_id.as_deref())
    .execute(conn)?;
    Ok(())
}
