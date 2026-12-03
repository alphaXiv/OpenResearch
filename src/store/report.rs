#![deny(
    clippy::unwrap_used,
    reason = "ORX-872: keeps the parent module's #![expect] off this clean file"
)]

use super::*;

pub(crate) const NOTES_KEPT: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChatReport {
    pub body: Option<String>,
    pub version: Option<i64>,
    pub read: bool,
    pub updated_at: Option<i64>,
    pub enabled: Option<bool>,
    pub error: Option<String>,
    pub failed_at: Option<i64>,
    pub notes: Vec<(i64, String)>,
    pub due_at: Option<i64>,
    pub turn_due_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ReportTaken {
    pub read_at: i64,
    pub last_note: Option<i64>,
    pub due_at: Option<i64>,
    pub turn_due_at: Option<i64>,
    pub unread_version: Option<i64>,
}

pub(crate) enum ReportOutcome<'a> {
    Written(&'a str),
    Unchanged,
    Failed(&'a str),
}

impl Store {
    pub(crate) fn chat_report(&self, chat: &str) -> Result<Option<ChatReport>> {
        let report = self
            .conn
            .query_row(
                "SELECT v.body, MAX(COALESCE(v.written_at, r.confirmed_at),
                                    COALESCE(r.confirmed_at, v.written_at)),
                        r.error, r.error_at, r.due_at, r.turn_due_at, r.enabled,
                        v.id, r.read_version IS NOT NULL AND r.read_version = v.id
                 FROM chat_reports r
                 LEFT JOIN chat_report_versions v ON v.id = (
                     SELECT MAX(id) FROM chat_report_versions
                     WHERE chat_session_id = r.chat_session_id)
                 WHERE r.chat_session_id = ?1",
                [chat],
                |row| {
                    Ok(ChatReport {
                        body: row.get(0)?,
                        updated_at: row.get(1)?,
                        error: row.get(2)?,
                        failed_at: row.get(3)?,
                        due_at: row.get(4)?,
                        turn_due_at: row.get(5)?,
                        enabled: row.get(6)?,
                        version: row.get(7)?,
                        read: row.get::<_, Option<bool>>(8)?.unwrap_or(false),
                        notes: Vec::new(),
                    })
                },
            )
            .optional()?;
        let Some(mut report) = report else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare(
            "SELECT id, note FROM chat_report_notes WHERE chat_session_id = ?1 ORDER BY id",
        )?;
        let notes = stmt.query_map([chat], |row| Ok((row.get(0)?, row.get(1)?)))?;
        report.notes = notes.collect::<std::result::Result<_, _>>()?;
        Ok(Some(report))
    }

    pub(crate) fn mark_chat_report_read(&self, chat: &str, version: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE chat_reports SET read_version = MAX(COALESCE(read_version, 0), ?2)
             WHERE chat_session_id = ?1 AND EXISTS (
                 SELECT 1 FROM chat_report_versions WHERE chat_session_id = ?1 AND id = ?2)",
            params![chat, version],
        )? > 0)
    }

    pub(crate) fn chat_report_due(&self, chat: &str, note: Option<&str>, now: i64) -> Result<()> {
        let tx = self.begin_immediate()?;
        self.conn.execute(
            "INSERT INTO chat_reports (chat_session_id) VALUES (?1)
             ON CONFLICT(chat_session_id) DO NOTHING",
            [chat],
        )?;
        if let Some(note) = note {
            self.conn.execute(
                "INSERT INTO chat_report_notes (chat_session_id, note)
                 SELECT ?1, ?2 FROM chat_reports WHERE chat_session_id = ?1 AND enabled IS NOT 0",
                params![chat, note],
            )?;
            self.conn.execute(
                "DELETE FROM chat_report_notes WHERE chat_session_id = ?1 AND id NOT IN (
                     SELECT id FROM chat_report_notes WHERE chat_session_id = ?1
                     ORDER BY id DESC LIMIT ?2)",
                params![chat, NOTES_KEPT as i64],
            )?;
        }
        self.conn.execute(
            "UPDATE chat_reports
             SET due_at = CASE WHEN enabled THEN MAX(COALESCE(due_at, 0), ?2) ELSE due_at END
             WHERE chat_session_id = ?1",
            params![chat, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn chat_report_due_after_turn(&self, chat: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_reports SET turn_due_at = MAX(COALESCE(turn_due_at, 0), ?2)
             WHERE chat_session_id = ?1 AND enabled",
            params![chat, now],
        )?;
        Ok(())
    }

    pub(crate) fn open_chat_report(&self, chat: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO chat_reports (chat_session_id, enabled, turn_due_at) VALUES (?1, 1, ?2)
             ON CONFLICT(chat_session_id) DO UPDATE SET enabled = 1, turn_due_at = ?2
                 WHERE enabled IS NULL",
            params![chat, now],
        )?;
        Ok(())
    }

    pub(crate) fn set_chat_report_enabled(
        &self,
        chat: &str,
        enabled: bool,
        now: i64,
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        self.conn.execute(
            "INSERT INTO chat_reports (chat_session_id, enabled, due_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(chat_session_id) DO UPDATE SET enabled = ?2, due_at = ?3,
                 turn_due_at = NULL",
            params![chat, enabled, enabled.then_some(now)],
        )?;
        if !enabled {
            self.conn.execute(
                "DELETE FROM chat_report_notes WHERE chat_session_id = ?1",
                [chat],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn chats_opening_reports(
        &self,
        now: i64,
        after: i64,
        recent: i64,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT t.session_id FROM chat_turns t JOIN runs r
                 ON r.chat_session_id = t.session_id
                 OR r.id IN (SELECT run_id FROM run_subscriptions s
                             WHERE s.chat_session_id = t.session_id)
             WHERE r.ended_at IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM chat_reports c
                               WHERE c.chat_session_id = t.session_id AND c.enabled IS NOT NULL)
               AND (t.state IN ('preparing', 'retrying', 'running') OR t.updated_at > ?1 - ?3)
               AND CASE WHEN t.state IN ('preparing', 'retrying', 'running') THEN ?1
                        ELSE t.updated_at END >= MAX(r.ended_at, t.created_at) + ?2
             UNION
             SELECT later.chat_session_id FROM runs later JOIN runs r
                 ON r.chat_session_id = later.chat_session_id
                 OR r.id IN (SELECT run_id FROM run_subscriptions s
                             WHERE s.chat_session_id = later.chat_session_id)
             WHERE later.chat_session_id IS NOT NULL AND later.created_at > ?1 - ?3
               AND r.ended_at IS NOT NULL AND later.created_at > r.ended_at
               AND later.id <> r.id
               AND NOT EXISTS (SELECT 1 FROM chat_reports c
                               WHERE c.chat_session_id = later.chat_session_id
                                 AND c.enabled IS NOT NULL)",
        )?;
        let rows = stmt.query_map(params![now, after, recent], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn due_chat_reports(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT chat_session_id FROM chat_reports
             WHERE enabled AND (due_at IS NOT NULL OR turn_due_at IS NOT NULL)",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn chat_turn_running_from(&self, chat: &str, at: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_turns WHERE session_id = ?1 AND created_at <= ?2
                              AND state IN ('preparing', 'retrying', 'running'))",
            params![chat, at],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn finish_chat_report(
        &self,
        chat: &str,
        outcome: ReportOutcome,
        taken: ReportTaken,
        now: i64,
    ) -> Result<bool> {
        let settled = "due_at = CASE WHEN due_at = ?2 THEN NULL ELSE due_at END,
                       turn_due_at = CASE WHEN turn_due_at = ?3 THEN NULL ELSE turn_due_at END";
        let tx = self.begin_immediate()?;
        match outcome {
            ReportOutcome::Written(body) => {
                if let Some(version) = taken.unread_version {
                    let read: bool = self
                        .conn
                        .query_row(
                            "SELECT read_version IS NOT NULL AND read_version >= ?2
                             FROM chat_reports WHERE chat_session_id = ?1",
                            params![chat, version],
                            |row| row.get(0),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if read {
                        return Ok(false);
                    }
                }
                let changed = self.conn.execute(
                    &format!(
                        "UPDATE chat_reports SET {settled}, error = NULL, error_at = NULL
                         WHERE chat_session_id = ?1"
                    ),
                    params![chat, taken.due_at, taken.turn_due_at],
                )?;
                if changed > 0 {
                    self.conn.execute(
                        "INSERT INTO chat_report_versions (chat_session_id, written_at, body)
                         VALUES (?1, ?2, ?3)",
                        params![chat, taken.read_at, body],
                    )?;
                }
            }
            ReportOutcome::Unchanged => {
                self.conn.execute(
                    &format!(
                        "UPDATE chat_reports SET {settled}, error = NULL, error_at = NULL,
                             confirmed_at = ?4
                         WHERE chat_session_id = ?1"
                    ),
                    params![chat, taken.due_at, taken.turn_due_at, taken.read_at],
                )?;
            }
            ReportOutcome::Failed(message) => {
                self.conn.execute(
                    &format!(
                        "UPDATE chat_reports SET {settled}, error = ?4, error_at = ?5
                         WHERE chat_session_id = ?1"
                    ),
                    params![chat, taken.due_at, taken.turn_due_at, message, now],
                )?;
            }
        }
        if !matches!(outcome, ReportOutcome::Failed(_)) {
            self.conn.execute(
                "DELETE FROM chat_report_notes WHERE chat_session_id = ?1 AND id <= ?2",
                params![chat, taken.last_note],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn chat_report_blocked(&self, chat: &str, message: &str, now: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE chat_reports SET error = ?2, error_at = ?3
             WHERE chat_session_id = ?1 AND error IS NOT ?2",
            params![chat, message, now],
        )? > 0)
    }

    pub(crate) fn clear_chat_report_error(&self, chat: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chat_reports SET error = NULL WHERE chat_session_id = ?1",
            [chat],
        )?;
        Ok(())
    }

    pub(crate) fn chat_report_runs(
        &self,
        chat: &str,
        since: i64,
        limit: usize,
    ) -> Result<Vec<StoredRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "{SELECT_RUN} WHERE (chat_session_id = ?1
                     OR id IN (SELECT run_id FROM run_subscriptions WHERE chat_session_id = ?1))
                 AND (updated_at > ?2 OR status IN ('submitting', 'starting', 'running'))
             ORDER BY created_at DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(params![chat, since, limit as i64], row_to_run)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub(crate) fn chat_report_notices(
        &self,
        chat: &str,
        since: i64,
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id, body FROM run_notices WHERE chat_session_id = ?1 AND delivered_at > ?2
             ORDER BY delivered_at DESC, id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![chat, since, limit as i64], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }
}
