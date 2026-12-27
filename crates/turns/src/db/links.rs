use super::schema;
use super::schema::{chat_messages, chat_turns};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use std::collections::{BTreeSet, HashMap, HashSet};
use store::Store;
use store_sql::{fragment, Fragment};
use system::error::Result;

pub fn turn_state(
    session: Fragment<Text>,
    client_turn: Fragment<Nullable<Text>>,
) -> Fragment<Nullable<Text>> {
    fragment(
        chat_turns::table
            .filter(chat_turns::session_id.eq(session))
            .filter(chat_turns::client_turn_id.nullable().eq(client_turn))
            .select(chat_turns::state)
            .single_value(),
    )
}

pub fn turn_in_states(
    session: Fragment<Text>,
    client_turn: Fragment<Nullable<Text>>,
    states: &'static [&'static str],
) -> Fragment<Bool> {
    fragment(diesel::dsl::exists(
        chat_turns::table
            .filter(chat_turns::session_id.eq(session))
            .filter(chat_turns::client_turn_id.nullable().eq(client_turn))
            .filter(chat_turns::state.eq_any(states)),
    ))
}

pub fn session_has_turn(session: Fragment<Text>) -> Fragment<Bool> {
    fragment(diesel::dsl::exists(
        chat_turns::table.filter(chat_turns::session_id.eq(session)),
    ))
}

pub fn turn_key(store: &Store, turn_id: &str) -> Result<Option<(String, String)>> {
    Ok(chat_turns::table
        .find(turn_id)
        .select((chat_turns::session_id, chat_turns::client_turn_id))
        .first(&mut *store.conn())
        .optional()?)
}

pub fn turn_is_unfinished(turn_id: &str) -> Fragment<Bool> {
    fragment(diesel::dsl::exists(
        chat_turns::table
            .find(turn_id.to_owned())
            .filter(chat_turns::state.eq_any(crate::db::UNFINISHED_TURN_STATES)),
    ))
}

pub fn last_message_at(
    session: Fragment<Text>,
    conversational: bool,
) -> Fragment<Nullable<BigInt>> {
    let messages = chat_messages::table.filter(chat_messages::session_id.eq(session));
    if conversational {
        fragment(
            messages
                .filter(chat_messages::role.eq_any(["user", "assistant"]))
                .select(diesel::dsl::max(chat_messages::created_at))
                .single_value(),
        )
    } else {
        fragment(
            messages
                .select(diesel::dsl::max(chat_messages::created_at))
                .single_value(),
        )
    }
}

pub struct NoticeTurn {
    pub created_at: i64,
    pub completed: bool,
    pub recovered_at: Option<i64>,
}

pub fn last_completed_turns(
    conn: &mut SqliteConnection,
    chats: &BTreeSet<String>,
) -> QueryResult<HashMap<String, i64>> {
    use schema::chat_turns;
    Ok(chat_turns::table
        .filter(chat_turns::session_id.eq_any(chats))
        .filter(chat_turns::state.eq("completed"))
        .group_by(chat_turns::session_id)
        .select((
            chat_turns::session_id,
            diesel::dsl::max(chat_turns::updated_at),
        ))
        .load::<(String, Option<i64>)>(conn)?
        .into_iter()
        .filter_map(|(chat, at)| Some((chat, at?)))
        .collect())
}

pub fn notice_turns(
    conn: &mut SqliteConnection,
    keys: &BTreeSet<(String, String)>,
) -> QueryResult<HashMap<(String, String), NoticeTurn>> {
    use schema::chat_turns;
    let recovery = diesel::alias!(chat_turns as recovery);
    let mut found = HashMap::new();
    let client_ids = keys.iter().map(|(_, id)| id).collect::<BTreeSet<_>>();
    for (chat, client_turn_id, created_at, state, recovered_at) in chat_turns::table
        .left_join(
            recovery.on(recovery
                .field(chat_turns::id)
                .nullable()
                .eq(chat_turns::recovered_by_turn_id)),
        )
        .filter(chat_turns::session_id.eq_any(keys.iter().map(|(chat, _)| chat)))
        .filter(chat_turns::client_turn_id.eq_any(client_ids))
        .select((
            chat_turns::session_id,
            chat_turns::client_turn_id,
            chat_turns::created_at,
            chat_turns::state,
            recovery.field(chat_turns::created_at).nullable(),
        ))
        .load::<(String, String, i64, String, Option<i64>)>(conn)?
    {
        let key = (chat, client_turn_id);
        if keys.contains(&key) {
            found.entry(key).or_insert(NoticeTurn {
                created_at,
                completed: state == "completed",
                recovered_at,
            });
        }
    }
    Ok(found)
}

