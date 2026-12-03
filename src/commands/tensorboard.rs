use crate::engine::handle::Handle;
use crate::error::{anyhow, Result};
use crate::jobs::ssh::sh_quote;
use crate::jobs::BackendDescriptor;
use crate::store::{LaunchSpec, StoredRun};

const PORT: u16 = 6006;

pub async fn run(args: crate::TensorboardArgs) -> Result<()> {
    let found = crate::plane::local_plane::ApiClient::discover()
        .await?
        .call(
            reqwest::Method::GET,
            &format!("runs/{}/tensorboard", urlencoding::encode(&args.run_id)),
            None,
        )
        .await?;
    let dir = found["dir"].as_str().ok_or_else(|| {
        anyhow!(
            "OpenResearch did not say where run {}'s files are.",
            args.run_id
        )
    })?;
    let Some(host) = found["host"].as_str() else {
        let logdir = std::path::Path::new(dir).join("tensorboard");
        println!("tensorboard --logdir \"{}\"", logdir.display());
        return Ok(());
    };
    let remote = format!(
        "tensorboard --logdir {}/tensorboard --port {PORT}",
        crate::jobs::ssh::shell_path(dir)
    );
    println!(
        "ssh -L {PORT}:localhost:{PORT} {} {}\nThen open http://localhost:{PORT}",
        sh_quote(host),
        sh_quote(&remote)
    );
    Ok(())
}

pub(crate) fn run_dir(
    run: &StoredRun,
    launch: Option<&LaunchSpec>,
) -> Result<Option<(Option<String>, String)>> {
    let containerized = launch.is_some_and(|launch| !launch.options["container"].is_null());
    let engine_dir = |root: &str| {
        let root = root.strip_prefix("~/").unwrap_or(root);
        format!("{root}/runs/{}", run.id)
    };
    Ok(match crate::engine::handle_of(run) {
        Some(Handle::Local { dir } | Handle::Tinker { dir }) => Some((None, dir)),
        Some(Handle::Ssh { host, root }) if !containerized => Some((Some(host), engine_dir(&root))),
        Some(Handle::Slurm { host, root, .. }) => Some((Some(host), engine_dir(&root))),
        Some(Handle::Legacy { descriptor }) => legacy_run_dir(&run.id, &descriptor)?,
        None if !crate::engine::is_engine_row(run) => {
            legacy_run_dir(&run.id, &BackendDescriptor::parse(&run.backend_json)?)?
        }
        _ => None,
    })
}

fn legacy_run_dir(
    run_id: &str,
    backend: &BackendDescriptor,
) -> Result<Option<(Option<String>, String)>> {
    Ok(match backend.kind.as_str() {
        "local_job" | "tinker_job" => {
            let dir = crate::jobs::localbox::run_dir(run_id);
            Some((None, dir.to_string_lossy().into_owned()))
        }
        "ssh_job" if backend.ssh_container.is_none() => {
            let (host, dir) = backend.ssh_ref()?;
            Some((Some(host.into()), dir.into()))
        }
        "slurm_job" => Some((
            Some(backend.slurm_ref()?.0.into()),
            crate::jobs::slurm::run_dir(backend.remote_root.as_deref(), run_id),
        )),
        _ => None,
    })
}
