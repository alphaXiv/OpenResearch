use super::schema;
use super::TurnsDb;
use crate::{stored_to_wire, TurnEvent, Turns};
use agents::transcript::WireMessage;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text};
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
            if let Some(parent) = parent {
                diesel::update(m::table.find(&id))
                    .set(m::parent_id.eq(parent))
                    .execute(&mut *self.conn())?;
            }
        }
        tx.commit()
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

fn insert_message(store: &Store, owners: store::Owners, m: &StoredChatMessage) -> Result<()> {
    let native_harness = match &m.native_harness {
        Some(harness) => Some(harness.clone()),
        None if m.base_native_session_id.is_some() || m.result_native_session_id.is_some() => {
            owners.chats.chat_session_harness(store, &m.session_id)?
        }
        None => None,
    };
    diesel::insert_into(schema::chat_messages::table)
        .values(StoredChatMessage {
            native_harness,
            ..m.clone()
        })
        .execute(&mut *store.conn())?;
    Ok(())
}

pub(crate) struct MessageWrites<'a> {
    store: &'a Store,
    events: Vec<TurnEvent>,
}

impl MessageWrites<'_> {
    pub(crate) fn save(
        &mut self,
        session_id: &str,
        mut message: WireMessage,
    ) -> Result<WireMessage> {
        crate::targets::cap_tool_parts(&mut message.parts);
        self.upsert_message(session_id, &mut message, None)?;
        Ok(message)
    }

    pub(crate) fn upsert_message(
        &mut self,
        session_id: &str,
        message: &mut WireMessage,
        turn: Option<&crate::ctx::TurnCtx>,
    ) -> Result<Option<usize>> {
        use diesel::query_dsl::methods::FilterDsl;
        use diesel::upsert::excluded;
        use schema::{chat_messages as c, turn_sessions as t};

        let exists = diesel::select(diesel::dsl::exists(c::table.find(&message.id)))
            .get_result::<bool>(&mut *self.store.conn())?;
        if !exists && message.parent_id.is_none() {
            message.parent_id = t::table
                .find(session_id)
                .select(t::active_leaf_id)
                .first(&mut *self.store.conn())?;
        }

        let completed = store_sql::coalesce_nullable(excluded(c::completed_at), c::completed_at);
        let session = store_sql::coalesce_nullable(
            excluded(c::result_native_session_id),
            c::result_native_session_id,
        );
        let native = store_sql::coalesce_nullable(
            excluded(c::result_native_message_id),
            c::result_native_message_id,
        );
        let harness = store_sql::coalesce_nullable(excluded(c::native_harness), c::native_harness);

        let written = diesel::insert_into(c::table)
            .values((
                c::id.eq(&message.id),
                c::session_id.eq(session_id),
                c::role.eq(&message.role),
                c::parts_json.eq(serde_json::to_value(&message.parts)?),
                c::created_at.eq(message.created_at),
                c::completed_at.eq(message.completed_at),
                c::parent_id.eq(&message.parent_id),
                c::result_native_session_id
                    .eq(turn.and_then(|ctx| ctx.native_session_id.as_deref())),
                c::result_native_message_id
                    .eq(turn.and_then(|ctx| ctx.native_message_id.as_deref())),
                c::native_harness.eq(turn.map(|ctx| &ctx.harness)),
            ))
            .on_conflict(c::id)
            .do_update()
            .set((
                c::parts_json.eq(excluded(c::parts_json)),
                c::completed_at.eq(completed),
                c::result_native_session_id.eq(session),
                c::result_native_message_id.eq(native),
                c::native_harness.eq(harness),
            ))
            .filter(
                c::parts_json
                    .ne(excluded(c::parts_json))
                    .or(c::completed_at.is_not(completed))
                    .or(c::result_native_session_id.is_not(session))
                    .or(c::result_native_message_id.is_not(native))
                    .or(c::native_harness.is_not(harness))
                    .or(turn.is_none().into_sql::<Bool>()),
            )
            .returning((
                c::session_id,
                c::role,
                c::created_at,
                c::completed_at,
                c::parent_id,
                store_sql::length(c::parts_json),
            ))
            .get_result::<(String, String, i64, Option<i64>, Option<String>, i64)>(
                &mut *self.store.conn(),
            )
            .optional()?;
        let Some((session_id, role, created_at, completed_at, parent_id, bytes)) = written else {
            return Ok(None);
        };
        if !exists {
            TurnsDb(self.store).set_chat_session_active_leaf(&session_id, Some(&message.id))?;
        }

        message.role = role;
        message.created_at = created_at;
        message.completed_at = completed_at;
        message.parent_id = parent_id;
        self.events.push(TurnEvent::message(message, &session_id));
        Ok(Some(bytes as usize))
    }
}