pub fn turn_exists(
    session: Fragment<Text>,
    client_turn: Fragment<Nullable<Text>>,
) -> Fragment<Bool> {
    fragment(diesel::dsl::exists(
        chat_turns::table
            .filter(chat_turns::session_id.eq(session))
            .filter(chat_turns::client_turn_id.nullable().eq(client_turn)),
    ))
}

pub fn accepted_turn_mentions(
    session: Fragment<Text>,
    client_turn: Fragment<Nullable<Text>>,
    needle: String,
) -> Fragment<Bool> {
    fragment(diesel::dsl::exists(
        chat_turns::table
            .filter(chat_turns::session_id.eq(session))
            .filter(chat_turns::client_turn_id.nullable().eq(client_turn))
            .filter(chat_turns::delivery_state.eq("accepted"))
            .filter(store_sql::instr(chat_turns::prepared_input, needle).gt(0)),
    ))
}

pub fn message_native_ids(
    store: &Store,
    in_sessions: impl FnOnce(Fragment<Text>) -> Fragment<Bool>,
) -> Result<Vec<(Option<String>, Option<String>)>> {
    Ok(chat_messages::table
        .filter(in_sessions(fragment(chat_messages::session_id)))
        .select((
            chat_messages::base_native_session_id,
            chat_messages::result_native_session_id,
        ))
        .load(&mut *store.conn())?)
}

const PROMPT_PART_JSONB: &str = "\x47type\x67prompt";

fn prompt_candidates(session_id: &str) -> chat_messages::BoxedQuery<'_, diesel::sqlite::Sqlite> {
    chat_messages::table
        .filter(chat_messages::session_id.eq(session_id))
        .filter(store_sql::contains_text(
            chat_messages::parts_json,
            "prompt",
        ))
        .into_boxed()
}

pub(super) fn with_prompts(
    session_id: &str,
) -> chat_messages::BoxedQuery<'_, diesel::sqlite::Sqlite> {
    prompt_candidates(session_id).filter(store_sql::contains_text(
        chat_messages::parts_json,
        PROMPT_PART_JSONB,
    ))
}

pub(crate) fn assistant_prompt_candidates(
    store: &Store,
    session_id: &str,
) -> Result<Vec<super::StoredChatMessage>> {
    let mut candidates = prompt_candidates(session_id)
        .filter(chat_messages::role.eq("assistant"))
        .select((
            super::StoredChatMessage::as_select(),
            store_sql::rowid(chat_messages::table),
        ))
        .load::<(super::StoredChatMessage, i64)>(&mut *store.conn())?;
    candidates.sort_unstable_by_key(|(message, rowid)| (message.created_at, *rowid));
    Ok(candidates.into_iter().map(|(message, _)| message).collect())
}

pub fn has_prompts(store: &Store, session_id: &str) -> Result<bool> {
    Ok(
        diesel::select(diesel::dsl::exists(with_prompts(session_id)))
            .get_result(&mut *store.conn())?,
    )
}

pub fn prompt_messages(
    store: &Store,
    session_id: &str,
) -> Result<Vec<(String, serde_json::Value)>> {
    Ok(with_prompts(session_id)
        .select((chat_messages::id, chat_messages::parts_json))
        .load(&mut *store.conn())?)
}

pub fn branch_message_ids(store: &Store, leaf: &str, session_id: &str) -> Result<Vec<String>> {
    Ok(store_sql::ancestors_within(
        chat_messages::id,
        chat_messages::parent_id,
        chat_messages::session_id,
        leaf,
        session_id,
    )
    .load::<(String, i64)>(&mut *store.conn())?
    .into_iter()
    .map(|(id, _)| id)
    .collect())
}

pub(super) const BRANCH_PAGE: usize = 256;

pub(super) fn walk_branch_until(
    conn: &mut SqliteConnection,
    session: &str,
    leaf: &str,
    page_size: usize,
    mut visit: impl FnMut(store_sql::ChatAncestor) -> bool,
) -> Result<()> {
    let mut next = Some(leaf.to_owned());
    while let Some(id) = next {
        let page = store_sql::chat_ancestor_page(conn, session, &id, page_size as i64)?;
        next = page.last().and_then(|row| row.parent_id.clone());
        for row in page {
            if visit(row) {
                return Ok(());
            }
        }
    }
    Ok(())
}

