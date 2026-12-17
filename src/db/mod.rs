mod cascade;
mod ui_state;

pub use ui_state::*;

#[derive(Clone, Copy)]
pub struct AppDb<'a>(pub &'a store::Store);

impl std::ops::Deref for AppDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
