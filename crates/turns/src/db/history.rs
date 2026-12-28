use super::StoredChatTurn;
use diesel::prelude::*;
use diesel::sql_types::{Bool, Text};
use store::Store;
use system::error::Result;

pub struct MessageWindow {
    pub messages: Vec<super::StoredChatMessage>,
    pub active_leaf_id: Option<String>,
    pub has_earlier: bool,
    pub branch_only: bool,
    pub page_before: Option<String>,
}

pub fn message_window(
    store: &Store,
    session: &str,
    before: Option<&str>,
    from: Option<&str>,
    compact: bool,
) -> Result<MessageWindow> {
    use super::schema::{chat_messages as m, turn_sessions as t};
    const PAGE: usize = 64;
    store.conn().transaction(|conn| {
        let ordered = m::table
            .filter(m::session_id.eq(session))
            .order((m::created_at.asc(), store_sql::rowid(m::table).asc()));
        let rows =
            ordered
                .select((m::id, m::parent_id, m::role))
                .load::<(String, Option<String>, String)>(conn)?;
        let leaf = t::table
            .find(session)
            .select(t::active_leaf_id)
            .first::<Option<String>>(conn)
            .optional()?
            .flatten();
        let full = |conn: &mut SqliteConnection| -> Result<MessageWindow> {
            Ok(MessageWindow {
                messages: ordered
                    .select(super::StoredChatMessage::as_select())
                    .load(conn)?,
                active_leaf_id: leaf.clone(),
                has_earlier: false,
                branch_only: false,
                page_before: None,
            })
        };
        if rows.len() <= PAGE {
            return full(conn);
        }
        let mut next = leaf.as_deref();
        let mut path = Vec::with_capacity(rows.len());
        for (i, (id, parent, _)) in rows.iter().enumerate().rev() {
            if next == Some(id.as_str()) {
                path.push(i);
                next = parent.as_deref();
            }
        }
        if path.is_empty() || next.is_some() {
            return full(conn);
        }
        path.reverse();
        let position = |id: &str| path.iter().position(|&i| rows[i].0 == id);
        let boundary = |n: usize| n > 0 && rows[path[n]].2 == "user" && path[n - 1] + 1 == path[n];
        let end = match before {
            Some(id) => match position(id) {
                Some(n) if boundary(n) => n,
                _ => return full(conn),
            },
            None => path.len(),
        };
        let mut start = match from {
            Some(id) => match position(id) {
                Some(n) if n < end => n,
                _ => return full(conn),
            },
            None => end.saturating_sub(PAGE),
        };
        while start > 0 && !boundary(start) {
            start -= 1;
        }
        let window = &path[start..end];
        let start = if start == 0 { 0 } else { path[start] };
        let end = path.get(end).copied().unwrap_or(rows.len());
        let selected = if compact
            && (window.len() < end - start || before.is_some() && path.len() < rows.len())
        {
            let versions: std::collections::HashSet<_> =
                window.iter().map(|&i| (&rows[i].1, &rows[i].2)).collect();
            let indices: Vec<_> = rows
                .iter()
                .enumerate()
                .filter_map(|(i, (_, parent, role))| {
                    versions.contains(&(parent, role)).then_some(i)
                })
                .collect();
            (!indices.iter().copied().eq(start..end)).then_some(indices)
        } else {
            None
        };
        if start > 0 || selected.is_some() {
            let prompts = super::links::with_prompts(session)
                .select((m::id, m::parts_json))
                .load::<(String, serde_json::Value)>(conn)?;
            if prompts.iter().any(|(id, parts)| {
                parts.as_array().is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|part| part["type"] == "prompt" && part["prompt"]["resolved"] != true)
                }) && selected.as_ref().map_or_else(
                    || rows[..start].iter().any(|row| row.0 == *id),
                    |indices| !indices.iter().any(|&i| rows[i].0 == *id),
                )
            }) {
                return full(conn);
            }
        }
        let messages = if let Some(indices) = &selected {
            let mut messages = Vec::with_capacity(indices.len());
            for chunk in indices.chunks(PAGE * 2) {
                messages.extend(
                    ordered
                        .filter(m::id.eq_any(chunk.iter().map(|&i| &rows[i].0)))
                        .select(super::StoredChatMessage::as_select())
                        .load::<super::StoredChatMessage>(conn)?,
                );
            }
            messages
        } else {
            ordered
                .offset(start as i64)
                .limit((end - start) as i64)
                .select(super::StoredChatMessage::as_select())
                .load(conn)?
        };
        Ok(MessageWindow {
            messages,
            active_leaf_id: leaf,
            has_earlier: start > 0,
            branch_only: selected.is_some(),
            page_before: before.map(str::to_owned),
        })
    })
}

