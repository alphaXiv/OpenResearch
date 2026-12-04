use diesel::prelude::*;
use diesel::OptionalExtension;
use serde::Serialize;

use super::schema::{chat_sessions, usage_limits};
use super::{now_ms, Store};
use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimit {
    pub harness: String,
    pub profile: Option<String>,
    pub reset_at: i64,
    #[serde(skip)]
    pub since: i64,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = usage_limits, check_for_backend(diesel::sqlite::Sqlite))]
struct UsageLimitRow {
    harness: String,
    profile: String,
    reset_at: i64,
    since: i64,
}

impl From<UsageLimitRow> for UsageLimit {
    fn from(row: UsageLimitRow) -> Self {
        Self {
            harness: row.harness,
            profile: (!row.profile.is_empty()).then_some(row.profile),
            reset_at: row.reset_at,
            since: row.since,
        }
    }
}

impl Store {
    pub fn record_usage_limit(
        &self,
        harness: &str,
        profile: Option<&str>,
        reset_at: i64,
        since: i64,
    ) -> Result<()> {
        diesel::insert_into(usage_limits::table)
            .values((
                usage_limits::harness.eq(harness),
                usage_limits::profile.eq(profile.unwrap_or_default()),
                usage_limits::reset_at.eq(reset_at),
                usage_limits::since.eq(since),
            ))
            .on_conflict((usage_limits::harness, usage_limits::profile))
            .do_update()
            .set(usage_limits::reset_at.eq(reset_at))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn clear_usage_limit(
        &self,
        harness: &str,
        profile: Option<&str>,
        reset_at: Option<i64>,
    ) -> Result<Option<UsageLimit>> {
        let mut limit = diesel::delete(usage_limits::table)
            .filter(usage_limits::harness.eq(harness))
            .filter(usage_limits::profile.eq(profile.unwrap_or_default()))
            .into_boxed();
        if let Some(reset_at) = reset_at {
            limit = limit.filter(usage_limits::reset_at.eq(reset_at));
        }
        Ok(limit
            .returning(UsageLimitRow::as_returning())
            .get_result(&mut *self.conn())
            .optional()?
            .map(UsageLimit::from))
    }

    pub fn usage_limits(&self) -> Result<Vec<UsageLimit>> {
        let rows = usage_limits::table
            .order(usage_limits::reset_at)
            .select(UsageLimitRow::as_select())
            .load(&mut *self.conn())?;
        Ok(rows.into_iter().map(UsageLimit::from).collect())
    }

    pub fn usage_limit(&self, harness: &str, profile: Option<&str>) -> Result<Option<UsageLimit>> {
        Ok(usage_limits::table
            .find((harness, profile.unwrap_or_default()))
            .select(UsageLimitRow::as_select())
            .first(&mut *self.conn())
            .optional()?
            .map(UsageLimit::from))
    }

    pub fn set_chat_limit_timer_stopped(&self, session_id: &str, stopped: bool) -> Result<()> {
        let chat = chat_sessions::table.filter(chat_sessions::id.eq(session_id));
        if stopped {
            diesel::update(chat.filter(chat_sessions::limit_timer_stopped_at.is_null()))
                .set(chat_sessions::limit_timer_stopped_at.eq(now_ms()))
                .execute(&mut *self.conn())?;
        } else {
            diesel::update(chat)
                .set(chat_sessions::limit_timer_stopped_at.eq(None::<i64>))
                .execute(&mut *self.conn())?;
        }
        Ok(())
    }

    pub fn chat_limit_timer_stopped(&self, session_id: &str) -> Result<bool> {
        Ok(chat_sessions::table
            .filter(chat_sessions::id.eq(session_id))
            .select(chat_sessions::limit_timer_stopped_at.is_not_null())
            .first::<bool>(&mut *self.conn())
            .optional()?
            .unwrap_or(false))
    }
}
