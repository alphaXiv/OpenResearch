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

use async_trait::async_trait;
use tokio::io::AsyncReadExt as _;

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
pub struct CommitSource {
    pub repo: PathBuf,
    pub commit_sha: String,
}

impl CommitSource {
    fn head(project: &LocalProject, experiment: &LocalExperiment) -> Result<Self> {
        let repo = PathBuf::from(&project.repo_path);
        let commit_sha = system::git::local_head_sha(&repo, &experiment.branch_name)?;
        Ok(Self { repo, commit_sha })
    }

    pub(crate) fn command(&self, format: &str) -> Vec<String> {
        let git = system::shell_env::find("git").unwrap_or_else(|| "git".into());
        let mut command: Vec<_> = [git.as_path(), "-C".as_ref(), &self.repo]
            .map(|arg| arg.to_string_lossy().into_owned())
            .into();
        command.extend(ARCHIVE.map(String::from));
        command.extend([format!("--format={format}"), self.commit_sha.clone()]);
        command
    }

    pub(crate) fn start_git_archive(&self, format: &str) -> Result<Archive> {
        let command = self.command(format);
        let mut git = system::process::tokio_command(&command[0])
            .args(&command[1..])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| anyhow!("Could not run git archive: {e}"))?;
        let mut stderr = git.stderr.take().expect("piped stderr");
        Ok(Archive {
            bytes: git.stdout.take().expect("piped stdout"),
            errors: tokio::spawn(async move {
                let mut errors = Vec::new();
                let _ = stderr.read_to_end(&mut errors).await;
                errors
            }),
            git,
            commit_sha: self.commit_sha.clone(),
        })
    }
}

pub(crate) struct Archive {
    git: tokio::process::Child,
    bytes: tokio::process::ChildStdout,
    errors: tokio::task::JoinHandle<Vec<u8>>,
    commit_sha: String,
}

impl Archive {
    pub(crate) async fn next_chunk(&mut self) -> Result<Vec<u8>> {
        let mut chunk = Vec::with_capacity(ARCHIVE_CHUNK);
        (&mut self.bytes)
            .take(ARCHIVE_CHUNK as u64)
            .read_to_end(&mut chunk)
            .await?;
        if chunk.is_empty() {
            let status = self.git.wait().await?;
            if !status.success() {
                let stderr = (&mut self.errors).await?;
                let output = std::process::Output {
                    status,
                    stdout: Vec::new(),
                    stderr,
                };
                return Err(jobs::Refused {
                    status: None,
                    message: format!(
                        "git archive failed for {}: {}",
                        self.commit_sha,
                        system::git::failure_detail(&output)
                    ),
                }
                .into());
            }
        }
        Ok(chunk)
    }
}

const ARCHIVE_CHUNK: usize = 256 * 1024;

// Snapshots carry committed blob bytes; Git for Windows' system autocrlf would add CRs.
const ARCHIVE: [&str; 5] = ["-c", "core.autocrlf=false", "-c", "core.eol=lf", "archive"];

pub fn checkout_script(source: &CommitSource, command: &str) -> String {
    let git = source
        .command("tar")
        .iter()
        .map(|arg| shell_quote(&system::process::bash_path(Path::new(arg))))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "set -eo pipefail; mkdir -p repo; {git} | tar -xf - -C repo; cd repo\n{}",
        with_uv(command)
    )
}

pub const TENSORBOARD_LOGDIR: &str = "TENSORBOARD_LOGDIR";

pub const TENSORBOARD_LOGDIR_EXPORT: &str = "export TENSORBOARD_LOGDIR=\"$PWD/tensorboard\";";

pub(crate) const ENSURE_UV: &str = include_str!("ensure_uv.sh");

pub(crate) fn with_uv(command: &str) -> String {
    format!("{ENSURE_UV}orx_ensure_uv || true\n{command}")
}

pub async fn ensure_uv_on_this_machine() {
    let installed = system::process::tokio_command(system::process::bash_program())
        .args(["-c", &format!("{ENSURE_UV}orx_ensure_uv")])
        .output()
        .await;
    match installed {
        Ok(output) => {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                eprintln!("orx up: {line}");
            }
        }
        Err(error) => eprintln!("orx up: Couldn't install uv: {error}"),
    }
}

