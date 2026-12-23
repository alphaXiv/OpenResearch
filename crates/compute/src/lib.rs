pub mod adapters;
pub mod backend;
pub mod commands;
pub mod handle;
pub mod jobs;
pub mod prepare;
mod run;
pub mod ssh_identity;
pub mod trackio;

pub use run::{
    public_backend, Contact, EngineRunState, LaunchSpec, NotifyCursor, Phase, StoredRun,
    SubmissionFence, SubmitterIdentity,
};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

use async_trait::async_trait;

use crate::jobs::BackendDescriptor;
use backend::{Capabilities, ComputeBackend, LocalExperiment, LocalProject, Preflight, RunSpec};
use system::error::{anyhow, Result};

pub const BACKENDS: &[&str] = &[
    "local",
    "tinker",
    "hf",
    "modal",
    "k8s",
    "ssh",
    "slurm",
    "ray",
    "vercel",
    "openresearch",
];

pub const FLAVORED_BACKENDS: &[&str] = &["hf", "modal", "slurm", "ray", "vercel", "openresearch"];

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

pub const RUN_ID_ENV: &str = "ORX_RUN_ID";

static LABELS: std::sync::LazyLock<HashMap<String, String>> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../ui/messages/en.json"))
        .expect("English message catalog")
});

pub fn label(key: &str) -> &'static str {
    &LABELS[key]
}

fn launch_env(intent: &backend::RunIntent) -> Result<HashMap<String, String>> {
    let run = &intent.run;
    let mut env = (intent.env.saved)(run)?;
    let context = (intent.env.context)(run, &env);
    env.extend(context);
    if let Ok(token) = crate::jobs::huggingface::resolve_token() {
        env.entry("HF_TOKEN".to_string()).or_insert(token);
    }
    Ok(env)
}

#[derive(Debug, Clone)]
pub struct Source {
    pub revision: String,
    archive: Option<SourceArchive>,
}

#[derive(Debug, Clone)]
pub struct SourceArchive {
    pub digest: String,
    pub size: u64,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy)]
enum Delivery {
    Git,
    Tar,
    RayPackage,
}

impl Source {
    fn create(
        project: &LocalProject,
        experiment: &LocalExperiment,
        delivery: Delivery,
    ) -> Result<Self> {
        let repo = Path::new(&project.repo_path);
        let revision = system::git::local_head_sha(repo, &experiment.branch_name)?;
        let archive = match delivery {
            Delivery::Git => None,
            Delivery::Tar => Some(SourceArchive::create(repo, &revision, "tar")?),
            Delivery::RayPackage => Some(SourceArchive::create(repo, &revision, "zip")?),
        };
        Ok(Self { revision, archive })
    }

    pub fn archive(&self) -> Result<&SourceArchive> {
        self.archive
            .as_ref()
            .ok_or_else(|| anyhow!("This backend's source archive was not created."))
    }

    pub fn tar(&self) -> Option<&SourceArchive> {
        self.archive
            .as_ref()
            .filter(|archive| archive.path.extension().is_some_and(|kind| kind == "tar"))
    }
}

impl SourceArchive {
    fn create(repo: &Path, revision: &str, format: &str) -> Result<Self> {
        let dir = system::paths::data_dir().join("source-snapshots");
        prepare_snapshot_dir(&dir)?;

        let staged = dir.join(format!(".{}.{format}", uuid::Uuid::new_v4()));
        archive(repo, revision, format, &staged)?;
        let (digest, size) = system::paths::digest_file(&staged)?;
        let path = dir.join(format!("{digest}.{format}"));
        install_content_addressed(&staged, &path, &digest, size)?;
        Ok(Self { digest, size, path })
    }

    pub fn apply_to_descriptor(&self, descriptor: &mut BackendDescriptor) {
        descriptor.source_digest = Some(self.digest.clone());
        descriptor.source_path = Some(self.path.to_string_lossy().into_owned());
        descriptor.source_size = Some(self.size);
    }

