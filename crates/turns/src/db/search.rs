use super::schema::{chat_messages as m, turn_sessions};
use diesel::prelude::*;
use diesel::sql_types::{Bool, Text};
use std::collections::{HashMap, HashSet};
use store::Store;
use store_sql::{fragment, Fragment};
use system::error::Result;

pub enum MessageScope {
    Chat(String),
    Sessions(Box<dyn FnOnce(Fragment<Text>) -> Fragment<Bool>>),
    All,
}

pub struct MessageSearch {
    pub terms: Vec<String>,
    pub scope: MessageScope,
    pub limit: usize,
    pub after: Option<i64>,
}

pub struct MessageHit {
    pub session_id: String,
    pub message_id: String,
    pub part_id: Option<String>,
    pub spawn_part_id: Option<String>,
    pub role: String,
    pub created_at: i64,
    pub on_active_branch: bool,
    pub snippet: String,
}

#[derive(Default)]
pub struct MessageHits {
    pub hits: Vec<MessageHit>,
    pub cursor: Option<String>,
    pub requires_longer_query: bool,
}

#[derive(Queryable)]
struct Candidate {
    rowid: i64,
    id: String,
    session_id: String,
    role: String,
    created_at: i64,
}

#[derive(Queryable)]
struct SearchPart {
    text: String,
    part_id: Option<String>,
    spawn_part_id: Option<String>,
}

diesel::table! {
    chat_search (rowid) {
        rowid -> BigInt,
        text -> Text,
    }
}

diesel::table! {
    chat_search_parts (message_rowid) {
        message_rowid -> BigInt,
        part_id -> Nullable<Text>,
        spawn_part_id -> Nullable<Text>,
        text -> Text,
    }
}

diesel::allow_tables_to_appear_in_same_query!(chat_search, super::schema::chat_messages);

