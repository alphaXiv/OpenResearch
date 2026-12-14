use crate::engine::handle::Handle;
use crate::error::Result;
use crate::jobs::BackendDescriptor;
use crate::store::StoredRun;
use orx_compute::api::LaunchSpec;

#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[schemars(rename = "TensorboardDir")]
pub struct RunDir {
    pub host: Option<String>,
    pub dir: String,
}

pub fn run_dir(run: &StoredRun, launch: Option<&LaunchSpec>) -> Result<Option<RunDir>> {
    let containerized = launch.is_some_and(|launch| !launch.options["container"].is_null());
    let engine_dir = |root: &str| {
        let root = root.strip_prefix("~/").unwrap_or(root);
        format!("{root}/runs/{}", run.id)
    };
    Ok(match crate::engine::handle_of(run) {
        Some(Handle::Local { dir } | Handle::Tinker { dir }) => Some(RunDir { host: None, dir }),
        Some(Handle::Ssh { host, root }) if !containerized => Some(RunDir {
            host: Some(host),
            dir: engine_dir(&root),
        }),
        Some(Handle::Slurm { host, root, .. }) => Some(RunDir {
            host: Some(host),
            dir: engine_dir(&root),
        }),
        Some(Handle::Legacy { descriptor }) => legacy_run_dir(&run.id, &descriptor)?,
        None if !crate::engine::is_engine_row(run) => {
            legacy_run_dir(&run.id, &BackendDescriptor::from_value(&run.backend_json)?)?
        }
        _ => None,
    })
}

fn legacy_run_dir(run_id: &str, backend: &BackendDescriptor) -> Result<Option<RunDir>> {
    Ok(Some(match backend.kind.as_str() {
        "local_job" | "tinker_job" => RunDir {
            host: None,
            dir: crate::jobs::localbox::run_dir(run_id)
                .to_string_lossy()
                .into_owned(),
        },
        "ssh_job" if backend.ssh_container.is_none() => {
            let (host, dir) = backend.ssh_ref()?;
            RunDir {
                host: Some(host.into()),
                dir: dir.into(),
            }
        }
        "slurm_job" => RunDir {
            host: Some(backend.slurm_ref()?.0.into()),
            dir: crate::jobs::slurm::run_dir(backend.remote_root.as_deref(), run_id),
        },
        _ => return Ok(None),
    }))
}