    pub fn from_run(run: &StoredRun, descriptor: &BackendDescriptor) -> Result<Self> {
        let digest = descriptor
            .source_digest
            .clone()
            .ok_or_else(|| anyhow!("Run {} has no recorded source digest.", run.id))?;
        let recorded_path = descriptor
            .source_path
            .as_deref()
            .map(PathBuf::from)
            .ok_or_else(|| anyhow!("Run {} has no recorded source archive.", run.id))?;
        let path = if recorded_path.is_file() {
            recorded_path
        } else {
            system::paths::data_dir()
                .join("source-snapshots")
                .join(format!("{digest}.tar"))
        };
        if !path.is_file() {
            return Err(anyhow!(
                "Run {} source archive is missing at {}.",
                run.id,
                path.display()
            ));
        }
        let size = descriptor
            .source_size
            .or_else(|| std::fs::metadata(&path).ok().map(|m| m.len()))
            .unwrap_or(0);
        let (actual_digest, actual_size) = system::paths::digest_file(&path)?;
        if actual_digest != digest || (size != 0 && actual_size != size) {
            return Err(anyhow!(
                "Run {} source archive failed its digest check.",
                run.id
            ));
        }
        Ok(Self { digest, size, path })
    }
}

// Snapshots carry committed blob bytes; Git for Windows' system autocrlf would add CRs.
const ARCHIVE: [&str; 5] = ["-c", "core.autocrlf=false", "-c", "core.eol=lf", "archive"];

pub fn archive_digest(repo: &Path, revision: &str) -> Result<String> {
    use sha2::{Digest as _, Sha256};
    let mut child = system::git::command()
        .current_dir(repo)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(ARCHIVE)
        .args(["--format=tar", revision])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("Could not run git archive: {e}"))?;
    let mut tar = child.stdout.take().expect("piped stdout");
    let hashed = std::thread::spawn(move || {
        let mut hasher = Sha256::new();
        std::io::copy(&mut tar, &mut hasher).map(|_| format!("{:x}", hasher.finalize()))
    });
    let output = child.wait_with_output()?;
    let digest = hashed
        .join()
        .map_err(|_| anyhow!("Reading git archive stopped"))??;
    if !output.status.success() {
        return Err(anyhow!(
            "git archive failed for {revision}: {}",
            system::git::failure_detail(&output)
        ));
    }
    Ok(digest)
}

fn archive(repo: &Path, revision: &str, format: &str, destination: &Path) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(destination)?;
    let output = system::git::command()
        .current_dir(repo)
        .args(ARCHIVE)
        .args([&format!("--format={format}"), revision])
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
        system::git::failure_detail(&output)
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
        let (digest, size) = system::paths::digest_file(destination)?;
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
            let (digest, size) = system::paths::digest_file(destination)?;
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

pub fn snapshot_script(archive_path: &str, command: &str) -> String {
    format!(
        "set -eo pipefail; mkdir -p repo; tar -xf {} -C repo; cd repo; {}",
        shell_quote(archive_path),
        command
    )
}

pub fn checkout_script(repo: &Path, revision: &str, command: &str) -> String {
    let git = system::shell_env::find("git").unwrap_or_else(|| "git".into());
    format!(
        "set -eo pipefail; mkdir -p repo; {} -C {} {} --format=tar {revision} | tar -xf - -C repo; cd repo; {command}",
        shell_quote(&system::process::bash_path(&git)),
        shell_quote(&system::process::bash_path(repo)),
        ARCHIVE.join(" "),
    )
}

pub const TENSORBOARD_LOGDIR: &str = "TENSORBOARD_LOGDIR";

pub const TENSORBOARD_LOGDIR_EXPORT: &str = "export TENSORBOARD_LOGDIR=\"$PWD/tensorboard\";";

pub fn staged_script(command: &str) -> String {
    format!("set -eo pipefail; cd repo; {command}")
}

