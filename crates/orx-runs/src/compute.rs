use crate::store::RunStoreExt;

use std::path::Path;
use std::process::Stdio;

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

use crate::error::{anyhow, Result};
use crate::store::model::{LocalExperiment, LocalProject};
use crate::store::Store;
pub use orx_compute::source::*;

pub fn create_snapshot(
    project: &LocalProject,
    experiment: &LocalExperiment,
    include_ray_package: bool,
) -> Result<SourceSnapshot> {
    let repo = Path::new(&project.repo_path);
    let revision = orx_projects::git::local_head_sha(repo, &experiment.branch_name)?;
    let dir = crate::store::data_dir().join("source-snapshots");
    prepare_snapshot_dir(&dir)?;

    let nonce = uuid::Uuid::new_v4();
    let tar_tmp = dir.join(format!(".{nonce}.tar"));
    archive(repo, &revision, "tar", &tar_tmp)?;
    let (digest, size) = digest_file(&tar_tmp)?;
    let path = dir.join(format!("{digest}.tar"));
    install_content_addressed(&tar_tmp, &path, &digest, size)?;

    let ray_package = if include_ray_package {
        let zip_tmp = dir.join(format!(".{nonce}.zip"));
        archive(repo, &revision, "zip", &zip_tmp)?;
        let (zip_digest, zip_size) = digest_file(&zip_tmp)?;
        let zip_path = dir.join(format!("{zip_digest}.zip"));
        install_content_addressed(&zip_tmp, &zip_path, &zip_digest, zip_size)?;
        Some((zip_digest, zip_path))
    } else {
        None
    };

    Ok(SourceSnapshot {
        revision,
        digest,
        size,
        path,
        ray_package,
    })
}

fn archive(repo: &Path, revision: &str, format: &str, destination: &Path) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(destination)?;
    let output = orx_projects::git::git_command()
        .current_dir(repo)
        // Snapshots carry committed blob bytes; Git for Windows' system autocrlf would add CRs.
        .args(["-c", "core.autocrlf=false", "-c", "core.eol=lf"])
        .args(["archive", &format!("--format={format}"), revision])
        .stdout(Stdio::from(file))
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| anyhow!("Could not run git archive: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let _ = std::fs::remove_file(destination);
    Err(anyhow!(
        "git archive failed for {}: {}",
        revision,
        orx_projects::git::failure_detail(&output)
    ))
}

fn prepare_snapshot_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let metadata = std::fs::metadata(path)?;
        // SAFETY: geteuid takes no arguments, cannot fail and touches no memory.
        if !metadata.file_type().is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(anyhow!(
                "Source snapshot directory {} is not owned by the current user.",
                path.display()
            ));
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn install_content_addressed(
    source: &Path,
    destination: &Path,
    expected_digest: &str,
    expected_size: u64,
) -> Result<()> {
    if destination.exists() {
        let (digest, size) = digest_file(destination)?;
        if digest == expected_digest && size == expected_size {
            std::fs::remove_file(source)?;
            restrict_snapshot_file(destination)?;
            return Ok(());
        }
        std::fs::remove_file(destination)?;
    }
    match std::fs::rename(source, destination) {
        Ok(()) => restrict_snapshot_file(destination),
        Err(_err) if destination.exists() => {
            let (digest, size) = digest_file(destination)?;
            std::fs::remove_file(source)?;
            if digest == expected_digest && size == expected_size {
                restrict_snapshot_file(destination)
            } else {
                Err(anyhow!(
                    "Cached source snapshot {} failed its digest check.",
                    destination.display()
                ))
            }
        }
        Err(err) => Err(err.into()),
    }
}

fn restrict_snapshot_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

async fn stage_snapshot(
    project: &LocalProject,
    experiment: &LocalExperiment,
    include_ray_package: bool,
) -> Result<SourceSnapshot> {
    let project = project.clone();
    let experiment = experiment.clone();
    tokio::task::spawn_blocking(move || create_snapshot(&project, &experiment, include_ray_package))
        .await
        .map_err(|error| anyhow!("source snapshot task failed: {error}"))?
}

