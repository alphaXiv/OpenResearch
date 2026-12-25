use super::schema::{chat_sessions, usage_limits};
use super::ChatsDb;
use diesel::prelude::*;
use diesel::sql_types::Text;
use diesel::OptionalExtension;
use serde::Serialize;
use system::error::Result;
use system::now_ms;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Queryable, Selectable, schemars::JsonSchema)]
#[diesel(table_name = usage_limits, check_for_backend(diesel::sqlite::Sqlite))]
#[serde(rename_all = "camelCase")]
pub struct UsageLimit {
    pub harness: agents::Harness,
    #[diesel(
        select_expression = store_sql::nullif(usage_limits::profile, ""),
        select_expression_type = store_sql::nullif<Text, usage_limits::profile, diesel::dsl::AsExprOf<&'static str, Text>>,
    )]
    pub profile: Option<String>,
    #[diesel(
        select_expression = store_sql::nullif(usage_limits::model, ""),
        select_expression_type = store_sql::nullif<Text, usage_limits::model, diesel::dsl::AsExprOf<&'static str, Text>>,
    )]
    pub model: Option<String>,
    pub reset_at: i64,
    #[serde(skip)]
    pub since: i64,
}

impl ChatsDb<'_> {
    pub fn record_usage_limit(
        self,
        harness: &agents::Harness,
        profile: Option<&str>,
        model: Option<&str>,
        reset_at: i64,
        since: i64,
    ) -> Result<UsageLimit> {
        let limit = diesel::insert_into(usage_limits::table)
            .values((
                usage_limits::harness.eq(harness),
                usage_limits::profile.eq(profile.unwrap_or_default()),
                usage_limits::model.eq(model.unwrap_or_default()),
                usage_limits::reset_at.eq(reset_at),
                usage_limits::since.eq(since),
            ))
            .on_conflict((
                usage_limits::harness,
                usage_limits::profile,
                usage_limits::model,
            ))
            .do_update()
            .set(usage_limits::reset_at.eq(reset_at))
            .returning(UsageLimit::as_returning())
            .get_result(&mut *self.conn())?;
        self.widen_usage_limit(&limit, since)?;
        Ok(limit)
    }

    pub fn widen_usage_limit(self, limit: &UsageLimit, since: i64) -> Result<bool> {
        if limit.since <= since {
            return Ok(true);
        }
        let widened = diesel::update(usage_limits::table)
            .filter(usage_limits::harness.eq(&limit.harness))
            .filter(usage_limits::profile.eq(limit.profile.as_deref().unwrap_or_default()))
            .filter(usage_limits::model.eq(limit.model.as_deref().unwrap_or_default()))
            .filter(usage_limits::since.gt(since))
            .set(usage_limits::since.eq(since))
            .execute(&mut *self.conn())?;
        Ok(widened > 0)
    }

    pub fn clear_usage_limit(
        self,
        harness: &agents::Harness,
        profile: Option<&str>,
        model: Option<&str>,
        reset_at: Option<i64>,
    ) -> Result<Option<UsageLimit>> {
        let mut limit = diesel::delete(usage_limits::table)
            .filter(usage_limits::harness.eq(harness))
            .filter(usage_limits::profile.eq(profile.unwrap_or_default()))
            .filter(usage_limits::model.eq(model.unwrap_or_default()))
            .into_boxed();
        if let Some(reset_at) = reset_at {
            limit = limit.filter(usage_limits::reset_at.eq(reset_at));
        }
        Ok(limit
            .returning(UsageLimit::as_returning())
            .get_result(&mut *self.conn())
            .optional()?)
    }

    pub fn usage_limits(self) -> Result<Vec<UsageLimit>> {
        Ok(usage_limits::table
            .order(usage_limits::reset_at.desc())
            .select(UsageLimit::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn usage_limit(
        self,
        harness: &agents::Harness,
        profile: Option<&str>,
        model: Option<&str>,
    ) -> Result<Option<UsageLimit>> {
        Ok(usage_limits::table
            .filter(usage_limits::harness.eq(harness))
            .filter(usage_limits::profile.eq(profile.unwrap_or_default()))
            .filter(usage_limits::model.eq_any(["", model.unwrap_or_default()]))
            .order(usage_limits::reset_at.desc())
            .select(UsageLimit::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn set_chat_limit_timer_stopped(self, session_id: &str, stopped: bool) -> Result<()> {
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

    pub fn pause_chat(self, session_id: &str) -> Result<()> {
        self.change_research(session_id, "user_paused", || {
            diesel::update(chat_sessions::table.filter(chat_sessions::id.eq(session_id)))
                .set(chat_sessions::paused_at.eq(now_ms()))
                .execute(&mut *self.conn())?;
            Ok(())
        })
    }

    pub fn unpause_chat(self, session_id: &str, paused_at: Option<i64>) -> Result<bool> {
        let paused = chat_sessions::table
            .filter(chat_sessions::id.eq(session_id))
            .filter(chat_sessions::paused_at.is_not_null());
        self.change_research(session_id, "resume", || {
            let changed = match paused_at {
                Some(at) => diesel::update(paused.filter(chat_sessions::paused_at.eq(at)))
                    .set(chat_sessions::paused_at.eq(None::<i64>))
                    .execute(&mut *self.conn())?,
                None => diesel::update(paused)
                    .set(chat_sessions::paused_at.eq(None::<i64>))
                    .execute(&mut *self.conn())?,
            };
            Ok(changed > 0)
        })
    }

    pub fn chat_paused_at(self, session_id: &str) -> Result<Option<i64>> {
        Ok(chat_sessions::table
            .filter(chat_sessions::id.eq(session_id))
            .select(chat_sessions::paused_at)
            .first::<Option<i64>>(&mut *self.conn())
            .optional()?
            .flatten())
    }

    pub fn chat_limit_timer_stopped(self, session_id: &str) -> Result<bool> {
        Ok(chat_sessions::table
            .filter(chat_sessions::id.eq(session_id))
            .select(chat_sessions::limit_timer_stopped_at.is_not_null())
            .first::<bool>(&mut *self.conn())
            .optional()?
            .unwrap_or(false))
    }
}