/// Bash runs each line once it has read it, so a command that does not parse fails only after
/// the source arrived, and the provider's copy still finds the container running.
pub fn gated_script(archive_path: &str, command: &str) -> String {
    format!(
        "set -eo pipefail; mkdir -p \"$(dirname -- {archive})\"; while [ ! -f {ready} ]; do sleep 0.1; done; mkdir -p repo; tar -xf {archive} -C repo; cd repo\n{command}",
        archive = shell_quote(archive_path),
        ready = shell_quote(&format!("{archive_path}.ready")),
    )
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

pub fn remove_hf_staging(run: &StoredRun) -> Result<()> {
    let descriptor = BackendDescriptor::from_value(&run.backend_json)?;
    if !matches!(descriptor.kind.as_str(), "hf_job" | "engine") {
        return Ok(());
    }
    if let (Some(path), Some(digest)) = (descriptor.source_path, descriptor.source_digest) {
        let staging = Path::new(&path)
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!("{digest}.hf"));
        if staging.is_dir() {
            std::fs::remove_dir_all(staging)?;
        }
    }
    Ok(())
}

async fn stage_snapshot(
    project: &LocalProject,
    experiment: &LocalExperiment,
    delivery: Delivery,
) -> Result<Source> {
    let project = project.clone();
    let experiment = experiment.clone();
    tokio::task::spawn_blocking(move || Source::create(&project, &experiment, delivery))
        .await
        .map_err(|error| anyhow!("source snapshot task failed: {error}"))?
}

fn ready() -> Result<Preflight> {
    Ok(Preflight {
        ready: true,
        detail: None,
    })
}

macro_rules! backend_adapter {
    (
        $name:ident, $id:literal, $label:literal, $remote:literal, $flavors:literal,
        $requires_flavor:literal, $transport:literal, $delivery:ident,
        preflight |$preflight_args:ident| $preflight:expr,
        prepare |$prepare_args:ident, $source:ident, $run_id:ident, $command:ident| $prepare:expr
    ) => {
        struct $name;

        #[async_trait]
        impl ComputeBackend for $name {
            fn capabilities(&self) -> Capabilities {
                Capabilities {
                    id: $id,
                    label: $label,
                    remote: $remote,
                    flavors: $flavors,
                    requires_flavor: $requires_flavor,
                    source_transport: $transport,
                }
            }

            async fn preflight(&self, spec: &RunSpec) -> Result<Preflight> {
                let $preflight_args = spec;
                $preflight
            }

            async fn stage_source(
                &self,
                project: &LocalProject,
                experiment: &LocalExperiment,
            ) -> Result<Source> {
                stage_snapshot(project, experiment, Delivery::$delivery).await
            }

            async fn prepare(
                &self,
                spec: &RunSpec,
                source: &Source,
                run_id: &str,
                command: &str,
            ) -> Result<LaunchSpec> {
                let $prepare_args = spec;
                let $source = source;
                let $run_id = run_id;
                let $command = command;
                $prepare
            }
        }
    };
}

backend_adapter!(
    LocalCompute,
    "local",
    "This machine",
    false,
    false,
    false,
    "git",
    Git,
    preflight | _spec | ready(),
    prepare | spec,
    source,
    _run_id,
    command | prepare::localrun::launch_spec(spec, source, command, "local_job")
);

backend_adapter!(
    TinkerCompute,
    "tinker",
    "Tinker",
    false,
    false,
    false,
    "local controller, remote model compute",
    Git,
    preflight | _spec | {
        crate::jobs::tinker::resolve_api_key()?;
        ready()
    },
    prepare | spec,
    source,
    _run_id,
    command | prepare::localrun::launch_spec(spec, source, command, "tinker_job")
);

backend_adapter!(
    HuggingFaceCompute,
    "hf",
    "Hugging Face Jobs",
    true,
    true,
    true,
    "private job volume",
    Tar,
    preflight | spec | {
        if spec.flavor.is_none() {
            return Ok(not_ready("Hugging Face Jobs requires --flavor."));
        }
        let token = crate::jobs::huggingface::resolve_token()?;
        crate::jobs::huggingface::jobs_namespace(&token).await?;
        ready()
    },
    prepare | spec,
    source,
    run_id,
    command | prepare::hf::launch_spec(spec, source, run_id, command).await
);

