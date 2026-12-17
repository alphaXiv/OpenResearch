mod acp;
mod cascade;
mod chat_subscriptions;
mod history;
mod messages;
mod report;
mod search;
mod sessions;
mod swarm;
mod swarm_rows;
mod usage_limits;

pub use chat_subscriptions::*;
pub use history::*;
pub use report::*;
pub use search::*;
pub use sessions::*;
pub use swarm::*;
pub use swarm_rows::*;
pub use usage_limits::*;

#[derive(Clone, Copy)]
pub struct ChatsDb<'a>(pub &'a store::Store);

impl std::ops::Deref for ChatsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
