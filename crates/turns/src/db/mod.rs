mod history;
mod links;
mod native;
mod schema;
mod search;
mod sessions;
mod swarm;
mod telemetry;
mod transcript;
mod turns;

pub use history::*;
pub use links::*;
pub use native::*;
pub use search::{search_messages, MessageHit, MessageHits, MessageScope, MessageSearch};
pub use sessions::{
    active_leaf_of, create_turn_session, native_session_id_of, set_plan_reset_pending, turn_states,
    TurnState,
};
pub use telemetry::*;
pub use transcript::transcript_page;
pub use turns::*;

#[derive(Clone, Copy)]
pub(crate) struct TurnsDb<'a>(pub(crate) &'a store::Store);

impl std::ops::Deref for TurnsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}

pub fn active_chat_turn(store: &store::Store, chat: &str) -> system::error::Result<Option<String>> {
    use diesel::prelude::*;
    use schema::chat_turns as t;
    Ok(t::table
        .filter(t::session_id.eq(chat))
        .filter(t::state.eq_any(crate::db::UNFINISHED_TURN_STATES))
        .order(t::created_at.desc())
        .select(t::id)
        .first(&mut *store.conn())
        .optional()?)
}

pub struct TurnTables;

impl store::TurnTables for TurnTables {
    fn suppress_unreported_usage(&self, store: &store::Store) -> system::error::Result<()> {
        telemetry::suppress_unreported_usage(store)
    }
}