backend_adapter!(
    ModalCompute,
    "modal",
    "Modal",
    true,
    true,
    true,
    "sandbox filesystem",
    Tar,
    preflight | spec | {
        if spec.flavor.is_none() {
            return Ok(not_ready("Modal requires --flavor."));
        }
        crate::jobs::modal::preflight(&spec.caller_python_overrides).await?;
        ready()
    },
    prepare | spec,
    source,
    run_id,
    command | prepare::modal::launch_spec(spec, source, run_id, command)
);

backend_adapter!(
    VercelCompute,
    "vercel",
    "Vercel Sandbox",
    true,
    true,
    false,
    "sandbox filesystem",
    Tar,
    preflight | spec | {
        if let Err(error) = crate::jobs::vercel::resolve_flavor(spec.flavor.as_deref()) {
            return Ok(not_ready(error.to_string()));
        }
        crate::jobs::vercel::preflight(&spec.caller_python_overrides).await?;
        ready()
    },
    prepare | spec,
    source,
    run_id,
    command | prepare::vercel::launch_spec(spec, source, run_id, command).await
);

backend_adapter!(
    KubernetesCompute,
    "k8s",
    "Kubernetes",
    true,
    false,
    false,
    "kubectl cp",
    Tar,
    preflight | spec | {
        let settings = prepare::k8s::settings_for(spec)?;
        let check =
            crate::jobs::kubernetes::preflight(settings.context.as_deref(), &settings.namespace)
                .await;
        if !check.kubectl_found || !check.reachable || !check.can_create_jobs {
            return Ok(not_ready(check.error.as_deref().unwrap_or(
                "kubectl cannot reach the cluster or create Jobs in the namespace.",
            )));
        }
        if !check.can_patch_jobs {
            return Ok(not_ready(format!(
                "kubectl can create Jobs in namespace {} but not patch them, and orx patches a \
                 run's Job to start its timeout. Allow patching Jobs there, then run again.",
                settings.namespace
            )));
        }
        ready()
    },
    prepare | spec,
    source,
    run_id,
    command | prepare::k8s::launch_spec(spec, source, run_id, command).await
);

backend_adapter!(
    SshCompute,
    "ssh",
    "SSH",
    true,
    false,
    false,
    "SSH tar stream",
    Tar,
    preflight | _spec | ready(),
    prepare | spec,
    _source,
    _run_id,
    command | prepare::ssh::launch_spec(spec, command)
);

backend_adapter!(
    SlurmCompute,
    "slurm",
    "Slurm",
    true,
    false,
    false,
    "SSH tar stream",
    Tar,
    preflight | _spec | ready(),
    prepare | spec,
    _source,
    _run_id,
    command | prepare::slurm::launch_spec(spec, command)
);

backend_adapter!(
    RayCompute,
    "ray",
    "Ray Jobs",
    true,
    false,
    false,
    "working_dir package",
    RayPackage,
    preflight | _spec | {
        let address = crate::jobs::ray::resolve_address(None);
        crate::jobs::ray::preflight(&address).await?;
        ready()
    },
    prepare | spec,
    source,
    run_id,
    command | prepare::ray::launch_spec(spec, source, run_id, command).await
);

backend_adapter!(
    OpenResearchCompute,
    "openresearch",
    "OpenResearch",
    true,
    true,
    true,
    "SSH tar stream",
    Tar,
    preflight | spec | {
        let Some(flavor) = spec.flavor.as_deref() else {
            return Ok(not_ready("OpenResearch requires --flavor."));
        };
        let Some(creds) = account::credentials::load_credentials().await? else {
            return Ok(not_ready("OpenResearch requires `orx login`."));
        };
        if let account::openresearch::SandboxTarget::New { gpu, .. } =
            crate::jobs::openresearch::parse_flavor(flavor, 0, None)?
        {
            if let Ok(Ok(catalog)) = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                account::openresearch::OpenResearch::new(&creds).catalog(),
            )
            .await
            {
                let mut ids: Vec<_> = catalog.offers.into_iter().map(|o| o.gpu).collect();
                ids.sort();
                ids.dedup();
                if !ids.is_empty() && !ids.contains(&gpu) {
                    return Ok(not_ready(format!(
                        "No OpenResearch offers for GPU '{gpu}'. Available now: {}. \
                         See `orx compute`.",
                        ids.join(", ")
                    )));
                }
            }
        }
        ready()
    },
    prepare | spec,
    _source,
    _run_id,
    _command | prepare::openresearch::launch_spec(spec).await
);

