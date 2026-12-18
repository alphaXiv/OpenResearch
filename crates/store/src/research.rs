use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text};

use super::rows::IdRow;
use super::schema::chat_sessions;
use super::Store;
use system::error::Result;

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = chat_sessions, check_for_backend(diesel::sqlite::Sqlite))]
pub struct ChatResearch {
    #[diesel(column_name = id)]
    pub session_id: String,
    #[diesel(column_name = research_from)]
    pub from: Option<i64>,
    #[diesel(column_name = research_reviewed_at)]
    pub reviewed_at: Option<i64>,
    #[diesel(column_name = research_woke_at)]
    pub woke_at: Option<i64>,
    #[diesel(column_name = research_quiet_wakes)]
    pub quiet_wakes: i64,
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

const RESEARCH_CHAT: &str = "c.research_from IS NOT NULL
     AND c.research_stopped_at IS NULL
     AND c.archived = 0
     AND c.side_parent_session_id IS NULL
     AND c.delegate_parent_id IS NULL
     AND NOT EXISTS (SELECT 1 FROM swarm_members m WHERE m.session_id = c.id)
     AND NOT EXISTS (SELECT 1 FROM swarms s WHERE s.status = 'running'
                     AND (s.session_id = c.id OR s.companion_session_id = c.id))";

impl Store {
    pub fn is_research_chat(&self, session_id: &str) -> Result<bool> {
        let row = diesel::sql_query(format!(
            "SELECT COUNT(*) AS n FROM chat_sessions c WHERE c.id = ?1 AND {RESEARCH_CHAT}"
        ))
        .bind::<Text, _>(session_id)
        .get_result::<Count>(&mut *self.conn())?;
        Ok(row.n > 0)
    }

    pub fn arm_chat_research(&self, session_id: &str, now: i64) -> Result<()> {
        diesel::sql_query(
            "UPDATE chat_sessions SET research_from = ?2,
                 research_reviewed_at = COALESCE(research_reviewed_at, ?2),
                 research_quiet_wakes = 0,
                 research_reviews = 0, research_stopped_at = NULL
             WHERE id = ?1",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn researching_chats(&self) -> Result<Vec<ChatResearch>> {
        let ids: Vec<String> = diesel::sql_query(format!(
            "SELECT c.id FROM chat_sessions c
             WHERE {RESEARCH_CHAT} AND c.paused_at IS NULL
             ORDER BY c.research_from"
        ))
        .load::<IdRow>(&mut *self.conn())?
        .into_iter()
        .map(|row| row.id)
        .collect();
        Ok(chat_sessions::table
            .filter(chat_sessions::id.eq_any(ids))
            .select(ChatResearch::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn record_chat_research_wake(
        &self,
        session_id: &str,
        now: i64,
        review: bool,
        quiet: bool,
    ) -> Result<()> {
        diesel::sql_query(
            "UPDATE chat_sessions SET research_woke_at = ?2,
                 research_reviewed_at = CASE WHEN ?3 THEN ?2 ELSE research_reviewed_at END,
                 research_reviews = research_reviews + CASE WHEN ?3 THEN 1 ELSE 0 END,
                 research_quiet_wakes = CASE WHEN ?4 THEN research_quiet_wakes + 1 ELSE 0 END
             WHERE id = ?1",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(now)
        .bind::<Bool, _>(review)
        .bind::<Bool, _>(quiet)
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn chat_research_reviews(&self, session_id: &str) -> Result<i64> {
        Ok(chat_sessions::table
            .filter(chat_sessions::id.eq(session_id))
            .select(chat_sessions::research_reviews)
            .first(&mut *self.conn())?)
    }

    pub fn stop_chat_research(&self, session_id: &str, now: i64) -> Result<()> {
        diesel::update(chat_sessions::table.filter(chat_sessions::id.eq(session_id)))
            .set(chat_sessions::research_stopped_at.eq(now))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn chat_runs_in_flight(&self, session_id: &str) -> Result<bool> {
        let row = diesel::sql_query(
            "SELECT COUNT(*) AS n FROM (
                 SELECT id AS run FROM runs WHERE chat_session_id = ?1
                 UNION SELECT run_id FROM chat_runs
                 WHERE chat_session_id = ?1 AND subscribed_at IS NOT NULL AND dismissed = 0
             ) c JOIN runs r ON r.id = c.run
             WHERE r.status IN ('submitting', 'starting', 'running')",
        )
        .bind::<Text, _>(session_id)
        .get_result::<Count>(&mut *self.conn())?;
        Ok(row.n > 0)
    }

    pub fn chat_runs_launched_since(&self, session_id: &str, since: i64) -> Result<bool> {
        let row = diesel::sql_query(
            "SELECT COUNT(*) AS n FROM runs WHERE chat_session_id = ?1 AND created_at >= ?2",
        )
        .bind::<Text, _>(session_id)
        .bind::<BigInt, _>(since)
        .get_result::<Count>(&mut *self.conn())?;
        Ok(row.n > 0)
    }

    pub fn chat_results_delivered_since(&self, session_id: &str, since: i64) -> Result<i64> {
        let row = diesel::sql_query(
            "SELECT COUNT(DISTINCT run_id) AS n FROM run_notices
             WHERE chat_session_id = ?1 AND kind = ?2 AND delivered_at >= ?3",
        )
        .bind::<Text, _>(session_id)
        .bind::<Text, _>(super::notices::TERMINAL)
        .bind::<BigInt, _>(since)
        .get_result::<Count>(&mut *self.conn())?;
        Ok(row.n)
    }

    pub fn chat_last_turn_ended_at(&self, session_id: &str) -> Result<Option<i64>> {
        use super::schema::chat_turns;
        Ok(chat_turns::table
            .filter(chat_turns::session_id.eq(session_id))
            .order(chat_turns::updated_at.desc())
            .select((chat_turns::state, chat_turns::updated_at))
            .first::<(String, i64)>(&mut *self.conn())
            .optional()?
            .and_then(|(state, at)| (state == "completed").then_some(at)))
    }
}
