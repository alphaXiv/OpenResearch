use crate::error::Result;
use crate::store::{Store, TurnStoreExt};

pub const SWARM_MEMBER_NO_BLOCKING_QUESTION: &str =
    "Swarm members must not block on interactive questions. Call `swarm_ask` instead and continue working on another lane while waiting for an answer.";

pub fn is_swarm_member_session(session_id: &str) -> Result<bool> {
    let store = Store::open()?;
    let Some(member) = store.get_swarm_member_by_session(session_id)? else {
        return Ok(false);
    };
    Ok(store
        .get_swarm(&member.swarm_id)?
        .is_some_and(|swarm| swarm.status == "running"))
}