fn kind(id: &str) -> Result<Box<dyn ComputeBackend>> {
    match id {
        "local" => Ok(Box::new(LocalCompute)),
        "tinker" => Ok(Box::new(TinkerCompute)),
        "hf" => Ok(Box::new(HuggingFaceCompute)),
        "modal" => Ok(Box::new(ModalCompute)),
        "k8s" => Ok(Box::new(KubernetesCompute)),
        "ssh" => Ok(Box::new(SshCompute)),
        "slurm" => Ok(Box::new(SlurmCompute)),
        "ray" => Ok(Box::new(RayCompute)),
        "vercel" => Ok(Box::new(VercelCompute)),
        "openresearch" => Ok(Box::new(OpenResearchCompute)),
        _ => Err(anyhow!("Unknown compute backend '{id}'.")),
    }
}

pub fn kinds() -> Vec<Capabilities> {
    BACKENDS
        .iter()
        .filter_map(|id| kind(id).ok())
        .map(|backend| backend.capabilities())
        .collect()
}

pub struct Deps<'a> {
    pub clock: Arc<dyn system::clock::Clock>,
    pub data_dir: &'a Path,
    pub ledger: Arc<dyn backend::Ledger>,
    pub ssh: &'a dyn Fn(&handle::Key) -> Result<Arc<adapters::ssh::Ssh>>,
    pub boxes: adapters::openresearch::TransportFactory,
    pub env: backend::RunEnv,
}

pub fn open(key: &handle::Key, deps: Deps<'_>) -> Result<Arc<dyn backend::Backend>> {
    use handle::Key;
    let clock = deps.clock;
    let spools = deps.data_dir.join("run-logs");
    Ok(match key {
        Key::Ssh { .. } => (deps.ssh)(key)?,
        Key::Slurm { .. } => Arc::new(adapters::slurm::Slurm::new((deps.ssh)(key)?, clock)),
        Key::Local => Arc::new(adapters::local::Local::new(
            deps.data_dir.join("local-runs"),
        )),
        Key::Api { provider, account } => {
            (adapters::hosted::provider(provider)?.build)(account, clock, spools, deps.ledger)?
        }
        Key::OpenResearch { .. } => Arc::new(adapters::openresearch::OpenResearch::new(
            deps.ledger,
            deps.boxes,
            deps.env,
        )),
    })
}

pub async fn check(spec: &RunSpec) -> Result<Preflight> {
    kind(spec.backend.as_deref().unwrap_or("local"))?
        .preflight(spec)
        .await
}

pub async fn plan(
    spec: &RunSpec,
    project: &LocalProject,
    experiment: &LocalExperiment,
    run_id: &str,
    command: &str,
) -> Result<(Source, LaunchSpec)> {
    let backend = kind(spec.backend.as_deref().unwrap_or("local"))?;
    let source = backend.stage_source(project, experiment).await?;
    let launch = backend.prepare(spec, &source, run_id, command).await?;
    Ok((source, launch))
}

