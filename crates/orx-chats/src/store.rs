use crate::error::Result;
pub use orx_store::*;
pub use orx_turns::store::TurnStoreExt;

pub trait ChatStoreExt {
    fn admit_flag_wakes(&self, chat: &str, turn: &str, now: i64) -> Result<Vec<String>>;
}

impl ChatStoreExt for Store {
    fn admit_flag_wakes(&self, chat: &str, turn: &str, now: i64) -> Result<Vec<String>> {
        self.admit_flag_wakes_with(chat, turn, now, |run, body| {
            crate::engine::flags::wake(run, body, true)
        })
    }
}
