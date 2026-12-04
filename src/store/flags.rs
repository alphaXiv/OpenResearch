use super::artifacts::CANCEL_LOCK;
use super::rows::Exists;
use super::schema::{run_monitor_events, run_notices, runs};
use super::{now_ms, open_lifecycle_lock_at, schema, StopContext, Store, StoredRun};
use crate::error::{anyhow, Context, Result};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Jsonb, Nullable, Text};
use serde_json::Value;
use std::collections::BTreeSet;

pub const WATCH_FLAG: &str = "watch_flag";
pub(crate) const FLAG_DELIVERY_UNCONFIRMED: &str =
    "The chat turn was accepted without confirming that the flag reached the agent";

pub(crate) fn flag_ask_dedupe(request: Option<&str>) -> String {
    format!("ask:{}", request.unwrap_or_default())
}

pub(crate) struct NewFlag {
    pub run_id: String,
    pub body: Value,
    pub wakes: Vec<(String, String)>,
    pub noted: Vec<(String, String)>,
    pub only_if_clear: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Raise {
    Raised,
    Stopped,
    Repeated,
    Waits,
}

#[derive(Debug, Clone)]
pub(crate) struct FlagEvent {
    pub seq: i64,
    pub kind: String,
    pub at: i64,
    pub body: Value,
}

#[derive(Debug, Clone, QueryableByName)]
pub(crate) struct FlagNotice {
    #[diesel(sql_type = BigInt)]
    pub id: i64,
    #[diesel(sql_type = Text)]
    pub flag_id: String,
    #[diesel(sql_type = Text)]
    pub chat_session_id: String,
    #[diesel(sql_type = Text)]
    pub dedupe: String,
    #[diesel(sql_type = Bool)]
    pub claimed: bool,
    #[diesel(sql_type = Bool)]
    pub attached: bool,
    #[diesel(sql_type = Bool)]
    pub delivered: bool,
    #[diesel(sql_type = Bool)]
    pub retired: bool,
    #[diesel(sql_type = Nullable<Text>)]
    pub turn: Option<String>,
}

#[derive(QueryableByName)]
struct RunId {
    #[diesel(sql_type = Text)]
    run_id: String,
}

#[derive(QueryableByName)]
struct Admitted {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = Text)]
    flag_id: String,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = Bool)]
    ended: bool,
}

