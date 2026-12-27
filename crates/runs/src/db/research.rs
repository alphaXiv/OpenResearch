use super::schema::{run_notices, runs};
use diesel::prelude::*;
use store::Store;
use system::error::Result;

pub fn chats_launched_run_since(store: &Store, chats: &[String], since: i64) -> Result<bool> {
    Ok(diesel::select(diesel::dsl::exists(
        runs::table
            .filter(runs::chat_session_id.eq_any(chats))
            .filter(runs::created_at.ge(since)),
    ))
    .get_result(&mut *store.conn())?)
}

pub fn chats_got_result_since(store: &Store, chats: &[String], since: i64) -> Result<bool> {
    Ok(diesel::select(diesel::dsl::exists(
        run_notices::table
            .filter(run_notices::chat_session_id.eq_any(chats))
            .filter(run_notices::kind.eq(super::TERMINAL))
            .filter(run_notices::delivered_at.ge(since)),
    ))
    .get_result(&mut *store.conn())?)
}
