use crate::store::Store;

pub use orx_agents::native_store::relocate_opencode_sessions;
pub use orx_projects::projects::*;

pub fn recover_project_moves(store: &Store) {
    orx_projects::projects::recover_project_moves(store, &relocate_opencode_sessions);
}
