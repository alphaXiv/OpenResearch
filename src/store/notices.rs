use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};

use super::artifacts::TAIL_LOG;
use super::{now_ms, schema, ChatIdRow, StopBy, Store, StoredRun, WATCH_FLAG};
use crate::error::{anyhow, Result};

pub(crate) struct TerminalEvidence {
    tail: String,
    last_error: Option<String>,
    signals: String,
}

pub const TERMINAL: &str = "terminal";

pub const ATTENTION: &str = "attention";

pub(crate) const INCOMPLETE_SIGNAL_NOTICE: &str = "signal-collection-incomplete";

pub(crate) const SIGNAL_AVAILABILITY_PREFIX: &str = "\n\nSignal availability: ";

const SIGNAL_COLLECTION_FAILED: &str = "'s signal collection could not finish: ";

const READ_SAVED_OUTPUT: &str = ". Read any saved output with `orx logs ";

pub const RECOVERED: &str = "recovered";

pub const NOTIFY: &str = "notify";

const TERMINAL_LOG_BYTES: u64 = 4 * 1024;

const TERMINAL_LOG_SCAN: u64 = 64 * 1024;

const TERMINAL_LOG_LINES: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Queryable)]
pub struct RunNotice {
    pub id: i64,
    pub run_id: String,
    pub chat_session_id: String,
    pub kind: String,
    pub dedupe: String,
    pub body: String,
    pub created_at: i64,
    pub client_turn_id: String,
}

impl RunNotice {
    pub(crate) fn terminal_signal_details(run: &str, reason: &str) -> String {
        let reason = reason.trim_end_matches(['.', ' ']);
        format!("{reason}\n\nAny signals already read are kept{READ_SAVED_OUTPUT}{run}`.")
    }

    pub(crate) fn signal_collection_failed(run: &str, cause: &str, kept: bool) -> String {
        let kept = if kept {
            "The signals read before then are kept"
        } else {
            "No signals were kept"
        };
        format!(
            "[orx] Run `{run}`{SIGNAL_COLLECTION_FAILED}{cause}. {kept}{READ_SAVED_OUTPUT}{run}`."
        )
    }

    fn incomplete_signal_cause(&self) -> Option<&str> {
        if self.kind != ATTENTION || self.dedupe != INCOMPLETE_SIGNAL_NOTICE {
            return None;
        }
        let prefix = format!("[orx] Run `{}`{SIGNAL_COLLECTION_FAILED}", self.run_id);
        let (cause_and_kept, _) = self
            .body
            .strip_prefix(&prefix)?
            .rsplit_once(READ_SAVED_OUTPUT)?;
        cause_and_kept.rsplit_once(". ").map(|(cause, _)| cause)
    }

    pub(crate) fn is_flag_wake(&self) -> bool {
        self.client_turn_id.starts_with(FLAG_WAKE_TURN)
    }
}

const RUN_NOTICE_TURN: &str = "run-notice:";

const FLAG_WAKE_TURN: &str = "flag-wake:";

const PENDING_NOTICE: &str = "n.delivered_at IS NULL AND n.retired_at IS NULL
    AND (n.kind != 'flag_wake' OR (
        n.dedupe NOT GLOB 'resume:*'
        AND (n.client_turn_id IS NULL OR n.client_turn_id GLOB 'flag-wake:*')
        AND (EXISTS (
            SELECT 1 FROM chat_turns t WHERE t.session_id = n.chat_session_id
              AND t.client_turn_id = n.client_turn_id
        ) OR NOT EXISTS (
            SELECT 1 FROM run_notices p
            WHERE p.run_id = n.run_id AND p.chat_session_id = n.chat_session_id
              AND p.kind = 'terminal' AND p.delivered_at IS NULL AND p.retired_at IS NULL
        ))
    ))";

const RUN_NOTICE_RETRY_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