pub struct RunRequest {
    pub spec: orx_compute::api::RunSpec,
    pub force: bool,
    pub chat_session_id: Option<String>,
    pub agent_origin: Option<String>,
    pub identity: Box<dyn FnOnce() -> Result<Option<crate::store::InvocationIdentity>> + Send>,
}

pub struct Submission {
    pub run_id: String,
    pub experiment: LocalExperiment,
    pub source: SourceSnapshot,
    pub command: String,
    pub launch: orx_compute::api::LaunchSpec,
    pub monitor_config: Option<serde_json::Value>,
    pub telemetry_report: Option<serde_json::Value>,
}

pub async fn submit<F, Fut>(request: RunRequest, insert: F) -> Result<String>
where
    F: FnOnce(Submission) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let RunRequest {
        spec,
        force,
        chat_session_id,
        agent_origin,
        identity,
    } = request;
    validate_run_args(&spec)?;
    let backend_id = spec.backend.as_deref().unwrap_or("local");
    let backend = backend(backend_id)?;
    let store = Store::open()?;
    let preflight = backend.preflight(&spec).await?;
    if !preflight.ready {
        return Err(anyhow!(
            "{}",
            preflight
                .detail
                .filter(|detail| !detail.trim().is_empty())
                .unwrap_or_else(|| "Compute backend is not ready.".to_string())
        ));
    }
    let artifacts_lock = store.run_artifacts_lock()?;
    let deadline = std::time::Instant::now() + crate::store::RUN_ARTIFACTS_WAIT;
    let _artifacts_guard = loop {
        match artifacts_lock.try_read() {
            Ok(guard) => break guard,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(crate::store::RUN_ARTIFACTS_POLL).await;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Err(anyhow!("Run artifacts are busy; retry the run submission."))
            }
            Err(error) => return Err(error.into()),
        }
    };
    let experiment = store
        .get_local_experiment(&spec.experiment_id)?
        .ok_or_else(|| anyhow!("Local experiment {} not found.", spec.experiment_id))?;
    let project = store
        .get_local_project(&experiment.project_id)?
        .ok_or_else(|| anyhow!("Local project {} not found.", experiment.project_id))?;
    let command =
        crate::experiments::effective_run_command(&experiment, project.run_command.as_deref())
            .ok_or_else(|| anyhow!("{}", crate::invocation::no_run_command(&project.id)))?
            .to_string();
    let source = stage_snapshot(&project, &experiment, backend.ray_package()).await?;
    let run_id = uuid::Uuid::new_v4().to_string();
    let launch = backend.prepare(&spec, &source, &run_id, &command).await?;

    let chat_harness = match &chat_session_id {
        Some(session) => store.get_chat_session(session)?.map(|chat| chat.harness),
        None => None,
    };
    let identity = identity()?;
    let report = (backend_id != "openresearch")
        .then(|| {
            orx_account::telemetry::pending_event_payload(
                "experiment_finished",
                run_attribution(identity.as_ref(), chat_harness, agent_origin.as_deref()),
            )
        })
        .flatten()
        .map(|(_, payload)| payload);

    let dir = crate::store::data_dir().join("submission-locks");
    std::fs::create_dir_all(&dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join(&experiment.id))?;
    let mut lock = fd_lock::RwLock::new(file);
    let _guard = lock.write()?;
    if !force {
        if let Some(run) = store
            .list_runs_by_experiment(&experiment.id)?
            .into_iter()
            .find(|run| !crate::store::is_terminal_status(&run.status))
        {
            return Err(anyhow!(
                "Run {} is already in flight for this experiment ({}). Wait for it with \
                 `orx exp wait {exp}`; cancel it with `orx exp cancel {exp}` only if it \
                 should stop, or pass --force to launch anyway.",
                run.id,
                run.status,
                exp = experiment.id
            ));
        }
    }
    let settings = store.experiment_monitor_settings(&experiment.id)?;
    let has_time_limit = launch.options["timeout_seconds"]
        .as_i64()
        .is_some_and(|seconds| seconds > 0);
    let monitor_config =
        crate::engine::rules::freeze(&experiment.id, settings.as_ref(), has_time_limit)?;
    let branch = experiment.branch_name.clone();
    insert(Submission {
        run_id: run_id.clone(),
        experiment,
        source,
        command,
        launch,
        monitor_config,
        telemetry_report: report,
    })
    .await?;
    if project.github_enabled() {
        if let Err(error) = orx_projects::git::spawn_branch_publication(
            Path::new(&project.repo_path),
            &branch,
            &project.github_owner,
            &project.github_repo,
        ) {
            eprintln!(
                "GitHub sync could not start; compute is already running from the source snapshot: {error}"
            );
        }
    }
    Ok(run_id)
}

