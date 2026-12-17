use super::RunsDb;
use super::StopContext;
use super::{notice_has_turn, pending_notice, CHAT_DONE};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};
use serde_json::Value;
use std::collections::BTreeSet;
use store::schema::{run_monitor_events, run_notices, runs};
use store::{schema, StoredRun};
use system::error::{anyhow, Context, Result};
use system::now_ms;

pub const WATCH_FLAG: &str = "watch_flag";

pub const FLAG_DELIVERY_UNCONFIRMED: &str =
    "The chat turn was accepted without confirming that the flag reached the agent";

pub fn flag_ask_dedupe(request: Option<&str>) -> String {
    format!("ask:{}", request.unwrap_or_default())
}

pub struct NewFlag {
    pub run_id: String,
    pub body: Value,
    pub wakes: Vec<(String, String)>,
    pub noted: Vec<(String, String)>,
    pub only_if_clear: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Raise {
    Raised,
    Stopped,
    Repeated,
    Waits,
}

#[derive(Debug, Clone, Queryable)]
pub struct FlagEvent {
    pub seq: i64,
    pub kind: String,
    pub at: i64,
    pub body: Value,
}

#[derive(Debug, Clone)]
pub struct FlagWake {
    pub id: i64,
    pub flag_id: String,
    pub chat_session_id: String,
    pub dedupe: String,
    pub claimed: bool,
    pub attached: bool,
    pub delivered: bool,
    pub retired: bool,
    pub turn: Option<String>,
}

pub struct FlagChoice {
    pub run_id: String,
    pub body: Value,
    pub wakes: Vec<(String, String)>,
}

#[derive(Debug, PartialEq)]
pub enum Chosen {
    Recorded,
    Repeated,
    Settled,
}

fn settles(event: &FlagEvent) -> bool {
    event.kind == "choice" && matches!(event.body["c"].as_str(), Some("keep" | "stop"))
}

pub fn open_flag(events: &[FlagEvent]) -> Option<&str> {
    let settled: BTreeSet<&str> = events
        .iter()
        .filter(|event| settles(event))
        .filter_map(|event| event.body["flagId"].as_str())
        .collect();
    events
        .iter()
        .rev()
        .filter(|event| event.kind == "flag")
        .filter_map(|event| event.body["id"].as_str())
        .find(|id| !settled.contains(id))
}

impl RunsDb<'_> {
    pub fn retire_unadmitted_flag_wakes(self, now: i64) -> Result<()> {
        use diesel::sqlite::expression::dsl::json_extract_string;
        use schema::chat_sessions;
        let tx = self.begin_immediate()?;
        let mut conn = self.conn();
        let candidates = run_notices::table
            .filter(run_notices::kind.eq(WATCH_FLAG))
            .filter(run_notices::delivered_at.is_null())
            .filter(run_notices::retired_at.is_null())
            .filter(diesel::dsl::not(notice_has_turn()))
            .select((
                run_notices::id,
                run_notices::run_id,
                run_notices::chat_session_id,
                run_notices::dedupe,
                run_notices::flag_id,
                run_notices::created_at,
            ))
            .load::<(i64, String, String, String, String, i64)>(&mut *conn)?;
        if candidates.is_empty() {
            drop(conn);
            return tx.commit();
        }
        let run_ids = candidates
            .iter()
            .map(|(_, run, ..)| run.clone())
            .collect::<BTreeSet<_>>();
        let found_runs = runs::table
            .filter(runs::id.eq_any(&run_ids))
            .select((
                runs::id,
                runs::cancel_requested,
                runs::cancel_accepted_at,
                runs::status,
                store_sql::coalesce(runs::ended_at, runs::updated_at),
            ))
            .load::<(String, bool, Option<i64>, String, i64)>(&mut *conn)?
            .into_iter()
            .map(|(id, requested, accepted, status, ended)| {
                (id, (requested, accepted, status, ended))
            })
            .collect::<std::collections::HashMap<_, _>>();
        let archived = chat_sessions::table
            .filter(chat_sessions::id.eq_any(candidates.iter().map(|(_, _, chat, ..)| chat)))
            .select((chat_sessions::id, chat_sessions::archived))
            .load::<(String, bool)>(&mut *conn)?
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();
        let done = run_notices::table
            .filter(run_notices::run_id.eq_any(&run_ids))
            .filter(run_notices::dedupe.eq(CHAT_DONE))
            .select((run_notices::run_id, run_notices::chat_session_id))
            .load::<(String, String)>(&mut *conn)?
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        let choices = run_monitor_events::table
            .filter(run_monitor_events::run_id.eq_any(&run_ids))
            .filter(run_monitor_events::kind.eq("choice"))
            .order(run_monitor_events::seq)
            .select((
                run_monitor_events::run_id,
                json_extract_string(run_monitor_events::body_json, "$.flagId"),
                json_extract_string(run_monitor_events::body_json, "$.c"),
                json_extract_string(run_monitor_events::body_json, "$.by"),
                json_extract_string(run_monitor_events::body_json, "$.requestId"),
            ))
            .load::<(
                String,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            )>(&mut *conn)?;
        let mut retired = Vec::new();
        for (id, run, chat, dedupe, flag, created_at) in candidates {
            let flag_choices = || {
                choices
                    .iter()
                    .filter(|choice| choice.0 == run && choice.1.as_deref() == Some(flag.as_str()))
            };
            let alive = found_runs
                .get(&run)
                .is_some_and(|(requested, accepted, status, ended)| {
                    !requested
                        && accepted.is_none()
                        && status != "cancelled"
                        && archived.get(&chat) == Some(&false)
                        && !done.contains(&(run.clone(), chat.clone()))
                        && if dedupe.starts_with("ask:") {
                            flag_choices()
                                .next_back()
                                .is_some_and(|(_, _, c, by, request)| {
                                    c.as_deref() == Some("ask")
                                        && by.as_deref() == Some("user")
                                        && dedupe
                                            == format!(
                                                "ask:{}",
                                                request.as_deref().unwrap_or_default()
                                            )
                                })
                        } else {
                            (!matches!(status.as_str(), "done" | "failed" | "lost")
                                || *ended < created_at)
                                && flag_choices().next().is_none()
                        }
                });
            if !alive {
                retired.push(id);
            }
        }
        diesel::update(run_notices::table.filter(run_notices::id.eq_any(retired)))
            .set((
                run_notices::retired_at.eq(now),
                run_notices::client_turn_id.eq(None::<String>),
                run_notices::next_delivery_at.eq(None::<i64>),
                run_notices::delivery_error.eq(None::<String>),
            ))
            .execute(&mut *conn)?;
        drop(conn);
        tx.commit()
    }

