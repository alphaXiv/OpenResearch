use super::*;

/// Normalized transcript entry; `parts_json` is the wire-format parts array
/// the UI renders (orx is the system of record for transcripts, not the
/// harness's own storage).
#[derive(Debug, Clone)]
pub struct StoredChatMessage {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub parts_json: String,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    /// Message this one follows on its branch. NULL only for a branch root.
    pub parent_id: Option<String>,
    /// Harness session id current *before* this turn ran. Re-sampling a turn
    /// resumes from it, so a fork branches the harness's own history instead of
    /// appending onto the sibling's.
    pub base_native_session_id: Option<String>,
    /// Harness session id this turn ended at, recorded on the assistant reply.
    /// Selecting a branch restores it, so the next message continues the branch
    /// on screen rather than whichever fork ran most recently.
    pub result_native_session_id: Option<String>,
    /// Claude message this turn ended at within `result_native_session_id`,
    /// where a fork of the branch past it branches the native session.
    pub result_native_message_id: Option<String>,
    /// The harness that owns both native session ids on this message.
    pub native_harness: Option<String>,
}

/// Where a running turn's harness can go on from, written with the transcript flush it matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTurnCheckpoint {
    pub keep_id: String,
    pub offset: u64,
    pub state_json: String,
}

pub enum TurnCheckpointWrite<'a> {
    Keep,
    Set {
        turn_id: &'a str,
        keep_id: &'a str,
        offset: u64,
        state_json: &'a str,
    },
    /// The transcript moved past the last checkpoint without a new one.
    Clear {
        turn_id: &'a str,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredChatTurn {
    pub id: String,
    pub session_id: String,
    pub user_message_id: Option<String>,
    pub assistant_message_id: String,
    pub client_turn_id: String,
    pub request_hash: String,
    pub prepared_input: String,
    #[serde(skip)]
    pub flag_input: Option<String>,
    pub settings_json: String,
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

#[derive(Debug, Clone)]
pub struct StoredQueuedChatMessage {
    pub id: String,
    pub session_id: String,
    pub client_turn_id: String,
    pub request_hash: String,
    pub payload_json: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTurnAdmission {
    Inserted,
    Existing(Box<StoredChatTurn>),
    Conflict,
}

pub(crate) const CHAT_TURN_LEASE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// Delete turn leases not renewed within the TTL, except `held`, the claim tokens of this
/// process's running turns: a stall or sleep leaves them stale but their turns alive.
/// The recovery a turn cut short offers: replay a prompt the agent never saw, otherwise
/// ask it to carry on, since replaying could repeat work.
const RECOVERY_ACTION_SQL: &str =
    "CASE WHEN delivery_state IN ('not_sent', 'rejected') THEN 'retry' ELSE 'continue' END";

/// A turn cut short that resumes on its own at the next start, or at once past startup.
pub(crate) const QUIT_ERROR_KIND: &str = "server_quit";

/// A crash or a lapsed lease may come from the turn itself, so a turn it cuts short resumes on
/// its own only if the agent never saw its prompt, and only once: a setup that crashes orx
/// retries a message once, not at every start.
const RESTART_RETRY_SQL: &str =
    "delivery_state IN ('not_sent', 'rejected') AND restart_retried = 0";

pub(super) fn expire_turn_leases(conn: &Connection, held: &[String]) -> Result<()> {
    conn.execute(
        "DELETE FROM chat_turn_leases
         WHERE heartbeat_at < ?1 AND claim_token NOT IN (SELECT value FROM json_each(?2))",
        params![
            expired_before(CHAT_TURN_LEASE_TTL),
            serde_json::to_string(held)?
        ],
    )?;
    Ok(())
}

fn write_turn_checkpoint(conn: &Connection, checkpoint: TurnCheckpointWrite<'_>) -> Result<()> {
    match checkpoint {
        TurnCheckpointWrite::Keep => {}
        TurnCheckpointWrite::Set {
            turn_id,
            keep_id,
            offset,
            state_json,
        } => {
            conn.execute(
                "INSERT INTO chat_turn_checkpoints (turn_id, keep_id, offset, state_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(turn_id) DO UPDATE SET keep_id = ?2, offset = ?3, state_json = ?4,
                     updated_at = ?5",
                params![turn_id, keep_id, offset as i64, state_json, now_ms()],
            )?;
        }
        TurnCheckpointWrite::Clear { turn_id } => {
            conn.execute(
                "DELETE FROM chat_turn_checkpoints WHERE turn_id = ?1",
                params![turn_id],
            )?;
        }
    }
    Ok(())
}

pub(super) fn upsert_chat_message_with(conn: &Connection, m: &StoredChatMessage) -> Result<()> {
    conn.execute(
        // A streaming message is written many times; only its parts and a
        // late-arriving harness session id may change, never its place in
        // the tree.
        "INSERT INTO chat_messages
                 (id, session_id, role, parts_json, created_at, parent_id,
                  base_native_session_id, result_native_session_id, completed_at, native_harness,
                  result_native_message_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                     COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                         AND (?7 IS NOT NULL OR ?8 IS NOT NULL))), ?11)
             ON CONFLICT(id) DO UPDATE SET
                 parts_json = excluded.parts_json,
                 completed_at = COALESCE(excluded.completed_at, completed_at),
                 result_native_session_id = COALESCE(
                     excluded.result_native_session_id, result_native_session_id),
                 result_native_message_id = COALESCE(
                     excluded.result_native_message_id, result_native_message_id),
                 native_harness = COALESCE(excluded.native_harness, native_harness)",
        params![
            m.id,
            m.session_id,
            m.role,
            m.parts_json,
            m.created_at,
            m.parent_id,
            m.base_native_session_id,
            m.result_native_session_id,
            m.completed_at,
            m.native_harness,
            m.result_native_message_id
        ],
    )?;
    Ok(())
}

