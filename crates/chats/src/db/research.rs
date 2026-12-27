use super::schema::{chat_sessions as c, swarm_members as m, swarms as s};
use super::{ChatStore, ChatsDb};
use account::telemetry::{self, Event};
use diesel::dsl::{exists, not};
use diesel::prelude::*;
use diesel::sql_types::Bool;
use diesel::sqlite::Sqlite;
use system::error::Result;

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = c, check_for_backend(Sqlite))]
pub struct ChatResearch {
    #[diesel(column_name = id)]
    pub session_id: String,
    #[diesel(column_name = research_from)]
    pub from: Option<i64>,
    #[diesel(column_name = research_woke_at)]
    pub woke_at: Option<i64>,
    #[diesel(column_name = research_goal)]
    pub goal: Option<String>,
}

fn main_chats<'a>() -> c::BoxedQuery<'a, Sqlite> {
    c::table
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

fn researching() -> Box<dyn BoxableExpression<c::table, Sqlite, SqlType = Bool>> {
    Box::new(
        c::research_from
            .is_not_null()
            .and(c::research_stopped_at.is_null())
            .and(c::paused_at.is_null())
            .and(c::archived.eq(false)),
    )
}

pub(super) fn research_chats<'a>() -> c::BoxedQuery<'a, Sqlite> {
    main_chats().filter(researching())
}

impl ChatsDb<'_> {
    pub fn research_is_on(self, session_id: &str) -> Result<bool> {
        Ok(diesel::select(exists(
            c::table.filter(c::id.eq(session_id)).filter(researching()),
        ))
        .get_result(&mut *self.conn())?)
    }

    pub fn change_research<T>(
        self,
        session_id: &str,
        cause: &str,
        change: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let tx = self.begin_immediate()?;
        let was = self.research_is_on(session_id)?;
        let changed = change()?;
        let event = match (was, self.research_is_on(session_id)?) {
            (false, true) => self.get_chat_session(session_id)?.and_then(|session| {
                telemetry::staged(Event::ResearchStarted {
                    chat: session_id,
                    trigger: cause,
                    harness: agents::telemetry_harness(&session.harness),
                })
            }),
            (true, false) => telemetry::staged(Event::ResearchEnded {
                chat: session_id,
                reason: cause,
            }),
            _ => None,
        };
        if let Some((id, payload)) = event {
            telemetry::stage(self.0, &id, &payload)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn research_chat(self, session_id: &str) -> Result<Option<ChatResearch>> {
        Ok(research_chats()
            .filter(c::id.eq(session_id))
            .select(ChatResearch::as_select())
            .first(&mut *self.conn())
            .optional()?)
    }

    pub fn researching_chats(self) -> Result<Vec<ChatResearch>> {
        Ok(research_chats()
            .order(c::research_from)
            .select(ChatResearch::as_select())
            .load(&mut *self.conn())?)
    }

    pub fn is_main_chat(self, session_id: &str) -> Result<bool> {
        Ok(
            diesel::select(exists(main_chats().filter(c::id.eq(session_id))))
                .get_result(&mut *self.conn())?,
        )
    }

    pub fn start_chat_research(self, session_id: &str, goal: &str, now: i64) -> Result<bool> {
        let chat = || {
            c::table
                .filter(c::id.eq(session_id))
                .filter(c::research_stopped_at.is_null())
                .filter(c::paused_at.is_null())
        };
        self.change_research(session_id, "agent", || {
            diesel::update(chat().filter(c::research_from.is_null()))
                .set(c::research_from.eq(now))
                .execute(&mut *self.conn())?;
            Ok(diesel::update(chat())
                .set(c::research_goal.eq(goal))
                .execute(&mut *self.conn())?
                > 0)
        })
    }

    pub fn note_user_wrote(self, session_id: &str, now: i64) -> Result<()> {
        diesel::update(
            c::table
                .filter(c::id.eq(session_id))
                .filter(c::paused_at.is_not_null()),
        )
        .set(c::research_from.eq(None::<i64>))
        .execute(&mut *self.conn())?;
        self.note_user_resumed(session_id, now)
    }

    pub fn note_user_resumed(self, session_id: &str, now: i64) -> Result<()> {
        let chat = || c::table.filter(c::id.eq(session_id));
        diesel::update(chat().filter(c::research_stopped_at.is_not_null()))
            .set((
                c::research_from.eq(None::<i64>),
                c::research_stopped_at.eq(None::<i64>),
            ))
            .execute(&mut *self.conn())?;
        diesel::update(chat().filter(c::research_from.is_not_null()))
            .set(c::research_from.eq(now))
            .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn record_chat_research_wake(self, session_id: &str, now: i64) -> Result<()> {
        diesel::update(
            c::table
                .filter(c::id.eq(session_id))
                .filter(c::research_from.le(now)),
        )
        .set(c::research_woke_at.eq(now))
        .execute(&mut *self.conn())?;
        Ok(())
    }

    pub fn end_chat_research(self, session_id: &str, reason: &str) -> Result<bool> {
        self.change_research(session_id, reason, || {
            Ok(diesel::update(
                c::table
                    .filter(c::id.eq(session_id))
                    .filter(c::research_from.is_not_null()),
            )
            .set(c::research_from.eq(None::<i64>))
            .execute(&mut *self.conn())?
                > 0)
        })
    }

    pub fn end_all_chat_research(self) -> Result<Vec<String>> {
        let tx = self.begin_immediate()?;
        let ids = c::table
            .filter(c::research_from.is_not_null())
            .select(c::id)
            .load::<String>(&mut *self.conn())?;
        for id in &ids {
            self.end_chat_research(id, "setting_off")?;
        }
        tx.commit()?;
        Ok(ids)
    }

    pub fn stop_chat_research(self, session_id: &str, now: i64) -> Result<()> {
        self.change_research(session_id, "user_stopped", || {
            diesel::update(c::table.filter(c::id.eq(session_id)))
                .set(c::research_stopped_at.eq(now))
                .execute(&mut *self.conn())?;
            Ok(())
        })
    }
}
