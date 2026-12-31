mod hosts;
mod schema;

pub use hosts::*;

#[derive(Clone, Copy)]
pub struct HostsDb<'a>(pub &'a store::Store);

impl std::ops::Deref for HostsDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