const CHAT_TURN_COLS: &str = "id, session_id, user_message_id, assistant_message_id, \
    client_turn_id, request_hash, prepared_input, settings_json, state, delivery_state, \
    attempt_count, next_retry_at, error_kind, error_message, recovery_action, \
    recovered_by_turn_id, created_at, updated_at, flag_input";

fn row_to_chat_turn(
    row: &rusqlite::Row<'_>,
) -> std::result::Result<StoredChatTurn, rusqlite::Error> {
    Ok(StoredChatTurn {
        id: row.get(0)?,
        session_id: row.get(1)?,
        user_message_id: row.get(2)?,
        assistant_message_id: row.get(3)?,
        client_turn_id: row.get(4)?,
        request_hash: row.get(5)?,
        prepared_input: row.get(6)?,
        flag_input: row.get(18)?,
        settings_json: row.get(7)?,
        state: row.get(8)?,
        delivery_state: row.get(9)?,
        attempt_count: row.get(10)?,
        next_retry_at: row.get(11)?,
        error_kind: row.get(12)?,
        error_message: row.get(13)?,
        recovery_action: row.get(14)?,
        recovered_by_turn_id: row.get(15)?,
        created_at: row.get(16)?,
        updated_at: row.get(17)?,
    })
}

impl Store {
    pub fn chat_turn_leased(&self, chat_session_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_turn_leases WHERE chat_session_id = ?1 AND heartbeat_at >= ?2)",
            params![chat_session_id, expired_before(CHAT_TURN_LEASE_TTL)], |row| row.get(0),
        )?)
    }

    pub fn claim_chat_turn(
        &self,
        chat_session_id: &str,
        token: &str,
        held: &[String],
    ) -> Result<bool> {
        self.clear_stale_data_dir_move_lease()?;
        expire_turn_leases(&self.conn, held)?;
        self.conn.execute(
            "DELETE FROM chat_turn_leases
             WHERE NOT EXISTS (
                 SELECT 1 FROM chat_sessions
                 WHERE chat_sessions.id = chat_turn_leases.chat_session_id
             )",
            [],
        )?;
        let claimed = self.conn.execute(
            "INSERT OR IGNORE INTO chat_turn_leases
                 (chat_session_id, claim_token, heartbeat_at)
             SELECT ?1, ?2, ?3
             WHERE NOT EXISTS (SELECT 1 FROM data_dir_move_lease WHERE id = 1)",
            params![chat_session_id, token, now_ms()],
        )?;
        Ok(claimed == 1)
    }

    pub fn renew_chat_turn(&self, chat_session_id: &str, token: &str) -> Result<bool> {
        let renewed = self.conn.execute(
            "UPDATE chat_turn_leases SET heartbeat_at = ?3
             WHERE chat_session_id = ?1 AND claim_token = ?2",
            params![chat_session_id, token, now_ms()],
        )?;
        Ok(renewed == 1)
    }

    pub fn write_chat_turn_checkpoint(&self, checkpoint: TurnCheckpointWrite<'_>) -> Result<()> {
        write_turn_checkpoint(&self.conn, checkpoint)
    }

    pub fn chat_turn_checkpoint(&self, turn_id: &str) -> Result<Option<StoredTurnCheckpoint>> {
        Ok(self
            .conn
            .query_row(
                "SELECT keep_id, offset, state_json FROM chat_turn_checkpoints WHERE turn_id = ?1",
                params![turn_id],
                |row| {
                    Ok(StoredTurnCheckpoint {
                        keep_id: row.get(0)?,
                        offset: row.get::<_, i64>(1)? as u64,
                        state_json: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Only a server runs turns, so a server holding the engine lock knows every lease it
    /// finds belongs to one that died.
    pub fn clear_chat_turn_leases(&self) -> Result<()> {
        self.conn.execute("DELETE FROM chat_turn_leases", [])?;
        Ok(())
    }

    pub fn release_chat_turn(&self, chat_session_id: &str, token: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM chat_turn_leases
             WHERE chat_session_id = ?1 AND claim_token = ?2",
            params![chat_session_id, token],
        )?;
        Ok(())
    }

    /// The turn the chat's agent is in now, if one is going.
    pub(crate) fn active_chat_turn(&self, chat: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM chat_turns WHERE session_id = ?1
                   AND state IN ('preparing', 'retrying', 'running')
                 ORDER BY created_at DESC LIMIT 1",
                [chat],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Insert or replace a message's parts — assistant messages are rewritten
    /// as their parts stream in.
    pub fn upsert_chat_message(&self, m: &StoredChatMessage) -> Result<()> {
        upsert_chat_message_with(&self.conn, m)
    }

    /// Persist a message on the session's active branch and report its parent.
    /// `m.parent_id` is derived from the session's leaf, not read. Immediate: a
    /// torn read-leaf/append would make a permission card and its own reply
    /// siblings, hiding one of them.
    pub fn upsert_chat_message_on_branch(&self, m: &StoredChatMessage) -> Result<Option<String>> {
        self.upsert_chat_message_with_checkpoint(m, TurnCheckpointWrite::Keep)
    }

    /// [`Self::upsert_chat_message_on_branch`], committing the turn's checkpoint with it so
    /// a resumed turn never applies output the message already shows, or misses some.
    pub fn upsert_chat_message_with_checkpoint(
        &self,
        m: &StoredChatMessage,
        checkpoint: TurnCheckpointWrite<'_>,
    ) -> Result<Option<String>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        write_turn_checkpoint(&tx, checkpoint)?;
        // Outer None = no such row yet; inner None = a row that is a branch root.
        let known: Option<Option<String>> = tx
            .query_row(
                "SELECT parent_id FROM chat_messages WHERE id = ?1",
                params![m.id],
                |row| row.get(0),
            )
            .optional()?;
        let parent = match &known {
            Some(parent) => parent.clone(),
            None => tx
                .query_row(
                    "SELECT active_leaf_id FROM chat_sessions WHERE id = ?1",
                    params![m.session_id],
                    |row| row.get(0),
                )
                .optional()?
                .flatten(),
        };
        upsert_chat_message_with(
            &tx,
            &StoredChatMessage {
                parent_id: parent.clone(),
                ..m.clone()
            },
        )?;
        if known.is_none() {
            tx.execute(
                "UPDATE chat_sessions SET active_leaf_id = ?2 WHERE id = ?1",
                params![m.session_id, m.id],
            )?;
        }
        tx.commit()?;
        Ok(parent)
    }

    /// Reattaches each recovery card stored as a branch root, as a turn without a user message
    /// once left it, to the message before it, since a root card hides the history above it.
    pub fn reattach_root_recovery_cards(&self) -> Result<()> {
        self.conn.execute(
            r#"UPDATE chat_messages AS m SET parent_id = (
                   SELECT p.id FROM chat_messages p
                   WHERE p.session_id = m.session_id
                     AND (p.created_at, p.rowid) < (m.created_at, m.rowid)
                   ORDER BY p.created_at DESC, p.rowid DESC LIMIT 1
               )
               WHERE m.parent_id IS NULL AND m.role = 'assistant'
                 AND instr(m.parts_json, '"id":"turn-recovery"') > 0"#,
            [],
        )?;
        Ok(())
    }

    pub fn upsert_chat_recovery_message_if_actionable(
        &self,
        turn_id: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        let transaction = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let actionable = transaction.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM chat_turns
               WHERE id = ?1 AND state = 'failed' AND recovery_action IS NOT NULL
                 AND recovered_by_turn_id IS NULL
             )",
            params![turn_id],
            |row| row.get::<_, bool>(0),
        )?;
        if actionable {
            let exists = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_messages WHERE id = ?1)",
                params![message.id],
                |row| row.get::<_, bool>(0),
            )?;
            upsert_chat_message_with(&transaction, message)?;
            if !exists {
                transaction.execute(
                    "UPDATE chat_sessions SET active_leaf_id = ?2 WHERE id = ?1",
                    params![message.session_id, message.id],
                )?;
            }
        }
        transaction.commit()?;
        Ok(actionable)
    }

    pub(crate) fn append_chat_turn(
        tx: &rusqlite::Transaction<'_>,
        user_message: Option<&StoredChatMessage>,
        turn: &StoredChatTurn,
    ) -> Result<ChatTurnAdmission> {
        let session_exists = tx
            .query_row(
                "SELECT 1 FROM chat_sessions WHERE id = ?1",
                params![turn.session_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !session_exists {
            return Err(anyhow!("chat session not found"));
        }
        let existing = tx
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns
                     WHERE session_id = ?1 AND client_turn_id = ?2"
                ),
                params![turn.session_id, turn.client_turn_id],
                row_to_chat_turn,
            )
            .optional()?;
        if let Some(existing) = existing {
            return Ok(if existing.request_hash == turn.request_hash {
                ChatTurnAdmission::Existing(Box::new(existing))
            } else {
                ChatTurnAdmission::Conflict
            });
        }
        let steer_exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_steer_receipts WHERE session_id = ?1 AND client_turn_id = ?2)",
            params![turn.session_id, turn.client_turn_id],
            |row| row.get(0),
        )?;
        if steer_exists {
            return Ok(ChatTurnAdmission::Conflict);
        }
        if let Some(message) = user_message {
            tx.execute(
                "INSERT INTO chat_messages
                 (id, session_id, role, parts_json, created_at, parent_id,
                  base_native_session_id, result_native_session_id, completed_at, native_harness)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                         COALESCE(?10, (SELECT harness FROM chat_sessions WHERE id = ?2
                             AND (?7 IS NOT NULL OR ?8 IS NOT NULL))))",
                params![
                    message.id,
                    message.session_id,
                    message.role,
                    message.parts_json,
                    message.created_at,
                    message.parent_id,
                    message.base_native_session_id,
                    message.result_native_session_id,
                    message.completed_at,
                    message.native_harness,
                ],
            )?;
            tx.execute(
                "UPDATE chat_sessions SET active_leaf_id = ?2 WHERE id = ?1",
                params![message.session_id, message.id],
            )?;
        }
        tx.execute(
            "INSERT INTO chat_turns
             (id, session_id, user_message_id, assistant_message_id, client_turn_id,
              request_hash, prepared_input, settings_json, state, delivery_state,
              attempt_count, next_retry_at, error_kind, error_message, recovery_action,
              recovered_by_turn_id, created_at, updated_at, flag_input)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                     ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                turn.id,
                turn.session_id,
                turn.user_message_id,
                turn.assistant_message_id,
                turn.client_turn_id,
                turn.request_hash,
                turn.prepared_input,
                turn.settings_json,
                turn.state,
                turn.delivery_state,
                turn.attempt_count,
                turn.next_retry_at,
                turn.error_kind,
                turn.error_message,
                turn.recovery_action,
                turn.recovered_by_turn_id,
                turn.created_at,
                turn.updated_at,
                turn.flag_input,
            ],
        )?;
        Ok(ChatTurnAdmission::Inserted)
    }

    pub fn get_chat_turn(&self, session_id: &str, turn_id: &str) -> Result<Option<StoredChatTurn>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns WHERE id = ?1 AND session_id = ?2"
                ),
                params![turn_id, session_id],
                row_to_chat_turn,
            )
            .optional()?)
    }

    /// The turn a user message started.
    pub fn chat_turn_for_user_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns
                     WHERE session_id = ?1 AND user_message_id = ?2
                     ORDER BY created_at, rowid LIMIT 1"
                ),
                params![session_id, message_id],
                row_to_chat_turn,
            )
            .optional()?)
    }

    pub fn latest_chat_turn(&self, session_id: &str) -> Result<Option<StoredChatTurn>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns WHERE session_id = ?1
                     ORDER BY created_at DESC, rowid DESC LIMIT 1"
                ),
                params![session_id],
                row_to_chat_turn,
            )
            .optional()?)
    }

    pub(crate) fn steer_receipt(
        &self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<(String, bool)>> {
        Ok(self.conn.query_row(
            "SELECT request_hash, delivered FROM chat_steer_receipts WHERE session_id = ?1 AND client_turn_id = ?2",
            params![session_id, client_turn_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?)
    }

    pub(crate) fn claim_steer(
        &self,
        session_id: &str,
        client_turn_id: &str,
        request_hash: &str,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             AND NOT EXISTS (SELECT 1 FROM chat_turns WHERE session_id = ?1 AND client_turn_id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_queued_messages WHERE session_id = ?1 AND client_turn_id = ?2)",
            params![session_id, client_turn_id, request_hash],
        )? == 1)
    }

    pub(crate) fn finish_steer(&self, session_id: &str, client_turn_id: &str) -> Result<()> {
        self.conn.execute("UPDATE chat_steer_receipts SET delivered = 1 WHERE session_id = ?1 AND client_turn_id = ?2", params![session_id, client_turn_id])?;
        Ok(())
    }

    pub(crate) fn discard_steer(&self, session_id: &str, client_turn_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM chat_steer_receipts WHERE session_id = ?1 AND client_turn_id = ?2 AND delivered = 0", params![session_id, client_turn_id])?;
        Ok(())
    }

    pub fn get_chat_turn_by_client_id(
        &self,
        session_id: &str,
        client_turn_id: &str,
    ) -> Result<Option<StoredChatTurn>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {CHAT_TURN_COLS} FROM chat_turns
                     WHERE session_id = ?1 AND client_turn_id = ?2"
                ),
                params![session_id, client_turn_id],
                row_to_chat_turn,
            )
            .optional()?)
    }

    pub fn has_chat_submission(&self, session_id: &str, client_turn_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_queued_messages WHERE session_id = ?1 AND client_turn_id = ?2)
                 OR EXISTS(SELECT 1 FROM chat_turns WHERE session_id = ?1 AND client_turn_id = ?2)
                 OR EXISTS(SELECT 1 FROM chat_steer_receipts WHERE session_id = ?1 AND client_turn_id = ?2 AND delivered = 1)",
            params![session_id, client_turn_id],
            |row| row.get(0),
        )?)
    }

    pub fn chat_native_thread_has_named_model(
        &self,
        session_id: &str,
        native_session_id: &str,
    ) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM chat_turns t
                JOIN chat_messages m ON m.id = t.assistant_message_id
                WHERE t.session_id = ?1 AND m.result_native_session_id = ?2
                  AND json_extract(t.settings_json, '$.model') IS NOT NULL
            )",
            params![session_id, native_session_id],
            |row| row.get(0),
        )?)
    }

    pub fn insert_queued_chat_message(&self, message: &StoredQueuedChatMessage) -> Result<()> {
        let changed = self.conn.execute(
            "INSERT INTO chat_queued_messages
             (id, session_id, client_turn_id, request_hash, payload_json, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6
             WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             AND NOT EXISTS (SELECT 1 FROM chat_steer_receipts WHERE session_id = ?2 AND client_turn_id = ?3)",
            params![
                message.id,
                message.session_id,
                message.client_turn_id,
                message.request_hash,
                message.payload_json,
                message.created_at,
            ],
        )?;
        if changed == 0 {
            return Err(anyhow!(
                "chat session not found or message already admitted as steering"
            ));
        }
        Ok(())
    }

    pub fn update_queued_chat_message(&self, id: &str, payload_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_queued_messages SET payload_json = ?2 WHERE id = ?1",
            params![id, payload_json],
        )?;
        Ok(())
    }

    pub fn delete_queued_chat_message(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM chat_queued_messages WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// Deletes a queued message consumed as a steer and records its original
    /// submission id and request hash as a delivered steer receipt so a retry
    /// of the original send cannot execute it a second time.
    pub fn consume_queued_steer_message(&self, id: &str) -> Result<()> {
        let tx = self.begin_immediate()?;
        tx.execute(
            "INSERT OR IGNORE INTO chat_steer_receipts (session_id, client_turn_id, request_hash, delivered)
             SELECT session_id, client_turn_id, request_hash, 1
             FROM chat_queued_messages
             WHERE id = ?1",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM chat_queued_messages WHERE id = ?1",
            params![id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_queued_chat_messages_for_session(&self, session_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM chat_queued_messages WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(())
    }

    pub fn list_queued_chat_messages(&self) -> Result<Vec<StoredQueuedChatMessage>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, client_turn_id, request_hash, payload_json, created_at
             FROM chat_queued_messages ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredQueuedChatMessage {
                id: row.get(0)?,
                session_id: row.get(1)?,
                client_turn_id: row.get(2)?,
                request_hash: row.get(3)?,
                payload_json: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn list_queued_chat_messages_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<StoredQueuedChatMessage>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, client_turn_id, request_hash, payload_json, created_at
             FROM chat_queued_messages WHERE session_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id], |row| {
            Ok(StoredQueuedChatMessage {
                id: row.get(0)?,
                session_id: row.get(1)?,
                client_turn_id: row.get(2)?,
                request_hash: row.get(3)?,
                payload_json: row.get(4)?,
                created_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn update_chat_turn_progress(
        &self,
        id: &str,
        state: &str,
        delivery_state: &str,
        attempt_count: i64,
        next_retry_at: Option<i64>,
    ) -> Result<()> {
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.begin_immediate())
            .transpose()?;
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE chat_turns SET state = ?2, delivery_state = ?3, attempt_count = ?4,
                 next_retry_at = ?5, updated_at = ?6
             WHERE id = ?1 AND state IN ('preparing', 'retrying', 'running')",
            params![id, state, delivery_state, attempt_count, next_retry_at, now],
        )?;
        let accepted = changed != 0 && state == "running" && delivery_state == "accepted";
        if accepted {
            self.confirm_flag_wake_delivery(id, now)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        if accepted {
            crate::commands::up::api_v2::flag_turn_changed(self, id);
        }
        Ok(())
    }

    pub fn complete_chat_turn(&self, id: &str) -> Result<bool> {
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.begin_immediate())
            .transpose()?;
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE chat_turns SET state = 'completed', delivery_state = 'accepted', next_retry_at = NULL,
                 error_kind = NULL, error_message = NULL, recovery_action = NULL,
                 updated_at = ?2 WHERE id = ?1
                   AND state IN ('preparing', 'retrying', 'running')",
            params![id, now],
        )?;
        if changed != 0 {
            self.confirm_flag_wake_delivery(id, now)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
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
        let changed = self.conn.execute(
            "UPDATE chat_turns SET state = 'failed', delivery_state = ?2,
                 next_retry_at = NULL, error_kind = ?3, error_message = ?4,
                 recovery_action = ?5, updated_at = ?6 WHERE id = ?1
                   AND state IN ('preparing', 'retrying', 'running')",
            params![
                id,
                delivery_state,
                error_kind,
                error_message,
                recovery_action,
                now_ms(),
            ],
        )?;
        Ok(changed > 0)
    }

    pub fn interrupt_chat_turn(&self, id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_turns SET state = 'interrupted', next_retry_at = NULL,
                 recovery_action = NULL, error_kind = 'cancelled', updated_at = ?2
             WHERE id = ?1 AND state IN ('preparing', 'retrying', 'running', 'failed')
               AND recovered_by_turn_id IS NULL",
            params![id, now_ms()],
        )?;
        Ok(())
    }

    /// Claim a terminal recovery action exactly once. `Retry` reuses this row;
    /// `Continue` records the newly-created recovery turn after admission.
    pub fn mark_chat_turn_recovered(&self, id: &str, recovered_by: &str) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE chat_turns SET recovered_by_turn_id = ?2, recovery_action = NULL,
                 updated_at = ?3
             WHERE id = ?1 AND recovered_by_turn_id IS NULL AND state = 'failed'",
            params![id, recovered_by, now_ms()],
        )?;
        Ok(changed > 0)
    }

    pub fn mark_chat_turn_recovered_with_message(
        &self,
        id: &str,
        recovered_by: &str,
        message: &StoredChatMessage,
    ) -> Result<bool> {
        let transaction = self.begin_immediate()?;
        let changed = transaction.execute(
            "UPDATE chat_turns SET recovered_by_turn_id = ?2, recovery_action = NULL,
                 updated_at = ?3
             WHERE id = ?1 AND recovered_by_turn_id IS NULL AND state = 'failed'",
            params![id, recovered_by, now_ms()],
        )?;
        if changed > 0 {
            upsert_chat_message_with(&transaction, message)?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    pub fn reset_chat_turn_for_retry(&self, id: &str, started_at: i64) -> Result<bool> {
        let transaction = self.begin_immediate()?;
        let changed = transaction.execute(
            "UPDATE chat_turns SET state = 'preparing', delivery_state = 'not_sent',
                 attempt_count = 0, next_retry_at = NULL, error_kind = NULL,
                 error_message = NULL, recovery_action = NULL, updated_at = ?2
             WHERE id = ?1 AND state = 'failed' AND recovery_action = 'retry'
                   AND recovered_by_turn_id IS NULL",
            params![id, started_at],
        )?;
        if changed > 0 {
            transaction.execute(
                "UPDATE chat_messages SET completed_at = NULL, created_at = ?2 WHERE id =
                 (SELECT assistant_message_id FROM chat_turns WHERE id = ?1)",
                params![id, started_at],
            )?;
        }
        transaction.commit()?;
        Ok(changed > 0)
    }

    pub fn set_chat_turn_settings(&self, id: &str, settings_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_turns SET settings_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, settings_json, now_ms()],
        )?;
        Ok(())
    }

    /// Fail an in-flight turn because this server is quitting, so the next start resumes it.
    pub fn fail_chat_turn_for_quit(&self, turn_id: &str) -> Result<()> {
        self.conn.execute(
            &format!(
                "UPDATE chat_turns
                 SET state = 'failed', error_kind = '{QUIT_ERROR_KIND}',
                     error_message = 'OpenResearch quit before this turn finished.',
                     recovery_action = {RECOVERY_ACTION_SQL},
                     next_retry_at = NULL, updated_at = ?1
                 WHERE state IN ('preparing', 'retrying', 'running')
                   AND id = ?2"
            ),
            params![now_ms(), turn_id],
        )?;
        Ok(())
    }

    /// Turns that resume on their own ([`QUIT_ERROR_KIND`]) and are still their chat's latest
    /// and unrecovered, oldest first.
    pub fn chat_turns_to_resume(&self) -> Result<Vec<StoredChatTurn>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_TURN_COLS} FROM chat_turns
             WHERE state = 'failed' AND error_kind = '{QUIT_ERROR_KIND}'
               AND recovery_action IS NOT NULL AND recovered_by_turn_id IS NULL
               AND NOT EXISTS (
                 SELECT 1 FROM chat_turns later
                 WHERE later.session_id = chat_turns.session_id
                   AND (later.created_at, later.rowid) > (chat_turns.created_at, chat_turns.rowid)
               )
             ORDER BY created_at ASC"
        ))?;
        let rows = stmt.query_map([], row_to_chat_turn)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// On server startup no in-flight task survives. Convert unfinished rows
    /// into explicit, user-recoverable terminal states without replaying them.
    pub fn reconcile_unfinished_chat_turns(&self) -> Result<Vec<StoredChatTurn>> {
        // Sub-agent usage outliving its parent turn: its native connection died with the server.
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
        let now = now_ms();
        let transaction = self.begin_immediate()?;
        expire_turn_leases(&transaction, held)?;
        let newly_reconciled = {
            let mut statement = transaction.prepare(
                "SELECT id FROM chat_turns
                 WHERE state IN ('preparing', 'retrying', 'running')
                   AND NOT EXISTS (
                     SELECT 1 FROM chat_turn_leases
                     WHERE chat_turn_leases.chat_session_id = chat_turns.session_id
                   )",
            )?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<std::collections::HashSet<_>, _>>()?
        };
        transaction.execute(
            &format!(
                "UPDATE chat_turns
                 SET state = 'failed',
                     error_kind = CASE WHEN {RESTART_RETRY_SQL}
                         THEN 'server_quit' ELSE 'server_restarted' END,
                     restart_retried = restart_retried OR ({RESTART_RETRY_SQL}),
                     error_message = 'OpenResearch restarted before this turn finished.',
                     recovery_action = {RECOVERY_ACTION_SQL},
                     next_retry_at = NULL, updated_at = ?1
                 WHERE state IN ('preparing', 'retrying', 'running')
                   AND NOT EXISTS (
                     SELECT 1 FROM chat_turn_leases
                     WHERE chat_turn_leases.chat_session_id = chat_turns.session_id
                   )"
            ),
            params![now],
        )?;
        transaction.commit()?;
        self.recover_terminal_usage()?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CHAT_TURN_COLS} FROM chat_turns
             WHERE state = 'failed' AND recovery_action IS NOT NULL
               AND recovered_by_turn_id IS NULL
             ORDER BY created_at ASC"
        ))?;
        let rows = stmt.query_map([], row_to_chat_turn)?;
        let rows = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        if include_existing_failures {
            Ok(rows)
        } else {
            Ok(rows
                .into_iter()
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
        let mut query = self.conn.prepare(
            "SELECT assistant_message_id FROM chat_turns WHERE session_id = ?1
             AND state != 'completed' AND delivery_state != 'accepted'",
        )?;
        let replies = query
            .query_map([session_id], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(replies)
    }

    /// A chat's messages created at or after `since`, oldest first.
    pub fn list_chat_messages_since(
        &self,
        session_id: &str,
        since: i64,
    ) -> Result<Vec<StoredChatMessage>> {
        let mut stmt = self.conn.prepare(
            // rowid tiebreak: a user message and its reply can share a millisecond.
            "SELECT id, session_id, role, parts_json, created_at, parent_id,
                    base_native_session_id, result_native_session_id, completed_at, native_harness,
                    result_native_message_id
             FROM chat_messages
             WHERE session_id = ?1 AND created_at >= ?2 ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id, since], |row| {
            Ok(StoredChatMessage {
                id: row.get(0)?,
                session_id: row.get(1)?,
                role: row.get(2)?,
                parts_json: row.get(3)?,
                created_at: row.get(4)?,
                completed_at: row.get(8)?,
                parent_id: row.get(5)?,
                base_native_session_id: row.get(6)?,
                result_native_session_id: row.get(7)?,
                native_harness: row.get(9)?,
                result_native_message_id: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn has_chat_messages(&self, session_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM chat_messages WHERE session_id = ?1)",
            params![session_id],
            |row| row.get(0),
        )?)
    }

    /// Message ids that start with `msg_` and `hex`, at most two: enough to
    /// tell a unique match from an ambiguous one.
    pub fn chat_message_ids_with_prefix(&self, hex: &str) -> Result<Vec<String>> {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM chat_messages WHERE id GLOB ?1 LIMIT 2")?;
        let rows = stmt.query_map([format!("msg_{hex}*")], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// A single chat message by id (used to reconcile a message's persisted
    /// state against an in-memory copy mid-turn). `None` if it doesn't exist.
    pub fn get_chat_message(&self, id: &str) -> Result<Option<StoredChatMessage>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, session_id, role, parts_json, created_at, parent_id,
                        base_native_session_id, result_native_session_id, completed_at, native_harness,
                        result_native_message_id
                 FROM chat_messages WHERE id = ?1",
                params![id],
                |row| {
                    Ok(StoredChatMessage {
                        id: row.get(0)?,
                        session_id: row.get(1)?,
                        role: row.get(2)?,
                        parts_json: row.get(3)?,
                        created_at: row.get(4)?,
                        completed_at: row.get(8)?,
                        parent_id: row.get(5)?,
                        base_native_session_id: row.get(6)?,
                        result_native_session_id: row.get(7)?,
                        native_harness: row.get(9)?,
                        result_native_message_id: row.get(10)?,
                    })
                },
            )
            .optional()?)
    }
}
