use super::*;

pub const TERMINAL: &str = "terminal";

pub const ATTENTION: &str = "attention";

pub(crate) const INCOMPLETE_SIGNAL_NOTICE: &str = "signal-collection-incomplete";

pub(crate) const SIGNAL_AVAILABILITY_PREFIX: &str = "\n\nSignal availability: ";

const SIGNAL_COLLECTION_FAILED: &str = "'s signal collection could not finish: ";

const READ_SAVED_OUTPUT: &str = ". Read any saved output with `orx logs ";

pub const RECOVERED: &str = "recovered";

pub const NOTIFY: &str = "notify";

const TERMINAL_LOG_BYTES: u64 = 4 * 1024;

/// How much of a log's end is read to find its last human lines among progress records.
const TERMINAL_LOG_SCAN: u64 = 64 * 1024;

const TERMINAL_LOG_LINES: usize = 40;

pub(crate) struct TerminalEvidence {
    tail: String,
    last_error: Option<String>,
    signals: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
        matches!(
            NoticeOutbox::for_turn(&self.client_turn_id),
            NoticeOutbox::Flag
        )
    }
}

/// Flag wakes have a table of their own because older servers drain `run_notices` and would
/// deliver a wake they cannot read.
#[derive(Clone, Copy)]
enum NoticeOutbox {
    Run,
    Flag,
}

impl NoticeOutbox {
    fn table(self) -> &'static str {
        match self {
            Self::Run => "run_notices",
            Self::Flag => "flag_wakes",
        }
    }

    fn turn_prefix(self) -> &'static str {
        match self {
            Self::Run => "run-notice:",
            Self::Flag => "flag-wake:",
        }
    }

    fn for_turn(client_turn_id: &str) -> Self {
        if client_turn_id.starts_with(Self::Flag.turn_prefix()) {
            Self::Flag
        } else {
            Self::Run
        }
    }
}

const RUN_NOTICE_RETRY_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// The line that says why a run failed, as a person scanning its log's end finds it: a Python
/// traceback's exception line, else the last line that names an error.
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

