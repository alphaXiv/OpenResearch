use super::TurnsDb;
use crate::Turns;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Jsonb, Nullable, Text};
use store::rows::IdRow;
use store::schema;
use store::{Store, UNFINISHED_TURN_STATES};
use system::error::{anyhow, Result};
use system::lease::Leases;
use system::now_ms;

const RECOVERY_ACTION_SQL: &str =
    "CASE WHEN delivery_state IN ('not_sent', 'rejected') THEN 'retry' ELSE 'continue' END";

pub(crate) const QUIT_ERROR_KIND: &str = "server_quit";

const RESTARTED_ERROR_KIND: &str = "server_restarted";

const RESTART_RETRY_SQL: &str =
    "delivery_state IN ('not_sent', 'rejected') AND restart_retried = 0";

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
pub(crate) struct StoredTurnCheckpoint {
    pub keep_id: String,
    pub offset: u64,
    pub state_json: serde_json::Value,
}

pub(crate) enum TurnCheckpointWrite<'a> {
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

#[derive(Debug, Clone, PartialEq, Eq, Queryable, QueryableByName, Selectable, Insertable)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTurnAdmission {
    Inserted,
    Existing(Box<StoredChatTurn>),
    Conflict,
}

impl TurnsDb<'_> {
    pub(crate) fn write_chat_turn_checkpoint(
        self,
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
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn chat_turn_checkpoint(
        self,
        turn_id: &str,
    ) -> Result<Option<StoredTurnCheckpoint>> {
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

    pub(crate) fn upsert_chat_message_with_checkpoint(
        self,
        m: &StoredChatMessage,
        checkpoint: TurnCheckpointWrite<'_>,
    ) -> Result<Option<String>> {
        let tx = self.begin_immediate()?;
        self.write_chat_turn_checkpoint(checkpoint)?;
        let parent = Turns::upsert_message_on_branch(self.0, m)?;
        tx.commit()?;
        Ok(parent)
    }

    pub(crate) fn reattach_root_recovery_cards(self) -> Result<()> {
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

    pub(crate) fn upsert_chat_recovery_message_if_actionable(
        self,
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
            Turns::upsert_message(self.0, message)?;
            if !exists {
                self.set_chat_session_active_leaf(&message.session_id, Some(&message.id))?;
            }
        }
        transaction.commit()?;
        Ok(actionable)
    }

    pub(crate) fn update_chat_turn_progress(
        self,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<bool> {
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
        Ok(accepted)
    }

    pub(crate) fn complete_chat_turn(self, id: &str) -> Result<bool> {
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

    pub(crate) fn interrupt_chat_turn(self, id: &str) -> Result<()> {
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

    pub(crate) fn fail_chat_turn_for_quit(self, turn_id: &str) -> Result<()> {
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

    pub(crate) fn reconcile_unfinished_chat_turns(
        self,
        leases: &Leases,
    ) -> Result<Vec<StoredChatTurn>> {
        Turns::finalize_usage_turns(self.0, "codex-late:", "cancelled")?;
        self.reconcile_unfinished_chat_turns_inner(leases, true, &[])
    }

    pub(crate) fn reconcile_expired_unfinished_chat_turns(
        self,
        leases: &Leases,
        held: &[String],
    ) -> Result<Vec<StoredChatTurn>> {
        self.reconcile_unfinished_chat_turns_inner(leases, false, held)
    }

    fn reconcile_unfinished_chat_turns_inner(
        self,
        leases: &Leases,
        include_existing_failures: bool,
        held: &[String],
    ) -> Result<Vec<StoredChatTurn>> {
        use schema::chat_turns;
        let transaction = self.begin_immediate()?;
        let leased = leases.at(self.data_dir()).leased_chats(held)?;
        let newly_reconciled: std::collections::HashSet<String> = diesel::sql_query(format!(
            "UPDATE chat_turns
             SET state = 'failed',
                 error_kind = CASE WHEN {RESTART_RETRY_SQL}
                     THEN '{QUIT_ERROR_KIND}' ELSE '{RESTARTED_ERROR_KIND}' END,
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
        .load::<IdRow>(&mut *self.conn())?
        .into_iter()
        .map(|row| row.id)
        .collect();
        transaction.commit()?;
        self.recover_terminal_usage(leases, held)?;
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
}

fn write_message(store: &Store, m: &StoredChatMessage, conflict: &str) -> Result<()> {
    diesel::sql_query(format!(
        "INSERT INTO chat_messages
             (id, session_id, role, parts_json, created_at, parent_id,
              base_native_session_id, result_native_session_id, completed_at, native_harness,
              result_native_message_id)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                 COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                     AND (?7 IS NOT NULL OR ?8 IS NOT NULL))), ?11
         {conflict}"
    ))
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
    .execute(&mut *store.conn())?;
    Ok(())
}

fn messages_since(store: &Store, session_id: &str, since: i64) -> Result<Vec<StoredChatMessage>> {
    Ok(diesel::sql_query(
        // rowid tiebreak: a user message and its reply can share a millisecond.
        "SELECT * FROM chat_messages
         WHERE session_id = ?1 AND created_at >= ?2 ORDER BY created_at ASC, rowid ASC",
    )
    .bind::<diesel::sql_types::Text, _>(session_id)
    .bind::<diesel::sql_types::BigInt, _>(since)
    .load::<StoredChatMessage>(&mut *store.conn())?)
}

fn recent_turns(store: &Store, session_id: &str, limit: usize) -> Result<Vec<StoredChatTurn>> {
    Ok(diesel::sql_query(
        "SELECT * FROM chat_turns WHERE session_id = ?1
         ORDER BY created_at DESC, rowid DESC LIMIT ?2",
    )
    .bind::<Text, _>(session_id)
    .bind::<BigInt, _>(limit as i64)
    .load::<StoredChatTurn>(&mut *store.conn())?)
}

impl Turns {
    pub fn messages(store: &Store, session_id: &str) -> Result<Vec<StoredChatMessage>> {
        messages_since(store, session_id, i64::MIN)
    }

    pub fn message(store: &Store, id: &str) -> Result<Option<StoredChatMessage>> {
        use schema::chat_messages;
        Ok(chat_messages::table
            .find(id)
            .select(StoredChatMessage::as_select())
            .first(&mut *store.conn())
            .optional()?)
    }

    pub fn latest_replies(store: &Store, session_id: &str) -> Result<Vec<StoredChatMessage>> {
        let Some(turn) = Self::latest_turn(store, session_id)? else {
            return Ok(Vec::new());
        };
        let mut messages = messages_since(store, session_id, turn.created_at)?;
        messages.retain(|message| {
            message.role == "assistant" && message.id != turn.assistant_message_id
        });
        messages.extend(Self::message(store, &turn.assistant_message_id)?);
        Ok(messages)
    }

    pub fn latest_turn(store: &Store, session_id: &str) -> Result<Option<StoredChatTurn>> {
        Ok(recent_turns(store, session_id, 1)?.pop())
    }

    pub fn agent_failures(
        store: &Store,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<StoredChatTurn>> {
        Ok(recent_turns(store, session_id, 2)?
            .into_iter()
            .take_while(|turn| {
                turn.created_at > since
                    && turn.state == "failed"
                    && !turn
                        .error_kind
                        .as_deref()
                        .is_some_and(|kind| [QUIT_ERROR_KIND, RESTARTED_ERROR_KIND].contains(&kind))
            })
            .collect())
    }

    pub fn turn_by_client_id(
        store: &Store,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .filter(chat_turns::session_id.eq(session_id))
            .filter(chat_turns::client_turn_id.eq(client_turn_id))
            .select(StoredChatTurn::as_select())
            .first(&mut *store.conn())
            .optional()?)
    }

    pub fn turns_to_resume(store: &Store) -> Result<Vec<StoredChatTurn>> {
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
        .load::<StoredChatTurn>(&mut *store.conn())?)
    }

    pub fn upsert_message(store: &Store, m: &StoredChatMessage) -> Result<()> {
        write_message(
            store,
            m,
            "WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(id) DO UPDATE SET
                 parts_json = excluded.parts_json,
                 completed_at = COALESCE(excluded.completed_at, completed_at),
                 result_native_session_id = COALESCE(
                     excluded.result_native_session_id, result_native_session_id),
                 result_native_message_id = COALESCE(
                     excluded.result_native_message_id, result_native_message_id),
                 native_harness = COALESCE(excluded.native_harness, native_harness)",
        )
    }

    pub fn upsert_message_on_branch(
        store: &Store,
        m: &StoredChatMessage,
    ) -> Result<Option<String>> {
        use schema::{chat_messages, chat_sessions};
        let tx = store.begin_immediate()?;
        let known: Option<Option<String>> = chat_messages::table
            .find(&m.id)
            .select(chat_messages::parent_id)
            .first(&mut *store.conn())
            .optional()?;
        let parent = match &known {
            Some(parent) => parent.clone(),
            None => chat_sessions::table
                .find(&m.session_id)
                .select(chat_sessions::active_leaf_id)
                .first::<Option<String>>(&mut *store.conn())
                .optional()?
                .flatten(),
        };
        Self::upsert_message(
            store,
            &StoredChatMessage {
                parent_id: parent.clone(),
                ..m.clone()
            },
        )?;
        if known.is_none() {
            TurnsDb(store).set_chat_session_active_leaf(&m.session_id, Some(&m.id))?;
        }
        tx.commit()?;
        Ok(parent)
    }

    pub fn set_branch(
        store: &Store,
        session_id: &str,
        messages: &[StoredChatMessage],
        leaf: Option<&str>,
        native: Option<(Option<&str>, Option<&str>)>,
    ) -> Result<()> {
        use schema::chat_sessions as c;
        for message in messages {
            Self::upsert_message(store, message)?;
        }
        match native {
            Some((native_id, fork_at)) => store.update_chat_session(
                session_id,
                (
                    c::active_leaf_id.eq(leaf),
                    c::native_session_id.eq(native_id),
                    c::native_fork_at.eq(fork_at),
                    c::updated_at.eq(now_ms()),
                ),
            ),
            None => store.update_chat_session(session_id, c::active_leaf_id.eq(leaf)),
        }
    }

    pub fn switch_agent(
        store: &Store,
        session_id: &str,
        marker: &StoredChatMessage,
        native_id: Option<&str>,
        fork_at: Option<&str>,
    ) -> Result<()> {
        use schema::chat_sessions as c;
        let tx = store.begin_immediate()?;
        diesel::sql_query(
            "UPDATE chat_messages SET native_harness = (SELECT harness FROM chat_sessions WHERE id = ?1)
             WHERE session_id = ?1 AND native_harness IS NULL
               AND (role = 'user' OR base_native_session_id IS NOT NULL OR result_native_session_id IS NOT NULL)",
        )
        .bind::<Text, _>(session_id)
        .execute(&mut *store.conn())?;
        Self::upsert_message(store, marker)?;
        store.update_chat_session(
            session_id,
            (
                c::native_session_id.eq(native_id),
                c::context_usage_json.eq(None::<serde_json::Value>),
                c::active_leaf_id.eq(&marker.id),
                c::native_fork_at.eq(fork_at),
            ),
        )?;
        tx.commit()
    }

    pub fn append_turn(
        store: &Store,
        user_message: Option<&StoredChatMessage>,
        turn: &StoredChatTurn,
    ) -> Result<ChatTurnAdmission> {
        use schema::{chat_sessions, chat_steer_receipts, chat_turns};
        let session_exists: bool = diesel::select(diesel::dsl::exists(
            chat_sessions::table.find(&turn.session_id),
        ))
        .get_result(&mut *store.conn())?;
        if !session_exists {
            return Err(anyhow!("chat session not found"));
        }
        if let Some(existing) =
            Self::turn_by_client_id(store, &turn.session_id, &turn.client_turn_id)?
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
        .get_result(&mut *store.conn())?;
        if steer_exists {
            return Ok(ChatTurnAdmission::Conflict);
        }
        if let Some(message) = user_message {
            write_message(store, message, "")?;
            TurnsDb(store).set_chat_session_active_leaf(&message.session_id, Some(&message.id))?;
        }
        diesel::insert_into(chat_turns::table)
            .values(turn)
            .execute(&mut *store.conn())?;
        Ok(ChatTurnAdmission::Inserted)
    }

    pub fn fail_turn(
        store: &Store,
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
        .execute(&mut *store.conn())?;
        Ok(changed > 0)
    }

    pub fn reset_for_retry(store: &Store, id: &str, started_at: i64) -> Result<bool> {
        use schema::{chat_messages, chat_turns};
        let transaction = store.begin_immediate()?;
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
        .execute(&mut *store.conn())?;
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
            .execute(&mut *store.conn())?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }
}
