use crate::error::{Context, Result};
use crate::store::RunStoreExt;
use orx_compute::config::RUN_ID_ENV;

pub fn saved_project_env(
    store: &crate::store::Store,
    project_id: &str,
) -> Result<std::collections::HashMap<String, String>> {
    Ok(merge_saved_env(store.project_env(project_id)?))
}

pub fn merge_saved_env(
    project_vars: Vec<crate::store::ProjectEnvVar>,
) -> std::collections::HashMap<String, String> {
    orx_compute::config::merge_saved_env(project_vars.into_iter().map(|var| (var.key, var.value)))
}

pub fn saved_run_env(
    run: &crate::store::StoredRun,
) -> Result<std::collections::HashMap<String, String>> {
    crate::store::Store::open()
        .and_then(|store| saved_project_env(&store, &run.project_id))
        .with_context(|| {
            format!(
                "Couldn't read project {}'s environment for run {}.",
                run.project_id, run.id
            )
        })
}

pub fn run_env(run: &crate::store::StoredRun) -> Result<orx_compute::api::RunEnv> {
    let saved = saved_run_env(run)?;
    let context = run_context_env(run, &saved);
    Ok(orx_compute::api::RunEnv { saved, context })
}

const EXPERIMENT_ENV: &str = "ORX_EXPERIMENT";
const EXPERIMENT_TITLE_ENV: &str = "ORX_EXPERIMENT_TITLE";
const PARENT_EXPERIMENT_ENV: &str = "ORX_PARENT_EXPERIMENT";
const COMMIT_ENV: &str = "ORX_COMMIT";

pub fn run_context_env(
    run: &crate::store::StoredRun,
    saved: &std::collections::HashMap<String, String>,
) -> Vec<(String, String)> {
    use orx_compute::trackio::PROJECT;

    let mut env = vec![(RUN_ID_ENV.to_string(), run.id.clone())];
    let trackio_project = saved.get(PROJECT);
    env.extend(trackio_project.map(|project| (PROJECT.to_string(), project.clone())));
    match stored_run_context(run, trackio_project.is_none()) {
        Ok(context) => env.extend(context),
        Err(error) => {
            eprintln!(
                "warning: could not read run {}'s experiment for its environment: {error}",
                run.id
            )
        }
    }
    env
}

fn stored_run_context(
    run: &crate::store::StoredRun,
    needs_trackio_project: bool,
) -> Result<Vec<(String, String)>> {
    let store = crate::store::Store::open()?;
    let mut env = Vec::new();
    if let Some(experiment) = store.get_local_experiment(&run.experiment_id)? {
        let parent = match &experiment.parent_experiment_id {
            Some(id) => store.get_local_experiment(id)?,
            None => None,
        };
        if let Some(parent) = parent {
            env.push((PARENT_EXPERIMENT_ENV.to_string(), parent.slug));
        }
        if let Some(title) = experiment.title.filter(|title| !title.trim().is_empty()) {
            env.push((EXPERIMENT_TITLE_ENV.to_string(), title));
        }
        env.push((EXPERIMENT_ENV.to_string(), experiment.slug));
    }
    if let Some(commit) = run.commit_sha.as_ref().filter(|sha| !sha.is_empty()) {
        env.push((COMMIT_ENV.to_string(), commit.clone()));
    }
    if needs_trackio_project {
        if let Some(project) = store.get_local_project(&run.project_id)? {
            env.push((orx_compute::trackio::PROJECT.to_string(), project.slug));
        }
    }
    Ok(env)
}
