use std::collections::{HashMap, HashSet};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Store;
use crate::error::{anyhow, Result};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum SearchScope {
    Chat,
    Project,
    All,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchRequest {
    q: String,
    scope: SearchScope,
    session_id: Option<String>,
    project_id: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

enum SearchFilter {
    Chat(String),
    Project(String),
    All,
}

pub(crate) struct SearchQuery {
    terms: Vec<String>,
    filter: SearchFilter,
    limit: usize,
    after: Option<SearchCursor>,
    fingerprint: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct SearchCursor {
    rowid: i64,
    fingerprint: String,
}

impl SearchRequest {
    pub(crate) fn prepare(self) -> Result<SearchQuery> {
        if self.q.chars().count() > 256 {
            return Err(anyhow!("Search is limited to 256 characters."));
        }
        // FTS5 folds case itself; lowercasing first breaks letters like `İ` that Rust and FTS5 fold differently.
        let terms: Vec<_> = self.q.split_whitespace().map(str::to_owned).collect();
        let filter = match self.scope {
            SearchScope::Chat => SearchFilter::Chat(
                self.session_id
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| anyhow!("Choose a chat to search."))?,
            ),
            SearchScope::Project => SearchFilter::Project(
                self.project_id
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| anyhow!("Choose a project to search."))?,
            ),
            SearchScope::All => SearchFilter::All,
        };
        let scope_id = match &filter {
            SearchFilter::Chat(id) | SearchFilter::Project(id) => Some(id.as_str()),
            SearchFilter::All => None,
        };
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(&terms, self.scope, scope_id))?)
        );
        let after = self
            .cursor
            .map(|encoded| {
                let bytes = if encoded.len() <= 1024 {
                    URL_SAFE_NO_PAD.decode(encoded).ok()
                } else {
                    None
                };
                let cursor = bytes
                    .and_then(|bytes| serde_json::from_slice::<SearchCursor>(&bytes).ok())
                    .filter(|cursor| cursor.fingerprint == fingerprint);
                cursor.ok_or_else(|| anyhow!("Search changed. Start from the first result."))
            })
            .transpose()?;
        let limit = self.limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err(anyhow!("Request between 1 and 100 search results."));
        }
        Ok(SearchQuery {
            terms,
            filter,
            limit,
            after,
            fingerprint,
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchPage {
    pub(crate) hits: Vec<SearchHit>,
    pub(crate) cursor: Option<String>,
    pub(crate) indexing: bool,
    pub(crate) requires_longer_query: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchHit {
    pub(crate) session_id: String,
    project_id: String,
    message_id: String,
    part_id: Option<String>,
    spawn_part_id: Option<String>,
    role: String,
    created_at: i64,
    chat_title: Option<String>,
    archived: bool,
    on_active_branch: bool,
    pub(crate) snippet: String,
}

#[derive(QueryableByName)]
struct Bounds {
    #[diesel(sql_type = Nullable<BigInt>)]
    lower: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    upper: Option<i64>,
}

#[derive(QueryableByName)]
struct Candidate {
    #[diesel(sql_type = BigInt)]
    rowid: i64,
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    session_id: String,
    #[diesel(sql_type = Text)]
    project_id: String,
    #[diesel(sql_type = Text)]
    role: String,
    #[diesel(sql_type = BigInt)]
    created_at: i64,
    #[diesel(sql_type = Nullable<Text>)]
    title: Option<String>,
    #[diesel(sql_type = Bool)]
    archived: bool,
}

#[derive(QueryableByName)]
struct SearchPart {
    #[diesel(sql_type = Text)]
    text: String,
    #[diesel(sql_type = Nullable<Text>)]
    part_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    spawn_part_id: Option<String>,
}

#[derive(QueryableByName)]
struct BranchMessage {
    #[diesel(sql_type = Text)]
    id: String,
}

impl Store {
    pub(crate) fn search_chat_messages(&self, query: &SearchQuery) -> Result<SearchPage> {
        self.conn()
            .transaction(|snapshot| search_chat_messages(snapshot, query))
    }
}

fn search_chat_messages(snapshot: &mut SqliteConnection, query: &SearchQuery) -> Result<SearchPage> {
        let mut page = SearchPage {
            hits: Vec::new(),
            cursor: None,
            indexing: false,
            requires_longer_query: false,
        };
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
        if scan && !matches!(query.filter, SearchFilter::Chat(_)) {
            page.requires_longer_query = true;
            return Ok(page);
        }
        let expression = indexed_terms
            .iter()
            .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        let (scope_column, scope_id) = match &query.filter {
            SearchFilter::Chat(id) => ("m.session_id", Some(id.as_str())),
            SearchFilter::Project(id) => ("s.project_id", Some(id.as_str())),
            SearchFilter::All => ("NULL", None),
        };
        let (lower, upper) = if scan || matches!(query.filter, SearchFilter::All) {
            (i64::MIN, i64::MAX)
        } else {
            let sql = format!(
                "SELECT min(m.rowid) AS lower, max(m.rowid) AS upper FROM chat_messages m
                 JOIN chat_sessions s ON s.id = m.session_id WHERE {scope_column} = ?1"
            );
            let bounds = diesel::sql_query(sql)
                .bind::<Nullable<Text>, _>(scope_id)
                .get_result::<Bounds>(snapshot)?;
            let (Some(lower), Some(upper)) = (bounds.lower, bounds.upper) else {
                return Ok(page);
            };
            (lower, upper)
        };
        let (source, predicate, order) = if scan {
            ("chat_messages m", "?1 = ''", "m.rowid")
        } else {
            (
                "chat_search JOIN chat_messages m ON m.rowid = chat_search.rowid",
                "chat_search MATCH ?1",
                "chat_search.rowid",
            )
        };
        let sql = format!(
            "SELECT m.rowid AS rowid, m.id AS id, m.session_id AS session_id, s.project_id AS project_id, m.role AS role, m.created_at AS created_at, s.title AS title, s.archived AS archived
             FROM {source} JOIN chat_sessions s ON s.id = m.session_id
             WHERE {predicate} AND {scope_column} IS ?2
               AND {order} >= ?3 AND {order} <= ?4
             ORDER BY {order} DESC LIMIT ?5"
        );
        let streaming_sql = format!(
            "SELECT m.rowid AS rowid, m.id AS id, m.session_id AS session_id, s.project_id AS project_id, m.role AS role, m.created_at AS created_at, s.title AS title, s.archived AS archived
             FROM chat_messages m JOIN chat_sessions s ON s.id = m.session_id
             WHERE m.role = 'assistant' AND m.completed_at IS NULL
               AND {scope_column} IS ?1
               AND m.rowid >= ?2 AND m.rowid <= ?3
             ORDER BY m.rowid DESC LIMIT ?4"
        );
        let mut after = query.after.clone();
        let mut last_hit = None;
        let mut branches: HashMap<String, HashSet<String>> = HashMap::new();
        let batch_size = query.limit + 1;
        let map_row = |row: Candidate, unindexed: bool| {
            (
                SearchCursor {
                    rowid: row.rowid,
                    fingerprint: query.fingerprint.clone(),
                },
                SearchHit {
                    message_id: row.id,
                    part_id: None,
                    spawn_part_id: None,
                    session_id: row.session_id,
                    project_id: row.project_id,
                    role: row.role,
                    created_at: row.created_at,
                    chat_title: row.title,
                    archived: row.archived,
                    on_active_branch: false,
                    snippet: String::new(),
                },
                unindexed,
            )
        };
        'pages: loop {
            if after.as_ref().is_some_and(|cursor| cursor.rowid <= lower) {
                break;
            }
            let upper = after
                .as_ref()
                .map_or(upper, |cursor| upper.min(cursor.rowid - 1));
            let mut candidates = diesel::sql_query(&sql)
                .bind::<Text, _>(&expression)
                .bind::<Nullable<Text>, _>(scope_id)
                .bind::<BigInt, _>(lower)
                .bind::<BigInt, _>(upper)
                .bind::<BigInt, _>(batch_size as i64)
                .load::<Candidate>(snapshot)?
                .into_iter()
                .map(|row| map_row(row, scan))
                .collect::<Vec<_>>();
            let mut has_more = candidates.len() == batch_size;
            if !scan {
                let extra = diesel::sql_query(&streaming_sql)
                    .bind::<Nullable<Text>, _>(scope_id)
                    .bind::<BigInt, _>(lower)
                    .bind::<BigInt, _>(upper)
                    .bind::<BigInt, _>(batch_size as i64)
                    .load::<Candidate>(snapshot)?
                    .into_iter()
                    .map(|row| map_row(row, true))
                    .collect::<Vec<_>>();
                has_more |= extra.len() == batch_size;
                if !extra.is_empty() {
                    candidates.extend(extra);
                    candidates
                        .sort_by(|a, b| b.0.rowid.cmp(&a.0.rowid).then_with(|| b.2.cmp(&a.2)));
                    candidates.dedup_by_key(|item| item.0.rowid);
                    if candidates.len() > batch_size {
                        candidates.truncate(batch_size);
                        has_more = true;
                    }
                }
            }
            for (cursor, mut hit, unindexed) in candidates {
                after = Some(cursor.clone());
                let parts: Vec<_> = diesel::sql_query(
                    "SELECT text, part_id, spawn_part_id FROM chat_search_parts WHERE message_rowid = ?1",
                )
                .bind::<BigInt, _>(cursor.rowid)
                .load::<SearchPart>(snapshot)?
                .into_iter()
                .map(|part| (part.text, part.part_id, part.spawn_part_id))
                .collect();
                let text = parts
                    .iter()
                    .map(|part| part.0.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                if scan || unindexed || indexed_terms.len() != query.terms.len() {
                    let lower = text.to_lowercase();
                    if !lowered.iter().all(|term| lower.contains(term)) {
                        continue;
                    }
                }
                if page.hits.len() == query.limit {
                    page.cursor = Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&last_hit)?));
                    break 'pages;
                }
                let target = parts
                    .iter()
                    .find(|part| {
                        let text = part.0.to_lowercase();
                        lowered.iter().all(|term| text.contains(term))
                    })
                    .or_else(|| {
                        parts.iter().find(|part| {
                            let text = part.0.to_lowercase();
                            lowered.iter().any(|term| text.contains(term))
                        })
                    });
                if let Some(part) = target {
                    hit.part_id.clone_from(&part.1);
                    hit.spawn_part_id.clone_from(&part.2);
                }
                if !branches.contains_key(&hit.session_id) {
                    let ids = diesel::sql_query(
                        "WITH RECURSIVE branch(id, parent_id) AS (
                            SELECT id, parent_id FROM chat_messages WHERE session_id = ?1 AND id = coalesce(
                                (SELECT active_leaf_id FROM chat_sessions WHERE id = ?1),
                                (SELECT id FROM chat_messages WHERE session_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1))
                            UNION
                            SELECT m.id, m.parent_id FROM chat_messages m JOIN branch b ON m.id = b.parent_id WHERE m.session_id = ?1
                         ) SELECT id FROM branch"
                    )
                    .bind::<Text, _>(&hit.session_id)
                    .load::<BranchMessage>(snapshot)?
                    .into_iter()
                    .map(|message| message.id)
                    .collect::<HashSet<_>>();
                    branches.insert(hit.session_id.clone(), ids);
                }
                hit.on_active_branch = branches[&hit.session_id].contains(&hit.message_id);
                hit.snippet = snippet(
                    target.map_or(text.as_str(), |part| part.0.as_str()),
                    &lowered,
                );
                page.hits.push(hit);
                last_hit = Some(cursor);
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
