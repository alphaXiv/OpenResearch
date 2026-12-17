use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use diesel::{OptionalExtension, SqliteExpressionMethods};
use store::schema::{
    chat_report_notes, chat_report_versions, chat_reports, chat_sessions, run_notices,
};
use store::StoredRun;
use system::error::Result;

pub const NOTES_KEPT: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub struct ChatReport {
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
pub struct ReportTaken {
    pub read_at: i64,
    pub last_note: Option<i64>,
    pub due_at: Option<i64>,
    pub turn_due_at: Option<i64>,
    pub unread_version: Option<i64>,
}

pub enum ReportOutcome<'a> {
    Written(&'a str),
    Unchanged,
    Failed(&'a str),
}

impl ChatsDb<'_> {
    pub fn chat_report(self, chat: &str) -> Result<Option<ChatReport>> {
        use chat_report_versions as v;
        use chat_reports as r;
        let report = r::table
            .find(chat)
            .select((
                r::error,
                r::error_at,
                r::due_at,
                r::turn_due_at,
                r::enabled,
                r::confirmed_at,
                r::read_version,
            ))
            .first::<(
                Option<String>,
                Option<i64>,
                Option<i64>,
                Option<i64>,
                Option<bool>,
                Option<i64>,
                Option<i64>,
            )>(&mut *self.conn())
            .optional()?;
        let Some((error, failed_at, due_at, turn_due_at, enabled, confirmed_at, read_version)) =
            report
        else {
            return Ok(None);
        };
        let latest: Option<(i64, String, i64)> = v::table
            .filter(v::chat_session_id.eq(chat))
            .order(v::id.desc())
            .select((v::id, v::body, v::written_at))
            .first(&mut *self.conn())
            .optional()?;
        let written_at = latest.as_ref().map(|(_, _, at)| *at);
        let version = latest.as_ref().map(|(id, _, _)| *id);
        let notes = chat_report_notes::table
            .filter(chat_report_notes::chat_session_id.eq(chat))
            .order(chat_report_notes::id)
            .select((chat_report_notes::id, chat_report_notes::note))
            .load(&mut *self.conn())?;
        Ok(Some(ChatReport {
            body: latest.map(|(_, body, _)| body),
            updated_at: written_at
                .or(confirmed_at)
                .zip(confirmed_at.or(written_at))
                .map(|(a, b)| a.max(b)),
            error,
            failed_at,
            due_at,
            turn_due_at,
            enabled,
            version,
            read: read_version.is_some() && read_version == version,
            notes,
        }))
    }

    pub fn mark_chat_report_read(self, chat: &str, version: i64) -> Result<bool> {
        use chat_report_versions as v;
        use chat_reports as r;
        let tx = self.begin_immediate()?;
        let written = diesel::select(diesel::dsl::exists(
            v::table
                .filter(v::chat_session_id.eq(chat))
                .filter(v::id.eq(version)),
        ))
        .get_result::<bool>(&mut *self.conn())?;
        let changed = written
            && diesel::update(r::table.find(chat))
                .set(
                    r::read_version.eq(store_sql::greatest(
                        store_sql::coalesce(r::read_version, 0_i64),
                        version,
                    )
                    .nullable()),
                )
                .execute(&mut *self.conn())?
                > 0;
        tx.commit()?;
        Ok(changed)
    }

    pub fn chat_report_due(self, chat: &str, note: Option<&str>, now: i64) -> Result<()> {
        use chat_report_notes as n;
        use chat_reports as r;
        let tx = self.begin_immediate()?;
        diesel::insert_into(r::table)
            .values(chat_sessions::table.find(chat).select(chat_sessions::id))
            .into_columns(r::chat_session_id)
            .on_conflict(r::chat_session_id)
            .do_nothing()
            .execute(&mut *self.conn())?;
        if let Some(note) = note {
            diesel::insert_into(n::table)
                .values(
                    r::table
                        .filter(r::chat_session_id.eq(chat))
                        .filter(r::enabled.is_not(false))
                        .select((r::chat_session_id, note.into_sql::<Text>())),
                )
                .into_columns((n::chat_session_id, n::note))
                .execute(&mut *self.conn())?;
            let recent = diesel::alias!(store::schema::chat_report_notes as recent);
            let kept = recent
                .filter(recent.field(n::chat_session_id).eq(chat))
                .order(recent.field(n::id).desc())
                .select(recent.field(n::id))
                .limit(NOTES_KEPT as i64);
            diesel::delete(
                n::table
                    .filter(n::chat_session_id.eq(chat))
                    .filter(n::id.ne_all(kept)),
            )
            .execute(&mut *self.conn())?;
        }
        diesel::update(r::table.find(chat).filter(r::enabled.eq(true)))
            .set(
                r::due_at
                    .eq(store_sql::greatest(store_sql::coalesce(r::due_at, 0_i64), now).nullable()),
            )
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn chat_report_due_after_turn(self, chat: &str, now: i64) -> Result<()> {
        use chat_reports as r;
        diesel::update(r::table.find(chat).filter(r::enabled.eq(true)))
            .set(r::turn_due_at.eq(
                store_sql::greatest(store_sql::coalesce(r::turn_due_at, 0_i64), now).nullable(),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn open_chat_report(self, chat: &str, now: i64) -> Result<()> {
        use chat_reports as r;
        let tx = self.begin_immediate()?;
        diesel::insert_into(r::table)
            .values(chat_sessions::table.find(chat).select((
                chat_sessions::id,
                Some(true).into_sql::<Nullable<Bool>>(),
                Some(now).into_sql::<Nullable<BigInt>>(),
            )))
            .into_columns((r::chat_session_id, r::enabled, r::turn_due_at))
            .on_conflict(r::chat_session_id)
            .do_nothing()
            .execute(&mut *self.conn())?;
        diesel::update(r::table.find(chat).filter(r::enabled.is_null()))
            .set((r::enabled.eq(true), r::turn_due_at.eq(now)))
            .execute(&mut *self.conn())?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_chat_report_enabled(self, chat: &str, enabled: bool, now: i64) -> Result<()> {
        use chat_reports as r;
        let due_at = enabled.then_some(now);
        let tx = self.begin_immediate()?;
        diesel::insert_into(r::table)
            .values(chat_sessions::table.find(chat).select((
                chat_sessions::id,
                Some(enabled).into_sql::<Nullable<Bool>>(),
                due_at.into_sql::<Nullable<BigInt>>(),
            )))
            .into_columns((r::chat_session_id, r::enabled, r::due_at))
            .on_conflict(r::chat_session_id)
            .do_update()
            .set((
                r::enabled.eq(enabled),
                r::due_at.eq(due_at),
                r::turn_due_at.eq(None::<i64>),
            ))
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

    pub fn chats_opening_reports(self, now: i64, after: i64, recent: i64) -> Result<Vec<String>> {
        use diesel::dsl::{case_when, exists, not};
        use store::schema::{chat_runs as cr, chat_turns as t, runs as r};
        const ACTIVE: [&str; 3] = ["preparing", "retrying", "running"];
        let later = diesel::alias!(store::schema::runs as later);
        let mut opening: std::collections::BTreeSet<String> = t::table
            .inner_join(
                r::table.on(r::chat_session_id
                    .eq(t::session_id.nullable())
                    .or(r::id.eq_any(
                        cr::table
                            .filter(cr::chat_session_id.eq(t::session_id))
                            .filter(cr::subscribed_at.is_not_null())
                            .select(cr::run_id),
                    ))),
            )
            .filter(r::ended_at.is_not_null())
            .filter(not(exists(
                chat_reports::table
                    .filter(chat_reports::chat_session_id.eq(t::session_id))
                    .filter(chat_reports::enabled.is_not_null()),
            )))
            .filter(t::state.eq_any(ACTIVE).or(t::updated_at.gt(now - recent)))
            .filter(
                case_when(t::state.eq_any(ACTIVE), now.into_sql::<BigInt>())
                    .otherwise(t::updated_at)
                    .ge(store_sql::greatest(r::ended_at.assume_not_null(), t::created_at) + after),
            )
            .select(t::session_id)
            .distinct()
            .load::<String>(&mut *self.conn())?
            .into_iter()
            .collect();
        let later_chat = later.field(r::chat_session_id);
        opening.extend(
            later
                .inner_join(
                    r::table.on(r::chat_session_id.eq(later_chat).or(r::id.eq_any(
                        cr::table
                            .filter(cr::chat_session_id.nullable().eq(later_chat))
                            .filter(cr::subscribed_at.is_not_null())
                            .select(cr::run_id),
                    ))),
                )
                .filter(later_chat.is_not_null())
                .filter(later.field(r::created_at).gt(now - recent))
                .filter(r::ended_at.is_not_null())
                .filter(later.field(r::created_at).nullable().gt(r::ended_at))
                .filter(later.field(r::id).ne(r::id))
                .filter(not(exists(
                    chat_reports::table
                        .filter(chat_reports::chat_session_id.nullable().eq(later_chat))
                        .filter(chat_reports::enabled.is_not_null()),
                )))
                .select(later_chat.assume_not_null())
                .distinct()
                .load::<String>(&mut *self.conn())?,
        );
        Ok(opening.into_iter().collect())
    }

    pub fn due_chat_reports(self) -> Result<Vec<String>> {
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

    pub fn finish_chat_report(
        self,
        chat: &str,
        outcome: ReportOutcome,
        taken: ReportTaken,
        now: i64,
    ) -> Result<bool> {
        let (error, error_at, confirmed_at) = match outcome {
            ReportOutcome::Written(_) => (None, None, None),
            ReportOutcome::Unchanged => (None, None, Some(taken.read_at)),
            ReportOutcome::Failed(message) => (Some(message), Some(now), None),
        };
        let tx = self.begin_immediate()?;
        if let (ReportOutcome::Written(_), Some(version)) = (&outcome, taken.unread_version) {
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
        let changed = diesel::update(chat_reports::table.find(chat))
            .set((
                chat_reports::due_at.eq(store_sql::nullif_nullable(
                    chat_reports::due_at,
                    taken.due_at.into_sql::<Nullable<BigInt>>(),
                )),
                chat_reports::turn_due_at.eq(store_sql::nullif_nullable(
                    chat_reports::turn_due_at,
                    taken.turn_due_at.into_sql::<Nullable<BigInt>>(),
                )),
                chat_reports::error.eq(&error),
                chat_reports::error_at.eq(error_at),
                confirmed_at.map(|at| chat_reports::confirmed_at.eq(at)),
            ))
            .execute(&mut *self.conn())?;
        if let ReportOutcome::Written(body) = outcome {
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
        if error.is_none() {
            diesel::delete(
                chat_report_notes::table
                    .filter(chat_report_notes::chat_session_id.eq(chat))
                    .filter(chat_report_notes::id.nullable().le(taken.last_note)),
            )
            .execute(&mut *self.conn())?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn chat_report_blocked(self, chat: &str, message: &str, now: i64) -> Result<bool> {
        Ok(diesel::update(
            chat_reports::table
                .find(chat)
                .filter(chat_reports::error.is_not(message)),
        )
        .set((
            chat_reports::error.eq(message),
            chat_reports::error_at.eq(now),
        ))
        .execute(&mut *self.conn())?
            > 0)
    }

    pub fn clear_chat_report_error(self, chat: &str) -> Result<()> {
        diesel::update(chat_reports::table.find(chat))
            .set(chat_reports::error.eq(None::<String>))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn chat_report_runs(self, chat: &str, since: i64, limit: usize) -> Result<Vec<StoredRun>> {
        use store::schema::{chat_runs as cr, runs as r};
        Ok(r::table
            .filter(
                r::chat_session_id.eq(chat).or(r::id.eq_any(
                    cr::table
                        .filter(cr::chat_session_id.eq(chat))
                        .filter(cr::subscribed_at.is_not_null())
                        .select(cr::run_id),
                )),
            )
            .filter(r::updated_at.gt(since).or(r::status.eq_any([
                "submitting",
                "starting",
                "running",
            ])))
            .order(r::created_at.desc())
            .limit(i64::try_from(limit)?)
            .select(StoredRun::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn chat_report_notices(
        self,
        chat: &str,
        since: i64,
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        Ok(run_notices::table
            .filter(run_notices::chat_session_id.eq(chat))
            .filter(run_notices::kind.ne(runs::WATCH_FLAG))
            .filter(run_notices::delivered_at.gt(since))
            .order((run_notices::delivered_at.desc(), run_notices::id.desc()))
            .limit(i64::try_from(limit)?)
            .select((run_notices::run_id, run_notices::body))
            .load(&mut *self.conn())?)
    }
}
