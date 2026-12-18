use super::schema;
use super::TurnsDb;
use crate::Turns;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use store::Store;
use system::error::{anyhow, Result};
use system::lease::Leases;
use system::now_ms;

type RecoveryAction = diesel::dsl::case_when<
    diesel::dsl::EqAny<schema::chat_turns::delivery_state, [&'static str; 2]>,
    diesel::dsl::AsExprOf<&'static str, Text>,
    Text,
>;

fn recovery_action(
) -> diesel::helper_types::Otherwise<RecoveryAction, diesel::dsl::AsExprOf<&'static str, Text>> {
    diesel::dsl::case_when(
        schema::chat_turns::delivery_state.eq_any(UNDELIVERED),
        "retry".into_sql::<Text>(),
    )
    .otherwise("continue".into_sql::<Text>())
}

const UNDELIVERED: [&str; 2] = ["not_sent", "rejected"];

pub(crate) const QUIT_ERROR_KIND: &str = "server_quit";

const RESTARTED_ERROR_KIND: &str = "server_restarted";

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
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
    pub native_harness: Option<agents::Harness>,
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

#[derive(Debug, Clone, PartialEq, Eq, Queryable, Selectable, Insertable)]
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
        owners: store::Owners,
        m: &StoredChatMessage,
        checkpoint: TurnCheckpointWrite<'_>,
    ) -> Result<Option<String>> {
        let tx = self.begin_immediate()?;
        self.write_chat_turn_checkpoint(checkpoint)?;
        let parent = Turns::upsert_message_on_branch(self.0, owners, m)?;
        tx.commit()?;
        Ok(parent)
    }

    pub(crate) fn reattach_root_recovery_cards(self) -> Result<()> {
        use schema::chat_messages as m;
        let tx = self.begin_immediate()?;
        let roots = m::table
            .filter(m::parent_id.is_null())
            .filter(m::role.eq("assistant"))
            .select((
                m::id,
                m::session_id,
                m::created_at,
                store_sql::rowid(m::table),
                m::parts_json,
            ))
            .load::<(String, String, i64, i64, serde_json::Value)>(&mut *self.conn())?;
        for (id, session_id, created_at, rowid, parts) in roots {
            let elements: Vec<&serde_json::Value> = match &parts {
                serde_json::Value::Array(parts) => parts.iter().collect(),
                serde_json::Value::Object(parts) => parts.values().collect(),
                _ => Vec::new(),
            };
            if !elements
                .iter()
                .any(|part| part.get("id").and_then(|id| id.as_str()) == Some("turn-recovery"))
            {
                continue;
            }
            let parent = m::table
                .filter(m::session_id.eq(&session_id))
                .filter(store_sql::row_lt(
                    (m::created_at, store_sql::rowid(m::table)),
                    (created_at.into_sql::<BigInt>(), rowid.into_sql::<BigInt>()),
                ))
                .order((m::created_at.desc(), store_sql::rowid(m::table).desc()))
                .select(m::id)
                .first::<String>(&mut *self.conn())
                .optional()?;
            diesel::update(m::table.find(&id))
                .set(m::parent_id.eq(parent))
                .execute(&mut *self.conn())?;
        }
        tx.commit()
    }

    pub(crate) fn upsert_chat_recovery_message_if_actionable(
        self,
        owners: store::Owners,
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
            Turns::upsert_message(self.0, owners, message)?;
            if !exists {
                self.set_chat_session_active_leaf(&message.session_id, Some(&message.id))?;
            }
        }
        transaction.commit()?;
        Ok(actionable)
    }

    pub(crate) fn update_chat_turn_progress(
        self,
        owners: store::Owners,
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
            self.confirm_flag_wake_delivery(owners, id, now)?;
        }
        tx.commit()?;
        Ok(accepted)
    }

    fn confirm_flag_wake_delivery(
        self,
        owners: store::Owners,
        turn_id: &str,
        now: i64,
    ) -> Result<()> {
        use schema::chat_turns;
        let Some((session_id, client_turn_id)) = chat_turns::table
            .find(turn_id)
            .select((chat_turns::session_id, chat_turns::client_turn_id))
            .first::<(String, String)>(&mut *self.conn())
            .optional()?
        else {
            return Ok(());
        };
        owners
            .runs
            .confirm_flag_wake_delivery(self.0, &session_id, &client_turn_id, now)
    }

    pub(crate) fn complete_chat_turn(self, owners: store::Owners, id: &str) -> Result<bool> {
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
            self.confirm_flag_wake_delivery(owners, id, now)?;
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
        use schema::chat_turns as t;
        diesel::update(
            t::table
                .filter(t::state.eq_any(["preparing", "retrying", "running"]))
                .filter(t::id.eq(turn_id)),
        )
        .set((
            t::state.eq("failed"),
            t::error_kind.eq(QUIT_ERROR_KIND),
            t::error_message.eq("OpenResearch quit before this turn finished."),
            t::recovery_action.eq(recovery_action().nullable()),
            t::next_retry_at.eq(None::<i64>),
            t::updated_at.eq(now_ms()),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn reconcile_unfinished_chat_turns(
        self,
        leases: &Leases,
    ) -> Result<Vec<StoredChatTurn>> {
        for harness in agents::Harness::BUILTIN {
            Turns::finalize_usage_turns(self.0, &format!("{harness}-late:"), "cancelled")?;
        }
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
        let restart_retry = || {
            chat_turns::delivery_state
                .eq_any(UNDELIVERED)
                .and(chat_turns::restart_retried.eq(false))
        };
        let newly_reconciled: std::collections::HashSet<String> = diesel::update(
            chat_turns::table
                .filter(chat_turns::state.eq_any(["preparing", "retrying", "running"]))
                .filter(chat_turns::session_id.ne_all(&leased)),
        )
        .set((
            chat_turns::state.eq("failed"),
            chat_turns::error_kind.eq(diesel::dsl::case_when(
                restart_retry(),
                QUIT_ERROR_KIND.into_sql::<Text>(),
            )
            .otherwise(RESTARTED_ERROR_KIND.into_sql::<Text>())
            .nullable()),
            chat_turns::restart_retried.eq(chat_turns::restart_retried.or(restart_retry())),
            chat_turns::error_message.eq("OpenResearch restarted before this turn finished."),
            chat_turns::recovery_action.eq(recovery_action().nullable()),
            chat_turns::next_retry_at.eq(None::<i64>),
            chat_turns::updated_at.eq(now_ms()),
        ))
        .returning(chat_turns::id)
        .get_results::<String>(&mut *self.conn())?
        .into_iter()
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

fn message_row(
    store: &Store,
    owners: store::Owners,
    m: &StoredChatMessage,
) -> Result<StoredChatMessage> {
    let native_harness = match &m.native_harness {
        Some(harness) => Some(harness.clone()),
        None if m.base_native_session_id.is_some() || m.result_native_session_id.is_some() => {
            owners.chats.chat_session_harness(store, &m.session_id)?
        }
        None => None,
    };
    Ok(StoredChatMessage {
        native_harness,
        ..m.clone()
    })
}

fn messages_since(store: &Store, session_id: &str, since: i64) -> Result<Vec<StoredChatMessage>> {
    use schema::chat_messages as m;
    Ok(m::table
        .filter(m::session_id.eq(session_id))
        .filter(m::created_at.ge(since))
        .order((m::created_at.asc(), store_sql::rowid(m::table).asc()))
        .select(StoredChatMessage::as_select())
        .load(&mut *store.conn())?)
}

fn recent_turns(store: &Store, session_id: &str, limit: usize) -> Result<Vec<StoredChatTurn>> {
    use schema::chat_turns as t;
    Ok(t::table
        .filter(t::session_id.eq(session_id))
        .order((t::created_at.desc(), store_sql::rowid(t::table).desc()))
        .limit(limit as i64)
        .select(StoredChatTurn::as_select())
        .load(&mut *store.conn())?)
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
        use schema::chat_turns as t;
        let later = diesel::alias!(schema::chat_turns as later);
        Ok(t::table
            .filter(t::state.eq("failed"))
            .filter(t::error_kind.eq(QUIT_ERROR_KIND))
            .filter(t::recovery_action.is_not_null())
            .filter(t::recovered_by_turn_id.is_null())
            .filter(diesel::dsl::not(diesel::dsl::exists(
                later
                    .filter(later.field(t::session_id).eq(t::session_id))
                    .filter(store_sql::row_gt(
                        (later.field(t::created_at), store_sql::alias_rowid(later)),
                        (t::created_at, store_sql::rowid(t::table)),
                    )),
            )))
            .order(t::created_at.asc())
            .select(StoredChatTurn::as_select())
            .load(&mut *store.conn())?)
    }

    pub fn upsert_message(
        store: &Store,
        owners: store::Owners,
        m: &StoredChatMessage,
    ) -> Result<()> {
        use diesel::upsert::excluded;
        use schema::chat_messages as c;
        let tx = store.begin_immediate()?;
        if !owners.chats.chat_session_exists(store, &m.session_id)? {
            return tx.commit();
        }
        diesel::insert_into(c::table)
            .values(message_row(store, owners, m)?)
            .on_conflict(c::id)
            .do_update()
            .set((
                c::parts_json.eq(excluded(c::parts_json)),
                c::completed_at.eq(store_sql::coalesce_nullable(
                    excluded(c::completed_at),
                    c::completed_at,
                )),
                c::result_native_session_id.eq(store_sql::coalesce_nullable(
                    excluded(c::result_native_session_id),
                    c::result_native_session_id,
                )),
                c::result_native_message_id.eq(store_sql::coalesce_nullable(
                    excluded(c::result_native_message_id),
                    c::result_native_message_id,
                )),
                c::native_harness.eq(store_sql::coalesce_nullable(
                    excluded(c::native_harness),
                    c::native_harness,
                )),
            ))
            .execute(&mut *store.conn())?;
        tx.commit()
    }

    pub fn upsert_message_on_branch(
        store: &Store,
        owners: store::Owners,
        m: &StoredChatMessage,
    ) -> Result<Option<String>> {
        use schema::{chat_messages, turn_sessions};
        let tx = store.begin_immediate()?;
        let known: Option<Option<String>> = chat_messages::table
            .find(&m.id)
            .select(chat_messages::parent_id)
            .first(&mut *store.conn())
            .optional()?;
        let parent = match &known {
            Some(parent) => parent.clone(),
            None => turn_sessions::table
                .find(&m.session_id)
                .select(turn_sessions::active_leaf_id)
                .first::<Option<String>>(&mut *store.conn())
                .optional()?
                .flatten(),
        };
        Self::upsert_message(
            store,
            owners,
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
        owners: store::Owners,
        session_id: &str,
        messages: &[StoredChatMessage],
        leaf: Option<&str>,
        native: Option<(Option<&str>, Option<&str>)>,
    ) -> Result<()> {
        use schema::turn_sessions as t;
        for message in messages {
            Self::upsert_message(store, owners, message)?;
        }
        match native {
            Some((native_id, fork_at)) => {
                let tx = store.begin_immediate()?;
                super::sessions::update!(
                    store,
                    session_id,
                    t::active_leaf_id.eq(leaf),
                    t::native_session_id.eq(native_id),
                    t::native_fork_at.eq(fork_at),
                )?;
                TurnsDb(store).touch_chat_session(owners, session_id)?;
                tx.commit()
            }
            None => super::sessions::update!(store, session_id, t::active_leaf_id.eq(leaf)),
        }
    }

    pub fn switch_agent(
        store: &Store,
        owners: store::Owners,
        session_id: &str,
        marker: &StoredChatMessage,
        native_id: Option<&str>,
        fork_at: Option<&str>,
    ) -> Result<()> {
        use schema::turn_sessions as t;
        let tx = store.begin_immediate()?;
        let harness = owners.chats.chat_session_harness(store, session_id)?;
        diesel::update(
            schema::chat_messages::table
                .filter(schema::chat_messages::session_id.eq(session_id))
                .filter(schema::chat_messages::native_harness.is_null())
                .filter(
                    schema::chat_messages::role
                        .eq("user")
                        .or(schema::chat_messages::base_native_session_id.is_not_null())
                        .or(schema::chat_messages::result_native_session_id.is_not_null()),
                ),
        )
        .set(schema::chat_messages::native_harness.eq(harness))
        .execute(&mut *store.conn())?;
        Self::upsert_message(store, owners, marker)?;
        super::sessions::update!(
            store,
            session_id,
            t::native_session_id.eq(native_id),
            t::context_usage_json.eq(None::<serde_json::Value>),
            t::active_leaf_id.eq(&marker.id),
            t::native_fork_at.eq(fork_at),
        )?;
        tx.commit()
    }

    pub fn append_turn(
        store: &Store,
        owners: store::Owners,
        user_message: Option<&StoredChatMessage>,
        turn: &StoredChatTurn,
    ) -> Result<ChatTurnAdmission> {
        use schema::chat_turns;
        let chats = owners.chats;
        if !chats.chat_session_exists(store, &turn.session_id)? {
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
        if chats.steer_receipt_exists(store, &turn.session_id, &turn.client_turn_id)? {
            return Ok(ChatTurnAdmission::Conflict);
        }
        if let Some(message) = user_message {
            diesel::insert_into(schema::chat_messages::table)
                .values(message_row(store, owners, message)?)
                .execute(&mut *store.conn())?;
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

pub const UNFINISHED_TURN_STATES: [&str; 3] = ["preparing", "retrying", "running"];
