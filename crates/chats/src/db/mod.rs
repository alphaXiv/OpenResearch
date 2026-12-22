mod cascade;
mod chat_subscriptions;
mod history;
mod messages;
mod report;
mod research;
mod schema;
mod search;
mod sessions;
mod swarm;
mod swarm_rows;
mod tables;
mod usage_limits;

pub(crate) use chat_subscriptions::*;
pub(crate) use history::*;
pub(crate) use report::*;
pub(crate) use research::*;
pub use search::{SearchPage, SearchRequest};
pub use sessions::CHAT_ATTACHMENTS_DIR;
pub use swarm::SwarmQuestionStatus;
pub(crate) use swarm::*;
pub use swarm_rows::SwarmStatus;
pub(crate) use swarm_rows::*;
pub use tables::ChatTables;
pub(crate) use tables::{load_session, load_sessions, top_level_chat, ChatRow, ChatStore};
pub use usage_limits::UsageLimit;

#[derive(Clone, Copy)]
pub(crate) struct ChatsDb<'a>(pub(crate) &'a store::Store);

impl std::ops::Deref for ChatsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
