use api::NotFound;
use store::{LocalExperiment, LocalProject, Store, StoredRun};
use system::error::Result;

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

pub fn local_run(store: &Store, run_id: &str) -> Result<Option<StoredRun>> {
    match store.get_run(run_id)? {
        Some(run) => Ok(store.get_local_experiment(&run.experiment_id)?.map(|_| run)),
        None => Ok(None),
    }
}

pub fn resolve_experiment(store: &Store, exp_id: &str) -> Result<LocalExperiment> {
    store.get_local_experiment(exp_id)?.ok_or_else(|| {
        not_found(format!(
            "Experiment {exp_id} was not found. `orx project view` lists their ids."
        ))
    })
}

pub fn resolve_run(store: &Store, run_id: &str) -> Result<StoredRun> {
    local_run(store, run_id)?.ok_or_else(|| {
        not_found(format!(
            "Run {run_id} was not found. `orx runs` lists their ids."
        ))
    })
}
