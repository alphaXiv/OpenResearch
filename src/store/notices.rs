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

    /// A 0.2.x wake-up row, for migration fixtures.
    #[cfg(test)]
    pub fn register_run_wakeup(&self, run_id: &str, chat_session_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO chat_run_wakeups (run_id, chat_session_id, requested_at)
             VALUES (?1, ?2, ?3)",
            params![run_id, chat_session_id, now_ms()],
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub fn claim_run_wakeup(&self, run_id: &str, chat_session_id: &str) -> Result<Option<String>> {
        let token = uuid::Uuid::new_v4().to_string();
        let claimed = self.conn.execute(
            "UPDATE chat_run_wakeups
             SET state = 'claimed', claim_token = ?3, claimed_at = ?4
             WHERE run_id = ?1 AND chat_session_id = ?2 AND state = 'pending'",
            params![run_id, chat_session_id, token, now_ms()],
        )?;
        Ok((claimed == 1).then_some(token))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::*;

    #[test]
    fn engine_migration_enqueues_every_finished_pending_or_claimed_result_except_cancelled() {
        let (dir, store) = engine_fixture();
        for phase in ["done", "failed", "lost", "cancelled"] {
            for state in ["pending", "claimed"] {
                let id = format!("{phase}_{state}");
                let mut run = run_fixture(&id, phase, Some("owner"));
                run.ended_at = Some(101);
                run.exit_code = Some(7);
                run.result_markdown = Some("payload ended".into());
                store.upsert_run(&run).unwrap();
                store.register_run_wakeup(&id, "foreign").unwrap();
                if state == "claimed" {
                    store.claim_run_wakeup(&id, "foreign").unwrap().unwrap();
                }
                std::fs::write(dir.join(format!("run-logs/{id}.log")), "result line\n").unwrap();
            }
        }
        store.migrate_run_wakeups().unwrap();
        for phase in ["done", "failed", "lost", "cancelled"] {
            for state in ["pending", "claimed"] {
                let id = format!("{phase}_{state}");
                assert_eq!(
                    store
                        .conn
                        .query_row(
                            "SELECT COUNT(*) FROM run_subscriptions WHERE run_id = ?1",
                            [&id],
                            |row| row.get::<_, i64>(0)
                        )
                        .unwrap(),
                    0
                );
                let notice: Option<(String, String, Option<i64>)> = store
                    .conn
                    .query_row(
                        "SELECT body, dedupe, delivered_at FROM run_notices WHERE run_id = ?1",
                        [&id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()
                    .unwrap();
                if phase == "cancelled" {
                    assert!(notice.is_none());
                    continue;
                }
                let (body, dedupe, delivered) = notice.unwrap();
                assert_eq!(
                    body,
                    store
                        .terminal_notice_body(&store.get_run(&id).unwrap().unwrap())
                        .unwrap()
                );
                assert!(body.contains(&format!("**{phase}**")));
                assert!(body.contains("Exit code: 7\nDuration: 100 ms\nReason: payload ended"));
                assert!(body.ends_with("Recent log:\nresult line"));
                assert_eq!(dedupe, TERMINAL);
                assert!(delivered.is_none());
            }
        }
        let frozen = store.run_notice_batch("foreign").unwrap();
        assert_eq!(frozen.len(), 7);
        store.migrate_run_wakeups().unwrap();
        assert_eq!(store.run_notice_batch("foreign").unwrap(), frozen);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stopped_notice_keeps_the_actor_and_last_validation_step() {
        let (dir, store) = engine_fixture();
        let mut run = run_fixture("stopped-facts", "running", None);
        store.upsert_run(&run).unwrap();
        let mut snapshot = orx_signals::Snapshot::new(&run.id, "1-7", "facts");
        snapshot.feed(b"::orx:: {\"phase\":\"train\",\"step\":100,\"m\":{\"val_bpb\":1.940825}}\n::orx:: {\"step\":123,\"m\":{\"loss\":6.2}}\n", true, 1000, true).unwrap();
        std::fs::create_dir_all(dir.join("run-signals")).unwrap();
        std::fs::write(
            dir.join("run-signals/stopped-facts.json"),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();
        for (by, actor) in [
            (StopBy::User, "the user"),
            (StopBy::Agent, "the agent"),
            (StopBy::Rule, "rule budget"),
        ] {
            let stop = match by {
                StopBy::User => crate::commands::exp::exp_cancel_stop(None, None).unwrap().1,
                StopBy::Agent => StopContext::by(by),
                StopBy::Rule => StopContext {
                    rule: Some(serde_json::json!({"name":"budget"})),
                    ..StopContext::by(by)
                },
            };
            store.conn.execute(
                "UPDATE runs SET stop_context_json = ?1, cancel_accepted_at = 1000 WHERE id = ?2",
                params![serde_json::to_string(&stop).unwrap(), run.id],
            ).unwrap();
            run.status = "cancelled".into();
            let body = store.terminal_notice_body(&run).unwrap();
            assert_eq!(
                body.lines()
                    .find_map(|line| line.strip_prefix("Stopped by: ")),
                Some(format!("{actor}.").as_str()),
                "{body}"
            );
            assert!(body.contains("val_bpb = 1.940825 at step 100"), "{body}");
            assert!(!body.contains("val_bpb = 1.940825 at step 123"), "{body}");
        }
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_queued_terminal_body_does_not_freeze_a_pending_signal_read() {
        let (dir, store) = engine_fixture();
        let run = store.get_run("failed").unwrap().unwrap();
        store.queue_signal_collection(&run.id).unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(!body.contains("final log is still being read"), "{body}");
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn terminal_notices_leave_out_empty_facts_and_keep_a_nonfinite_value() {
        let (dir, store) = engine_fixture();
        let mut run = run_fixture("notice-facts", "done", None);
        store.upsert_run(&run).unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(!body.contains("\nReason:"), "{body}");
        assert!(!body.contains("Last headline/chart values"), "{body}");

        run.status = "cancelled".into();
        let mut snapshot = orx_signals::Snapshot::new(&run.id, "1-7", "facts");
        snapshot.feed(
            b"::orx:: {\"step\":18,\"m\":{\"loss\":1.5}}\n::orx:: {\"step\":19,\"m\":{\"loss\":NaN}}\n",
            true, 1000, true,
        ).unwrap();
        let path = dir.join("run-signals");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join("notice-facts.json"),
            serde_json::to_vec(&snapshot).unwrap(),
        )
        .unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(body.contains("loss = NaN at step 19"), "{body}");
        assert!(!body.contains("loss = null"), "{body}");
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn terminal_notice_of_a_cancelled_run_gives_the_recorded_cancel_reason() {
        let (dir, store) = engine_fixture();
        let mut run = run_fixture("cancelled", "cancelled", None);
        run.cancel_reason = Some("Cancel requested with `orx exp cancel`.".into());
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(body.contains("\nReason: Cancel requested with `orx exp cancel`.\n"));
        run.result_markdown = Some("Killed by signal 15.".into());
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(body
            .contains("\nReason: Cancel requested with `orx exp cancel`. Killed by signal 15.\n"));
        run.status = "done".into();
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(body.contains("\nReason: Killed by signal 15.\n"));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_run_that_never_started_tells_the_agent_why_in_words_and_runs_no_clock() {
        let (dir, store) = engine_fixture();
        let mut run = run_fixture("unstarted", "failed", Some("owner"));
        run.created_at = 1_000;
        run.ended_at = Some(14_000);
        run.result_markdown = Some(
            r#"Request to /sandboxes failed (400 Bad Request): {"error":{"message":"No offer available for L40S × 1 with ≥100 GB disk. Try a different configuration."}}"#.into(),
        );
        store.upsert_run(&run).unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(
            body.contains("\nDuration: none, the run never started\n"),
            "{body}"
        );
        let reason = "There was no L40S free to rent. Try another GPU, or launch again.";
        assert!(body.contains(&format!("\nReason: {reason}\n")), "{body}");
        let view = crate::plane::Run::from_store(&store, &run).unwrap();
        assert!(view.never_started());
        assert_eq!(view.failure_detail(), Some(format!("reason: {reason}")));
        store
            .insert_run_notice(&run.id, "owner", TERMINAL, TERMINAL, &body, 14_000)
            .unwrap();
        let shown = store
            .chat_shown_runs()
            .unwrap()
            .into_iter()
            .find(|shown| shown.session_id == "owner" && shown.run.id == run.id)
            .unwrap();
        assert_eq!(shown.run.result_markdown, run.result_markdown);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_run_is_timed_from_its_start_not_its_launch() {
        let (dir, store) = engine_fixture();
        let mut run = run_fixture("started", "running", None);
        run.created_at = 1_000;
        store.upsert_run(&run).unwrap();
        assert!(store
            .set_engine_phase(
                "started",
                "running",
                "failed",
                Some(64_000),
                Some(1),
                Some(4_000)
            )
            .unwrap());
        let run = store.get_run("started").unwrap().unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(body.contains("\nDuration: 60000 ms\n"), "{body}");
        let view = crate::plane::Run::from_store(&store, &run).unwrap();
        assert!(!view.never_started());
        assert_eq!(view.duration_secs, 60);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_run_without_a_message_gives_its_logs_last_error_and_the_log_a_person_reads() {
        let (dir, store) = engine_fixture();
        let mut run = store.get_run("failed").unwrap().unwrap();
        run.result_markdown = None;
        let records: String = (0..200)
            .map(|step| format!("::orx:: {{\"step\":{step}}}\n"))
            .collect();
        std::fs::write(
            dir.join("run-logs/failed.log"),
            format!(
                "step 340 | loss 1.2\n{records}Traceback (most recent call last):\n  File \"train.py\", line 212, in <module>\n    loss = model(x, y)\ntorch.OutOfMemoryError: CUDA out of memory.\n"
            ),
        )
        .unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(
            body.contains(
                "\nReason: Last error in the log: `torch.OutOfMemoryError: CUDA out of memory.`\n"
            ),
            "{body}"
        );
        let tail = body.split("Recent log:\n").nth(1).unwrap();
        assert!(!tail.contains("::orx:: {"), "{tail}");
        assert!(tail.starts_with("step 340 | loss 1.2\nTraceback"), "{tail}");
        let hint = tail.lines().last().unwrap();
        for fact in ["200", "`orx logs failed`", "path", "preview"] {
            assert!(hint.contains(fact), "{hint}");
        }
        let detail = crate::plane::Run::from_store(&store, &run)
            .unwrap()
            .failure_detail()
            .unwrap();
        for fact in [
            "torch.OutOfMemoryError",
            "`orx logs failed`",
            "path",
            "preview",
        ] {
            assert!(detail.contains(fact), "{detail}");
        }
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_last_error_is_a_tracebacks_exception_else_the_last_line_naming_one() {
        assert_eq!(
            last_error("Traceback (most recent call last):\n  File \"a.py\"\n    x()\nValueError: bad\nexiting\n"),
            Some("ValueError: bad")
        );
        assert_eq!(
            last_error("ERROR one\nworking\nthread 'main' panicked at src/main.rs:3\nbye\n"),
            Some("thread 'main' panicked at src/main.rs:3")
        );
        assert_eq!(
            last_error("::orx:: {\"m\":{\"error\":1}}\nall good\n"),
            None
        );
    }

    #[test]
    fn engine_terminal_renderer_bounds_log_bytes_and_lines_without_splitting_utf8() {
        let (dir, store) = engine_fixture();
        let run = store.get_run("failed").unwrap().unwrap();
        let path = dir.join("run-logs/failed.log");
        let lines: String = (0..100).map(|i| format!("line-{i:03}\n")).collect();
        std::fs::write(&path, &lines).unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        let tail = body.split("Recent log:\n").nth(1).unwrap();
        assert_eq!(tail.lines().count(), 40);
        assert!(tail.starts_with("line-060\n"));
        assert!(tail.ends_with("line-099"));
        std::fs::write(&path, format!("{}a", "🦀".repeat(1500))).unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        let tail = body.split("Recent log:\n").nth(1).unwrap();
        assert!(tail.len() <= 4096);
        assert!(!tail.contains('\u{fffd}'));
        assert!(tail.ends_with('a'));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_wakeup_migration_imports_new_legacy_rows_after_downgrade() {
        let (dir, store) = engine_fixture();
        store.migrate_run_wakeups().unwrap();
        let delivered = store.run_notice_batch("foreign").unwrap();
        assert_eq!(delivered.len(), 1);
        store
            .mark_run_notice_batch_delivered("foreign", &delivered[0].client_turn_id, 600)
            .unwrap();
        drop(store);

        let legacy = Connection::open(dir.join("orx.db")).unwrap();
        legacy
            .execute_batch(
                "INSERT INTO chat_run_wakeups (run_id, chat_session_id, requested_at)
                 VALUES ('slurm_job', 'foreign', 700), ('lost', 'foreign', 701);
                 INSERT INTO chat_run_wakeups
                     (run_id, chat_session_id, requested_at, state, delivered_at)
                 VALUES ('done', 'foreign', 702, 'delivered', 703);",
            )
            .unwrap();
        drop(legacy);

        let store = Store::open_at(dir.clone()).unwrap();
        store.migrate_run_wakeups().unwrap();
        assert!(store
            .run_subscribers("slurm_job")
            .unwrap()
            .iter()
            .any(|chat| chat == "foreign"));
        let notices = store.run_notice_batch("foreign").unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].run_id, "lost");
        assert_eq!(
            store
                .conn
                .query_row(
                    "SELECT delivered_at FROM run_notices
                     WHERE run_id = 'failed' AND chat_session_id = 'foreign'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            600
        );
        store.migrate_run_wakeups().unwrap();
        assert_eq!(store.run_notice_batch("foreign").unwrap(), notices);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn terminal_notice_prefers_kept_ranges_to_the_published_legacy_log_generation() {
        let (dir, store) = engine_fixture();
        let run = store.get_run("failed").unwrap().unwrap();
        let path = dir.join("run-logs/failed.log");
        std::fs::write(&path, "obsolete generation\n").unwrap();
        let generation = uuid::Uuid::new_v4();
        let published = "UPGRADE_BEGIN\nFINAL_METRIC=0.862\nUPGRADE_END\n";
        std::fs::write(
            path.with_extension(format!("{generation}.log")),
            format!("{published}unpublished bytes\n"),
        )
        .unwrap();
        std::fs::write(
            path.with_extension("cursor.json"),
            serde_json::to_vec(&serde_json::json!({
                "generation": generation.to_string(),
                "identity": "legacy-log",
                "boundary": "boundary",
                "bytes": published.len(),
            }))
            .unwrap(),
        )
        .unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert_eq!(
            body.split_once("Recent log:\n").unwrap().1,
            published.trim_end()
        );
        let collected = "collected after adoption\nUPGRADE_END\n";
        std::fs::write(&path, format!("{collected}unpublished bytes\n")).unwrap();
        let manifest = path.with_extension("ranges.json");
        std::fs::write(
            &manifest,
            serde_json::to_vec(&serde_json::json!([{
                "offset": 0,
                "len": collected.len(),
                "file": &path,
                "ident": "1-2",
                "eof": true,
            }]))
            .unwrap(),
        )
        .unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert_eq!(
            body.split_once("Recent log:\n").unwrap().1,
            collected.trim_end()
        );
        std::fs::write(&path, "truncated").unwrap();
        assert!(store.terminal_notice_body(&run).is_err());
        std::fs::write(&path, collected).unwrap();
        std::fs::remove_file(manifest).unwrap();
        let engine_cursor = path.with_extension("engine-cursor.json");
        std::fs::write(
            &engine_cursor,
            serde_json::to_vec(&serde_json::json!({"offset": collected.len()})).unwrap(),
        )
        .unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert_eq!(
            body.split_once("Recent log:\n").unwrap().1,
            collected.trim_end()
        );
        std::fs::remove_file(engine_cursor).unwrap();
        std::fs::write(dir.join("run-logs/failed.tail.log"), "retained tail\n").unwrap();
        let body = store.terminal_notice_body(&run).unwrap();
        assert!(body.ends_with("Recent log:\nretained tail"));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_wakeup_migration_rolls_back_on_an_unreadable_completion_log() {
        let (dir, store) = engine_fixture();
        let path = dir.join("run-logs/failed.log");
        std::fs::create_dir(&path).unwrap();
        assert!(store.migrate_run_wakeups().is_err());
        for table in ["run_notices", "run_subscriptions"] {
            assert_eq!(
                store
                    .conn
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
        assert_eq!(
            store
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM chat_run_wakeups WHERE engine_migrated != 0",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .conn
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
        std::fs::remove_dir(&path).unwrap();
        store.migrate_run_wakeups().unwrap();
        assert_eq!(store.run_notice_batch("foreign").unwrap().len(), 1);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_run_and_chat_deletion_remove_only_their_outbox_rows_transactionally() {
        let (dir, store) = engine_fixture();
        for (run, chat) in [("done", "owner"), ("done", "foreign"), ("failed", "owner")] {
            store.subscribe_run(run, chat, 1).unwrap();
            store
                .insert_run_notice(run, chat, TERMINAL, TERMINAL, "result", 1)
                .unwrap();
        }
        let tx = store.begin().unwrap();
        tx.execute("DELETE FROM runs WHERE id = 'done'", [])
            .unwrap();
        assert_eq!(
            store
                .conn
                .query_row("SELECT COUNT(*) FROM run_notices", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        tx.rollback().unwrap();
        assert_eq!(
            store
                .conn
                .query_row("SELECT COUNT(*) FROM run_notices", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            3
        );
        store.delete_chat_session("foreign").unwrap();
        for table in ["run_notices", "run_subscriptions"] {
            assert_eq!(
                store
                    .conn
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                        .get::<_, i64>(0))
                    .unwrap(),
                2
            );
        }
        store
            .conn
            .execute("DELETE FROM runs WHERE id = 'done'", [])
            .unwrap();
        for table in ["run_notices", "run_subscriptions"] {
            let rows: Vec<(String, String)> = store
                .conn
                .prepare(&format!("SELECT run_id, chat_session_id FROM {table}"))
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap();
            assert_eq!(rows, [("failed".into(), "owner".into())]);
        }
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_notice_backoff_survives_restart_and_expires_after_one_day() {
        let (dir, store) = engine_fixture();
        for run in ["ssh_job", "slurm_job"] {
            store
                .insert_run_notice(run, "owner", TERMINAL, TERMINAL, "result", 1)
                .unwrap();
        }
        let start = 1_000_000;
        let frozen = store.run_notice_batch_at("owner", start).unwrap();
        assert_eq!(frozen.len(), 2);
        drop(store);

        let deadline = start + RUN_NOTICE_RETRY_WINDOW_MS;
        let mut now = start;
        let mut failures = 0;
        while now < deadline {
            let store = Store::open_at(dir.clone()).unwrap();
            assert_eq!(store.run_notice_batch_at("owner", now).unwrap(), frozen);
            failures += 1;
            assert_eq!(
                store
                    .record_run_notice_failure(
                        "owner",
                        &frozen[0].client_turn_id,
                        "rate limited",
                        false,
                        now
                    )
                    .unwrap(),
                Some(failures)
            );
            let expected_minutes = match failures {
                1 => 1,
                2 => 5,
                3 => 15,
                _ => 60,
            };
            let due = (now + expected_minutes * 60_000).min(deadline);
            let recorded: (i64, i64, Option<i64>) = store.conn.query_row(
                "SELECT first_failure_at, next_delivery_at, retired_at FROM run_notices WHERE id = ?1",
                [frozen[0].id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).unwrap();
            assert_eq!(recorded, (start, due, None));
            assert!(store
                .run_notice_batch_at("owner", due - 1)
                .unwrap()
                .is_empty());
            drop(store);
            now = due;
        }
        let store = Store::open_at(dir.clone()).unwrap();
        assert!(store
            .run_notice_batch_at("owner", deadline)
            .unwrap()
            .is_empty());
        let retired: (i64, String) = store
            .conn
            .query_row(
                "SELECT retired_at, delivery_error FROM run_notices WHERE id = ?1",
                [frozen[0].id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            retired,
            (
                deadline,
                "Retry window expired after 24 hours: rate limited".into()
            )
        );
        assert_eq!(
            store
                .record_run_notice_failure(
                    "owner",
                    &frozen[0].client_turn_id,
                    "again",
                    false,
                    deadline
                )
                .unwrap(),
            None
        );
        assert!(store.pending_run_notice_sessions().unwrap().is_empty());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dismissed_run_notices_do_not_wake_the_chat() {
        let dir = std::env::temp_dir().join(format!("orx-told-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();

        store.dismiss_run_notices("cancelled", "owner", 1).unwrap();
        assert!(!store
            .insert_run_notice("cancelled", "owner", TERMINAL, TERMINAL, "cancelled", 2)
            .unwrap());
        assert!(!store
            .insert_run_notice(
                "cancelled",
                "owner",
                ATTENTION,
                "cancel-stopped",
                "stopped",
                3
            )
            .unwrap());
        store
            .insert_run_notice("ended", "owner", TERMINAL, TERMINAL, "done", 1)
            .unwrap();
        store.dismiss_run_notices("ended", "owner", 2).unwrap();
        assert!(store.pending_run_notice_sessions().unwrap().is_empty());

        store
            .insert_run_notice("cancelled", "subscriber", TERMINAL, TERMINAL, "done", 1)
            .unwrap();
        assert_eq!(store.pending_run_notice_sessions().unwrap(), ["subscriber"]);

        store
            .insert_run_notice("retrying", "owner", ATTENTION, "attention:0", "outage", 1)
            .unwrap();
        let batch = store.run_notice_batch_at("owner", 10).unwrap();
        store
            .record_run_notice_failure("owner", &batch[0].client_turn_id, "busy", false, 11)
            .unwrap();
        store.dismiss_run_notices("retrying", "owner", 12).unwrap();
        assert!(store
            .run_notice_batch_at("owner", i64::MAX / 2)
            .unwrap()
            .is_empty());
        assert_eq!(store.run_notice_error("retrying").unwrap(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_retired_notice_batch_does_not_block_idle_and_is_reported_on_its_run() {
        let dir = std::env::temp_dir().join(format!("orx-retired-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO runs (id, experiment_id, project_id, status, backend_json, created_at, updated_at)
                 VALUES ('run', 'experiment', 'project', 'done', '{\"kind\":\"engine\"}', 1, 1)",
                [],
            )
            .unwrap();
        store
            .insert_run_notice("run", "owner", TERMINAL, TERMINAL, "done", 1)
            .unwrap();
        let pending = store.pending_work(&[]).unwrap();
        assert_eq!(pending.runs[0].after_quit, AfterQuit::Reports);
        assert!(!pending.blocks_quit());
        assert_eq!(store.run_notice_error("run").unwrap(), None);
        let batch = store.run_notice_batch_at("owner", 10).unwrap();
        store
            .record_run_notice_failure(
                "owner",
                &batch[0].client_turn_id,
                "harness removed",
                true,
                20,
            )
            .unwrap();
        assert!(store.pending_work(&[]).unwrap().is_empty());
        assert_eq!(
            store.run_notice_error("run").unwrap().as_deref(),
            Some("harness removed")
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_permanent_notice_failure_keeps_reason_and_unblocks_later_batches() {
        let (dir, store) = engine_fixture();
        store
            .insert_run_notice("ssh_job", "owner", ATTENTION, "attention:0", "outage", 1)
            .unwrap();
        let first = store.run_notice_batch_at("owner", 10).unwrap();
        assert_eq!(
            store
                .record_run_notice_failure(
                    "owner",
                    &first[0].client_turn_id,
                    "harness removed",
                    true,
                    20
                )
                .unwrap(),
            Some(1)
        );
        store
            .insert_run_notice("ssh_job", "owner", NOTIFY, "later", "later", 21)
            .unwrap();
        let later = store.run_notice_batch_at("owner", 21).unwrap();
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].body, "later");
        store
            .mark_run_notice_batch_delivered("owner", &later[0].client_turn_id, 22)
            .unwrap();
        assert!(!store.settle_outage_notice("ssh_job", "owner").unwrap());
        let retired: (i64, String) = store
            .conn
            .query_row(
                "SELECT retired_at, delivery_error FROM run_notices WHERE id = ?1",
                [first[0].id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(retired, (20, "harness removed".into()));
        assert!(store
            .insert_run_notice(
                "ssh_job",
                "owner",
                ATTENTION,
                "attention:0",
                "new outage",
                23
            )
            .unwrap());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_notices_dedupe_freeze_and_retry_across_connections() {
        let (dir, store) = engine_fixture();
        let second = Store::open_at(dir.clone()).unwrap();
        assert!(store.run_notice_batch("owner").unwrap().is_empty());
        assert_eq!(store.run_subscribers("ssh_job").unwrap(), ["owner"]);
        store.subscribe_run("ssh_job", "foreign", 1).unwrap();
        store.subscribe_run("ssh_job", "foreign", 2).unwrap();
        assert_eq!(
            store.run_subscribers("ssh_job").unwrap(),
            ["foreign", "owner"]
        );
        store.subscribe_run("ssh_job", "owner", 3).unwrap();
        assert_eq!(
            store.run_subscribers("ssh_job").unwrap(),
            ["foreign", "owner"]
        );
        assert_eq!(
            store
                .conn
                .query_row(
                    "SELECT created_at FROM run_subscriptions WHERE chat_session_id = 'foreign'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        {
            let tx = store.begin().unwrap();
            store
                .insert_run_notice("ssh_job", "owner", "terminal", "terminal", "rolled back", 1)
                .unwrap();
            tx.rollback().unwrap();
        }
        assert!(store.run_notice_batch("owner").unwrap().is_empty());
        assert!(store
            .insert_run_notice("ssh_job", "owner", "terminal", "terminal", "finished", 10)
            .unwrap());
        assert!(store
            .insert_run_notice(
                "slurm_job",
                "owner",
                "terminal",
                "terminal",
                "also finished",
                11
            )
            .unwrap());
        let frozen = store.run_notice_batch("owner").unwrap();
        assert_eq!(frozen.len(), 2);
        uuid::Uuid::parse_str(
            frozen[0]
                .client_turn_id
                .strip_prefix("run-notice:")
                .unwrap(),
        )
        .unwrap();
        assert!(frozen
            .iter()
            .all(|row| row.client_turn_id == frozen[0].client_turn_id));
        assert!(!second
            .insert_run_notice("ssh_job", "owner", "terminal", "terminal", "changed", 12)
            .unwrap());
        assert!(second
            .insert_run_notice("ssh_job", "owner", "notify", "notify:1", "new bytes", 13)
            .unwrap());
        assert!(second
            .insert_run_notice(
                "ssh_job",
                "foreign",
                "terminal",
                "terminal",
                "foreign result",
                14
            )
            .unwrap());
        assert_eq!(second.run_notice_batch("owner").unwrap(), frozen);
        assert_eq!(store.run_notice_batch("owner").unwrap(), frozen);
        let foreign = second.run_notice_batch("foreign").unwrap();
        assert_eq!(foreign.len(), 1);
        assert_ne!(foreign[0].client_turn_id, frozen[0].client_turn_id);
        let turn = frozen[0].client_turn_id.as_str();
        second
            .mark_run_notice_batch_delivered("foreign", turn, 15)
            .unwrap();
        assert_eq!(store.run_notice_batch("owner").unwrap(), frozen);
        second
            .mark_run_notice_batch_delivered("owner", turn, 16)
            .unwrap();
        store
            .mark_run_notice_batch_delivered("owner", turn, 17)
            .unwrap();
        assert_eq!(
            store
                .conn
                .query_row(
                    "SELECT MIN(delivered_at) FROM run_notices WHERE client_turn_id = ?1",
                    [turn],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            16
        );
        let next = store.run_notice_batch("owner").unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].body, "new bytes");
        assert_ne!(next[0].client_turn_id, frozen[0].client_turn_id);
        drop(second);
        drop(store);
        let reopened = Store::open_at(dir.clone()).unwrap();
        assert_eq!(reopened.run_notice_batch("owner").unwrap(), next);
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn engine_wakeup_migration_never_refires_and_preserves_foreign_chats() {
        let (dir, store) = engine_fixture();
        let claimed = store
            .claim_run_wakeup("failed", "foreign")
            .unwrap()
            .unwrap();
        assert!(!claimed.is_empty());
        store.subscribe_run("ssh_job", "foreign", 1).unwrap();
        assert_eq!(
            store
                .conn
                .query_row("SELECT COUNT(*) FROM run_notices", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        store.migrate_run_wakeups().unwrap();
        let subscriptions: Vec<(String, String)> = store
            .conn
            .prepare("SELECT run_id, chat_session_id FROM run_subscriptions ORDER BY 1,2")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert_eq!(
            subscriptions,
            [
                ("ssh_job".into(), "foreign".into()),
                ("ssh_job".into(), "owner".into())
            ]
        );
        let delivered: (String, String, i64) = store
            .conn
            .query_row(
                "SELECT kind, dedupe, delivered_at FROM run_notices WHERE run_id = 'done'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(delivered, ("terminal".into(), "terminal".into(), 500));
        let alert: (String, String, i64) = store.conn.query_row(
            "SELECT kind, chat_session_id, delivered_at FROM run_notices WHERE run_id = 'ssh_job'", [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(alert, ("attention".into(), "foreign".into(), 400));
        assert!(store.run_notice_batch("owner").unwrap().is_empty());
        let completion = store.run_notice_batch("foreign").unwrap();
        assert_eq!(completion.len(), 1);
        assert_eq!(completion[0].run_id, "failed");
        assert_eq!(
            completion[0].body,
            store
                .terminal_notice_body(&store.get_run("failed").unwrap().unwrap())
                .unwrap()
        );
        assert_eq!(completion[0].dedupe, TERMINAL);
        let key = store
            .outage_dedupe("ssh_job", "foreign", ATTENTION)
            .unwrap();
        assert_eq!(key, "attention:0");
        assert!(!store
            .insert_run_notice(
                "ssh_job",
                "foreign",
                ATTENTION,
                &key,
                "duplicate outage",
                500
            )
            .unwrap());
        let recovered_key = store
            .outage_dedupe("ssh_job", "foreign", RECOVERED)
            .unwrap();
        store
            .insert_run_notice(
                "ssh_job",
                "foreign",
                RECOVERED,
                &recovered_key,
                "recovered",
                501,
            )
            .unwrap();
        let next_key = store
            .outage_dedupe("ssh_job", "foreign", ATTENTION)
            .unwrap();
        assert_eq!(next_key, "attention:1");
        assert!(store
            .insert_run_notice(
                "ssh_job",
                "foreign",
                ATTENTION,
                &next_key,
                "next outage",
                502
            )
            .unwrap());
        assert!(!store
            .insert_run_notice(
                "done",
                "owner",
                "terminal",
                "terminal",
                "must not re-fire",
                600
            )
            .unwrap());
        let legacy_rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM chat_run_wakeups", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(legacy_rows, 4);
        store
            .conn
            .execute(
                "DELETE FROM run_subscriptions WHERE chat_session_id = 'foreign'",
                [],
            )
            .unwrap();
        drop(store);
        let reopened = Store::open_at(dir.clone()).unwrap();
        reopened.migrate_run_wakeups().unwrap();
        assert_eq!(
            reopened
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM run_subscriptions WHERE chat_session_id = 'foreign'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            reopened
                .conn
                .query_row("SELECT COUNT(*) FROM run_notices", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            5
        );
        assert_eq!(
            reopened
                .conn
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            2
        );
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_agent_that_read_an_ended_runs_log_is_not_woken_to_hear_it_again() {
        let dir = std::env::temp_dir().join(format!("orx-store-read-{}", uuid::Uuid::new_v4()));
        let store = Store::open_at(dir.clone()).unwrap();
        for chat in ["chat", "other"] {
            store
                .create_chat_session(&chat_session_fixture(chat))
                .unwrap();
        }
        store
            .upsert_run(&run_fixture("live", "running", Some("chat")))
            .unwrap();
        assert!(!store.result_read_by_agent("live", "chat", 5).unwrap());
        for (id, chat) in [("read", "chat"), ("claimed", "chat"), ("theirs", "other")] {
            store
                .upsert_run(&run_fixture(id, "done", Some(chat)))
                .unwrap();
            store
                .insert_run_notice(id, chat, TERMINAL, TERMINAL, "finished", 1)
                .unwrap();
        }
        store
            .conn
            .execute(
                "UPDATE run_notices SET client_turn_id = 'chat:turn' WHERE run_id = 'claimed'",
                [],
            )
            .unwrap();
        assert!(store.result_read_by_agent("read", "chat", 10).unwrap());
        assert!(
            !store.result_read_by_agent("claimed", "chat", 10).unwrap(),
            "already on its way"
        );
        assert!(
            !store.result_read_by_agent("theirs", "chat", 10).unwrap(),
            "another chat's"
        );
        let pending: Vec<String> = store
            .run_notice_batch_at("chat", 20)
            .unwrap()
            .into_iter()
            .map(|notice| notice.run_id)
            .collect();
        assert!(!pending.contains(&"read".to_owned()), "{pending:?}");
        assert_eq!(store.run_notice_batch_at("other", 20).unwrap().len(), 1);
        assert!(
            shown_ids(&store, "chat").contains(&"read".to_owned()),
            "shown until a reply completes"
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
