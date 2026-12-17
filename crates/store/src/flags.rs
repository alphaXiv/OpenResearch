use super::schema::{chat_turns, run_notices};
use super::Store;
use diesel::prelude::*;
use system::error::Result;

impl Store {
    pub fn confirm_flag_wake_delivery(&self, turn_id: &str, now: i64) -> Result<()> {
        let turn = chat_turns::table.find(turn_id);
        diesel::update(
            run_notices::table
                .filter(run_notices::kind.eq("watch_flag"))
                .filter(run_notices::delivered_at.is_null())
                .filter(run_notices::retired_at.is_null())
                .filter(
                    run_notices::chat_session_id
                        .nullable()
                        .eq(turn.select(chat_turns::session_id).single_value()),
                )
                .filter(
                    run_notices::client_turn_id
                        .eq(turn.select(chat_turns::client_turn_id).single_value()),
                ),
        )
        .set((
            run_notices::delivered_at.eq(now),
            run_notices::next_delivery_at.eq(None::<i64>),
        ))
        .execute(&mut *self.conn())?;
        Ok(())
    }
}