pub fn get_chat_turn(
    store: &Store,
    session_id: &str,
    turn_id: &str,
) -> Result<Option<StoredChatTurn>> {
    use super::schema::chat_turns;
    Ok(chat_turns::table
        .find(turn_id)
        .filter(chat_turns::session_id.eq(session_id))
        .select(StoredChatTurn::as_select())
        .first(&mut *store.conn())
        .optional()?)
}

pub fn chat_native_thread_has_named_model(
    store: &Store,
    session_id: &str,
    native_session_id: &str,
) -> Result<bool> {
    use super::schema::{chat_messages, chat_turns};
    Ok(diesel::select(diesel::dsl::exists(
        chat_turns::table
            .inner_join(
                chat_messages::table.on(chat_messages::id.eq(chat_turns::assistant_message_id)),
            )
            .filter(chat_turns::session_id.eq(session_id))
            .filter(chat_messages::result_native_session_id.eq(native_session_id))
            .filter(
                diesel::sqlite::expression::dsl::json_extract_string(
                    chat_turns::settings_json,
                    "$.model",
                )
                .is_not_null(),
            ),
    ))
    .get_result(&mut *store.conn())?)
}

pub fn unconfirmed_chat_replies(
    store: &Store,
    session_id: &str,
    assistant_message_id: Option<&str>,
) -> Result<std::collections::HashSet<String>> {
    use super::schema::chat_turns;
    let mut query = chat_turns::table
        .filter(chat_turns::session_id.eq(session_id))
        .into_boxed();
    if let Some(id) = assistant_message_id {
        query = query.filter(chat_turns::assistant_message_id.eq(id));
    }
    Ok(query
        .filter(chat_turns::state.ne("completed"))
        .filter(chat_turns::delivery_state.ne("accepted"))
        .select(chat_turns::assistant_message_id)
        .load::<String>(&mut *store.conn())?
        .into_iter()
        .collect())
}

pub fn chat_turn_for_user_message(
    store: &Store,
    session_id: &str,
    message_id: &str,
) -> Result<Option<StoredChatTurn>> {
    use super::schema::chat_turns as t;
    Ok(t::table
        .filter(t::session_id.eq(session_id))
        .filter(t::user_message_id.eq(message_id))
        .order((t::created_at, store_sql::rowid(t::table)))
        .select(StoredChatTurn::as_select())
        .first(&mut *store.conn())
        .optional()?)
}

pub fn has_chat_messages(store: &Store, session_id: &str) -> Result<bool> {
    use super::schema::chat_messages;
    Ok(diesel::select(diesel::dsl::exists(
        chat_messages::table.filter(chat_messages::session_id.eq(session_id)),
    ))
    .get_result(&mut *store.conn())?)
}

pub fn chat_message_in_session(store: &Store, session_id: &str, id: &str) -> Result<bool> {
    use super::schema::chat_messages as m;
    Ok(diesel::select(diesel::dsl::exists(
        m::table.find(id).filter(m::session_id.eq(session_id)),
    ))
    .get_result(&mut *store.conn())?)
}

pub fn chat_message_location(store: &Store, id: &str) -> Result<Option<(String, String)>> {
    use super::schema::chat_messages as m;
    Ok(m::table
        .find(id)
        .select((m::id, m::session_id))
        .first(&mut *store.conn())
        .optional()?)
}

pub fn chat_message_ids_with_prefix(store: &Store, hex: &str) -> Result<Vec<String>> {
    use super::schema::chat_messages;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(Vec::new());
    }
    Ok(chat_messages::table
        .filter(store_sql::glob(format!("msg_{hex}*"), chat_messages::id))
        .select(chat_messages::id)
        .limit(2)
        .load(&mut *store.conn())?)
}

pub type CostSample = (agents::Harness, Option<String>, Option<i64>);

pub fn chat_cost_samples(store: &Store, session_id: &str, since: i64) -> Result<Vec<CostSample>> {
    use super::schema::{chat_turns as t, chat_usage_executions as u, chat_usage_samples as s};
    let mut samples: Vec<CostSample> = t::table
        .inner_join(u::table.on(u::turn_id.eq(t::id)))
        .inner_join(s::table.on(s::execution_id.eq(u::execution_id)))
        .filter(t::session_id.eq(session_id))
        .filter(t::created_at.ge(since))
        .filter(s::cost_micros.is_not_null())
        .select((s::harness, s::cost_currency, s::cost_micros))
        .load(&mut *store.conn())?;
    for (late, after_late) in super::telemetry::late_turns(session_id) {
        samples.extend(
            u::table
                .inner_join(s::table.on(s::execution_id.eq(u::execution_id)))
                .filter(u::turn_id.ge(&late))
                .filter(u::turn_id.lt(&after_late))
                .filter(s::recorded_at.ge(since))
                .filter(s::cost_micros.is_not_null())
                .select((s::harness, s::cost_currency, s::cost_micros))
                .load::<CostSample>(&mut *store.conn())?,
        );
    }
    Ok(samples)
}