    pub fn admit_flag_wakes(self, chat: &str, turn: &str, now: i64) -> Result<Vec<String>> {
        self.retire_unadmitted_flag_wakes(now)?;
        diesel::update(
            run_notices::table
                .filter(run_notices::kind.eq(WATCH_FLAG))
                .filter(run_notices::chat_session_id.eq(chat))
                .filter(run_notices::client_turn_id.eq(turn))
                .filter(run_notices::delivered_at.is_null())
                .filter(run_notices::retired_at.is_null())
                .filter(diesel::dsl::not(pending_notice())),
        )
        .set(run_notices::client_turn_id.eq(None::<String>))
        .execute(&mut *self.conn())?;
        let rows = run_notices::table
            .inner_join(runs::table)
            .filter(run_notices::kind.eq(WATCH_FLAG))
            .filter(run_notices::chat_session_id.eq(chat))
            .filter(run_notices::client_turn_id.eq(turn))
            .filter(run_notices::delivered_at.is_null())
            .filter(run_notices::retired_at.is_null())
            .order(run_notices::id)
            .select((
                run_notices::id,
                run_notices::run_id,
                run_notices::flag_id,
                run_notices::body,
                run_notices::dedupe,
                runs::status,
            ))
            .load::<(i64, String, String, String, String, String)>(&mut *self.conn())?;
        let mut bodies = Vec::with_capacity(rows.len());
        for (id, run, flag, mut body, dedupe, status) in rows {
            let ended =
                dedupe.starts_with("ask:") && matches!(status.as_str(), "done" | "failed" | "lost");
            if ended {
                let run = self
                    .get_run(&run)?
                    .ok_or_else(|| anyhow!("Run {run} was deleted"))?;
                let event = self
                    .run_flag_events(&run.id)?
                    .into_iter()
                    .find(|event| event.kind == "flag" && event.body["id"] == flag)
                    .ok_or_else(|| anyhow!("Run {} has no flag {flag}", run.id))?;
                body = crate::flags::wake(&run, &event.body, true);
                diesel::update(run_notices::table.find(id))
                    .set(run_notices::body.eq(&body))
                    .execute(&mut *self.conn())?;
            }
            bodies.push(body);
        }
        Ok(bodies)
    }

