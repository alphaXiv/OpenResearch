use crate::commands::up::caller::Caller;
use crate::error::Result;
use crate::local::model::LocalProject;
use crate::store::Store;

pub use orx_projects::resolve::*;

pub fn current_project(store: &Store, caller: &Caller) -> Result<Option<LocalProject>> {
    orx_projects::resolve::current_project(
        store,
        caller.chat_session_id.as_deref(),
        caller.cwd.as_deref(),
    )
}
