use crate::local::model::{LocalExperiment, LocalProject};
use crate::store::{Store, StoredRun};
use system::error::Result;

#[derive(Debug)]
pub struct NotFound(String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFound {}

pub fn not_found(message: String) -> system::error::Error {
    NotFound(message).into()
}

pub fn resolve_project(store: &Store, project_id: &str) -> Result<LocalProject> {
    store.get_local_project(project_id)?.ok_or_else(|| {
        not_found(format!(
            "Project {project_id} was not found. `orx projects` lists their ids."
        ))
    })
}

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
        return Ok(Some(resolve_project(store, &chat.project_id)?));
    }
    let Some(cwd) = caller.cwd.as_deref() else {
        return Ok(None);
    };
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    Ok(store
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

pub fn resolve_experiment(store: &Store, exp_id: &str) -> Result<LocalExperiment> {
    store.get_local_experiment(exp_id)?.ok_or_else(|| {
        not_found(format!(
            "Experiment {exp_id} was not found. `orx project view` lists their ids."
        ))
    })
}

pub fn resolve_run(store: &Store, run_id: &str) -> Result<StoredRun> {
    crate::local::local_run(store, run_id)?.ok_or_else(|| {
        not_found(format!(
            "Run {run_id} was not found. `orx runs` lists their ids."
        ))
    })
}