pub fn staged_script(command: &str) -> String {
    format!("set -eo pipefail; cd repo\n{}", with_uv(command))
}

/// Bash runs each line once it has read it, so a command that does not parse fails only after
/// the source arrived, and the provider's copy still finds the container running.
pub fn gated_script(command: &str) -> String {
    format!("set -eo pipefail; {SOURCE_FOLDER}; while [ ! -f {SOURCE_READY} ]; do sleep 0.1; done; cd repo\n{}", with_uv(command))
}

pub(crate) const SOURCE_FOLDER: &str =
    "mkdir -p repo /tmp/orx-source; ln -sfn \"$PWD/repo\" /tmp/orx-source/repo";

pub(crate) const SOURCE_READY: &str = "/tmp/orx-source/ready";

pub(crate) const RECEIVE_SOURCE: &str = "set -e; cd /tmp; until [ -d orx-source/repo ]; do sleep 0.1; done; cd orx-source; if [ -e ready ]; then wc -c; exit; fi; rm -f pipe; mkfifo pipe; tar -xf - -C repo < pipe & tee pipe | wc -c; wait $!; rm pipe";

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn ready() -> Result<Preflight> {
    Ok(Preflight {
        ready: true,
        detail: None,
    })
}

macro_rules! backend_adapter {
    (
        $name:ident, $id:literal, $label:literal, $remote:literal,
        $requires_flavor:literal,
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
                    requires_flavor: $requires_flavor,
                }
            }

            async fn preflight(&self, spec: &RunSpec) -> Result<Preflight> {
                let $preflight_args = spec;
                $preflight
            }

            async fn prepare(
                &self,
                spec: &RunSpec,
                source: &CommitSource,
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
    preflight | _spec | ready(),
    prepare | spec,
    _source,
    _run_id,
    _command | prepare::localrun::launch_spec(spec, "local_job")
);

backend_adapter!(
    TinkerCompute,
    "tinker",
    "Tinker",
    false,
    false,
    preflight | _spec | {
        crate::jobs::tinker::resolve_api_key()?;
        ready()
    },
    prepare | spec,
    _source,
    _run_id,
    _command | prepare::localrun::launch_spec(spec, "tinker_job")
);

backend_adapter!(
    HuggingFaceCompute,
    "hf",
    "Hugging Face Jobs",
    true,
    true,
    preflight | spec | {
        if spec.flavor.is_none() {
            return Ok(not_ready("Hugging Face Jobs requires --flavor."));
        }
        let token = crate::jobs::huggingface::resolve_token()?;
        crate::jobs::huggingface::jobs_namespace(&token).await?;
        ready()
    },
    prepare | spec,
    _source,
    run_id,
    command | prepare::hf::launch_spec(spec, run_id, command).await
);

backend_adapter!(
    ModalCompute,
    "modal",
    "Modal",
    true,
    true,
    preflight | spec | {
        if spec.flavor.is_none() {
            return Ok(not_ready("Modal requires --flavor."));
        }
        crate::jobs::modal::preflight(&spec.caller_python_overrides).await?;
        ready()
    },
    prepare | spec,
    _source,
    run_id,
    _command | prepare::modal::launch_spec(spec, run_id)
);

backend_adapter!(
    VercelCompute,
    "vercel",
    "Vercel Sandbox",
    true,
    false,
    preflight | spec | {
        if let Err(error) = crate::jobs::vercel::resolve_flavor(spec.flavor.as_deref()) {
            return Ok(not_ready(error.to_string()));
        }
        crate::jobs::vercel::preflight(&spec.caller_python_overrides).await?;
        ready()
    },
    prepare | spec,
    _source,
    run_id,
    _command | prepare::vercel::launch_spec(spec, run_id).await
);

backend_adapter!(
    KubernetesCompute,
    "k8s",
    "Kubernetes",
    true,
    false,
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
) -> Result<(CommitSource, LaunchSpec)> {
    let backend = kind(spec.backend.as_deref().unwrap_or("local"))?;
    let source = {
        let (project, experiment) = (project.clone(), experiment.clone());
        tokio::task::spawn_blocking(move || CommitSource::head(&project, &experiment))
            .await
            .map_err(|error| anyhow!("git task failed: {error}"))??
    };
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
