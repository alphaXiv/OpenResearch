use crate::store::StoreExt;

use crate::error::Result;
use crate::store::Store;
pub use orx_runs::compute::*;

struct ProjectRepo(std::path::PathBuf);

impl orx_compute::api::Repo for ProjectRepo {
    fn file_at(&self, revision: &str, path: &str) -> Result<String> {
        orx_projects::git::file_at(&self.0, revision, path)
    }
}

pub fn run_spec(args: &crate::ExpRunArgs) -> Result<orx_compute::api::RunSpec> {
    let store = Store::open()?;
    let experiment = store.get_local_experiment(&args.exp_id)?;
    let settings = match &experiment {
        Some(experiment) => store.project_settings(&experiment.project_id)?,
        None => Default::default(),
    };
    let project = match &experiment {
        Some(experiment) => store.get_local_project(&experiment.project_id)?,
        None => None,
    };
    Ok(orx_compute::api::RunSpec {
        experiment_id: args.exp_id.clone(),
        project_id: experiment.map(|experiment| experiment.project_id),
        repo: project.map(|project| {
            std::sync::Arc::new(ProjectRepo(project.repo_path.into()))
                as std::sync::Arc<dyn orx_compute::api::Repo>
        }),
        slurm_account: settings.slurm.account,
        slurm_partition: settings.slurm.partition,
        slurm_qos: settings.slurm.qos,
        k8s_namespace: settings.k8s_namespace,
        backend: args.backend.clone(),
        flavor: args.flavor.clone(),
        org: args.org.clone(),
        host: args.host.clone(),
        container: args.container.clone(),
        no_container: args.no_container,
        manifest: args.manifest.clone(),
        image: args.image.clone(),
        timeout: args.timeout.clone(),
        cpus: args.cpus,
        mem: args.mem.clone(),
        partition: args.partition.clone(),
        qos: args.qos.clone(),
        nodelist: args.nodelist.clone(),
        constraint: args.constraint.clone(),
        exclude: args.exclude.clone(),
        sbatch_args: args.sbatch_args.clone(),
        disk: args.disk,
        provider: args.provider.clone(),
        caller_python_overrides: args.caller_python_overrides.clone(),
    })
}

pub fn run_request(args: crate::ExpRunArgs) -> Result<RunRequest> {
    let spec = run_spec(&args)?;
    Ok(RunRequest {
        spec,
        force: args.force,
        chat_session_id: args.chat_session_id.clone(),
        agent_origin: args.agent_origin.clone(),
        identity: Box::new(move || args.invocation_identity()),
    })
}
