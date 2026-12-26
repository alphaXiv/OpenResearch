mod artifacts;
mod chat_runs;
mod collections;
mod costs;
mod experiments;
mod flags;
mod notices;
mod research;
mod rows;
mod runs;
mod schema;
mod tables;
mod watch;

pub use artifacts::*;
pub use chat_runs::*;
pub use collections::*;
pub use costs::*;
pub(crate) use experiments::experiments_written;
pub use experiments::{experiments, experiments_may_differ_since};
pub use flags::*;
pub use notices::*;
pub use research::*;
pub use runs::*;
pub use tables::{chat_has_active_run, count_active_runs, project_counts, RunTables};
pub use watch::*;

#[derive(Clone, Copy)]
pub struct RunsDb<'a>(pub &'a store::Store);

impl std::ops::Deref for RunsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
