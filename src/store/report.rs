use super::rows::RunRow;
use super::schema::{
    chat_report_notes, chat_report_versions, chat_reports, chat_turns, run_notices,
};
use super::*;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use diesel::OptionalExtension;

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

#[derive(QueryableByName)]
struct ReportRow {
    #[diesel(sql_type = Nullable<Text>)]
    body: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    updated_at: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    error: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    failed_at: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    due_at: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    turn_due_at: Option<i64>,
    #[diesel(sql_type = Nullable<Bool>)]
    enabled: Option<bool>,
    #[diesel(sql_type = Nullable<BigInt>)]
    version: Option<i64>,
    #[diesel(sql_type = Nullable<Bool>)]
    read: Option<bool>,
}

#[derive(QueryableByName)]
struct ChatId {
    #[diesel(sql_type = Text)]
    chat_session_id: String,
}

impl Store {
    pub(crate) fn chat_report(&self, chat: &str) -> Result<Option<ChatReport>> {
        let report = diesel::sql_query(
            "SELECT v.body, MAX(COALESCE(v.written_at, r.confirmed_at),
                                COALESCE(r.confirmed_at, v.written_at)) AS updated_at,
                    r.error, r.error_at AS failed_at, r.due_at, r.turn_due_at, r.enabled,
                    v.id AS version, r.read_version IS NOT NULL AND r.read_version = v.id AS read
             FROM chat_reports r
             LEFT JOIN chat_report_versions v ON v.id = (
                 SELECT MAX(id) FROM chat_report_versions
                 WHERE chat_session_id = r.chat_session_id)
             WHERE r.chat_session_id = ?1",
        )
        .bind::<Text, _>(chat)
        .get_result::<ReportRow>(&mut *self.conn())
        .optional()?;
        let Some(report) = report else {
            return Ok(None);
        };
        let notes = chat_report_notes::table
            .filter(chat_report_notes::chat_session_id.eq(chat))
            .order(chat_report_notes::id)
            .select((chat_report_notes::id, chat_report_notes::note))
            .load(&mut *self.conn())?;
        Ok(Some(ChatReport {
            body: report.body,
            updated_at: report.updated_at,
            error: report.error,
            failed_at: report.failed_at,
            due_at: report.due_at,
            turn_due_at: report.turn_due_at,
            enabled: report.enabled,
            version: report.version,
            read: report.read.unwrap_or(false),
            notes,
        }))
    }

    pub(crate) fn mark_chat_report_read(&self, chat: &str, version: i64) -> Result<bool> {
        Ok(diesel::sql_query(
            "UPDATE chat_reports SET read_version = MAX(COALESCE(read_version, 0), ?2)
             WHERE chat_session_id = ?1 AND EXISTS (
                 SELECT 1 FROM chat_report_versions WHERE chat_session_id = ?1 AND id = ?2)",
        )
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(version)
        .execute(&mut *self.conn())?
            > 0)
    }

    pub(crate) fn chat_report_due(&self, chat: &str, note: Option<&str>, now: i64) -> Result<()> {
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "INSERT INTO chat_reports (chat_session_id)
             SELECT ?1 WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             ON CONFLICT(chat_session_id) DO NOTHING",
        )
        .bind::<Text, _>(chat)
        .execute(&mut *self.conn())?;
        if let Some(note) = note {
            diesel::sql_query(
                "INSERT INTO chat_report_notes (chat_session_id, note)
                 SELECT ?1, ?2 FROM chat_reports WHERE chat_session_id = ?1 AND enabled IS NOT 0",
            )
            .bind::<Text, _>(chat)
            .bind::<Text, _>(note)
            .execute(&mut *self.conn())?;
            diesel::sql_query(
                "DELETE FROM chat_report_notes WHERE chat_session_id = ?1 AND id NOT IN (
                     SELECT id FROM chat_report_notes WHERE chat_session_id = ?1
                     ORDER BY id DESC LIMIT ?2)",
            )
            .bind::<Text, _>(chat)
            .bind::<BigInt, _>(NOTES_KEPT as i64)
            .execute(&mut *self.conn())?;
        }
        diesel::sql_query(
            "UPDATE chat_reports
             SET due_at = CASE WHEN enabled THEN MAX(COALESCE(due_at, 0), ?2) ELSE due_at END
             WHERE chat_session_id = ?1",
        )
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn chat_report_due_after_turn(&self, chat: &str, now: i64) -> Result<()> {
        diesel::sql_query(
            "UPDATE chat_reports SET turn_due_at = MAX(COALESCE(turn_due_at, 0), ?2)
             WHERE chat_session_id = ?1 AND enabled",
        )
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn open_chat_report(&self, chat: &str, now: i64) -> Result<()> {
        diesel::sql_query(
            "INSERT INTO chat_reports (chat_session_id, enabled, turn_due_at)
             SELECT ?1, 1, ?2 WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             ON CONFLICT(chat_session_id) DO UPDATE SET enabled = 1, turn_due_at = ?2
                 WHERE enabled IS NULL",
        )
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn set_chat_report_enabled(
        &self,
        chat: &str,
        enabled: bool,
        now: i64,
    ) -> Result<()> {
        let tx = self.begin_immediate()?;
        diesel::sql_query(
            "INSERT INTO chat_reports (chat_session_id, enabled, due_at)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM chat_sessions WHERE id = ?1)
             ON CONFLICT(chat_session_id) DO UPDATE SET enabled = ?2, due_at = ?3,
                 turn_due_at = NULL",
        )
        .bind::<Text, _>(chat)
        .bind::<Bool, _>(enabled)
        .bind::<Nullable<BigInt>, _>(enabled.then_some(now))
        .execute(&mut *self.conn())?;
        if !enabled {
            diesel::delete(
                chat_report_notes::table.filter(chat_report_notes::chat_session_id.eq(chat)),
            )
            .execute(&mut *self.conn())?;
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
        let rows = diesel::sql_query(
            "SELECT DISTINCT t.session_id AS chat_session_id FROM chat_turns t JOIN runs r
                 ON r.chat_session_id = t.session_id
                 OR r.id IN (SELECT run_id FROM chat_runs s
                             WHERE s.chat_session_id = t.session_id AND s.subscribed_at IS NOT NULL)
             WHERE r.ended_at IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM chat_reports c
                               WHERE c.chat_session_id = t.session_id AND c.enabled IS NOT NULL)
               AND (t.state IN ('preparing', 'retrying', 'running') OR t.updated_at > ?1 - ?3)
               AND CASE WHEN t.state IN ('preparing', 'retrying', 'running') THEN ?1
                        ELSE t.updated_at END >= MAX(r.ended_at, t.created_at) + ?2
             UNION
             SELECT later.chat_session_id FROM runs later JOIN runs r
                 ON r.chat_session_id = later.chat_session_id
                 OR r.id IN (SELECT run_id FROM chat_runs s
                             WHERE s.chat_session_id = later.chat_session_id
                               AND s.subscribed_at IS NOT NULL)
             WHERE later.chat_session_id IS NOT NULL AND later.created_at > ?1 - ?3
               AND r.ended_at IS NOT NULL AND later.created_at > r.ended_at
               AND later.id <> r.id
               AND NOT EXISTS (SELECT 1 FROM chat_reports c
                               WHERE c.chat_session_id = later.chat_session_id
                                 AND c.enabled IS NOT NULL)",
        )
        .bind::<BigInt, _>(now)
        .bind::<BigInt, _>(after)
        .bind::<BigInt, _>(recent)
        .load::<ChatId>(&mut *self.conn())?;
        Ok(rows.into_iter().map(|row| row.chat_session_id).collect())
    }

    pub(crate) fn due_chat_reports(&self) -> Result<Vec<String>> {
        Ok(chat_reports::table
            .filter(chat_reports::enabled.eq(true))
            .filter(
                chat_reports::due_at
                    .is_not_null()
                    .or(chat_reports::turn_due_at.is_not_null()),
            )
            .select(chat_reports::chat_session_id)
            .load(&mut *self.conn())?)
    }

    pub(crate) fn chat_turn_running_from(&self, chat: &str, at: i64) -> Result<bool> {
        Ok(diesel::select(diesel::dsl::exists(
            chat_turns::table
                .filter(chat_turns::session_id.eq(chat))
                .filter(chat_turns::created_at.le(at))
                .filter(chat_turns::state.eq_any(["preparing", "retrying", "running"])),
        ))
        .get_result(&mut *self.conn())?)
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
                    let read = chat_reports::table
                        .find(chat)
                        .select(chat_reports::read_version.ge(version))
                        .first::<Option<bool>>(&mut *self.conn())
                        .optional()?
                        .flatten()
                        .unwrap_or(false);
                    if read {
                        return Ok(false);
                    }
                }
                let changed = diesel::sql_query(format!(
                    "UPDATE chat_reports SET {settled}, error = NULL, error_at = NULL
                     WHERE chat_session_id = ?1"
                ))
                .bind::<Text, _>(chat)
                .bind::<Nullable<BigInt>, _>(taken.due_at)
                .bind::<Nullable<BigInt>, _>(taken.turn_due_at)
                .execute(&mut *self.conn())?;
                if changed > 0 {
                    diesel::insert_into(chat_report_versions::table)
                        .values((
                            chat_report_versions::chat_session_id.eq(chat),
                            chat_report_versions::written_at.eq(taken.read_at),
                            chat_report_versions::body.eq(body),
                        ))
                        .execute(&mut *self.conn())?;
                }
            }
            ReportOutcome::Unchanged => {
                diesel::sql_query(format!(
                    "UPDATE chat_reports SET {settled}, error = NULL, error_at = NULL,
                         confirmed_at = ?4
                     WHERE chat_session_id = ?1"
                ))
                .bind::<Text, _>(chat)
                .bind::<Nullable<BigInt>, _>(taken.due_at)
                .bind::<Nullable<BigInt>, _>(taken.turn_due_at)
                .bind::<BigInt, _>(taken.read_at)
                .execute(&mut *self.conn())?;
            }
            ReportOutcome::Failed(message) => {
                diesel::sql_query(format!(
                    "UPDATE chat_reports SET {settled}, error = ?4, error_at = ?5
                     WHERE chat_session_id = ?1"
                ))
                .bind::<Text, _>(chat)
                .bind::<Nullable<BigInt>, _>(taken.due_at)
                .bind::<Nullable<BigInt>, _>(taken.turn_due_at)
                .bind::<Text, _>(message)
                .bind::<BigInt, _>(now)
                .execute(&mut *self.conn())?;
            }
        }
        if !matches!(outcome, ReportOutcome::Failed(_)) {
            diesel::sql_query(
                "DELETE FROM chat_report_notes WHERE chat_session_id = ?1 AND id <= ?2",
            )
            .bind::<Text, _>(chat)
            .bind::<Nullable<BigInt>, _>(taken.last_note)
            .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn chat_report_blocked(&self, chat: &str, message: &str, now: i64) -> Result<bool> {
        Ok(diesel::sql_query(
            "UPDATE chat_reports SET error = ?2, error_at = ?3
             WHERE chat_session_id = ?1 AND error IS NOT ?2",
        )
        .bind::<Text, _>(chat)
        .bind::<Text, _>(message)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?
            > 0)
    }

    pub(crate) fn clear_chat_report_error(&self, chat: &str) -> Result<()> {
        diesel::update(chat_reports::table.find(chat))
            .set(chat_reports::error.eq(None::<String>))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub(crate) fn chat_report_runs(
        &self,
        chat: &str,
        since: i64,
        limit: usize,
    ) -> Result<Vec<StoredRun>> {
        let rows = diesel::sql_query(
            "SELECT * FROM runs WHERE (chat_session_id = ?1
                     OR id IN (SELECT run_id FROM chat_runs
                               WHERE chat_session_id = ?1 AND subscribed_at IS NOT NULL))
                 AND (updated_at > ?2 OR status IN ('submitting', 'starting', 'running'))
             ORDER BY created_at DESC LIMIT ?3",
        )
        .bind::<Text, _>(chat)
        .bind::<BigInt, _>(since)
        .bind::<BigInt, _>(i64::try_from(limit)?)
        .load::<RunRow>(&mut *self.conn())?;
        Ok(rows.into_iter().map(StoredRun::from).collect())
    }

    pub(crate) fn chat_report_notices(
        &self,
        chat: &str,
        since: i64,
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        Ok(run_notices::table
            .filter(run_notices::chat_session_id.eq(chat))
            .filter(run_notices::kind.ne("flag_wake"))
            .filter(run_notices::delivered_at.gt(since))
            .order((run_notices::delivered_at.desc(), run_notices::id.desc()))
            .limit(i64::try_from(limit)?)
            .select((run_notices::run_id, run_notices::body))
            .load(&mut *self.conn())?)
    }
}
