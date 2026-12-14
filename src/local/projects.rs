use std::path::Path;

use crate::store::Store;

pub use orx_projects::projects::*;

pub fn recover_project_moves(store: &Store) {
    orx_projects::projects::recover_project_moves(store, &relocate_opencode_sessions);
}

pub fn relocate_opencode_sessions(from: &Path, to: &Path) {
    use super::native_store::{opencode_db, opencode_relocation, NativeStore};
    for database in [
        opencode_db(NativeStore::Isolated),
        opencode_db(NativeStore::Legacy),
    ] {
        let relocated = opencode_relocation(&database, |path| {
            path.strip_prefix(from)
                .map(|rest| to.join(rest))
                .unwrap_or_else(|_| path.to_path_buf())
        })
        .and_then(|changes| changes.map_or(Ok(()), super::native_store::OpenCodeRelocation::apply));
        if let Err(error) = relocated {
            eprintln!(
                "orx: {} still names {} for this chat: {error}",
                database.display(),
                from.display()
            );
        }
    }
}
