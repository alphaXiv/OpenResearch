mod acp;
mod cascade;
mod chat_subscriptions;
mod messages;
mod report;
mod search;
mod sessions;
mod swarm;
mod usage_limits;

pub(crate) use chat_subscriptions::*;
pub(crate) use report::*;
pub use search::{SearchPage, SearchRequest};
pub use sessions::CHAT_ATTACHMENTS_DIR;
pub use swarm::SwarmQuestionStatus;
pub(crate) use swarm::*;
pub use usage_limits::UsageLimit;

#[derive(Clone, Copy)]
pub(crate) struct ChatsDb<'a>(pub(crate) &'a store::Store);

impl std::ops::Deref for ChatsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
