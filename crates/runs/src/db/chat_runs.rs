use super::is_terminal_status;
use super::RunsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use store::{schema, Contact, StoredRun};
use system::error::Result;

#[derive(Debug, PartialEq, Eq)]
pub enum RunDismissal {
    Dismissed,
    NotAssociated,
    Refused(&'static str),
}

pub struct StoredChatShownRun {
    pub session_id: String,
    pub run: StoredRun,
    pub experiment_name: Option<String>,
    pub experiment_slug: String,
    pub run_no: i64,
    pub run_count: i64,
}

const ACTIVE: [&str; 3] = ["submitting", "starting", "running"];

const SETTLED: [&str; 4] = ["done", "failed", "cancelled", "lost"];

type Unsettled = Box<
    dyn BoxableExpression<
        schema::runs::table,
        diesel::sqlite::Sqlite,
        SqlType = diesel::sql_types::Nullable<diesel::sql_types::Bool>,
    >,
>;

fn unsettled() -> Unsettled {
    use diesel::sqlite::expression::dsl::json_extract_string;
    use schema::runs;
    Box::new(
        runs::status
            .ne_all(SETTLED)
            .or(runs::cancel_unconfirmed.is_not_null())
            .nullable()
            .or(json_extract_string(runs::contact, "$.type").eq("stopping")),
    )
}

struct NoticeTurn {
    created_at: i64,
    completed: bool,
    recovered_at: Option<i64>,
}

fn last_completed_turns(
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

fn notice_turns(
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

impl RunsDb<'_> {
    pub fn chat_active_runs(self) -> Result<Vec<(String, StoredRun)>> {
        use schema::{chat_runs, runs};
        let mut conn = self.conn();
        let active = runs::table
            .filter(runs::status.eq_any(ACTIVE))
            .select(StoredRun::as_select())
            .load::<StoredRun>(&mut *conn)?;
        let mut chats = BTreeSet::new();
        for run in &active {
            if let Some(chat) = &run.chat_session_id {
                chats.insert((chat.clone(), run.id.clone()));
            }
        }
        chats.extend(
            chat_runs::table
                .filter(chat_runs::subscribed_at.is_not_null())
                .filter(chat_runs::run_id.eq_any(active.iter().map(|run| &run.id)))
                .select((chat_runs::chat_session_id, chat_runs::run_id))
                .load::<(String, String)>(&mut *conn)?,
        );
        let active = active
            .into_iter()
            .map(|run| (run.id.clone(), run))
            .collect::<HashMap<_, _>>();
        Ok(chats
            .into_iter()
            .filter_map(|(chat, run)| Some((chat, active.get(&run)?.clone())))
            .collect())
    }

    pub fn chat_shown_runs(self) -> Result<Vec<StoredChatShownRun>> {
        use diesel::sqlite::expression::dsl::json_extract_string;
        use schema::{
            chat_runs, chat_sessions, local_experiments, run_monitor_events, run_notices, runs,
        };
        let mut conn = self.conn();
        let conn = &mut *conn;
        let unsettled_runs = runs::table
            .filter(unsettled())
            .select((runs::id, runs::chat_session_id))
            .load::<(String, Option<String>)>(conn)?;
        let unsettled_ids = unsettled_runs
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<HashSet<_>>();
        let mut candidates = BTreeSet::new();
        for (id, chat) in &unsettled_runs {
            if let Some(chat) = chat {
                candidates.insert((chat.clone(), id.clone()));
            }
        }
        candidates.extend(
            chat_runs::table
                .filter(chat_runs::subscribed_at.is_not_null())
                .filter(chat_runs::run_id.eq_any(&unsettled_ids))
                .select((chat_runs::chat_session_id, chat_runs::run_id))
                .load::<(String, String)>(conn)?,
        );
        let choice = diesel::alias!(run_monitor_events as choice);
        let flagged = run_monitor_events::table
            .inner_join(runs::table)
            .filter(run_monitor_events::kind.eq("flag"))
            .filter(runs::cancel_requested.eq(false))
            .filter(diesel::dsl::not(diesel::dsl::exists(
                choice
                    .filter(choice.field(run_monitor_events::run_id).eq(runs::id))
                    .filter(choice.field(run_monitor_events::kind).eq("choice"))
                    .filter(
                        json_extract_string(
                            choice.field(run_monitor_events::body_json),
                            "$.flagId",
                        )
                        .eq(json_extract_string(run_monitor_events::body_json, "$.id")),
                    )
                    .filter(
                        json_extract_string(choice.field(run_monitor_events::body_json), "$.c")
                            .eq_any(["keep", "stop"]),
                    ),
            )))
            .select((runs::id, runs::chat_session_id))
            .distinct()
            .load::<(String, Option<String>)>(conn)?;
        for (run, chat) in &flagged {
            if let Some(chat) = chat {
                candidates.insert((chat.clone(), run.clone()));
            }
        }
        let flagged = flagged
            .into_iter()
            .map(|(run, _)| run)
            .collect::<BTreeSet<_>>();
        candidates.extend(
            chat_runs::table
                .filter(chat_runs::subscribed_at.is_not_null())
                .filter(chat_runs::run_id.eq_any(&flagged))
                .select((chat_runs::chat_session_id, chat_runs::run_id))
                .load::<(String, String)>(conn)?,
        );
        let mut notices = run_notices::table
            .filter(run_notices::kind.eq(store::TERMINAL))
            .filter(run_notices::delivered_at.is_null())
            .select((
                run_notices::chat_session_id,
                run_notices::run_id,
                run_notices::delivered_at,
                run_notices::client_turn_id,
            ))
            .load::<(String, String, Option<i64>, Option<String>)>(conn)?;
        let latest_delivered = run_notices::table
            .inner_join(chat_sessions::table)
            .filter(run_notices::kind.eq(store::TERMINAL))
            .group_by(run_notices::chat_session_id)
            .select((
                run_notices::chat_session_id,
                diesel::dsl::max(run_notices::delivered_at),
            ))
            .load::<(String, Option<i64>)>(conn)?
            .into_iter()
            .filter_map(|(chat, at)| Some((chat, at?)))
            .collect::<BTreeMap<_, _>>();
        let replied = last_completed_turns(conn, &latest_delivered.keys().cloned().collect())?;
        for (chat, latest) in &latest_delivered {
            let since = replied.get(chat).copied().unwrap_or(-1);
            if *latest < since {
                continue;
            }
            notices.extend(
                run_notices::table
                    .filter(run_notices::kind.eq(store::TERMINAL))
                    .filter(run_notices::chat_session_id.eq(chat))
                    .filter(run_notices::delivered_at.ge(since))
                    .select((
                        run_notices::chat_session_id,
                        run_notices::run_id,
                        run_notices::delivered_at,
                        run_notices::client_turn_id,
                    ))
                    .load::<(String, String, Option<i64>, Option<String>)>(conn)?,
            );
        }
        let notice_chats = notices
            .iter()
            .map(|(chat, ..)| chat.clone())
            .collect::<BTreeSet<_>>();
        let replied = last_completed_turns(conn, &notice_chats)?;
        let turns = notice_turns(
            conn,
            &notices
                .iter()
                .filter_map(|(chat, _, _, turn)| Some((chat.clone(), turn.clone()?)))
                .collect(),
        )?;
        for (chat, run, delivered_at, client_turn_id) in notices {
            let turn = client_turn_id
                .as_ref()
                .and_then(|id| turns.get(&(chat.clone(), id.clone())));
            if turn.is_some_and(|turn| turn.completed) {
                continue;
            }
            let answered_after = match delivered_at {
                Some(delivered_at) => Some(turn.map_or(delivered_at, |turn| turn.created_at)),
                None => turn.and_then(|turn| turn.recovered_at),
            };
            let replied_after = answered_after
                .is_some_and(|at| replied.get(&chat).is_some_and(|reply| *reply > at));
            if !replied_after {
                candidates.insert((chat, run));
            }
        }
        let candidate_runs = candidates
            .iter()
            .map(|(_, run)| run.clone())
            .collect::<BTreeSet<_>>();
        let found = runs::table
            .filter(runs::id.eq_any(&candidate_runs))
            .select(StoredRun::as_select())
            .load::<StoredRun>(conn)?
            .into_iter()
            .map(|run| (run.id.clone(), run))
            .collect::<HashMap<_, _>>();
        let experiment_ids = found
            .values()
            .map(|run| run.experiment_id.clone())
            .collect::<BTreeSet<_>>();
        let mut siblings = BTreeMap::<String, Vec<(i64, String, Option<String>)>>::new();
        for (experiment, created_at, id, chat) in runs::table
            .filter(runs::experiment_id.eq_any(&experiment_ids))
            .select((
                runs::experiment_id,
                runs::created_at,
                runs::id,
                runs::chat_session_id,
            ))
            .load::<(String, i64, String, Option<String>)>(conn)?
        {
            siblings
                .entry(experiment)
                .or_default()
                .push((created_at, id, chat));
        }
        let sibling_ids = siblings
            .values()
            .flatten()
            .map(|(_, id, _)| id)
            .collect::<Vec<_>>();
        let mut subscribed = HashSet::new();
        let mut dismissed = HashSet::new();
        for (chat, run, subscribed_at, is_dismissed) in chat_runs::table
            .filter(chat_runs::run_id.eq_any(sibling_ids))
            .select((
                chat_runs::chat_session_id,
                chat_runs::run_id,
                chat_runs::subscribed_at,
                chat_runs::dismissed,
            ))
            .load::<(String, String, Option<i64>, bool)>(conn)?
        {
            if subscribed_at.is_some() {
                subscribed.insert((chat.clone(), run.clone()));
            }
            if is_dismissed {
                dismissed.insert((chat, run));
            }
        }
        let experiments = local_experiments::table
            .filter(local_experiments::id.eq_any(&experiment_ids))
            .select((
                local_experiments::id,
                local_experiments::title,
                local_experiments::slug,
            ))
            .load::<(String, Option<String>, String)>(conn)?
            .into_iter()
            .map(|(id, title, slug)| (id, (title, slug)))
            .collect::<HashMap<_, _>>();
        let followed = |chat: &str, run: &str, owner: Option<&str>| {
            owner == Some(chat) || subscribed.contains(&(chat.to_string(), run.to_string()))
        };
        let mut shown = Vec::new();
        for (chat, id) in candidates {
            let Some(run) = found.get(&id) else {
                continue;
            };
            let siblings = siblings
                .get(&run.experiment_id)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let position = (run.created_at, run.id.as_str());
            let kept = || {
                followed(&chat, &run.id, run.chat_session_id.as_deref())
                    && !dismissed.contains(&(chat.clone(), run.id.clone()))
                    && !siblings.iter().any(|(created_at, id, owner)| {
                        (*created_at, id.as_str()) > position
                            && followed(&chat, id, owner.as_deref())
                    })
            };
            if !unsettled_ids.contains(&run.id) && !kept() {
                continue;
            }
            let (title, slug) = experiments
                .get(&run.experiment_id)
                .map(|(title, slug)| (title.clone(), Some(slug.clone())))
                .unwrap_or_default();
            let mut run = run.clone();
            if !matches!(run.status.as_str(), "failed" | "lost") {
                run.result_markdown = None;
            }
            shown.push(StoredChatShownRun {
                session_id: chat,
                experiment_name: title.or_else(|| slug.clone()),
                experiment_slug: slug.unwrap_or_else(|| run.experiment_id.clone()),
                run_no: siblings
                    .iter()
                    .filter(|(created_at, id, _)| (*created_at, id.as_str()) <= position)
                    .count() as i64,
                run_count: siblings.len() as i64,
                run,
            });
        }
        Ok(shown)
    }

    pub fn dismiss_chat_run(self, session_id: &str, run_id: &str) -> Result<RunDismissal> {
        use schema::chat_runs;
        let tx = self.begin_immediate()?;
        let state = schema::runs::table
            .find(run_id)
            .filter(diesel::dsl::exists(
                schema::chat_sessions::table.find(session_id),
            ))
            .filter(
                schema::runs::chat_session_id
                    .eq(session_id)
                    .or(diesel::dsl::exists(
                        chat_runs::table
                            .filter(chat_runs::run_id.eq(schema::runs::id))
                            .filter(chat_runs::chat_session_id.eq(session_id))
                            .filter(chat_runs::subscribed_at.is_not_null()),
                    )
                    .nullable()),
            )
            .select((
                schema::runs::status,
                schema::runs::contact,
                schema::runs::cancel_unconfirmed,
            ))
            .first::<(String, Option<serde_json::Value>, Option<serde_json::Value>)>(
                &mut *self.conn(),
            )
            .optional()?;
        let Some((status, contact, cancel_unconfirmed)) = state else {
            return Ok(RunDismissal::NotAssociated);
        };
        if !is_terminal_status(&status) {
            return Ok(RunDismissal::Refused(
                "This run is still active. Stop it before dismissing it.",
            ));
        }
        let Ok(contact) = contact.map(serde_json::from_value::<Contact>).transpose() else {
            return Ok(RunDismissal::Refused(
                "This run's process state was written by a newer orx, so this one cannot tell whether its processes have stopped. Update orx before dismissing it.",
            ));
        };
        if matches!(contact, Some(Contact::Stopping { .. })) {
            return Ok(RunDismissal::Refused("This run has processes that are still stopping. Wait for them to stop before dismissing it."));
        }
        if cancel_unconfirmed.is_some() {
            return Ok(RunDismissal::Refused(
                "This run's stop is not confirmed. Check its processes before dismissing it.",
            ));
        }
        diesel::insert_into(chat_runs::table)
            .values((
                chat_runs::chat_session_id.eq(session_id),
                chat_runs::run_id.eq(run_id),
                chat_runs::dismissed.eq(true),
            ))
            .on_conflict((chat_runs::chat_session_id, chat_runs::run_id))
            .do_update()
            .set(chat_runs::dismissed.eq(true))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(RunDismissal::Dismissed)
    }

    pub fn subscribe_run(self, run_id: &str, chat_session_id: &str, created_at: i64) -> Result<()> {
        use diesel::upsert::excluded;
        use schema::{chat_runs, chat_sessions, runs};
        diesel::insert_into(chat_runs::table)
            .values(
                runs::table
                    .filter(runs::id.eq(run_id))
                    .filter(diesel::dsl::exists(
                        chat_sessions::table.find(chat_session_id),
                    ))
                    .select((
                        chat_session_id.into_sql::<Text>(),
                        runs::id,
                        Some(created_at).into_sql::<Nullable<BigInt>>(),
                    )),
            )
            .into_columns((
                chat_runs::chat_session_id,
                chat_runs::run_id,
                chat_runs::subscribed_at,
            ))
            .on_conflict((chat_runs::chat_session_id, chat_runs::run_id))
            .do_update()
            .set(chat_runs::subscribed_at.eq(store_sql::coalesce_nullable(
                chat_runs::subscribed_at,
                excluded(chat_runs::subscribed_at),
            )))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_followers(self, run_id: &str) -> Result<Vec<String>> {
        use schema::{chat_runs, runs};
        let mut conn = self.conn();
        let mut first = BTreeMap::<String, i64>::new();
        let owner = runs::table
            .find(run_id)
            .select(runs::chat_session_id)
            .first::<Option<String>>(&mut *conn)
            .optional()?
            .flatten();
        let subscribers = chat_runs::table
            .filter(chat_runs::run_id.eq(run_id))
            .select((chat_runs::chat_session_id, chat_runs::subscribed_at))
            .load::<(String, Option<i64>)>(&mut *conn)?;
        for (chat, at) in owner.map(|chat| (chat, 0)).into_iter().chain(
            subscribers
                .into_iter()
                .filter_map(|(chat, at)| Some((chat, at?))),
        ) {
            let entry = first.entry(chat).or_insert(at);
            *entry = (*entry).min(at);
        }
        let mut followers = first.into_iter().collect::<Vec<_>>();
        followers.sort_by(|(a_chat, a_at), (b_chat, b_at)| (a_at, a_chat).cmp(&(b_at, b_chat)));
        Ok(followers.into_iter().map(|(chat, _)| chat).collect())
    }
}