impl Store {
    pub fn last_notice_at(&self, run_id: &str, kind: &str) -> Result<Option<i64>> {
        use schema::run_notices as n;
        Ok(n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::kind.eq(kind))
            .select(diesel::dsl::max(n::created_at))
            .first(&mut *self.conn())?)
    }

    pub fn settle_outage_notice(&self, run_id: &str, chat: &str) -> Result<bool> {
        use schema::run_notices as n;
        let dedupe = self.outage_dedupe(run_id, chat, ATTENTION)?;
        let notice = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::chat_session_id.eq(chat))
            .filter(n::dedupe.eq(&dedupe));
        let mut conn = self.conn();
        let withdrawn =
            diesel::delete(notice.filter(n::client_turn_id.is_null())).execute(&mut *conn)?;
        diesel::update(notice.filter(n::retired_at.is_not_null()))
            .set(n::dedupe.eq(diesel::dsl::sql::<Text>(
                "'retired:' || client_turn_id || ':' || dedupe",
            )))
            .execute(&mut *conn)?;
        Ok(withdrawn == 0
            && diesel::select(diesel::dsl::exists(notice)).get_result::<bool>(&mut *conn)?)
    }

    pub fn insert_run_notice(
        &self,
        run_id: &str,
        chat_session_id: &str,
        kind: &str,
        dedupe: &str,
        body: &str,
        created_at: i64,
    ) -> Result<bool> {
        Ok(diesel::sql_query(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE NOT EXISTS (
                SELECT 1 FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2
                  AND dedupe = 'chat-done'
             ) AND EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(run_id, chat_session_id, flag_id, dedupe) DO NOTHING",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat_session_id)
        .bind::<Text, _>(kind)
        .bind::<Text, _>(dedupe)
        .bind::<Text, _>(body)
        .bind::<BigInt, _>(created_at)
        .execute(&mut *self.conn())?
            == 1)
    }

    pub(crate) fn dismiss_run_notices(&self, run_id: &str, chat: &str, now: i64) -> Result<()> {
        use schema::run_notices as n;
        let undelivered = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::chat_session_id.eq(chat))
            .filter(n::kind.ne("flag_wake"))
            .filter(n::delivered_at.is_null());
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at, delivered_at)
             SELECT ?1, ?2, 'chat-done', 'chat-done', '', ?3, ?3
             WHERE EXISTS (SELECT 1 FROM runs WHERE id = ?1)
               AND EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?2)
             ON CONFLICT(run_id, chat_session_id, flag_id, dedupe) DO NOTHING",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        diesel::delete(undelivered.filter(n::client_turn_id.is_null()))
            .execute(&mut *self.conn())?;
        diesel::update(undelivered.filter(n::retired_at.is_null()))
            .set((
                n::retired_at.eq(now),
                n::next_delivery_at.eq(None::<i64>),
                n::delivery_error.eq(None::<String>),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()
    }

    pub(crate) fn result_read_by_agent(&self, run_id: &str, chat: &str, now: i64) -> Result<bool> {
        Ok(diesel::sql_query(
            "UPDATE run_notices SET delivered_at = ?3, next_delivery_at = NULL
             WHERE run_id = ?1 AND chat_session_id = ?2 AND kind = ?4 AND delivered_at IS NULL
               AND client_turn_id IS NULL AND retired_at IS NULL
               AND EXISTS (SELECT 1 FROM runs WHERE id = ?1
                           AND status IN ('done', 'failed', 'cancelled', 'lost'))",
        )
        .bind::<Text, _>(run_id)
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(now)
        .bind::<Text, _>(TERMINAL)
        .execute(&mut *self.conn())?
            > 0)
    }

    pub(crate) fn queue_cancel_settled_notice(
        &self,
        run_id: &str,
        chat: &str,
        now: i64,
    ) -> Result<bool> {
        use schema::run_notices as n;
        let notified: bool = diesel::select(diesel::dsl::exists(
            n::table
                .filter(n::run_id.eq(run_id))
                .filter(n::chat_session_id.eq(chat))
                .filter(n::kind.eq(TERMINAL)),
        ))
        .get_result(&mut *self.conn())?;
        if !notified {
            return Ok(false);
        }
        let run = self
            .get_run(run_id)?
            .ok_or_else(|| anyhow!("Run {run_id} not found"))?;
        let view = crate::plane::Run::from_store(self, &run)?;
        let status = view.display_status();
        let detail = if view.cancel_unconfirmed.is_some() {
            run.result_markdown.as_deref().unwrap_or_default()
        } else {
            "All remaining processes have stopped."
        };
        self.insert_run_notice(
            run_id,
            chat,
            ATTENTION,
            "cancel-stopped",
            &format!("[orx] Run `{run_id}`: {status}. {detail}"),
            now,
        )
    }

    pub fn pending_run_notice_sessions(&self) -> Result<Vec<String>> {
        let rows = diesel::sql_query(format!(
            "SELECT DISTINCT n.chat_session_id AS id FROM run_notices n
             WHERE {PENDING_NOTICE}
               AND (n.next_delivery_at IS NULL OR n.next_delivery_at <= ?1)
             ORDER BY n.chat_session_id"
        ))
        .bind::<BigInt, _>(now_ms())
        .load::<ChatIdRow>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.id).collect())
    }

    pub fn record_run_notice_failure(
        &self,
        chat: &str,
        client_turn_id: &str,
        reason: &str,
        permanent: bool,
        now: i64,
    ) -> Result<Option<i64>> {
        use schema::run_notices as n;
        let batch = n::table
            .filter(n::chat_session_id.eq(chat))
            .filter(n::client_turn_id.eq(client_turn_id))
            .filter(n::delivered_at.is_null())
            .filter(n::retired_at.is_null());
        let tx = self.begin_immediate()?;
        let prior: Option<(i64, Option<i64>)> = batch
            .select((n::delivery_failures, n::first_failure_at))
            .first(&mut *self.conn())
            .optional()?;
        let Some((failures, first)) = prior else {
            tx.commit()?;
            return Ok(None);
        };
        let first = first.unwrap_or(now);
        let deadline = first.saturating_add(RUN_NOTICE_RETRY_WINDOW_MS);
        let retired = (permanent || now >= deadline).then_some(now);
        let delay_minutes = match failures {
            0 => 1,
            1 => 5,
            2 => 15,
            _ => 60,
        };
        let next = retired
            .is_none()
            .then(|| now.saturating_add(delay_minutes * 60 * 1000).min(deadline));
        let reason = if !permanent && now >= deadline {
            format!("Retry window expired after 24 hours: {reason}")
        } else {
            reason.to_string()
        };
        diesel::update(batch)
            .set((
                n::delivery_failures.eq(failures + 1),
                n::first_failure_at.eq(first),
                n::next_delivery_at.eq(next),
                n::delivery_error.eq(&reason),
                n::retired_at.eq(retired),
            ))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(Some(failures + 1))
    }

    pub(crate) fn run_notice_error(&self, run_id: &str) -> Result<Option<String>> {
        use schema::run_notices as n;
        let error: Option<Option<String>> = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::retired_at.is_not_null())
            .filter(n::delivery_error.is_not_null())
            .order((n::retired_at.desc(), n::id.desc()))
            .select(n::delivery_error)
            .first(&mut *self.conn())
            .optional()?;
        Ok(error.flatten())
    }

    pub fn expire_run_notice_batches(&self, now: i64) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_notices SET retired_at = ?1, next_delivery_at = NULL,
             delivery_error = 'Retry window expired after 24 hours: ' || delivery_error
             WHERE delivered_at IS NULL AND retired_at IS NULL
             AND first_failure_at <= ?1 - ?2",
        )
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(RUN_NOTICE_RETRY_WINDOW_MS)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn run_notice_batch(&self, chat_session_id: &str) -> Result<Vec<RunNotice>> {
        use schema::run_notices as n;

        #[derive(QueryableByName)]
        struct Next {
            #[diesel(sql_type = Bool)]
            is_flag: bool,
            #[diesel(sql_type = Nullable<Text>)]
            client_turn_id: Option<String>,
        }

        let now = now_ms();
        let tx = self.begin_immediate()?;
        self.expire_run_notice_batches(now)?;
        self.retire_unadmitted_flag_wakes(now)?;
        let next = diesel::sql_query(format!(
            "SELECT is_flag, client_turn_id FROM (
                 SELECT n.kind = 'flag_wake' AS is_flag, n.client_turn_id, n.created_at, n.id,
                        ROW_NUMBER() OVER (
                            PARTITION BY n.kind = 'flag_wake' ORDER BY n.client_turn_id IS NULL, n.id
                        ) AS oldest
                 FROM run_notices n
                 WHERE n.chat_session_id = ?1 AND {PENDING_NOTICE}
                   AND (n.next_delivery_at IS NULL OR n.next_delivery_at <= ?2)
             ) WHERE oldest = 1
             ORDER BY client_turn_id IS NULL, created_at, id, is_flag LIMIT 1"
        ))
        .bind::<Text, _>(chat_session_id)
        .bind::<BigInt, _>(now)
        .get_result::<Next>(&mut *self.conn())
        .optional()?;
        let Some(Next {
            is_flag,
            client_turn_id: assigned,
        }) = next
        else {
            tx.commit()?;
            return Ok(Vec::new());
        };
        let client_turn_id = match assigned {
            Some(id) => id,
            None => {
                let prefix = if is_flag {
                    FLAG_WAKE_TURN
                } else {
                    RUN_NOTICE_TURN
                };
                let id = format!("{prefix}{}", uuid::Uuid::new_v4());
                diesel::sql_query(format!(
                    "UPDATE run_notices SET client_turn_id = ?2 WHERE id IN (
                         SELECT n.id FROM run_notices n WHERE n.chat_session_id = ?1
                           AND (n.kind = 'flag_wake') = ?3 AND n.client_turn_id IS NULL
                           AND {PENDING_NOTICE}
                     )"
                ))
                .bind::<Text, _>(chat_session_id)
                .bind::<Text, _>(&id)
                .bind::<Bool, _>(is_flag)
                .execute(&mut *self.conn())?;
                id
            }
        };
        let mut query = n::table
            .filter(n::chat_session_id.eq(chat_session_id))
            .filter(n::client_turn_id.eq(&client_turn_id))
            .filter(n::delivered_at.is_null())
            .into_boxed();
        if is_flag {
            query = query.filter(n::retired_at.is_null());
        }
        let notices: Vec<RunNotice> = query
            .order(n::id)
            .select((
                n::id,
                n::run_id,
                n::chat_session_id,
                n::kind,
                n::dedupe,
                n::body,
                n::created_at,
                n::client_turn_id.assume_not_null(),
            ))
            .load(&mut *self.conn())?;
        let mut uncovered = Vec::with_capacity(notices.len());
        for mut notice in notices {
            if is_flag {
                notice.kind = WATCH_FLAG.to_owned();
            }
            if let Some(cause) = notice.incomplete_signal_cause() {
                if self.acknowledge_covered_signal_notice(&notice, cause)? {
                    continue;
                }
            }
            uncovered.push(notice);
        }
        tx.commit()?;
        Ok(uncovered)
    }

    pub fn mark_run_notice_batch_delivered(
        &self,
        chat_session_id: &str,
        client_turn_id: &str,
        delivered_at: i64,
    ) -> Result<()> {
        use schema::run_notices as n;
        diesel::update(
            n::table
                .filter(n::chat_session_id.eq(chat_session_id))
                .filter(n::client_turn_id.eq(client_turn_id))
                .filter(n::delivered_at.is_null()),
        )
        .set((
            n::delivered_at.eq(delivered_at),
            n::next_delivery_at.eq(None::<i64>),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    fn acknowledge_covered_signal_notice(&self, notice: &RunNotice, cause: &str) -> Result<bool> {
        let details = RunNotice::terminal_signal_details(&notice.run_id, cause);
        Ok(diesel::sql_query(
            "UPDATE run_notices AS pending SET delivered_at = ?2, next_delivery_at = NULL
             WHERE pending.id = ?1 AND pending.delivered_at IS NULL
               AND NOT EXISTS (
                   SELECT 1 FROM chat_turns t WHERE t.session_id = pending.chat_session_id
                     AND t.client_turn_id = pending.client_turn_id
               )
               AND EXISTS (
                   SELECT 1 FROM run_notices n JOIN chat_turns t
                     ON t.session_id = n.chat_session_id AND t.client_turn_id = n.client_turn_id
                   WHERE n.run_id = pending.run_id AND n.chat_session_id = pending.chat_session_id
                     AND n.dedupe = 'terminal' AND t.delivery_state = 'accepted'
                     AND instr(t.prepared_input, ?3) > 0
               )",
        )
        .bind::<BigInt, _>(notice.id)
        .bind::<BigInt, _>(now_ms())
        .bind::<Text, _>(format!("{SIGNAL_AVAILABILITY_PREFIX}{details}"))
        .execute(&mut *self.conn())?
            == 1)
    }

    pub fn outage_dedupe(&self, run_id: &str, chat: &str, kind: &str) -> Result<String> {
        use schema::run_notices as n;
        let generation: i64 = n::table
            .filter(n::run_id.eq(run_id))
            .filter(n::chat_session_id.eq(chat))
            .filter(n::kind.eq(RECOVERED))
            .count()
            .get_result(&mut *self.conn())?;
        Ok(format!("{kind}:{generation}"))
    }

    pub fn recent_log(&self, run_id: &str, bytes: u64) -> Result<String> {
        use std::io::{Read, Seek, SeekFrom};

        let mut read = Vec::new();
        let ranges = crate::commands::up::api_v2::kept_ranges(&self.data_dir, run_id)?;
        let tail = self.run_artifact_path(TAIL_LOG, run_id);
        let current = if let Some(range) = ranges.iter().max_by_key(|range| range.offset) {
            let file = std::fs::File::open(&range.file)?;
            Ok((file, range.file.clone(), range.len))
        } else if tail.exists() {
            let file = std::fs::File::open(&tail)?;
            let size = file.metadata()?.len();
            Ok((file, tail, size))
        } else {
            crate::jobs::ssh::service::logs::open_current(
                self.run_artifact_path(("run-logs", ".log"), run_id),
            )
        };
        match current {
            Ok((mut file, _, size)) => {
                let start = size.saturating_sub(bytes);
                file.seek(SeekFrom::Start(start))?;
                read.resize(usize::try_from(size - start)?, 0);
                file.read_exact(&mut read)?;
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
            Err(error) => return Err(error),
        }
        let first_character = read
            .iter()
            .position(|byte| byte & 0xc0 != 0x80)
            .unwrap_or(read.len());
        Ok(String::from_utf8_lossy(&read[first_character..]).into_owned())
    }

    pub fn terminal_notice_body(&self, run: &StoredRun) -> Result<String> {
        self.render_terminal_notice(run, self.terminal_evidence(run)?)
    }

    pub(crate) fn terminal_evidence(&self, run: &StoredRun) -> Result<TerminalEvidence> {
        let log = self.recent_log(&run.id, TERMINAL_LOG_SCAN)?;
        let records = log
            .lines()
            .filter(|line| line.trim_start().starts_with("::orx::"))
            .count();
        let lines: Vec<&str> = log
            .lines()
            .filter(|line| !line.trim_start().starts_with("::orx::"))
            .collect();
        let lines = &lines[lines.len().saturating_sub(TERMINAL_LOG_LINES)..];
        let mut tail = lines.join("\n");
        let mut start = tail
            .len()
            .saturating_sub(usize::try_from(TERMINAL_LOG_BYTES)?);
        while !tail.is_char_boundary(start) {
            start += 1;
        }
        tail.drain(..start);
        if records > 0 {
            tail.push_str(&format!(
                "\n({records} `::orx::` records left out. `orx logs {}` shows the log path and a tail preview.)",
                run.id
            ));
        }
        let mut signals = String::new();
        match crate::engine::monitor::offline(self, run, now_ms()) {
            Ok(monitor) => {
                let view = &monitor["view"];
                let names: std::collections::BTreeSet<_> = view["headline"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(
                        view["blocks"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .flat_map(|block| {
                                block["chart"].as_array().into_iter().flatten().chain(
                                    block["series"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .filter_map(|series| series.get("y")),
                                )
                            }),
                    )
                    .filter_map(serde_json::Value::as_str)
                    .collect();
                if !names.is_empty() {
                    signals.push_str("Last headline/chart values:\n");
                }
                for name in names {
                    let latest = monitor["latest"].get(name);
                    let point = monitor["series"][name]
                        .as_array()
                        .and_then(|points| points.last())
                        .and_then(|point| {
                            let value = if point[1].is_null() {
                                latest?
                                    .as_str()
                                    .filter(|value| {
                                        matches!(*value, "NaN" | "Infinity" | "-Infinity")
                                    })?
                                    .to_owned()
                            } else {
                                point[1].to_string()
                            };
                            Some((&point[0], value))
                        });
                    if let Some((at, value)) = point {
                        let axis = monitor["x"]["name"].as_str().unwrap_or("step");
                        signals.push_str(&format!("{name} = {value} at {axis} {at}\n"));
                    } else if let Some(value) = latest {
                        signals.push_str(&format!("{name} = {value} (step unavailable)\n"));
                    } else if let Some(value) = monitor["rows"]
                        .as_object()
                        .into_iter()
                        .flat_map(|tables| tables.values())
                        .find_map(|rows| {
                            rows.as_array()?.iter().rev().find_map(|row| row.get(name))
                        })
                    {
                        signals.push_str(&format!("{name} = {value} (step unavailable)\n"));
                    } else {
                        signals.push_str(&format!("{name}: no value reported\n"));
                    }
                }
            }
            Err(error) => signals.push_str(&format!(
                "Headline/chart values could not be read: {error:#}\n"
            )),
        }
        Ok(TerminalEvidence {
            tail,
            last_error: last_error(&log).map(str::to_owned),
            signals,
        })
    }

    pub(crate) fn render_terminal_notice(
        &self,
        run: &StoredRun,
        evidence: TerminalEvidence,
    ) -> Result<String> {
        let code = run
            .exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "unavailable".into());
        let view = crate::plane::Run::new(self, run)?;
        let duration = match (view.never_started(), run.ended_at) {
            (true, _) => "none, the run never started".into(),
            (false, Some(_)) => {
                format!("{} ms", crate::local::run_duration_ms(run, view.started_at))
            }
            (false, None) => "unavailable".into(),
        };
        let cancel_reason = run
            .cancel_reason
            .as_deref()
            .filter(|text| run.status == "cancelled" && !text.trim().is_empty());
        let result = run
            .result_markdown
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(|text| {
                if run.status == "failed" {
                    crate::plane::reason_words(text)
                } else {
                    text.to_owned()
                }
            });
        let reason = match (cancel_reason, result) {
            (Some(cancel), Some(result)) => Some(format!("{cancel} {result}")),
            (None, None) if run.status == "failed" => evidence
                .last_error
                .map(|line| format!("Last error in the log: `{line}`")),
            (cancel, result) => cancel.map(str::to_owned).or(result),
        }
        .map_or_else(String::new, |reason| format!("Reason: {reason}\n"));
        let mut facts = String::new();
        if run.status == "cancelled" {
            let actor = match self.run_stop(&run.id) {
                Ok(Some(stop)) => match stop.by {
                    StopBy::User => "the user".into(),
                    StopBy::Agent => "the agent".into(),
                    StopBy::Rule => format!(
                        "rule {}",
                        stop.rule
                            .as_ref()
                            .and_then(|rule| rule["name"].as_str())
                            .unwrap_or("(unnamed)")
                    ),
                },
                Ok(None) => "unknown (no stop attribution was recorded)".into(),
                Err(error) => format!("unknown ({error:#})"),
            };
            facts.push_str(&format!("Stopped by: {actor}.\n"));
        }
        facts.push_str(&evidence.signals);
        let status = view.display_status();
        Ok(format!(
            "[orx] Run `{}` finished with status **{}**.\nExit code: {code}\nDuration: {duration}\n{reason}{facts}\nRecent log:\n{tail}",
            run.id, status,
            tail = evidence.tail,
        ))
    }
}

pub fn last_error(log: &str) -> Option<&str> {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim_start().starts_with("::orx::"))
        .collect();
    let traceback = lines
        .iter()
        .rposition(|line| line.starts_with("Traceback (most recent call last)"));
    if let Some(at) = traceback {
        let exception = lines[at + 1..]
            .iter()
            .find(|line| !line.is_empty() && !line.starts_with(char::is_whitespace));
        if exception.is_some() {
            return exception.copied();
        }
    }
    const NAMES: [&str; 6] = [
        "error",
        "exception",
        "fatal",
        "panicked",
        "killed",
        "segmentation fault",
    ];
    lines.iter().rev().copied().find(|line| {
        let lower = line.to_lowercase();
        NAMES.iter().any(|name| lower.contains(name))
    })
}
