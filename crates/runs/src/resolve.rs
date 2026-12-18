use crate::db::RunsDb;
use api::NotFound;
use compute::StoredRun;
pub use projects::get as resolve_project;
use store::{LocalExperiment, Store};
use system::error::Result;

pub fn not_found(message: String) -> system::error::Error {
    NotFound(message).into()
}

pub fn local_run(store: &Store, run_id: &str) -> Result<Option<StoredRun>> {
    match RunsDb(store).get_run(run_id)? {
        Some(run) => Ok(RunsDb(store)
            .get_local_experiment(&run.experiment_id)?
            .map(|_| run)),
        None => Ok(None),
    }
}

pub fn resolve_experiment(store: &Store, exp_id: &str) -> Result<LocalExperiment> {
    RunsDb(store).get_local_experiment(exp_id)?.ok_or_else(|| {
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

pub fn shown_run(
    owners: store::Owners,
    store: &Store,
    chat: &str,
) -> std::result::Result<String, crate::view::Refusal> {
    use crate::view::Refusal;
    let runs: Vec<String> = RunsDb(store)
        .chat_shown_runs(owners)?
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