fn run_attribution(
    identity: Option<&crate::store::InvocationIdentity>,
    chat_harness: Option<String>,
    agent_origin: Option<&str>,
) -> serde_json::Value {
    let identity = identity.filter(|identity| {
        chat_harness
            .as_ref()
            .is_none_or(|harness| *harness == identity.harness)
    });
    let (harness, model, provider, attribution, reason) = match (identity, chat_harness) {
        (Some(identity), _) => (
            Some(identity.harness.clone()),
            Some(identity.model.clone()),
            identity.provider.clone(),
            "exact",
            None,
        ),
        (None, Some(harness)) => (
            Some(harness),
            None,
            None,
            "unresolved",
            Some("invoker_not_linked"),
        ),
        // The origin can arrive over HTTP: only the known marker labels reach telemetry.
        (None, None) => match agent_origin.filter(|origin| {
            ["claude-code", "codex", "opencode", "cursor", "unknown"].contains(origin)
        }) {
            Some(origin) => (
                Some(origin.to_string()).filter(|origin| origin != "unknown"),
                None,
                None,
                "unresolved",
                Some("external_agent"),
            ),
            None => (None, None, None, "manual", None),
        },
    };
    serde_json::json!({
        "harness": harness,
        "model": model,
        "provider": provider,
        "attribution": attribution,
        "attributionReason": reason,
        "status": "failed",
    })
}

struct ProjectRepo(std::path::PathBuf);

impl orx_compute::api::Repo for ProjectRepo {
    fn file_at(&self, revision: &str, path: &str) -> Result<String> {
        orx_projects::git::file_at(&self.0, revision, path)
    }
}

pub fn run_spec(args: &crate::launch::ExpRunArgs) -> Result<orx_compute::api::RunSpec> {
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

pub fn run_request(args: crate::launch::ExpRunArgs) -> Result<RunRequest> {
    let spec = run_spec(&args)?;
    Ok(RunRequest {
        spec,
        force: args.force,
        chat_session_id: args.chat_session_id.clone(),
        agent_origin: args.agent_origin.clone(),
        identity: Box::new(move || args.invocation_identity()),
    })
}

pub fn apply_compute_default(
    store: &Store,
    project_id: &str,
    backend: &mut Option<String>,
    flavor: &mut Option<String>,
) -> Result<()> {
    let (b, f) = resolve_compute_default(
        backend.take(),
        flavor.take(),
        orx_projects::projects::compute_default(store, project_id)?.map(|target| target.value),
    );
    *backend = b;
    *flavor = f;
    Ok(())
}

fn resolve_compute_default(
    explicit_backend: Option<String>,
    explicit_flavor: Option<String>,
    default: Option<(String, Option<String>)>,
) -> (Option<String>, Option<String>) {
    let Some((default_backend, default_flavor)) = default else {
        return (explicit_backend, explicit_flavor);
    };
    let backend = explicit_backend.unwrap_or_else(|| default_backend.clone());
    let flavor = explicit_flavor.or_else(|| {
        if backend == default_backend {
            default_flavor
        } else {
            None
        }
    });
    (Some(backend), flavor)
}

pub fn validate_compute_default(backend: &str, flavor: Option<&str>) -> Result<()> {
    if !BACKENDS.contains(&backend) {
        return Err(anyhow!(
            "Unknown backend '{backend}'. Valid backends: {}.",
            BACKENDS.join(", ")
        ));
    }
    if flavor.is_some_and(|f| !f.is_empty()) && !FLAVORED_BACKENDS.contains(&backend) {
        return Err(anyhow!(
            "Backend '{backend}' does not take a flavor (flavors apply to {}).",
            FLAVORED_BACKENDS.join(", ")
        ));
    }
    Ok(())
}