#[derive(Queryable, QueryableByName, Selectable)]
#[diesel(table_name = schema::chat_messages, check_for_backend(diesel::sqlite::Sqlite))]
pub struct BranchMessage {
    pub id: String,
    pub parent_id: Option<String>,
    pub role: String,
    pub base_native_session_id: Option<String>,
    pub result_native_session_id: Option<String>,
    pub result_native_message_id: Option<String>,
    pub native_harness: Option<agents::Harness>,
}

#[derive(QueryableByName)]
struct NativeAncestor {
    #[diesel(embed)]
    message: BranchMessage,
    #[diesel(sql_type = Bool)]
    possible: bool,
}

pub fn visit_branch_until(
    store: &Store,
    session: &str,
    leaf: &str,
    tool: Option<&str>,
    mut visit: impl FnMut(&BranchMessage, bool) -> Result<bool>,
) -> Result<()> {
    use diesel::sqlite::expression::dsl::{json_array_length, json_extract_string};
    use schema::chat_messages as m;
    let possible_tool = diesel::dsl::case_when(
        tool.is_some().into_sql::<Bool>(),
        json_array_length(m::parts_json)
            .ne(1)
            .or(json_extract_string(m::parts_json, "$[0].tool").is(tool.unwrap_or_default())),
    )
    .otherwise(false.into_sql::<Bool>());
    let rows = m::table
        .filter(m::session_id.eq(session))
        .select((BranchMessage::as_select(), possible_tool));
    let first = rows
        .filter(m::id.eq(leaf))
        .first(&mut *store.conn())
        .optional()?;
    let Some((message, possible)) = first else {
        let fallback = rows
            .order((m::created_at.desc(), store_sql::rowid(m::table).desc()))
            .load(&mut *store.conn())?;
        for (message, possible) in fallback {
            if visit(&message, possible)? {
                break;
            }
        }
        return Ok(());
    };
    if visit(&message, possible)? {
        return Ok(());
    }
    let mut seen = std::collections::HashSet::from([message.id]);
    let mut next = message.parent_id;
    let mut limit = 32;
    while let Some(id) = next.take() {
        let page = store_sql::native_ancestor_page::<NativeAncestor>(
            &mut store.conn(),
            session,
            &id,
            tool,
            limit,
        )?;
        for NativeAncestor { message, possible } in page {
            if seen.contains(&message.id) || visit(&message, possible)? {
                return Ok(());
            }
            seen.insert(message.id);
            next = message.parent_id;
        }
        limit = (limit * 4).min(super::links::BRANCH_PAGE as i64);
    }
    Ok(())
}

fn branch_rows(store: &Store, session: &str) -> Result<Vec<BranchMessage>> {
    use schema::chat_messages as m;
    Ok(m::table
        .filter(m::session_id.eq(session))
        .order((m::created_at.asc(), store_sql::rowid(m::table).asc()))
        .select(BranchMessage::as_select())
        .load(&mut *store.conn())?)
}

