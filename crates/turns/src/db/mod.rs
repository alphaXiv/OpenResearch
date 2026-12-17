mod acp;
mod sessions;
mod swarm;
mod telemetry;
mod turns;

pub use acp::*;
pub use telemetry::*;
pub use turns::*;

#[derive(Clone, Copy)]
pub(crate) struct TurnsDb<'a>(pub(crate) &'a store::Store);

impl std::ops::Deref for TurnsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
