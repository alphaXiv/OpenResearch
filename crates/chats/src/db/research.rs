use super::schema::{chat_sessions as c, swarm_members as m, swarms as s};
use super::ChatsDb;
use diesel::dsl::{exists, not};
use diesel::prelude::*;
use diesel::sqlite::Sqlite;
use system::error::Result;

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = c, check_for_backend(Sqlite))]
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

fn research_chats<'a>() -> c::BoxedQuery<'a, Sqlite> {
    c::table
        .filter(c::research_from.is_not_null())
        .filter(c::research_stopped_at.is_null())
        .filter(c::paused_at.is_null())
        .filter(c::archived.eq(false))
        .filter(c::side_parent_session_id.is_null())
        .filter(c::delegate_parent_id.is_null())
        .filter(not(exists(m::table.filter(m::session_id.eq(c::id)))))
        .filter(not(exists(
            s::table
                .filter(s::status.eq("running"))
                .filter(s::session_id.eq(c::id)),
        )))
        .filter(not(exists(
            s::table
                .filter(s::status.eq("running"))
                .filter(s::companion_session_id.eq(c::id.nullable())),
        )))
        .into_boxed()
}

impl ChatsDb<'_> {
    pub fn is_research_chat(self, session_id: &str) -> Result<bool> {
        Ok(research_chats()
            .filter(c::id.eq(session_id))
            .select(c::id)
            .first::<String>(&mut *self.conn())
            .optional()?
            .is_some())
    }

    pub fn research_chat(self, session_id: &str) -> Result<Option<ChatResearch>> {
        Ok(research_chats()
            .filter(c::id.eq(session_id))
            .select(ChatResearch::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn give_up_chat_research(self, session_id: &str, now: i64, from: i64) -> Result<bool> {
        Ok(diesel::update(
            c::table
                .filter(c::id.eq(session_id))
                .filter(c::research_from.eq(from)),
        )
        .set(c::research_stopped_at.eq(now))
        .execute(&mut *self.conn())?
            > 0)
    }

    pub fn researching_chats(self) -> Result<Vec<ChatResearch>> {
        Ok(research_chats()
            .order(c::research_from)
            .select(ChatResearch::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn arm_chat_research(self, session_id: &str, now: i64) -> Result<()> {
        diesel::update(c::table.filter(c::id.eq(session_id)))
            .set((
                c::research_from.eq(now),
                c::research_reviewed_at.eq(now),
                c::research_quiet_wakes.eq(0),
                c::research_reviews.eq(0),
                c::research_stopped_at.eq(None::<i64>),
            ))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn record_chat_research_wake(
        self,
        session_id: &str,
        now: i64,
        review: bool,
        quiet_wakes: i64,
    ) -> Result<()> {
        let chat = || {
            c::table
                .filter(c::id.eq(session_id))
                .filter(c::research_from.le(now))
        };
        diesel::update(chat())
            .set((
                c::research_woke_at.eq(now),
                c::research_quiet_wakes.eq(quiet_wakes),
            ))
            .execute(&mut *self.conn())?;
        if review {
            diesel::update(chat())
                .set((
                    c::research_reviewed_at.eq(now),
                    c::research_reviews.eq(c::research_reviews + 1),
                ))
                .execute(&mut *self.conn())?;
        }
        Ok(())
    }

    pub fn chat_research_reviews(self, session_id: &str) -> Result<i64> {
        Ok(c::table
            .filter(c::id.eq(session_id))
            .select(c::research_reviews)
            .first(&mut *self.conn())?)
    }

    pub fn stop_chat_research(self, session_id: &str, now: i64) -> Result<()> {
        diesel::update(c::table.filter(c::id.eq(session_id)))
            .set(c::research_stopped_at.eq(now))
            .execute(&mut *self.conn())?;
        Ok(())
    }
}