pub fn branch_to_root(store: &Store, session: &str, selected: &str) -> Result<Vec<BranchMessage>> {
    use std::collections::HashMap;
    let rows = branch_rows(store, session)?;
    let mut children = HashMap::new();
    for row in &rows {
        if let Some(parent) = row.parent_id.as_deref() {
            children.insert(parent, row.id.as_str());
        }
    }
    let mut tip = selected;
    while let Some(child) = children.remove(tip) {
        tip = child;
    }
    let mut id = tip.to_owned();
    let mut by_id: HashMap<_, _> = rows.into_iter().map(|row| (row.id.clone(), row)).collect();
    if !by_id.contains_key(selected) {
        return Err(anyhow!("message not found"));
    }
    let mut path = Vec::new();
    while let Some(row) = by_id.remove(&id) {
        let next = row.parent_id.clone();
        path.push(row);
        let Some(parent) = next else {
            return Ok(path);
        };
        id = parent;
    }
    Err(anyhow!("incomplete or cyclic chat branch"))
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

    pub(crate) fn write_messages<T>(
        &self,
        store: &Store,
        write: impl FnOnce(&mut MessageWrites<'_>) -> Result<T>,
    ) -> Result<T> {
        let tx = store.begin_outer_immediate()?;
        let mut messages = MessageWrites {
            store,
            events: Vec::new(),
        };
        let result = write(&mut messages)?;

        let _guard = self.msg_write.lock().unwrap();
        tx.commit()?;
        for event in messages.events {
            self.emit(event);
        }
        Ok(result)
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
            insert_message(store, owners, message)?;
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
        insert_message(store, owners, marker)?;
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
            insert_message(store, owners, message)?;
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
        use schema::chat_turns;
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
        Ok(changed > 0)
    }

    pub fn retry_message(
        &self,
        store: &Store,
        turn: &StoredChatTurn,
        started_at: i64,
        settings: &serde_json::Value,
    ) -> Result<WireMessage> {
        use schema::{chat_messages as m, chat_turns};
        self.write_messages(store, |messages| {
            diesel::update(chat_turns::table.find(&turn.id))
                .set((
                    chat_turns::settings_json.eq(settings),
                    chat_turns::updated_at.eq(now_ms()),
                ))
                .execute(&mut *store.conn())?;

            let stored = diesel::update(m::table.find(&turn.assistant_message_id))
                .set((
                    m::completed_at.eq(None::<i64>),
                    m::created_at.eq(started_at),
                ))
                .returning(StoredChatMessage::as_returning())
                .get_result(&mut *store.conn())
                .optional()?;
            let mut assistant =
                stored
                    .as_ref()
                    .map(stored_to_wire)
                    .unwrap_or_else(|| WireMessage {
                        id: turn.assistant_message_id.clone(),
                        role: "assistant".into(),
                        parts: Vec::new(),
                        created_at: started_at,
                        completed_at: None,
                        parent_id: turn.user_message_id.clone(),
                    });
            assistant.parts.retain(|part| {
                !(matches!(part.id.as_str(), "turn-retry" | "turn-recovery")
                    || part.tool.as_deref() == Some("error")
                        && part
                            .state
                            .as_ref()
                            .is_some_and(|state| state.status == "error"))
            });
            messages.save(&turn.session_id, assistant)
        })
    }

    pub fn mark_recovered(&self, store: &Store, turn_id: &str, recovered_by: &str) -> Result<bool> {
        use schema::chat_turns as t;
        self.write_messages(store, |messages| {
            let message_id = diesel::update(
                t::table
                    .find(turn_id)
                    .filter(t::recovered_by_turn_id.is_null())
                    .filter(t::state.eq_any(["failed", "interrupted"])),
            )
            .set((
                t::recovered_by_turn_id.eq(recovered_by),
                t::recovery_action.eq(None::<String>),
                t::updated_at.eq(now_ms()),
            ))
            .returning(t::assistant_message_id)
            .get_result::<String>(&mut *store.conn())
            .optional()?;
            let Some(message_id) = message_id else {
                return Ok(false);
            };

            if let Some(stored) = Self::message(store, &message_id)? {
                let mut assistant = stored_to_wire(&stored);
                let failure = assistant
                    .parts
                    .iter()
                    .find(|part| part.id == "turn-recovery")
                    .and_then(|part| part.state.as_ref()?.error.clone());
                assistant.parts.retain(|part| {
                    let repeats_failure = failure.is_some()
                        && matches!(part.tool.as_deref(), Some("error" | "api_error"))
                        && part
                            .state
                            .as_ref()
                            .is_some_and(|state| state.status == "error" && state.error == failure);
                    !matches!(part.id.as_str(), "turn-recovery" | "turn-retry") && !repeats_failure
                });
                messages.save(&stored.session_id, assistant)?;
            }
            Ok(true)
        })
    }
}

pub const UNFINISHED_TURN_STATES: [&str; 3] = ["preparing", "retrying", "running"];
