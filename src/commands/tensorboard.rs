//! `orx tensorboard <runId>`: the command that opens a run's TensorBoard logs.

use crate::engine::handle::Handle;
use crate::error::{anyhow, Result};
use crate::jobs::ssh::sh_quote;
use crate::jobs::BackendDescriptor;
use crate::store::{LaunchSpec, Store, StoredRun};

const PORT: u16 = 6006;

pub async fn run(args: crate::TensorboardArgs) -> Result<()> {
    let store = Store::open_for_reading()?;
    let run = crate::local::resolve::resolve_run(&store, &args.run_id)?;
    let launch = store
        .engine_run_state(&run.id)?
        .and_then(|state| state.launch);
    println!("{}", viewer_command(&run, launch.as_ref())?);
    Ok(())
}

/// Where the run's `tensorboard/` directory is: its host (`None` for this machine) and run dir.
fn run_dir(run: &StoredRun, launch: Option<&LaunchSpec>) -> Result<(Option<String>, String)> {
    let containerized = launch.is_some_and(|launch| !launch.options["container"].is_null());
    let engine_dir = |root: &str| {
        let root = root.strip_prefix("~/").unwrap_or(root);
        format!("{root}/runs/{}", run.id)
    };
    Ok(match crate::engine::handle_of(run) {
        Some(Handle::Local { dir } | Handle::Tinker { dir }) => (None, dir),
        Some(Handle::Ssh { host, root }) if !containerized => (Some(host), engine_dir(&root)),
        Some(Handle::Slurm { host, root, .. }) => (Some(host), engine_dir(&root)),
        Some(Handle::Legacy { descriptor }) => legacy_run_dir(&run.id, &descriptor)?,
        None if !crate::engine::is_engine_row(run) => {
            legacy_run_dir(&run.id, &BackendDescriptor::parse(&run.backend_json)?)?
        }
        _ => return Err(refusal()),
    })
}

fn legacy_run_dir(run_id: &str, backend: &BackendDescriptor) -> Result<(Option<String>, String)> {
    Ok(match backend.kind.as_str() {
        "local_job" | "tinker_job" => {
            let dir = crate::jobs::localbox::run_dir(run_id);
            (None, dir.to_string_lossy().into_owned())
        }
        "ssh_job" if backend.ssh_container.is_none() => {
            let (host, dir) = backend.ssh_ref()?;
            (Some(host.into()), dir.into())
        }
        "slurm_job" => (
            Some(backend.slurm_ref()?.0.into()),
            crate::jobs::slurm::run_dir(backend.remote_root.as_deref(), run_id),
        ),
        _ => return Err(refusal()),
    })
}

fn refusal() -> crate::error::Error {
    anyhow!("TensorBoard logs are kept only for local, Slurm, and SSH runs outside a container")
}

fn viewer_command(run: &StoredRun, launch: Option<&LaunchSpec>) -> Result<String> {
    let (host, dir) = run_dir(run, launch)?;
    let Some(host) = host else {
        let logdir = std::path::Path::new(&dir).join("tensorboard");
        return Ok(format!("tensorboard --logdir \"{}\"", logdir.display()));
    };
    let remote = format!(
        "tensorboard --logdir {}/tensorboard --port {PORT}",
        crate::jobs::ssh::shell_path(&dir)
    );
    Ok(format!(
        "ssh -L {PORT}:localhost:{PORT} {} {}\nThen open http://localhost:{PORT}",
        sh_quote(&host),
        sh_quote(&remote)
    ))
}
