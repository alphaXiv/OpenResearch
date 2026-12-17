mod telemetry;
mod ui_state;

pub use telemetry::stage;

#[derive(Clone, Copy)]
pub(crate) struct AccountDb<'a>(pub(crate) &'a store::Store);

impl std::ops::Deref for AccountDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
