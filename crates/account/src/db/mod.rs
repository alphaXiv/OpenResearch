mod telemetry;
mod ui_state;

#[derive(Clone, Copy)]
pub struct AccountDb<'a>(pub &'a store::Store);

impl std::ops::Deref for AccountDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