pub fn search_messages(store: &Store, query: MessageSearch) -> Result<MessageHits> {
    let mut page = MessageHits::default();
    if query.terms.is_empty() {
        return Ok(page);
    }
    let lowered: Vec<_> = query.terms.iter().map(|term| term.to_lowercase()).collect();
    let indexed_terms: Vec<_> = query
        .terms
        .iter()
        .filter(|term| term.chars().count() >= 3)
        .collect();
    let scan = indexed_terms.is_empty();
    if scan && !matches!(query.scope, MessageScope::Chat(_)) {
        page.requires_longer_query = true;
        return Ok(page);
    }
    let expression = indexed_terms
        .iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ");
    let everywhere = matches!(query.scope, MessageScope::All);
    let in_scope: Option<Fragment<Bool>> = match query.scope {
        MessageScope::Chat(id) => Some(fragment(m::session_id.eq(id))),
        MessageScope::Sessions(in_sessions) => Some(in_sessions(fragment(m::session_id))),
        MessageScope::All => None,
    };
    macro_rules! scoped {
        ($query:expr) => {{
            let mut query = $query.into_boxed();
            if let Some(in_scope) = &in_scope {
                query = query.filter(in_scope.clone());
            }
            query
        }};
    }
    let columns = (
        store_sql::rowid(m::table),
        m::id,
        m::session_id,
        m::role,
        m::created_at,
    );
    let mut conn = store.conn();
    let conn = &mut *conn;
    let (lower, upper) = if scan || everywhere {
        (i64::MIN, i64::MAX)
    } else {
        let bounds: (Option<i64>, Option<i64>) = scoped!(m::table.select((
            diesel::dsl::min(store_sql::rowid(m::table)),
            diesel::dsl::max(store_sql::rowid(m::table)),
        )))
        .get_result(conn)?;
        let (Some(lower), Some(upper)) = bounds else {
            return Ok(page);
        };
        (lower, upper)
    };
    let mut after = query.after;
    let mut branches: HashMap<String, HashSet<String>> = HashMap::new();
    let batch_size = query.limit + 1;
    'pages: loop {
        if after.is_some_and(|rowid| rowid <= lower) {
            break;
        }
        let upper = after.map_or(upper, |rowid| upper.min(rowid - 1));
        let found: Vec<Candidate> = if scan {
            scoped!(m::table
                .filter(store_sql::rowid(m::table).ge(lower))
                .filter(store_sql::rowid(m::table).le(upper))
                .select(columns)
                .order(store_sql::rowid(m::table).desc())
                .limit(batch_size as i64))
            .load(conn)?
        } else {
            scoped!(chat_search::table
                .inner_join(m::table.on(store_sql::rowid(m::table).eq(chat_search::rowid)))
                .filter(store_sql::fts_match(chat_search::table, &expression))
                .filter(chat_search::rowid.ge(lower))
                .filter(chat_search::rowid.le(upper))
                .select(columns)
                .order(chat_search::rowid.desc())
                .limit(batch_size as i64))
            .load(conn)?
        };
        let mut candidates = found.into_iter().map(|row| (row, scan)).collect::<Vec<_>>();
        let mut has_more = candidates.len() == batch_size;
        if !scan {
            let extra: Vec<Candidate> = scoped!(m::table
                .filter(m::role.eq("assistant"))
                .filter(m::completed_at.is_null())
                .filter(store_sql::rowid(m::table).ge(lower))
                .filter(store_sql::rowid(m::table).le(upper))
                .select(columns)
                .order(store_sql::rowid(m::table).desc())
                .limit(batch_size as i64))
            .load(conn)?;
            has_more |= extra.len() == batch_size;
            if !extra.is_empty() {
                candidates.extend(extra.into_iter().map(|row| (row, true)));
                candidates.sort_by(|a, b| b.0.rowid.cmp(&a.0.rowid).then_with(|| b.1.cmp(&a.1)));
                candidates.dedup_by_key(|item| item.0.rowid);
                if candidates.len() > batch_size {
                    candidates.truncate(batch_size);
                    has_more = true;
                }
            }
        }
        for (row, unindexed) in candidates {
            let parts: Vec<SearchPart> = chat_search_parts::table
                .filter(chat_search_parts::message_rowid.eq(row.rowid))
                .select((
                    chat_search_parts::text,
                    chat_search_parts::part_id,
                    chat_search_parts::spawn_part_id,
                ))
                .load(conn)?;
            let text = parts
                .iter()
                .map(|part| part.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if parts.is_empty() || scan || unindexed || indexed_terms.len() != query.terms.len() {
                let lower = text.to_lowercase();
                if !lowered.iter().all(|term| lower.contains(term)) {
                    after = Some(row.rowid);
                    continue;
                }
            }
            if page.hits.len() == query.limit {
                page.cursor = after.map(|rowid| rowid.to_string());
                break 'pages;
            }
            after = Some(row.rowid);
            let target = parts
                .iter()
                .find(|part| {
                    let text = part.text.to_lowercase();
                    lowered.iter().all(|term| text.contains(term))
                })
                .or_else(|| {
                    parts.iter().find(|part| {
                        let text = part.text.to_lowercase();
                        lowered.iter().any(|term| text.contains(term))
                    })
                });
            if !branches.contains_key(&row.session_id) {
                let leaf = turn_sessions::table
                    .find(&row.session_id)
                    .select(turn_sessions::active_leaf_id)
                    .first::<Option<String>>(conn)
                    .optional()?
                    .flatten();
                let leaf = match leaf {
                    Some(leaf) => Some(leaf),
                    None => m::table
                        .filter(m::session_id.eq(&row.session_id))
                        .order((m::created_at.desc(), store_sql::rowid(m::table).desc()))
                        .select(m::id)
                        .first::<String>(conn)
                        .optional()?,
                };
                let ids: HashSet<String> = match leaf {
                    None => HashSet::new(),
                    Some(leaf) => store_sql::ancestors_within(
                        m::id,
                        m::parent_id,
                        m::session_id,
                        &leaf,
                        &row.session_id,
                    )
                    .load::<(String, i64)>(conn)?
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect(),
                };
                branches.insert(row.session_id.clone(), ids);
            }
            page.hits.push(MessageHit {
                on_active_branch: branches[&row.session_id].contains(&row.id),
                snippet: snippet(
                    target.map_or(text.as_str(), |part| part.text.as_str()),
                    &lowered,
                ),
                part_id: target.and_then(|part| part.part_id.clone()),
                spawn_part_id: target.and_then(|part| part.spawn_part_id.clone()),
                session_id: row.session_id,
                message_id: row.id,
                role: row.role,
                created_at: row.created_at,
            });
        }
        if !has_more {
            break;
        }
    }
    Ok(page)
}

fn snippet(text: &str, terms: &[String]) -> String {
    let chars: Vec<_> = text.chars().collect();
    let mut lower = String::new();
    let mut source = Vec::new();
    for (index, ch) in chars.iter().enumerate() {
        let folded = ch.to_lowercase().to_string();
        source.extend(std::iter::repeat_n(index, folded.len()));
        lower.push_str(&folded);
    }
    let mut anchor = None;
    for term in terms {
        let mut matches = lower.match_indices(term.as_str());
        if let Some((start, matched)) = matches.next() {
            let count = matches.count() + 1;
            if anchor.is_none_or(|(fewest, _, _)| count < fewest) {
                anchor = Some((count, source[start], source[start + matched.len() - 1] + 1));
            }
        }
    }
    let start = anchor.map_or(0, |(_, start, _)| start.saturating_sub(60));
    let end = (start + 240)
        .max(anchor.map_or(0, |(_, _, end)| end))
        .min(chars.len());
    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    snippet.extend(&chars[start..end]);
    if end < chars.len() {
        snippet.push('…');
    }
    snippet
}
