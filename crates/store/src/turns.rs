use super::{schema, Store};
use diesel::prelude::*;
use system::error::Result;

pub const UNFINISHED_TURN_STATES: [&str; 3] = ["preparing", "retrying", "running"];

impl Store {
    pub fn active_chat_turn(&self, chat: &str) -> Result<Option<String>> {
        use schema::chat_turns as t;
        Ok(t::table
            .filter(t::session_id.eq(chat))
            .filter(t::state.eq_any(UNFINISHED_TURN_STATES))
            .order(t::created_at.desc())
            .select(t::id)
            .first(&mut *self.conn())
            .optional()?)
    }
}
