use std::collections::{HashMap, HashSet};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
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

impl Store {
    /// Reindex one bounded batch; the committed cursor survives a dashboard restart.
    pub(crate) fn backfill_chat_search(&self) -> Result<bool> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let through: Option<i64> = tx
            .query_row(
                "SELECT through_rowid FROM chat_search_backfill WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let Some(through) = through else {
            return Ok(false);
        };
        let end: Option<i64> = tx.query_row(
            "WITH pending AS (
                SELECT rowid, octet_length(parts_json) AS bytes FROM chat_messages
                WHERE rowid > ?1 ORDER BY rowid LIMIT 100
             ), bounded AS (
                SELECT rowid, sum(bytes) OVER (ORDER BY rowid) AS total FROM pending
             ) SELECT coalesce(max(CASE WHEN total <= 131072 THEN rowid END), min(rowid)) FROM bounded",
            [through], |row| row.get(0),
        )?;
        if let Some(end) = end {
            tx.execute(
                "DELETE FROM chat_search WHERE rowid > ?1 AND rowid <= ?2",
                params![through, end],
            )?;
            tx.execute(
                "INSERT INTO chat_search(rowid, text)
                 SELECT t.message_rowid, t.text
                 FROM chat_search_text t
                 JOIN chat_messages m ON m.rowid = t.message_rowid
                 WHERE t.message_rowid > ?1 AND t.message_rowid <= ?2
                   AND (m.role != 'assistant' OR m.completed_at IS NOT NULL)",
                params![through, end],
            )?;
            tx.execute(
                "UPDATE chat_search_backfill SET through_rowid = ?1 WHERE id = 1",
                [end],
            )?;
        } else {
            tx.execute("DELETE FROM chat_search_backfill", [])?;
            let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            tx.pragma_update(None, "user_version", version.max(2))?;
        }
        tx.commit()?;
        Ok(end.is_some())
    }

    pub(crate) fn search_chat_messages(&self, query: &SearchQuery) -> Result<SearchPage> {
        let snapshot = self.conn.unchecked_transaction()?;
        let mut page = SearchPage {
            hits: Vec::new(),
            cursor: None,
            indexing: snapshot.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_search_backfill)",
                [],
                |row| row.get(0),
            )?,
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
                "SELECT min(m.rowid), max(m.rowid) FROM chat_messages m
                 JOIN chat_sessions s ON s.id = m.session_id WHERE {scope_column} = ?1"
            );
            let bounds: (Option<i64>, Option<i64>) =
                snapshot.query_row(&sql, [scope_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let (Some(lower), Some(upper)) = bounds else {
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
            "SELECT m.rowid, m.id, m.session_id, s.project_id, m.role, m.created_at, s.title, s.archived
             FROM {source} JOIN chat_sessions s ON s.id = m.session_id
             WHERE {predicate} AND {scope_column} IS ?2
               AND {order} >= ?3 AND {order} <= ?4
             ORDER BY {order} DESC LIMIT ?5"
        );
        let streaming_sql = format!(
            "SELECT m.rowid, m.id, m.session_id, s.project_id, m.role, m.created_at, s.title, s.archived
             FROM chat_messages m JOIN chat_sessions s ON s.id = m.session_id
             WHERE m.role = 'assistant' AND m.completed_at IS NULL
               AND {scope_column} IS ?1
               AND m.rowid >= ?2 AND m.rowid <= ?3
             ORDER BY m.rowid DESC LIMIT ?4"
        );
        let mut statement = snapshot.prepare(&sql)?;
        let mut streaming_statement = (!scan)
            .then(|| snapshot.prepare(&streaming_sql))
            .transpose()?;
        let mut text_statement = snapshot.prepare(
            "SELECT text, part_id, spawn_part_id FROM chat_search_parts WHERE message_rowid = ?1",
        )?;
        let mut after = query.after.clone();
        let mut last_hit = None;
        let mut branches: HashMap<String, HashSet<String>> = HashMap::new();
        let batch_size = query.limit + 1;
        let map_row = |row: &rusqlite::Row<'_>, unindexed: bool| {
            Ok((
                SearchCursor {
                    rowid: row.get(0)?,
                    fingerprint: query.fingerprint.clone(),
                },
                SearchHit {
                    message_id: row.get(1)?,
                    part_id: None,
                    spawn_part_id: None,
                    session_id: row.get(2)?,
                    project_id: row.get(3)?,
                    role: row.get(4)?,
                    created_at: row.get(5)?,
                    chat_title: row.get(6)?,
                    archived: row.get(7)?,
                    on_active_branch: false,
                    snippet: String::new(),
                },
                unindexed,
            ))
        };
        'pages: loop {
            if after.as_ref().is_some_and(|cursor| cursor.rowid <= lower) {
                break;
            }
            let upper = after
                .as_ref()
                .map_or(upper, |cursor| upper.min(cursor.rowid - 1));
            let mut candidates = statement
                .query_map(
                    params![expression, scope_id, lower, upper, batch_size],
                    |row| map_row(row, scan),
                )?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut has_more = candidates.len() == batch_size;
            if let Some(streaming) = streaming_statement.as_mut() {
                let extra = streaming
                    .query_map(params![scope_id, lower, upper, batch_size], |row| {
                        map_row(row, true)
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                has_more |= extra.len() == batch_size;
                if !extra.is_empty() {
                    candidates.extend(extra);
                    // Descending by rowid; put unindexed=true first so dedup keeps the text check.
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
                let parts = text_statement
                    .query_map([cursor.rowid], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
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
                    let mut stmt = snapshot.prepare(
                        "WITH RECURSIVE branch(id, parent_id) AS (
                            SELECT id, parent_id FROM chat_messages WHERE session_id = ?1 AND id = coalesce(
                                (SELECT active_leaf_id FROM chat_sessions WHERE id = ?1),
                                (SELECT id FROM chat_messages WHERE session_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1))
                            UNION
                            SELECT m.id, m.parent_id FROM chat_messages m JOIN branch b ON m.id = b.parent_id WHERE m.session_id = ?1
                         ) SELECT id FROM branch"
                    )?;
                    let ids = stmt
                        .query_map([&hit.session_id], |row| row.get::<_, String>(0))?
                        .collect::<std::result::Result<HashSet<_>, _>>()?;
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