pub(crate) struct FlagChoice {
    pub run_id: String,
    pub body: Value,
    pub wakes: Vec<(String, String)>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Chosen {
    Recorded,
    Repeated,
    Settled,
}

fn settles(event: &FlagEvent) -> bool {
    event.kind == "choice" && matches!(event.body["c"].as_str(), Some("keep" | "stop"))
}

pub(super) fn open_flag(events: &[FlagEvent]) -> Option<&str> {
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

impl Store {
    pub(crate) fn retire_unadmitted_flag_wakes(&self, now: i64) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_notices AS w SET retired_at = ?1, client_turn_id = NULL,
                    next_delivery_at = NULL, delivery_error = NULL
             WHERE w.kind = 'flag_wake' AND delivered_at IS NULL AND retired_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM chat_turns t WHERE t.session_id = w.chat_session_id
                               AND t.client_turn_id = w.client_turn_id)
               AND NOT EXISTS (
                   SELECT 1 FROM runs r JOIN chat_sessions s ON s.id = w.chat_session_id
                   WHERE r.id = w.run_id AND r.cancel_requested = 0 AND r.cancel_accepted_at IS NULL
                     AND r.status NOT IN ('cancelled', 'stopping') AND s.archived = 0
                     AND NOT EXISTS (SELECT 1 FROM run_notices n WHERE n.run_id = r.id
                                     AND n.chat_session_id = s.id AND n.dedupe = 'chat-done')
                     AND CASE WHEN w.dedupe GLOB 'ask:*' THEN (
                         SELECT json_extract(e.body_json, '$.c') = 'ask'
                             AND json_extract(e.body_json, '$.by') = 'user'
                             AND w.dedupe = 'ask:' || COALESCE(json_extract(e.body_json, '$.requestId'), '')
                         FROM run_monitor_events e WHERE e.run_id = r.id AND e.kind = 'choice'
                           AND json_extract(e.body_json, '$.flagId') = w.flag_id
                         ORDER BY e.seq DESC LIMIT 1
                     ) ELSE (r.status NOT IN ('done', 'failed', 'lost')
                              OR COALESCE(r.ended_at, r.updated_at) < w.created_at)
                         AND NOT EXISTS (SELECT 1 FROM run_monitor_events e
                             WHERE e.run_id = r.id AND e.kind = 'choice'
                               AND json_extract(e.body_json, '$.flagId') = w.flag_id)
                     END
               )",
        )
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn admit_flag_wakes(&self, chat: &str, turn: &str, now: i64) -> Result<Vec<String>> {
        self.retire_unadmitted_flag_wakes(now)?;
        diesel::sql_query(
            "UPDATE run_notices AS w SET client_turn_id = NULL
             WHERE w.kind = 'flag_wake' AND w.chat_session_id = ?1 AND w.client_turn_id = ?2
               AND w.delivered_at IS NULL AND w.retired_at IS NULL
               AND NOT (w.dedupe NOT GLOB 'resume:*' AND w.client_turn_id GLOB 'flag-wake:*'
                   AND (EXISTS (SELECT 1 FROM chat_turns t WHERE t.session_id = ?1
                                AND t.client_turn_id = ?2)
                        OR NOT EXISTS (SELECT 1 FROM run_notices n
                            WHERE n.run_id = w.run_id AND n.chat_session_id = ?1
                              AND n.kind = 'terminal' AND n.delivered_at IS NULL
                              AND n.retired_at IS NULL)))",
        )
        .bind::<Text, _>(chat)
        .bind::<Text, _>(turn)
        .execute(&mut *self.conn())?;
        let rows = diesel::sql_query(
            "SELECT w.id, w.run_id, w.flag_id, w.body,
                    w.dedupe GLOB 'ask:*' AND r.status IN ('done', 'failed', 'lost') AS ended
             FROM run_notices w JOIN runs r ON r.id = w.run_id
             WHERE w.kind = 'flag_wake' AND w.chat_session_id = ?1 AND w.client_turn_id = ?2
               AND w.delivered_at IS NULL AND w.retired_at IS NULL ORDER BY w.id",
        )
        .bind::<Text, _>(chat)
        .bind::<Text, _>(turn)
        .load::<Admitted>(&mut *self.conn())?;
        let mut bodies = Vec::with_capacity(rows.len());
        for Admitted {
            id,
            run_id: run,
            flag_id: flag,
            mut body,
            ended,
        } in rows
        {
            if ended {
                let run = self
                    .get_run(&run)?
                    .ok_or_else(|| anyhow!("Run {run} was deleted"))?;
                let event = self
                    .run_flag_events(&run.id)?
                    .into_iter()
                    .find(|event| event.kind == "flag" && event.body["id"] == flag)
                    .ok_or_else(|| anyhow!("Run {} has no flag {flag}", run.id))?;
                body = crate::engine::flags::wake(&run, &event.body, true);
                diesel::update(run_notices::table.find(id))
                    .set(run_notices::body.eq(&body))
                    .execute(&mut *self.conn())?;
            }
            bodies.push(body);
        }
        Ok(bodies)
    }

    pub(crate) fn run_flag_events(&self, run_id: &str) -> Result<Vec<FlagEvent>> {
        let rows = run_monitor_events::table
            .filter(run_monitor_events::run_id.eq(run_id))
            .filter(run_monitor_events::kind.eq_any(["flag", "choice", "noted"]))
            .order(run_monitor_events::seq)
            .select((
                run_monitor_events::seq,
                run_monitor_events::kind,
                run_monitor_events::created_at,
                run_monitor_events::body_json,
            ))
            .load::<(i64, String, i64, Value)>(&mut *self.conn())?;
        Ok(rows
            .into_iter()
            .map(|(seq, kind, at, body)| FlagEvent {
                seq,
                kind,
                at,
                body,
            })
            .collect())
    }