pub fn validate_run_args(spec: &RunSpec) -> Result<()> {
    if let Some(timeout) = &spec.timeout {
        match spec.backend.as_deref().unwrap_or("local") {
            "local" | "ssh" => {
                return Err(anyhow!("--timeout does not apply to this backend."));
            }
            "ray" => {
                return Err(anyhow!("--timeout isn't supported on --backend ray."));
            }
            "tinker" => {}
            _ => {
                crate::jobs::huggingface::parse_timeout(timeout)?;
            }
        }
    }
    if (spec.container.is_some() || spec.no_container) && spec.backend.as_deref() != Some("ssh") {
        return Err(anyhow!(
            "--container and --no-container only apply with --backend ssh."
        ));
    }
    if spec.container.is_some() && spec.no_container {
        return Err(anyhow!("--container conflicts with --no-container."));
    }
    if let Some(reference) = &spec.container {
        system::settings::validate_container_reference(reference)?;
    }
    if spec.backend.as_deref() == Some("ssh") && (spec.image.is_some() || spec.flavor.is_some()) {
        return Err(anyhow!("SSH does not support --flavor or --image."));
    }
    if spec.manifest.is_some() && spec.backend.as_deref() != Some("k8s") {
        return Err(anyhow!("--manifest only applies with --backend k8s."));
    }
    if spec.host.is_some() && !matches!(spec.backend.as_deref(), Some("ssh") | Some("slurm")) {
        return Err(anyhow!("--host only applies with --backend ssh or slurm."));
    }
    if (spec.cpus.is_some() || spec.mem.is_some()) && spec.backend.as_deref() != Some("slurm") {
        return Err(anyhow!(
            "--cpus/--mem only apply with --backend slurm. Size other backends with --flavor."
        ));
    }
    if let Some(partition) = &spec.partition {
        if spec.backend.as_deref() != Some("slurm") {
            return Err(anyhow!("--partition only applies with --backend slurm."));
        }
        if !partition.split(',').all(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
        }) {
            return Err(anyhow!(
                "--partition expects names separated by commas (letters, digits, _, - or .)."
            ));
        }
    }
    let slurm_values = [
        ("--qos", &spec.qos),
        ("--nodelist", &spec.nodelist),
        ("--constraint", &spec.constraint),
        ("--exclude", &spec.exclude),
    ];
    for (flag, value) in slurm_values {
        let Some(value) = value else { continue };
        if spec.backend.as_deref() != Some("slurm") {
            return Err(anyhow!("{flag} only applies with --backend slurm."));
        }
        crate::jobs::slurm::parse_value(flag, value)?;
    }
    if !spec.sbatch_args.is_empty() && spec.backend.as_deref() != Some("slurm") {
        return Err(anyhow!("--sbatch-arg only applies with --backend slurm."));
    }
    for arg in &spec.sbatch_args {
        crate::jobs::slurm::parse_sbatch_arg(arg)?;
    }
    if spec.cpus == Some(0) {
        return Err(anyhow!("--cpus must be at least 1."));
    }
    if let Some(mem) = &spec.mem {
        crate::jobs::slurm::parse_mem(mem)?;
    }
    if spec.org.is_some() && spec.backend.as_deref() != Some("openresearch") {
        return Err(anyhow!("--org only applies with --backend openresearch."));
    }
    if spec.disk.is_some() && spec.backend.as_deref() != Some("openresearch") {
        return Err(anyhow!("--disk only applies with --backend openresearch."));
    }
    if spec.provider.is_some() && spec.backend.as_deref() != Some("openresearch") {
        return Err(anyhow!(
            "--provider only applies with --backend openresearch."
        ));
    }
    if spec.backend.as_deref() == Some("tinker") {
        if spec.flavor.is_some() {
            return Err(anyhow!("--backend tinker does not take --flavor."));
        }
        if spec.image.is_some() {
            return Err(anyhow!("--image does not apply to --backend tinker."));
        }
        if spec.timeout.is_some() {
            return Err(anyhow!("--timeout does not apply to --backend tinker."));
        }
    }
    if let Some(backend) = spec.backend.as_deref() {
        if !BACKENDS.contains(&backend) {
            return Err(anyhow!(
                "Unknown --backend '{backend}'. Local experiments support: hf (Hugging Face Jobs), \
                 modal (Modal serverless GPUs), k8s (your Kubernetes cluster), ssh (your own box), \
                 slurm (your Slurm cluster), ray (a Ray Jobs cluster), \
                 vercel (Vercel Sandbox microVMs), \
                 openresearch (an ephemeral OpenResearch box), tinker (local controller with remote model compute), \
                 local (this machine)."
            ));
        }
    }
    Ok(())
}

fn not_ready(detail: impl Into<String>) -> Preflight {
    Preflight {
        ready: false,
        detail: Some(detail.into()),
    }
}