pub fn turn_completed_since(
    store: &Store,
    since: i64,
    in_sessions: impl FnOnce(store_sql::Fragment<Text>) -> store_sql::Fragment<Bool>,
) -> Result<bool> {
    use super::schema::chat_turns as t;
    Ok(diesel::select(diesel::dsl::exists(
        t::table
            .filter(in_sessions(store_sql::fragment(t::session_id)))
            .filter(t::state.eq("completed"))
            .filter(t::updated_at.gt(since)),
    ))
    .get_result(&mut *store.conn())?)
}

#[derive(Debug, Clone, Queryable)]
pub struct LatestTurn {
    pub id: String,
    pub state: String,
    pub assistant_message_id: String,
    pub updated_at: i64,
}

fn latest_by_session<'a>(
    sessions: &'a [&'a str],
) -> super::schema::chat_turns::BoxedQuery<'a, diesel::sqlite::Sqlite> {
    use super::schema::{chat_turns as t, turn_sessions as s};
    let newest = diesel::alias!(super::schema::chat_turns as newest);
    t::table
        .filter(
            t::id.nullable().eq_any(
                s::table.filter(s::session_id.eq_any(sessions)).select(
                    newest
                        .filter(newest.field(t::session_id).eq(s::session_id))
                        .order((
                            newest.field(t::created_at).desc(),
                            store_sql::alias_rowid(newest).desc(),
                        ))
                        .select(newest.field(t::id))
                        .limit(1)
                        .single_value(),
                ),
            ),
        )
        .into_boxed()
}

#[derive(Queryable)]
pub struct TurnSummary {
    pub state: String,
    pub created_at: i64,
    pub error_kind: Option<String>,
    pub error_message: Option<String>,
}

pub fn latest_turn_summaries(
    store: &Store,
    sessions: &[&str],
) -> Result<std::collections::HashMap<String, TurnSummary>> {
    use super::schema::chat_turns as t;
    Ok(latest_by_session(sessions)
        .select((
            t::session_id,
            (t::state, t::created_at, t::error_kind, t::error_message),
        ))
        .load::<(String, TurnSummary)>(&mut *store.conn())?
        .into_iter()
        .collect())
}

pub fn latest_turns(
    store: &Store,
    sessions: &[&str],
) -> Result<std::collections::HashMap<String, LatestTurn>> {
    use super::schema::chat_turns as t;
    Ok(latest_by_session(sessions)
        .select((
            t::session_id,
            (t::id, t::state, t::assistant_message_id, t::updated_at),
        ))
        .load::<(String, LatestTurn)>(&mut *store.conn())?
        .into_iter()
        .collect())
}

pub fn untold_answers(
    store: &Store,
    target_session_id: &str,
    turn_id: &str,
    subscribed_at: i64,
    told_turn_id: Option<&str>,
) -> Result<Vec<String>> {
    use super::schema::chat_turns as e;
    use diesel::dsl::{exists, not};
    let (now, told) = diesel::alias!(
        super::schema::chat_turns as now,
        super::schema::chat_turns as told
    );
    let mut query = e::table
        .inner_join(now.on(now.field(e::id).eq(turn_id)))
        .filter(e::session_id.eq(target_session_id))
        .filter(e::id.ne(now.field(e::id)))
        .filter(e::state.eq_any(["completed", "failed", "interrupted"]))
        .filter(e::updated_at.ge(subscribed_at))
        .filter(store_sql::row_lt(
            (e::created_at, store_sql::rowid(e::table)),
            (now.field(e::created_at), store_sql::alias_rowid(now)),
        ))
        .select(e::assistant_message_id)
        .order((e::created_at, store_sql::rowid(e::table)))
        .into_boxed();
    if let Some(told_turn_id) = told_turn_id {
        query = query.filter(not(exists(
            told.filter(told.field(e::id).eq(told_turn_id))
                .filter(store_sql::row_le(
                    (e::created_at, store_sql::rowid(e::table)),
                    (told.field(e::created_at), store_sql::alias_rowid(told)),
                )),
        )));
    }
    Ok(query.load(&mut *store.conn())?)
}

pub fn turn_position(store: &Store, turn: &str) -> Result<Option<(i64, i64)>> {
    use super::schema::chat_turns as t;
    Ok(t::table
        .find(turn)
        .select((t::created_at, store_sql::rowid(t::table)))
        .first::<(i64, i64)>(&mut *store.conn())
        .optional()?)
}
