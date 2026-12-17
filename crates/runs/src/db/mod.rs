mod artifacts;
mod chat_runs;
mod collections;
mod costs;
mod experiments;
mod flags;
mod notices;
mod runs;
mod watch;

pub use artifacts::*;
pub use chat_runs::*;
pub use collections::*;
pub use costs::*;
pub use experiments::*;
pub use flags::*;
pub use notices::*;
pub use runs::*;
pub use watch::*;

#[derive(Clone, Copy)]
pub struct RunsDb<'a>(pub &'a store::Store);

impl std::ops::Deref for RunsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
