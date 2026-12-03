use crate::error::Result;
use crate::local::model::{LocalExperiment, LocalProject};
use crate::store::{Store, StoredRun};

#[derive(Debug)]
pub struct NotFound(String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFound {}

pub fn resolve_project(store: &Store, project_id: &str) -> Result<LocalProject> {
    store.get_local_project(project_id)?.ok_or_else(|| {
        NotFound(format!(
            "Project {project_id} was not found. `orx projects` lists their ids."
        ))
        .into()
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
    let cwd = caller.cwd()?;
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

pub(crate) fn shown_run(
    store: &Store,
    caller: &crate::commands::up::caller::Caller,
) -> std::result::Result<String, crate::engine::view::Refusal> {
    use crate::engine::view::Refusal;
    let chat = caller.chat_session_id.as_deref().ok_or_else(|| {
        Refusal::Invalid(
            "Pass a run id: `orx exp view show RUN`. Find run ids with `orx runs <projectId>`."
                .into(),
        )
    })?;
    let runs: Vec<String> = store
        .chat_shown_runs()?
        .into_iter()
        .filter(|shown| shown.session_id == chat)
        .map(|shown| shown.run.id)
        .collect();
    match runs.as_slice() {
        [shown] => Ok(shown.clone()),
        [] => Err(Refusal::Missing(
            "No run is shown in this chat. Pass its id with `orx exp view show RUN`.".into(),
        )),
        _ => Err(Refusal::Invalid(format!(
            "This chat shows several runs: {}. Choose one with `orx exp view show RUN`.",
            runs.join(", ")
        ))),
    }
}

pub fn resolve_experiment(store: &Store, exp_id: &str) -> Result<LocalExperiment> {
    store.get_local_experiment(exp_id)?.ok_or_else(|| {
        NotFound(format!(
            "Experiment {exp_id} was not found in the orx store at {}. Find local experiment ids with `orx project view`.",
            store.data_dir().display()
        ))
        .into()
    })
}

pub fn resolve_run(store: &Store, run_id: &str) -> Result<StoredRun> {
    crate::local::local_run(store, run_id)?.ok_or_else(|| {
        NotFound(format!(
            "Run {run_id} was not found in the orx store at {}. Find local run ids with `orx runs`.",
            store.data_dir().display()
        ))
        .into()
    })
}