impl Store {
    pub fn last_notice_at(&self, run_id: &str, kind: &str) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MAX(created_at) FROM run_notices WHERE run_id = ?1 AND kind = ?2",
            params![run_id, kind],
            |row| row.get(0),
        )?)
    }

    /// Ends an outage for a chat: withdraws its attention notice if it was never sent, and
    /// returns whether one was sent (or is in flight), so a recovery notice is owed.
    pub fn settle_outage_notice(&self, run_id: &str, chat: &str) -> Result<bool> {
        let dedupe = self.outage_dedupe(run_id, chat, ATTENTION)?;
        let withdrawn = self.conn.execute(
            "DELETE FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3
               AND client_turn_id IS NULL",
            params![run_id, chat, dedupe],
        )?;
        // Retired attention keeps its audit row without reserving the next outage's key.
        self.conn.execute(
            "UPDATE run_notices SET dedupe = 'retired:' || client_turn_id || ':' || dedupe
             WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3 AND retired_at IS NOT NULL",
            params![run_id, chat, dedupe],
        )?;
        Ok(withdrawn == 0
            && self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM run_notices
                   WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3)",
                params![run_id, chat, dedupe],
                |row| row.get(0),
            )?)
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
        Ok(self.conn.execute(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE NOT EXISTS (
                SELECT 1 FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = 'chat-done'
             ) ON CONFLICT(run_id, chat_session_id, dedupe) DO NOTHING",
            params![run_id, chat_session_id, kind, dedupe, body, created_at],
        )? == 1)
    }

    /// Dismiss run updates for the chat that asked to stop the run and go to Done.
    pub(crate) fn dismiss_run_notices(&self, run_id: &str, chat: &str, now: i64) -> Result<()> {
        let tx = self.begin_immediate()?;
        tx.execute(
            "INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at, delivered_at)
             VALUES (?1, ?2, 'chat-done', 'chat-done', '', ?3, ?3)
             ON CONFLICT(run_id, chat_session_id, dedupe) DO NOTHING",
            params![run_id, chat, now],
        )?;
        tx.execute(
            "DELETE FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2
             AND delivered_at IS NULL AND client_turn_id IS NULL",
            params![run_id, chat],
        )?;
        // An assigned batch keeps the body its retry hash was computed from, so it is retired.
        tx.execute(
            "UPDATE run_notices SET retired_at = ?3, next_delivery_at = NULL, delivery_error = NULL
             WHERE run_id = ?1 AND chat_session_id = ?2
             AND delivered_at IS NULL AND retired_at IS NULL",
            params![run_id, chat, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The chat's agent read an ended run's log itself, so the result notice still waiting for
    /// the chat would only repeat it: it counts as delivered now. One a turn already claimed stays.
    pub(crate) fn result_read_by_agent(&self, run_id: &str, chat: &str, now: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE run_notices SET delivered_at = ?3, next_delivery_at = NULL
             WHERE run_id = ?1 AND chat_session_id = ?2 AND kind = ?4 AND delivered_at IS NULL
               AND client_turn_id IS NULL AND retired_at IS NULL
               AND EXISTS (SELECT 1 FROM runs WHERE id = ?1
                           AND status IN ('done', 'failed', 'cancelled', 'lost'))",
            params![run_id, chat, now, TERMINAL],
        )? > 0)
    }

    pub(crate) fn queue_cancel_settled_notice(
        &self,
        run_id: &str,
        chat: &str,
        now: i64,
    ) -> Result<bool> {
        let notified: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2
             AND kind = ?3)",
            params![run_id, chat, TERMINAL],
            |row| row.get(0),
        )?;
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
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT chat_session_id FROM pending_chat_run_outbox
             WHERE next_delivery_at IS NULL OR next_delivery_at <= ?1 ORDER BY chat_session_id",
        )?;
        let rows = stmt.query_map([now_ms()], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn record_run_notice_failure(
        &self,
        chat: &str,
        client_turn_id: &str,
        reason: &str,
        permanent: bool,
        now: i64,
    ) -> Result<Option<i64>> {
        let tx = self.begin_immediate()?;
        let table = NoticeOutbox::for_turn(client_turn_id).table();
        let prior: Option<(i64, Option<i64>)> = tx
            .query_row(
                &format!(
                    "SELECT delivery_failures, first_failure_at FROM {table}
             WHERE chat_session_id = ?1 AND client_turn_id = ?2
             AND delivered_at IS NULL AND retired_at IS NULL LIMIT 1"
                ),
                params![chat, client_turn_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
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
        tx.execute(
            &format!("UPDATE {table} SET delivery_failures = ?3, first_failure_at = ?4,
             next_delivery_at = ?5, delivery_error = ?6, retired_at = ?7
             WHERE chat_session_id = ?1 AND client_turn_id = ?2 AND delivered_at IS NULL AND retired_at IS NULL"),
            params![chat, client_turn_id, failures + 1, first, next, reason, retired],
        )?;
        tx.commit()?;
        Ok(Some(failures + 1))
    }

    /// Why the run's latest retired notice batch never reached its chat.
    pub(crate) fn run_notice_error(&self, run_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT delivery_error FROM (
                     SELECT delivery_error, retired_at, id FROM run_notices WHERE run_id = ?1
                     UNION ALL
                     SELECT delivery_error, retired_at, id FROM flag_wakes WHERE run_id = ?1
                 ) WHERE retired_at IS NOT NULL AND delivery_error IS NOT NULL
                 ORDER BY retired_at DESC, id DESC LIMIT 1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn expire_run_notice_batches(&self, now: i64) -> Result<()> {
        for outbox in [NoticeOutbox::Run, NoticeOutbox::Flag] {
            let table = outbox.table();
            self.conn.execute(
                &format!(
                    "UPDATE {table} SET retired_at = ?1, next_delivery_at = NULL,
             delivery_error = 'Retry window expired after 24 hours: ' || delivery_error
             WHERE delivered_at IS NULL AND retired_at IS NULL
             AND first_failure_at <= ?1 - ?2"
                ),
                params![now, RUN_NOTICE_RETRY_WINDOW_MS],
            )?;
        }
        Ok(())
    }

    pub fn run_notice_batch(&self, chat_session_id: &str) -> Result<Vec<RunNotice>> {
        self.run_notice_batch_at(chat_session_id, now_ms())
    }

    pub fn run_notice_batch_at(&self, chat_session_id: &str, now: i64) -> Result<Vec<RunNotice>> {
        let tx = self.begin_immediate()?;
        self.expire_run_notice_batches(now)?;
        self.retire_unadmitted_flag_wakes(now)?;
        let next: Option<(bool, Option<String>)> = tx
            .query_row(
                "SELECT is_flag, client_turn_id FROM (
                     SELECT is_flag, client_turn_id, created_at, id,
                            ROW_NUMBER() OVER (
                                PARTITION BY is_flag ORDER BY client_turn_id IS NULL, id
                            ) AS oldest
                     FROM pending_chat_run_outbox
                     WHERE chat_session_id = ?1 AND (next_delivery_at IS NULL OR next_delivery_at <= ?2)
                 ) WHERE oldest = 1
                 ORDER BY client_turn_id IS NULL, created_at, id, is_flag LIMIT 1",
                params![chat_session_id, now],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((is_flag, assigned)) = next else {
            tx.commit()?;
            return Ok(Vec::new());
        };
        let outbox = if is_flag {
            NoticeOutbox::Flag
        } else {
            NoticeOutbox::Run
        };
        let table = outbox.table();
        let client_turn_id = match assigned {
            Some(id) => id,
            None => {
                // A released drain can resume a result batch even if it cannot see flag wakes.
                let id = format!("{}{}", outbox.turn_prefix(), uuid::Uuid::new_v4());
                tx.execute(
                    &format!(
                        "UPDATE {table} SET client_turn_id = ?2 WHERE id IN (
                         SELECT id FROM pending_chat_run_outbox WHERE chat_session_id = ?1
                           AND is_flag = ?3 AND client_turn_id IS NULL
                     )"
                    ),
                    params![chat_session_id, id, is_flag],
                )?;
                id
            }
        };
        let notices = {
            let mut stmt = tx.prepare(match outbox {
                NoticeOutbox::Run => "SELECT id, run_id, chat_session_id, kind, dedupe, body, created_at, client_turn_id
                     FROM run_notices WHERE chat_session_id = ?1 AND client_turn_id = ?2 AND delivered_at IS NULL ORDER BY id",
                NoticeOutbox::Flag => "SELECT id, run_id, chat_session_id, NULL, dedupe, body, created_at, client_turn_id
                     FROM flag_wakes WHERE chat_session_id = ?1 AND client_turn_id = ?2
                     AND delivered_at IS NULL AND retired_at IS NULL ORDER BY id",
            })?;
            let rows = stmt.query_map(params![chat_session_id, client_turn_id], |row| {
                Ok(RunNotice {
                    id: row.get(0)?,
                    run_id: row.get(1)?,
                    chat_session_id: row.get(2)?,
                    kind: if is_flag {
                        WATCH_FLAG.to_owned()
                    } else {
                        row.get(3)?
                    },
                    dedupe: row.get(4)?,
                    body: row.get(5)?,
                    created_at: row.get(6)?,
                    client_turn_id: row.get(7)?,
                })
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        let mut uncovered = Vec::with_capacity(notices.len());
        for notice in notices {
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
        let table = NoticeOutbox::for_turn(client_turn_id).table();
        self.conn.execute(
            &format!(
                "UPDATE {table} SET delivered_at = ?3, next_delivery_at = NULL
             WHERE chat_session_id = ?1 AND client_turn_id = ?2 AND delivered_at IS NULL"
            ),
            params![chat_session_id, client_turn_id, delivered_at],
        )?;
        Ok(())
    }

    /// Uses the accepted prompt because the terminal notice can predate collection settling.
    fn acknowledge_covered_signal_notice(&self, notice: &RunNotice, cause: &str) -> Result<bool> {
        let details = RunNotice::terminal_signal_details(&notice.run_id, cause);
        Ok(self.conn.execute(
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
            params![
                notice.id,
                now_ms(),
                format!("{SIGNAL_AVAILABILITY_PREFIX}{details}"),
            ],
        )? == 1)
    }

    /// Run under the engine lock after legacy delivery stops and before notice production.
    pub fn migrate_run_wakeups(&self) -> Result<()> {
        let needed: bool = self.conn.query_row(
            "SELECT user_version != 2 OR EXISTS (
                SELECT 1 FROM chat_run_wakeups WHERE engine_migrated = 0
             ) FROM pragma_user_version",
            [],
            |row| row.get(0),
        )?;
        if !needed {
            return Ok(());
        }

        let tx = self.begin_immediate()?;
        let wakeups = {
            let mut stmt = tx.prepare(
                "SELECT run_id, chat_session_id, state, requested_at, delivered_at, monitoring_alerted
                 FROM chat_run_wakeups WHERE engine_migrated = 0 ORDER BY run_id, chat_session_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, bool>(5)?,
                ))
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        for (run_id, chat, state, requested_at, delivered_at, alerted) in wakeups {
            let Some(run) = self.get_run(&run_id)? else {
                continue;
            };
            if matches!(state.as_str(), "pending" | "claimed") {
                if !is_terminal_status(&run.status) {
                    self.subscribe_run(&run_id, &chat, requested_at)?;
                } else if matches!(run.status.as_str(), "done" | "failed" | "lost") {
                    let body = self.terminal_notice_body(&run)?;
                    self.insert_run_notice(
                        &run_id,
                        &chat,
                        TERMINAL,
                        TERMINAL,
                        &body,
                        requested_at,
                    )?;
                }
            } else if state == "delivered" {
                self.insert_run_notice(&run_id, &chat, TERMINAL, TERMINAL, "", requested_at)?;
                tx.execute(
                    "UPDATE run_notices SET delivered_at = ?4 WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3",
                    params![run_id, chat, TERMINAL, delivered_at.unwrap_or(requested_at)],
                )?;
            }
            if alerted {
                let dedupe = self.outage_dedupe(&run_id, &chat, ATTENTION)?;
                self.insert_run_notice(&run_id, &chat, ATTENTION, &dedupe, "", requested_at)?;
                tx.execute(
                    "UPDATE run_notices SET delivered_at = ?4 WHERE run_id = ?1 AND chat_session_id = ?2 AND dedupe = ?3",
                    params![run_id, chat, dedupe, delivered_at.unwrap_or(requested_at)],
                )?;
            }
            tx.execute(
                "UPDATE chat_run_wakeups SET engine_migrated = 1
                 WHERE run_id = ?1 AND chat_session_id = ?2",
                params![run_id, chat],
            )?;
        }
        tx.pragma_update(None, "user_version", 2)?;
        tx.commit()?;
        Ok(())
    }

    /// Recovery notices advance the outage generation, including outages begun by 0.2.x.
    pub fn outage_dedupe(&self, run_id: &str, chat: &str, kind: &str) -> Result<String> {
        let generation: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM run_notices WHERE run_id = ?1 AND chat_session_id = ?2 AND kind = ?3",
            params![run_id, chat, RECOVERED], |row| row.get(0),
        )?;
        Ok(format!("{kind}:{generation}"))
    }

    /// The last `bytes` of a run's log as this machine keeps it: the newest kept range, else
    /// the tail collected after it ended, else the live log; empty before there is any.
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
        // Progress records are for orx; the agent reads the log a person would.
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
        let view = crate::plane::Run::with_store_state(self, run)?;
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
