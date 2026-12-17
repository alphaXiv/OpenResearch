use projects::db::ProjectsDb;
use store::LocalProject;
use store::Store;
use system::error::Result;

pub const CURRENT_PROJECT: &str = "current";

pub fn current_project(
    store: &Store,
    caller: &crate::commands::up::caller::Caller,
) -> Result<Option<LocalProject>> {
    let chat = caller
        .chat_session_id
        .as_deref()
        .map(|id| store.get_chat_session(id))
        .transpose()?
        .flatten();
    if let Some(chat) = chat {
        return Ok(Some(runs::resolve::resolve_project(
            store,
            &chat.project_id,
        )?));
    }
    let Some(cwd) = caller.cwd.as_deref() else {
        return Ok(None);
    };
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    Ok(ProjectsDb(store)
        .list_local_projects()?
        .into_iter()
        .filter_map(|project| {
            let root = std::path::Path::new(&project.repo_path);
            let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            cwd.starts_with(&root)
                .then(|| (root.components().count(), project))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, project)| project))
}

pub const SHOWN_RUN: &str = "shown";
