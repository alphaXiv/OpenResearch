use super::schema::chat_sessions;
use super::ChatsDb;
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use system::error::{anyhow, Result};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum SearchScope {
    Chat,
    Project,
    All,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchRequest {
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

pub struct SearchQuery {
    terms: Vec<String>,
    filter: SearchFilter,
    limit: usize,
    after: Option<i64>,
}

impl SearchRequest {
    pub fn prepare(self) -> Result<SearchQuery> {
        if self.q.chars().count() > 256 {
            return Err(anyhow!("Search is limited to 256 characters."));
        }
        // FTS5 folds case itself; lowercasing first breaks letters like `İ` that Rust and FTS5 fold differently.
        let terms = self.q.split_whitespace().map(str::to_owned).collect();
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
        let after = self
            .cursor
            .map(|cursor| cursor.parse())
            .transpose()
            .map_err(|_| anyhow!("Search changed. Start from the first result."))?;
        let limit = self.limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err(anyhow!("Request between 1 and 100 search results."));
        }
        Ok(SearchQuery {
            terms,
            filter,
            limit,
            after,
        })
    }
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchPage {
    pub hits: Vec<SearchHit>,
    pub cursor: Option<String>,
    pub requires_longer_query: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub session_id: String,
    project_id: String,
    message_id: String,
    part_id: Option<String>,
    spawn_part_id: Option<String>,
    role: String,
    created_at: i64,
    chat_title: Option<String>,
    archived: bool,
    on_active_branch: bool,
    pub snippet: String,
}

impl ChatsDb<'_> {
    pub fn search_chat_messages(self, query: &SearchQuery) -> Result<SearchPage> {
        use chat_sessions as s;
        let scope = match &query.filter {
            SearchFilter::Chat(id) => turns::db::MessageScope::Chat(id.clone()),
            SearchFilter::Project(id) => {
                let id = id.clone();
                turns::db::MessageScope::Sessions(Box::new(move |session| {
                    store_sql::fragment(
                        session.eq_any(s::table.filter(s::project_id.eq(id)).select(s::id)),
                    )
                }))
            }
            SearchFilter::All => turns::db::MessageScope::All,
        };
        let tx = self.begin_read()?;
        let found = turns::db::search_messages(
            self.0,
            turns::db::MessageSearch {
                terms: query.terms.clone(),
                scope,
                limit: query.limit,
                after: query.after,
            },
        )?;
        let sessions: HashSet<&str> = found
            .hits
            .iter()
            .map(|hit| hit.session_id.as_str())
            .collect();
        let chats: HashMap<String, (String, Option<String>, bool)> = s::table
            .filter(s::id.eq_any(sessions))
            .select((s::id, (s::project_id, s::title, s::archived)))
            .load::<(String, (String, Option<String>, bool))>(&mut *self.conn())?
            .into_iter()
            .collect();
        tx.commit()?;
        let hits = found
            .hits
            .into_iter()
            .map(|hit| {
                let (project_id, chat_title, archived) =
                    chats.get(&hit.session_id).cloned().ok_or_else(|| {
                        anyhow!("internal: chat {} vanished during search", hit.session_id)
                    })?;
                Ok(SearchHit {
                    session_id: hit.session_id,
                    project_id,
                    message_id: hit.message_id,
                    part_id: hit.part_id,
                    spawn_part_id: hit.spawn_part_id,
                    role: hit.role,
                    created_at: hit.created_at,
                    chat_title,
                    archived,
                    on_active_branch: hit.on_active_branch,
                    snippet: hit.snippet,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(SearchPage {
            hits,
            cursor: found.cursor,
            requires_longer_query: found.requires_longer_query,
        })
    }
}