pub fn branch_metadata_until(
    store: &Store,
    session: &str,
    leaf: &str,
    mut stop: impl FnMut(&store_sql::ChatAncestor) -> bool,
) -> Result<Vec<store_sql::ChatAncestor>> {
    let mut path = Vec::new();
    let mut seen = HashSet::new();
    walk_branch_until(&mut store.conn(), session, leaf, BRANCH_PAGE, |row| {
        if !seen.insert(row.id.clone()) {
            return true;
        }
        let done = stop(&row);
        path.push(row);
        done
    })?;
    path.reverse();
    Ok(path)
}

pub fn load_branch_messages(
    store: &Store,
    session: &str,
    path: &[store_sql::ChatAncestor],
) -> Result<Vec<super::StoredChatMessage>> {
    use super::schema::chat_messages as m;
    let mut conn = store.conn();
    let mut messages = Vec::with_capacity(path.len());
    for chunk in path.chunks(BRANCH_PAGE) {
        let mut rows: HashMap<_, _> = m::table
            .filter(m::id.eq_any(chunk.iter().map(|row| &row.id)))
            .select(super::StoredChatMessage::as_select())
            .load(&mut *conn)?
            .into_iter()
            .map(|row| (row.id.clone(), row))
            .collect();
        for row in chunk {
            let message = rows
                .remove(&row.id)
                .filter(|message| message.session_id == session)
                .ok_or_else(|| system::error::anyhow!("chat branch message unavailable"))?;
            messages.push(message);
        }
    }
    Ok(messages)
}

pub fn foreign_message_harnesses(
    store: &Store,
    session_harness: impl FnOnce(Fragment<Text>) -> Fragment<Nullable<Text>>,
) -> Result<Vec<agents::Harness>> {
    Ok(chat_messages::table
        .filter(chat_messages::native_harness.is_not_null())
        .filter(
            chat_messages::native_harness.ne(session_harness(fragment(chat_messages::session_id))),
        )
        .select(chat_messages::native_harness.assume_not_null())
        .distinct()
        .load(&mut *store.conn())?)
}

pub type MessageNativeRef = (String, Option<String>, Option<String>);

pub fn message_native_refs(
    store: &Store,
    harnesses: &[agents::Harness],
    session_harness: impl FnOnce(Fragment<Text>) -> Fragment<Nullable<Text>>,
) -> Result<Vec<MessageNativeRef>> {
    Ok(chat_messages::table
        .filter(
            store_sql::coalesce_nullable(
                chat_messages::native_harness,
                session_harness(fragment(chat_messages::session_id)),
            )
            .eq_any(harnesses),
        )
        .select((
            chat_messages::session_id,
            chat_messages::base_native_session_id,
            chat_messages::result_native_session_id,
        ))
        .load(&mut *store.conn())?)
}

pub fn attachment_message_parts(
    store: &Store,
    in_sessions: impl FnOnce(Fragment<Text>) -> Option<Fragment<Bool>>,
) -> Result<Vec<(String, serde_json::Value)>> {
    let messages = chat_messages::table
        .filter(
            chat_messages::role
                .eq("user")
                .or(store_sql::contains_text(chat_messages::parts_json, "steer")),
        )
        .select((chat_messages::role, chat_messages::parts_json));
    Ok(match in_sessions(fragment(chat_messages::session_id)) {
        Some(filter) => messages.filter(filter).load(&mut *store.conn())?,
        None => messages.load(&mut *store.conn())?,
    })
}

pub fn native_ids_outside(store: &Store, chat_ids: &[String]) -> Result<HashSet<String>> {
    use super::schema::turn_sessions as s;
    use chat_messages as m;
    let ids: Vec<Option<String>> = s::table
        .filter(s::native_session_id.is_not_null())
        .filter(s::session_id.ne_all(chat_ids))
        .select(s::native_session_id)
        .union(
            m::table
                .filter(m::base_native_session_id.is_not_null())
                .filter(m::session_id.ne_all(chat_ids))
                .select(m::base_native_session_id),
        )
        .union(
            m::table
                .filter(m::result_native_session_id.is_not_null())
                .filter(m::session_id.ne_all(chat_ids))
                .select(m::result_native_session_id),
        )
        .load(&mut *store.conn())?;
    Ok(ids.into_iter().flatten().collect())
}

pub fn session_mentions_native(session: Fragment<Text>, native_id: &str) -> Fragment<Bool> {
    fragment(
        session.eq_any(
            chat_messages::table
                .filter(
                    chat_messages::base_native_session_id
                        .eq(native_id.to_owned())
                        .or(chat_messages::result_native_session_id.eq(native_id.to_owned())),
                )
                .select(chat_messages::session_id),
        ),
    )
}
