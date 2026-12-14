use crate::error::Result;
use crate::store::{Store, ToldEvent};

pub fn mark_told(store: &Store, subscriber: &str, target: &str) -> Result<()> {
    let Some(turn) = store.latest_chat_turn(target)? else {
        return Ok(());
    };
    let event = ToldEvent::Turn(&turn.id);
    if let Some(token) = store.claim_chat_subscription(subscriber, target, event)? {
        store.settle_chat_subscription(subscriber, target, &token, Some(event))?;
    }
    Ok(())
}
