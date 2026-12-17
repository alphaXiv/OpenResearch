use super::Store;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use system::error::Result;

impl Store {
    pub fn confirm_flag_wake_delivery(&self, turn_id: &str, now: i64) -> Result<()> {
        diesel::sql_query(
            "UPDATE run_notices SET delivered_at = ?2, next_delivery_at = NULL
             WHERE kind = 'watch_flag' AND delivered_at IS NULL AND retired_at IS NULL
               AND (chat_session_id, client_turn_id) = (
                   SELECT session_id, client_turn_id FROM chat_turns WHERE id = ?1
               )",
        )
        .bind::<Text, _>(turn_id)
        .bind::<BigInt, _>(now)
        .execute(&mut *self.conn())?;
        Ok(())
    }
}
