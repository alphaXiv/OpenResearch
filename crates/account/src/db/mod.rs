mod announcements;
mod schema;
mod telemetry;
mod ui_state;

pub use telemetry::stage;
pub use ui_state::{
    run_watching, ui_state, unhide_agent, update_ui_state, RunBannerLevel, StoredAgentSelection,
    StoredUiState, UiStateChanges,
};

#[derive(Clone, Copy)]
pub(crate) struct AccountDb<'a>(pub(crate) &'a store::Store);

impl std::ops::Deref for AccountDb<'_> {
    type Target = store::Store;

    fn deref(&self) -> &store::Store {
        self.0
    }
}