    pub fn run_flag_events(self, run_id: &str) -> Result<Vec<FlagEvent>> {
        Ok(run_monitor_events::table
            .filter(run_monitor_events::run_id.eq(run_id))
            .filter(run_monitor_events::kind.eq_any(["flag", "choice", "noted"]))
            .order(run_monitor_events::seq)
            .select((
                run_monitor_events::seq,
                run_monitor_events::kind,
                run_monitor_events::created_at,
                run_monitor_events::body_json,
            ))
            .load(&mut *self.conn())?)
    }

    pub(super) fn append_monitor_event(
        self,
        run_id: &str,
        kind: &str,
        now: i64,
        body: &Value,
    ) -> Result<()> {
        diesel::insert_into(run_monitor_events::table)
            .values(
                run_monitor_events::table
                    .filter(run_monitor_events::run_id.eq(run_id))
                    .select((
                        run_id.into_sql::<Text>(),
                        store_sql::coalesce(
                            diesel::dsl::max(run_monitor_events::seq),
                            0_i64.into_sql::<BigInt>(),
                        ) + 1_i64,
                        kind.into_sql::<Text>(),
                        now.into_sql::<BigInt>(),
                        body.into_sql::<Jsonb>(),
                    )),
            )
            .into_columns((
                run_monitor_events::run_id,
                run_monitor_events::seq,
                run_monitor_events::kind,
                run_monitor_events::created_at,
                run_monitor_events::body_json,
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn record_revision(self, run_id: &str, turn: &str) -> Result<()> {
        let body = serde_json::json!({"turnId": turn});
        self.append_monitor_event(run_id, "revision", now_ms(), &body)
    }

    pub fn run_revising(self, run: &StoredRun) -> Result<bool> {
        use schema::chat_turns;
        use schema::run_monitor_events as e;
        if run.status != "cancelled" {
            return Ok(false);
        }
        let revision: Option<serde_json::Value> = e::table
            .filter(e::run_id.eq(&run.id))
            .filter(e::kind.eq("revision"))
            .order(e::seq.desc())
            .select(e::body_json)
            .first(&mut *self.conn())
            .optional()?;
        let Some(revision) = revision else {
            return Ok(false);
        };
        let turn = revision["turnId"].as_str().unwrap_or_default();
        Ok(diesel::select(
            diesel::dsl::exists(
                chat_turns::table
                    .find(turn)
                    .filter(chat_turns::state.eq_any(["preparing", "retrying", "running"])),
            )
            .and(diesel::dsl::not(diesel::dsl::exists(
                runs::table
                    .filter(runs::experiment_id.eq(&run.experiment_id))
                    .filter(runs::id.ne(&run.id))
                    .filter(runs::created_at.ge(run.created_at)),
            ))),
        )
        .get_result(&mut *self.conn())?)
    }

    pub fn run_flag_wakes(self, run_id: &str) -> Result<Vec<FlagWake>> {
        use schema::chat_turns;
        Ok(run_notices::table
            .left_join(
                chat_turns::table.on(chat_turns::session_id.eq(run_notices::chat_session_id).and(
                    chat_turns::client_turn_id
                        .nullable()
                        .eq(run_notices::client_turn_id),
                )),
            )
            .filter(run_notices::run_id.eq(run_id))
            .filter(run_notices::kind.eq(WATCH_FLAG))
            .order(run_notices::id)
            .select((
                run_notices::id,
                run_notices::flag_id,
                run_notices::chat_session_id,
                run_notices::dedupe,
                run_notices::client_turn_id,
                run_notices::delivered_at,
                run_notices::retired_at,
                chat_turns::state.nullable(),
            ))
            .load::<(
                i64,
                String,
                String,
                String,
                Option<String>,
                Option<i64>,
                Option<i64>,
                Option<String>,
            )>(&mut *self.conn())?
            .into_iter()
            .map(
                |(
                    id,
                    flag_id,
                    chat_session_id,
                    dedupe,
                    client_turn_id,
                    delivered,
                    retired,
                    turn,
                )| {
                    FlagWake {
                        id,
                        flag_id,
                        chat_session_id,
                        attached: dedupe.starts_with("resume:")
                            || client_turn_id
                                .as_deref()
                                .is_some_and(|id| !id.starts_with("flag-wake:")),
                        dedupe,
                        claimed: client_turn_id.is_some(),
                        delivered: delivered.is_some(),
                        retired: retired.is_some(),
                        turn,
                    }
                },
            )
            .collect())
    }

    pub fn flag_wake_runs_for_turn(self, turn_id: &str) -> Result<Vec<String>> {
        use schema::chat_turns;
        Ok(chat_turns::table
            .inner_join(
                run_notices::table.on(run_notices::chat_session_id
                    .eq(chat_turns::session_id)
                    .and(run_notices::client_turn_id.eq(chat_turns::client_turn_id.nullable()))),
            )
            .filter(chat_turns::id.eq(turn_id))
            .filter(run_notices::kind.eq(WATCH_FLAG))
            .filter(run_notices::retired_at.is_null())
            .select(run_notices::run_id)
            .distinct()
            .load(&mut *self.conn())?)
    }

    pub fn retire_unconfirmed_flag_wakes(
        self,
        chat: Option<&str>,
        now: i64,
    ) -> Result<BTreeSet<String>> {
        use schema::chat_turns;
        let rows = diesel::update(
            run_notices::table
                .filter(run_notices::kind.eq(WATCH_FLAG))
                .filter(
                    store_sql::glob("resume:*", run_notices::dedupe).or(diesel::dsl::not(
                        store_sql::glob(
                            "flag-wake:*",
                            run_notices::client_turn_id.assume_not_null(),
                        ),
                    )),
                )
                .filter(run_notices::delivered_at.is_null())
                .filter(run_notices::retired_at.is_null())
                .filter(
                    chat.is_none()
                        .into_sql::<Bool>()
                        .or(run_notices::chat_session_id.eq(chat.unwrap_or_default())),
                )
                .filter(diesel::dsl::exists(
                    chat_turns::table
                        .filter(chat_turns::session_id.eq(run_notices::chat_session_id))
                        .filter(
                            chat_turns::client_turn_id
                                .nullable()
                                .eq(run_notices::client_turn_id),
                        )
                        .filter(chat_turns::state.eq("completed")),
                )),
        )
        .set((
            run_notices::retired_at.eq(now),
            run_notices::delivery_error.eq(FLAG_DELIVERY_UNCONFIRMED),
        ))
        .returning(run_notices::run_id)
        .get_results::<String>(&mut *self.conn())?;
        Ok(rows.into_iter().collect())
    }

    pub fn flag_follow_up_runs(self, turn: Option<(&str, &str)>) -> Result<Vec<String>> {
        use diesel::sqlite::expression::dsl::json_extract_string;
        use schema::chat_turns;
        let choice = diesel::alias!(schema::run_monitor_events as choice);
        let result = diesel::alias!(schema::run_notices as result);
        let query = run_notices::table
            .inner_join(runs::table)
            .left_join(
                chat_turns::table.on(chat_turns::session_id.eq(run_notices::chat_session_id).and(
                    chat_turns::client_turn_id
                        .nullable()
                        .eq(run_notices::client_turn_id),
                )),
            )
            .filter(run_notices::kind.eq(WATCH_FLAG))
            .filter(runs::cancel_requested.eq(false))
            .filter(runs::cancel_accepted_at.is_null())
            .filter(diesel::dsl::not(diesel::dsl::exists(
                choice
                    .filter(
                        choice
                            .field(run_monitor_events::run_id)
                            .eq(run_notices::run_id),
                    )
                    .filter(choice.field(run_monitor_events::kind).eq("choice"))
                    .filter(
                        json_extract_string(
                            choice.field(run_monitor_events::body_json),
                            "$.flagId",
                        )
                        .eq(run_notices::flag_id.nullable()),
                    ),
            )))
            .select(run_notices::run_id)
            .distinct()
            .into_boxed();
        let rows = match turn {
            None => query
                .filter(
                    chat_turns::state
                        .nullable()
                        .eq("completed")
                        .and(run_notices::delivered_at.is_not_null())
                        .or(run_notices::retired_at
                            .is_not_null()
                            .and(run_notices::client_turn_id.is_null())
                            .and(runs::status.eq_any(["done", "failed", "lost"]))
                            .and(
                                store_sql::coalesce(runs::ended_at, runs::updated_at)
                                    .ge(run_notices::created_at),
                            )
                            .nullable()),
                )
                .load::<String>(&mut *self.conn())?,
            Some((chat, client_turn_id)) => query
                .filter(run_notices::chat_session_id.eq(chat))
                .filter(
                    run_notices::retired_at
                        .is_not_null()
                        .nullable()
                        .or(chat_turns::state
                            .nullable()
                            .eq_any(["interrupted", "failed"])),
                )
                .filter(diesel::dsl::not(diesel::dsl::exists(
                    result
                        .filter(result.field(run_notices::chat_session_id).eq(chat))
                        .filter(result.field(run_notices::kind).ne(WATCH_FLAG))
                        .filter(
                            result
                                .field(run_notices::dedupe)
                                .eq(CHAT_DONE)
                                .and(result.field(run_notices::run_id).eq(run_notices::run_id))
                                .nullable()
                                .or(result.field(run_notices::client_turn_id).eq(client_turn_id))
                                .or(result
                                    .field(run_notices::run_id)
                                    .eq(run_notices::run_id)
                                    .and(result.field(run_notices::kind).eq(store::TERMINAL))
                                    .and(result.field(run_notices::delivered_at).is_null())
                                    .and(result.field(run_notices::retired_at).is_null())
                                    .nullable()),
                        ),
                )))
                .load::<String>(&mut *self.conn())?,
        };
        Ok(rows)
    }

    pub fn queue_flag_follow_up(
        self,
        run: &str,
        latest: &FlagWake,
        dedupe: &str,
        body: &str,
        now: i64,
    ) -> Result<bool> {
        use diesel::sqlite::expression::dsl::json_extract_string;
        use schema::chat_sessions;
        let tx = self.begin_immediate()?;
        let chat = latest.chat_session_id.as_str();
        let live = diesel::select(
            diesel::dsl::exists(
                runs::table
                    .find(run)
                    .filter(runs::cancel_requested.eq(false))
                    .filter(runs::cancel_accepted_at.is_null()),
            )
            .and(diesel::dsl::exists(
                chat_sessions::table
                    .find(chat)
                    .filter(chat_sessions::archived.eq(false)),
            ))
            .and(diesel::dsl::not(diesel::dsl::exists(
                run_notices::table
                    .filter(run_notices::run_id.eq(run))
                    .filter(run_notices::chat_session_id.eq(chat))
                    .filter(run_notices::dedupe.eq(CHAT_DONE)),
            )))
            .and(diesel::dsl::not(diesel::dsl::exists(
                run_monitor_events::table
                    .filter(run_monitor_events::run_id.eq(run))
                    .filter(run_monitor_events::kind.eq("choice"))
                    .filter(
                        json_extract_string(run_monitor_events::body_json, "$.flagId")
                            .eq(&latest.flag_id),
                    ),
            ))),
        )
        .get_result::<bool>(&mut *self.conn())?;
        let newest = run_notices::table
            .filter(run_notices::run_id.eq(run))
            .filter(run_notices::kind.eq(WATCH_FLAG))
            .filter(run_notices::chat_session_id.eq(chat))
            .filter(run_notices::flag_id.eq(&latest.flag_id))
            .filter(
                run_notices::dedupe
                    .eq_any(["initial", "remind", "result"])
                    .or(store_sql::glob("resume:*", run_notices::dedupe)),
            )
            .order(run_notices::id.desc())
            .select(run_notices::id)
            .first::<i64>(&mut *self.conn())
            .optional()?;
        let available = live && newest == Some(latest.id);
        let inserted =
            available && self.insert_flag_wake(run, chat, &latest.flag_id, dedupe, body, now)?;
        tx.commit()?;
        Ok(inserted)
    }

    pub fn insert_flag_wake(
        self,
        run: &str,
        chat: &str,
        flag: &str,
        dedupe: &str,
        body: &str,
        now: i64,
    ) -> Result<bool> {
        use schema::chat_sessions;
        Ok(diesel::insert_into(run_notices::table)
            .values(
                runs::table
                    .filter(runs::id.eq(run))
                    .filter(diesel::dsl::exists(chat_sessions::table.find(chat)))
                    .select((
                        runs::id,
                        chat.into_sql::<Text>(),
                        WATCH_FLAG.into_sql::<Text>(),
                        flag.into_sql::<Text>(),
                        dedupe.into_sql::<Text>(),
                        body.into_sql::<Text>(),
                        now.into_sql::<BigInt>(),
                        dedupe.strip_prefix("resume:").into_sql::<Nullable<Text>>(),
                    )),
            )
            .into_columns((
                run_notices::run_id,
                run_notices::chat_session_id,
                run_notices::kind,
                run_notices::flag_id,
                run_notices::dedupe,
                run_notices::body,
                run_notices::created_at,
                run_notices::client_turn_id,
            ))
            .on_conflict((
                run_notices::run_id,
                run_notices::chat_session_id,
                run_notices::flag_id,
                run_notices::dedupe,
            ))
            .do_nothing()
            .execute(&mut *self.conn())?
            == 1)
    }

    pub fn pending_flag_review_runs(self) -> Result<Vec<String>> {
        use schema::chat_turns;
        Ok(run_notices::table
            .filter(run_notices::kind.eq(WATCH_FLAG))
            .filter(run_notices::retired_at.is_null())
            .filter(
                run_notices::delivered_at
                    .is_null()
                    .and(diesel::dsl::not(store_sql::glob(
                        "resume:*",
                        run_notices::dedupe,
                    )))
                    .and(run_notices::client_turn_id.is_null().or(store_sql::glob(
                        "flag-wake:*",
                        run_notices::client_turn_id.assume_not_null(),
                    )))
                    .or(diesel::dsl::exists(
                        chat_turns::table
                            .filter(chat_turns::session_id.eq(run_notices::chat_session_id))
                            .filter(
                                chat_turns::client_turn_id
                                    .nullable()
                                    .eq(run_notices::client_turn_id),
                            )
                            .filter(chat_turns::state.eq_any(["preparing", "retrying", "running"])),
                    )),
            )
            .select(run_notices::run_id)
            .distinct()
            .load(&mut *self.conn())?)
    }

    pub fn append_flags<'a>(
        self,
        flags: impl IntoIterator<Item = &'a NewFlag>,
        now: i64,
    ) -> Result<Vec<Raise>> {
        let tx = self.begin_immediate()?;
        let mut raised = Vec::new();
        for flag in flags {
            let stopped = runs::table
                .find(&flag.run_id)
                .select(
                    runs::status
                        .eq("cancelled")
                        .or(runs::cancel_requested)
                        .or(runs::cancel_accepted_at.is_not_null()),
                )
                .first::<bool>(&mut *self.conn())
                .with_context(|| format!("Could not read run {} to flag it", flag.run_id))?;
            if stopped {
                raised.push(Raise::Stopped);
                continue;
            }
            let events = self.run_flag_events(&flag.run_id)?;
            let open = open_flag(&events).is_some();
            let fingerprint = flag.body["fingerprint"].as_str();
            let repeated = fingerprint.is_some_and(|fingerprint| {
                events
                    .iter()
                    .any(|event| event.kind == "flag" && event.body["fingerprint"] == fingerprint)
            });
            if repeated {
                raised.push(Raise::Repeated);
                continue;
            }
            if flag.only_if_clear && open {
                raised.push(Raise::Waits);
                continue;
            }
            self.append_monitor_event(&flag.run_id, "flag", now, &flag.body)?;
            let id = flag.body["id"].as_str().unwrap_or_default();
            for (chat, body) in &flag.wakes {
                self.insert_flag_wake(&flag.run_id, chat, id, "initial", body, now)?;
            }
            raised.push(Raise::Raised);
        }
        tx.commit()?;
        Ok(raised)
    }

    pub fn record_flag_choices(
        self,
        choices: &[FlagChoice],
        stop: Option<(&str, &StopContext)>,
        now: i64,
    ) -> Result<Chosen> {
        let tx = self.begin_immediate()?;
        for (index, choice) in choices.iter().enumerate() {
            let flag = choice.body["flagId"].as_str().unwrap_or_default();
            let events = self.run_flag_events(&choice.run_id)?;
            let mine = |event: &&FlagEvent| event.kind == "choice" && event.body["flagId"] == flag;
            let request = choice.body["requestId"].as_str();
            if index == 0
                && request.is_some()
                && events
                    .iter()
                    .filter(mine)
                    .any(|event| event.body["requestId"].as_str() == request)
            {
                return Ok(Chosen::Repeated);
            }
            let stopping = runs::table
                .find(&choice.run_id)
                .select(runs::cancel_requested.or(runs::cancel_accepted_at.is_not_null()))
                .first::<bool>(&mut *self.conn())
                .with_context(|| {
                    format!(
                        "Could not read run {} to record a flag choice",
                        choice.run_id
                    )
                })?;
            if stopping
                || events
                    .iter()
                    .filter(mine)
                    .any(|event| settles(event) || choice.body["unsettled"] == true)
            {
                if index == 0 {
                    return Ok(Chosen::Settled);
                }
                continue;
            }
            if let Some((reason, stop)) = stop.filter(|_| index == 0) {
                if self
                    .accept_run_stop(&choice.run_id, Some(reason), Some(stop))?
                    .is_none()
                {
                    return Ok(Chosen::Settled);
                }
            }
            self.append_monitor_event(&choice.run_id, "choice", now, &choice.body)?;
            if matches!(choice.body["c"].as_str(), Some("keep" | "stop")) {
                diesel::update(
                    run_notices::table
                        .filter(run_notices::kind.eq(WATCH_FLAG))
                        .filter(run_notices::run_id.eq(&choice.run_id))
                        .filter(run_notices::flag_id.eq(flag))
                        .filter(run_notices::client_turn_id.is_null())
                        .filter(run_notices::delivered_at.is_null())
                        .filter(run_notices::retired_at.is_null()),
                )
                .set(run_notices::retired_at.eq(now))
                .execute(&mut *self.conn())?;
            }
            for (chat, body) in &choice.wakes {
                let dedupe = flag_ask_dedupe(request);
                self.insert_flag_wake(&choice.run_id, chat, flag, &dedupe, body, now)?;
            }
        }
        tx.commit()?;
        Ok(Chosen::Recorded)
    }
}

pub fn reattach_flag_wakes(
    store: &store::Store,
    chat: &str,
    previous: &str,
    recovery: &str,
) -> Result<()> {
    diesel::update(
        run_notices::table
            .filter(run_notices::kind.eq(WATCH_FLAG))
            .filter(run_notices::chat_session_id.eq(chat))
            .filter(run_notices::client_turn_id.eq(previous)),
    )
    .set((
        run_notices::client_turn_id.eq(recovery),
        run_notices::delivered_at.eq(None::<i64>),
        run_notices::retired_at.eq(None::<i64>),
        run_notices::delivery_failures.eq(0),
        run_notices::first_failure_at.eq(None::<i64>),
        run_notices::next_delivery_at.eq(None::<i64>),
        run_notices::delivery_error.eq(None::<String>),
    ))
    .execute(&mut *store.conn())?;
    Ok(())
}
