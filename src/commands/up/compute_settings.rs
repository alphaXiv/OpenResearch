use super::*;
pub(super) use compute::commands::mask_token;
use compute::commands::{ProjectCompute, ProjectRef};
use projects::db::ProjectsDb;
use remote::db::HostsDb;
use runs::db::RunsDb;

pub(super) async fn record_ssh_host_test(test: &SshHostTest) {
    let record = test.clone();
    if let Err(e) =
        tokio::task::spawn_blocking(move || HostsDb(&Store::open()?).save_host_test(&record))
            .await
            .map_err(|e| anyhow!("ssh task failed: {e}"))
            .and_then(|r| r)
    {
        eprintln!("orx up: could not record ssh test for {}: {e}", test.host);
    }
}

fn requested_project(
    caller: &caller::Caller,
    id: Option<&str>,
) -> std::result::Result<Option<(Store, store::LocalProject)>, ApiError> {
    let Some(id) = id else {
        return Ok(None);
    };
    let store = Store::open()?;
    let project = if id == crate::local::resolve::CURRENT_PROJECT {
        crate::local::resolve::current_project(&store, caller)?
    } else {
        Some(::runs::resolve::resolve_project(&store, id)?)
    };
    Ok(project.map(|project| (store, project)))
}

fn project_compute(store: &Store, project: &store::LocalProject) -> Result<ProjectCompute> {
    let own = ProjectsDb(store).project_settings(&project.id)?;
    Ok(ProjectCompute {
        project_default: own.compute,
        project_slurm: own.slurm,
        project_k8s_namespace: own.k8s_namespace,
        project: ProjectRef {
            id: project.id.clone(),
            name: project.name.clone(),
        },
    })
}

pub(super) fn requested_project_compute(
    caller: &caller::Caller,
    id: Option<&str>,
) -> std::result::Result<Option<ProjectCompute>, ApiError> {
    let Some((store, project)) = requested_project(caller, id)? else {
        return Ok(None);
    };
    Ok(Some(project_compute(&store, &project)?))
}

pub(super) fn set_project_compute(
    caller: &caller::Caller,
    id: Option<&str>,
    target: Option<store::ComputeDefault>,
) -> std::result::Result<Option<ProjectCompute>, ApiError> {
    let Some((store, project)) = requested_project(caller, id)? else {
        return Ok(None);
    };
    ProjectsDb(&store)
        .update_project_settings(&project.id, |settings| settings.compute = target)?;
    Ok(Some(project_compute(&store, &project)?))
}

pub(super) fn live_runs(backend: &str) -> Result<Vec<compute::commands::gpus::LiveRun>> {
    let store = Store::open()?;
    let mut runs = Vec::new();
    for run in RunsDb(&store).list_active_runs()? {
        let launch = RunsDb(&store)
            .engine_run_state(&run.id)?
            .and_then(|state| state.launch)
            .filter(|launch| launch.kind == backend);
        let Some(launch) = launch else {
            continue;
        };
        runs.push(compute::commands::gpus::LiveRun {
            handle: compute::handle::handle_of(&run),
            id: run.id,
            flavor: launch.options["flavor"].as_str().map(str::to_owned),
        });
    }
    Ok(runs)
}