    pub(super) fn append_monitor_event(
        &self,
        run_id: &str,
        kind: &str,
        now: i64,
        body: &Value,
    ) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO run_monitor_events (run_id, seq, kind, created_at, body_json)
             VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM run_monitor_events WHERE run_id = ?1),
                     ?2, ?3, ?4)",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(kind)
        .bind::<BigInt, _>(now)
        .bind::<Jsonb, _>(body)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn record_revision(&self, run_id: &str, turn: &str) -> Result<()> {
        let body = serde_json::json!({"turnId": turn});
        self.append_monitor_event(run_id, "revision", now_ms(), &body)
    }

    pub(crate) fn run_revising(&self, run: &StoredRun) -> Result<bool> {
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
        Ok(diesel::sql_query(
            "SELECT EXISTS(SELECT 1 FROM chat_turns WHERE id = ?1
                             AND state IN ('preparing', 'retrying', 'running'))
                    AND NOT EXISTS(SELECT 1 FROM runs WHERE experiment_id = ?2 AND id != ?3
                                     AND created_at >= ?4) AS found",
        )
        .bind::<Text, _>(turn)
        .bind::<Text, _>(&run.experiment_id)
        .bind::<Text, _>(&run.id)
        .bind::<BigInt, _>(run.created_at)
        .get_result::<Exists>(&mut *self.conn())?
        .found)
    }

    pub(crate) fn run_flag_notices(&self, run_id: &str) -> Result<Vec<FlagNotice>> {
        Ok(diesel::sql_query(
            "SELECT n.chat_session_id, n.dedupe, n.client_turn_id IS NOT NULL AS claimed,
                    n.delivered_at IS NOT NULL AS delivered,
                    n.retired_at IS NOT NULL AS retired, t.state AS turn, n.id, n.flag_id,
                    n.dedupe GLOB 'resume:*' OR COALESCE(n.client_turn_id NOT GLOB 'flag-wake:*', 0)
                        AS attached
             FROM run_notices n
             LEFT JOIN chat_turns t ON t.session_id = n.chat_session_id AND t.client_turn_id = n.client_turn_id
             WHERE n.run_id = ?1 AND n.kind = 'flag_wake' ORDER BY n.id",
        )
        .bind::<Text, _>(run_id)
        .load(&mut *self.conn())?)
    }

    pub(crate) fn flag_notice_runs_for_turn(&self, turn_id: &str) -> Result<Vec<String>> {
        let rows = diesel::sql_query(
            "SELECT DISTINCT n.run_id FROM chat_turns t
             JOIN run_notices n ON n.chat_session_id = t.session_id AND n.client_turn_id = t.client_turn_id
             WHERE t.id = ?1 AND n.kind = 'flag_wake' AND n.retired_at IS NULL",
        )
        .bind::<Text, _>(turn_id)
        .load::<RunId>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.run_id).collect())
    }

    pub(super) fn confirm_flag_wake_delivery(&self, turn_id: &str, now: i64) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_notices SET delivered_at = ?2, next_delivery_at = NULL
             WHERE kind = 'flag_wake' AND delivered_at IS NULL AND retired_at IS NULL
               AND (chat_session_id, client_turn_id) = (
                   SELECT session_id, client_turn_id FROM chat_turns WHERE id = ?1
               )",
        )
        .bind::<Text, _>(turn_id)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn reattach_flag_wakes(
        &self,
        chat: &str,
        previous: &str,
        recovery: &str,
    ) -> Result<()> {
        diesel::update(
            run_notices::table
                .filter(run_notices::kind.eq("flag_wake"))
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
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn retire_unconfirmed_flag_attachments(
        &self,
        chat: Option<&str>,
        now: i64,
    ) -> Result<BTreeSet<String>> {
        let rows = diesel::sql_query(
            "UPDATE run_notices AS w SET retired_at = ?2, delivery_error = ?3
             WHERE w.kind = 'flag_wake'
               AND (w.dedupe GLOB 'resume:*' OR w.client_turn_id NOT GLOB 'flag-wake:*')
               AND w.delivered_at IS NULL AND w.retired_at IS NULL
               AND (?1 IS NULL OR w.chat_session_id = ?1)
               AND EXISTS (
                   SELECT 1 FROM chat_turns t
                   WHERE t.session_id = w.chat_session_id AND t.client_turn_id = w.client_turn_id
                     AND t.state = 'completed'
               )
             RETURNING run_id",
        )
        .bind::<Nullable<Text>, _>(chat)
        .bind::<BigInt, _>(now)
        .bind::<Text, _>(FLAG_DELIVERY_UNCONFIRMED)
        .load::<RunId>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.run_id).collect())
    }

    pub(crate) fn flag_follow_up_runs(&self, turn: Option<(&str, &str)>) -> Result<Vec<String>> {
        let (chat, client_turn_id) = turn.unzip();
        let rows = diesel::sql_query(
            "SELECT DISTINCT n.run_id FROM run_notices n
             JOIN runs r ON r.id = n.run_id
             LEFT JOIN chat_turns t ON t.session_id = n.chat_session_id AND t.client_turn_id = n.client_turn_id
             WHERE n.kind = 'flag_wake' AND r.cancel_requested = 0 AND r.cancel_accepted_at IS NULL
               AND ((?1 IS NULL AND ((t.state = 'completed' AND n.delivered_at IS NOT NULL)
                        OR (n.retired_at IS NOT NULL AND n.client_turn_id IS NULL
                            AND r.status IN ('done', 'failed', 'lost')
                            AND COALESCE(r.ended_at, r.updated_at) >= n.created_at)))
                    OR (n.chat_session_id = ?1 AND (n.retired_at IS NOT NULL
                        OR t.state IN ('interrupted', 'failed'))
                        AND NOT EXISTS (SELECT 1 FROM run_notices result
                            WHERE result.chat_session_id = ?1 AND result.kind <> 'flag_wake'
                              AND (result.dedupe = 'chat-done' AND result.run_id = n.run_id
                                OR result.client_turn_id = ?2
                                OR (result.run_id = n.run_id AND result.kind = 'terminal'
                                    AND result.delivered_at IS NULL AND result.retired_at IS NULL)))))
               AND NOT EXISTS (
                   SELECT 1 FROM run_monitor_events e WHERE e.run_id = n.run_id AND e.kind = 'choice'
                     AND json_extract(e.body_json, '$.flagId') = n.flag_id)",
        )
        .bind::<Nullable<Text>, _>(chat)
        .bind::<Nullable<Text>, _>(client_turn_id)
        .load::<RunId>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.run_id).collect())
    }

    pub(crate) fn queue_flag_follow_up(
        &self,
        run: &str,
        latest: &FlagNotice,
        dedupe: &str,
        body: &str,
        now: i64,
    ) -> Result<bool> {
        let tx = self.begin_immediate()?;
        let available = diesel::sql_query(
            "SELECT EXISTS(SELECT 1 FROM runs r JOIN chat_sessions s ON s.id = ?3 WHERE r.id = ?1
                AND r.cancel_requested = 0 AND r.cancel_accepted_at IS NULL
                AND s.archived = 0
                AND ?4 = (SELECT n.id FROM run_notices n WHERE n.run_id = r.id
                    AND n.kind = 'flag_wake' AND n.chat_session_id = s.id AND n.flag_id = ?2
                    AND (n.dedupe IN ('initial', 'remind', 'result') OR n.dedupe GLOB 'resume:*')
                    ORDER BY n.id DESC LIMIT 1)
                AND NOT EXISTS (SELECT 1 FROM run_notices n WHERE n.run_id = r.id
                    AND n.chat_session_id = s.id AND n.dedupe = 'chat-done')
                AND NOT EXISTS (SELECT 1 FROM run_monitor_events e
                    WHERE e.run_id = r.id AND e.kind = 'choice'
                        AND json_extract(e.body_json, '$.flagId') = ?2)) AS found",
        )
        .bind::<Text, _>(run)
        .bind::<Text, _>(&latest.flag_id)
        .bind::<Text, _>(&latest.chat_session_id)
        .bind::<BigInt, _>(latest.id)
        .get_result::<Exists>(&mut *self.conn())?
        .found;
        let inserted = available
            && self.insert_flag_wake(
                run,
                &latest.chat_session_id,
                &latest.flag_id,
                dedupe,
                body,
                now,
            )?;
        tx.commit()?;
        Ok(inserted)
    }

    pub(crate) fn insert_flag_wake(
        &self,
        run: &str,
        chat: &str,
        flag: &str,
        dedupe: &str,
        body: &str,
        now: i64,
    ) -> Result<bool> {
        Ok(diesel::sql_query(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, flag_id, dedupe, body, created_at)
             SELECT ?1, ?2, 'flag_wake', ?3, ?4, ?5, ?6
             WHERE EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(run_id, chat_session_id, flag_id, dedupe) DO NOTHING",
        )
        .bind::<Text, _>(run)
        .bind::<Text, _>(chat)
        .bind::<Text, _>(flag)
        .bind::<Text, _>(dedupe)
        .bind::<Text, _>(body)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?
            == 1)
    }

    pub(crate) fn attach_flag_notice(
        &self,
        run: &str,
        chat: &str,
        flag: &str,
        body: &str,
        client_turn_id: &str,
        now: i64,
    ) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, flag_id, dedupe, body,
                                      created_at, client_turn_id)
             SELECT ?1, ?2, 'flag_wake', ?3, ?4, ?5, ?6, ?7
             WHERE EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(run_id, chat_session_id, flag_id, dedupe) DO NOTHING",
        )
        .bind::<Text, _>(run)
        .bind::<Text, _>(chat)
        .bind::<Text, _>(flag)
        .bind::<Text, _>(format!("resume:{client_turn_id}"))
        .bind::<Text, _>(body)
        .bind::<BigInt, _>(now)
        .bind::<Text, _>(client_turn_id)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn pending_flag_review_runs(&self) -> Result<Vec<String>> {
        let rows = diesel::sql_query(
            "SELECT DISTINCT w.run_id FROM run_notices w
             WHERE w.kind = 'flag_wake' AND w.retired_at IS NULL AND (
                 (w.delivered_at IS NULL AND w.dedupe NOT GLOB 'resume:*'
                     AND (w.client_turn_id IS NULL OR w.client_turn_id GLOB 'flag-wake:*'))
                 OR EXISTS (
                     SELECT 1 FROM chat_turns t
                     WHERE t.session_id = w.chat_session_id AND t.client_turn_id = w.client_turn_id
                       AND t.state IN ('preparing', 'retrying', 'running')
                 )
             )",
        )
        .load::<RunId>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.run_id).collect())
    }

    pub(crate) fn raise_flags(&self, flags: &[NewFlag], now: i64) -> Result<Vec<Raise>> {
        let tx = self.begin_immediate()?;
        let raised = self.append_flags(flags, now)?;
        tx.commit()?;
        Ok(raised)
    }

    pub(crate) fn append_flags<'a>(
        &self,
        flags: impl IntoIterator<Item = &'a NewFlag>,
        now: i64,
    ) -> Result<Vec<Raise>> {
        let mut raised = Vec::new();
        for flag in flags {
            let stopped = runs::table
                .find(&flag.run_id)
                .select(
                    runs::status
                        .eq_any(["cancelled", "stopping"])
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
        Ok(raised)
    }

    pub(crate) fn record_flag_choices(
        &self,
        choices: &[FlagChoice],
        stop: Option<(&str, &StopContext)>,
        now: i64,
    ) -> Result<Chosen> {
        let mut lock = match (stop, choices.first()) {
            (Some(_), Some(first)) => Some(open_lifecycle_lock_at(
                &self.run_lock_path(CANCEL_LOCK, &first.run_id)?,
            )?),
            _ => None,
        };
        let _guard = lock.as_mut().map(fd_lock::RwLock::write).transpose()?;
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
                    .accept_run_stop_locked(&choice.run_id, Some(reason), Some(stop))?
                    .is_none()
                {
                    return Ok(Chosen::Settled);
                }
            }
            self.append_monitor_event(&choice.run_id, "choice", now, &choice.body)?;
            if matches!(choice.body["c"].as_str(), Some("keep" | "stop")) {
                diesel::update(
                    run_notices::table
                        .filter(run_notices::kind.eq("flag_wake"))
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
