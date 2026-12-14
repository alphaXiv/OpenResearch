use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::Serialize;

use crate::api::{LaunchSpec, Run, RunSpec};
use crate::error::{anyhow, Result};
use crate::jobs::BackendDescriptor;
pub use orx_system::paths::digest_file;

#[derive(Debug, Clone)]
pub struct SourceSnapshot {
    pub revision: String,
    pub digest: String,
    pub size: u64,
    pub path: PathBuf,
    pub ray_package: Option<(String, PathBuf)>,
}

impl SourceSnapshot {
    pub fn apply_to_descriptor(&self, descriptor: &mut BackendDescriptor) {
        descriptor.source_digest = Some(self.digest.clone());
        descriptor.source_path = Some(self.path.to_string_lossy().into_owned());
        descriptor.source_size = Some(self.size);
    }

    pub fn from_run(run: &Run, descriptor: &BackendDescriptor) -> Result<Self> {
        let revision = run
            .commit_sha
            .clone()
            .ok_or_else(|| anyhow!("Run {} has no recorded source revision.", run.id))?;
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
            crate::data_dir::data_dir()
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
        let (actual_digest, actual_size) = digest_file(&path)?;
        if actual_digest != digest || (size != 0 && actual_size != size) {
            return Err(anyhow!(
                "Run {} source archive failed its digest check.",
                run.id
            ));
        }
        Ok(Self {
            revision,
            digest,
            size,
            path,
            ray_package: None,
        })
    }
}

pub fn snapshot_script(archive_path: &str, command: &str) -> String {
    format!(
        "set -eo pipefail; mkdir -p repo; tar -xf {} -C repo; cd repo; {}",
        shell_quote(archive_path),
        command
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

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "BackendCapabilities")]
pub struct Capabilities {
    pub id: &'static str,
    pub label: &'static str,
    pub remote: bool,
    pub flavors: bool,
    pub requires_flavor: bool,
    pub source_transport: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preflight {
    pub ready: bool,
    pub detail: Option<String>,
}

#[async_trait]
// async-trait marks its boxed futures `#[must_use]`; clippy 1.99 flags that generated code.
#[allow(clippy::double_must_use)]
pub trait ComputeBackend: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    fn ray_package(&self) -> bool;
    async fn preflight(&self, args: &RunSpec) -> Result<Preflight>;
    async fn prepare(
        &self,
        args: &RunSpec,
        source: &SourceSnapshot,
        run_id: &str,
        command: &str,
    ) -> Result<LaunchSpec>;
}

pub fn remove_hf_staging(backend_json: &serde_json::Value) -> Result<()> {
    let descriptor = BackendDescriptor::from_value(backend_json)?;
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

fn ready() -> Result<Preflight> {
    Ok(Preflight {
        ready: true,
        detail: None,
    })
}

macro_rules! backend_adapter {
    (
        $name:ident, $id:literal, $label:literal, $remote:literal, $flavors:literal,
        $requires_flavor:literal, $transport:literal, $ray_package:literal,
        preflight |$preflight_args:ident| $preflight:expr,
        prepare |$prepare_args:ident, $source:ident, $run_id:ident, $command:ident| $prepare:expr
    ) => {
        pub struct $name;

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

            fn ray_package(&self) -> bool {
                $ray_package
            }

            async fn preflight(&self, args: &RunSpec) -> Result<Preflight> {
                let $preflight_args = args;
                $preflight
            }

            async fn prepare(
                &self,
                args: &RunSpec,
                source: &SourceSnapshot,
                run_id: &str,
                command: &str,
            ) -> Result<LaunchSpec> {
                let $prepare_args = args;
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
    "local archive",
    false,
    preflight | _args | ready(),
    prepare | args,
    _source,
    _run_id,
    _command | crate::specs::localrun::launch_spec(args, "local_job")
);

backend_adapter!(
    TinkerCompute,
    "tinker",
    "Tinker",
    false,
    false,
    false,
    "local controller, remote model compute",
    false,
    preflight | _args | {
        crate::jobs::tinker::resolve_api_key()?;
        ready()
    },
    prepare | args,
    _source,
    _run_id,
    _command | crate::specs::localrun::launch_spec(args, "tinker_job")
);

backend_adapter!(
    HuggingFaceCompute,
    "hf",
    "Hugging Face Jobs",
    true,
    true,
    true,
    "private job volume",
    false,
    preflight | args | {
        if args.flavor.is_none() {
            return Ok(not_ready("Hugging Face Jobs requires --flavor."));
        }
        let token = crate::jobs::huggingface::resolve_token()?;
        crate::jobs::huggingface::jobs_namespace(&token).await?;
        ready()
    },
    prepare | args,
    source,
    run_id,
    command | crate::specs::hf::launch_spec(args, source, run_id, command).await
);

backend_adapter!(
    ModalCompute,
    "modal",
    "Modal",
    true,
    true,
    true,
    "sandbox filesystem",
    false,
    preflight | args | {
        if args.flavor.is_none() {
            return Ok(not_ready("Modal requires --flavor."));
        }
        crate::jobs::modal::preflight(&args.caller_python_overrides).await?;
        ready()
    },
    prepare | args,
    source,
    run_id,
    command | crate::specs::modal::launch_spec(args, source, run_id, command)
);

backend_adapter!(
    VercelCompute,
    "vercel",
    "Vercel Sandbox",
    true,
    true,
    false,
    "sandbox filesystem",
    false,
    preflight | args | {
        if let Err(error) = crate::jobs::vercel::resolve_flavor(args.flavor.as_deref()) {
            return Ok(not_ready(error.to_string()));
        }
        crate::jobs::vercel::preflight(&args.caller_python_overrides).await?;
        ready()
    },
    prepare | args,
    source,
    run_id,
    command | crate::specs::vercel::launch_spec(args, source, run_id, command).await
);

backend_adapter!(
    KubernetesCompute,
    "k8s",
    "Kubernetes",
    true,
    false,
    false,
    "kubectl cp",
    false,
    preflight | args | {
        let settings = crate::specs::k8s::settings_for(args)?;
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
    prepare | args,
    source,
    run_id,
    command | crate::specs::k8s::launch_spec(args, source, run_id, command).await
);

backend_adapter!(
    SshCompute,
    "ssh",
    "SSH",
    true,
    false,
    false,
    "SSH tar stream",
    false,
    preflight | _args | ready(),
    prepare | args,
    _source,
    _run_id,
    command | crate::specs::ssh::launch_spec(args, command)
);

backend_adapter!(
    SlurmCompute,
    "slurm",
    "Slurm",
    true,
    false,
    false,
    "SSH tar stream",
    false,
    preflight | _args | ready(),
    prepare | args,
    _source,
    _run_id,
    command | crate::specs::slurm::launch_spec(args, command)
);

backend_adapter!(
    RayCompute,
    "ray",
    "Ray Jobs",
    true,
    false,
    false,
    "working_dir package",
    true,
    preflight | _args | {
        let address = crate::jobs::ray::resolve_address(None);
        crate::jobs::ray::preflight(&address).await?;
        ready()
    },
    prepare | args,
    source,
    run_id,
    command | crate::specs::ray::launch_spec(args, source, run_id, command).await
);

backend_adapter!(
    OpenResearchCompute,
    "openresearch",
    "OpenResearch",
    true,
    true,
    true,
    "SSH tar stream",
    false,
    preflight | args | {
        let Some(flavor) = args.flavor.as_deref() else {
            return Ok(not_ready("OpenResearch requires --flavor."));
        };
        let Some(creds) = crate::config::load_credentials().await? else {
            return Ok(not_ready("OpenResearch requires `orx login`."));
        };
        if let crate::client::SandboxTarget::New { gpu, .. } =
            crate::jobs::openresearch::parse_flavor(flavor, 0, None)?
        {
            if let Ok(Ok(catalog)) = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                crate::client::list_catalog(&creds),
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
    prepare | args,
    _source,
    _run_id,
    _command | crate::specs::openresearch::launch_spec(args).await
);

pub fn backend(id: &str) -> Result<Box<dyn ComputeBackend>> {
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

pub fn capabilities() -> Vec<Capabilities> {
    BACKENDS
        .iter()
        .filter_map(|id| backend(id).ok())
        .map(|backend| backend.capabilities())
        .collect()
}

pub fn validate_run_args(args: &RunSpec) -> Result<()> {
    if let Some(timeout) = &args.timeout {
        match args.backend.as_deref().unwrap_or("local") {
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
    if (args.container.is_some() || args.no_container) && args.backend.as_deref() != Some("ssh") {
        return Err(anyhow!(
            "--container and --no-container only apply with --backend ssh."
        ));
    }
    if args.container.is_some() && args.no_container {
        return Err(anyhow!("--container conflicts with --no-container."));
    }
    if let Some(reference) = &args.container {
        crate::jobs::ssh::validate_container_reference(reference)?;
    }
    if args.backend.as_deref() == Some("ssh") && (args.image.is_some() || args.flavor.is_some()) {
        return Err(anyhow!("SSH does not support --flavor or --image."));
    }
    if args.manifest.is_some() && args.backend.as_deref() != Some("k8s") {
        return Err(anyhow!("--manifest only applies with --backend k8s."));
    }
    if args.host.is_some() && !matches!(args.backend.as_deref(), Some("ssh") | Some("slurm")) {
        return Err(anyhow!("--host only applies with --backend ssh or slurm."));
    }
    if (args.cpus.is_some() || args.mem.is_some()) && args.backend.as_deref() != Some("slurm") {
        return Err(anyhow!(
            "--cpus/--mem only apply with --backend slurm. Size other backends with --flavor."
        ));
    }
    if let Some(partition) = &args.partition {
        if args.backend.as_deref() != Some("slurm") {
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
        ("--qos", &args.qos),
        ("--nodelist", &args.nodelist),
        ("--constraint", &args.constraint),
        ("--exclude", &args.exclude),
    ];
    for (flag, value) in slurm_values {
        let Some(value) = value else { continue };
        if args.backend.as_deref() != Some("slurm") {
            return Err(anyhow!("{flag} only applies with --backend slurm."));
        }
        crate::jobs::slurm::parse_value(flag, value)?;
    }
    if !args.sbatch_args.is_empty() && args.backend.as_deref() != Some("slurm") {
        return Err(anyhow!("--sbatch-arg only applies with --backend slurm."));
    }
    for arg in &args.sbatch_args {
        crate::jobs::slurm::parse_sbatch_arg(arg)?;
    }
    if args.cpus == Some(0) {
        return Err(anyhow!("--cpus must be at least 1."));
    }
    if let Some(mem) = &args.mem {
        crate::jobs::slurm::parse_mem(mem)?;
    }
    if args.org.is_some() && args.backend.as_deref() != Some("openresearch") {
        return Err(anyhow!("--org only applies with --backend openresearch."));
    }
    if args.disk.is_some() && args.backend.as_deref() != Some("openresearch") {
        return Err(anyhow!("--disk only applies with --backend openresearch."));
    }
    if args.provider.is_some() && args.backend.as_deref() != Some("openresearch") {
        return Err(anyhow!(
            "--provider only applies with --backend openresearch."
        ));
    }
    if args.backend.as_deref() == Some("tinker") {
        if args.flavor.is_some() {
            return Err(anyhow!("--backend tinker does not take --flavor."));
        }
        if args.image.is_some() {
            return Err(anyhow!("--image does not apply to --backend tinker."));
        }
        if args.timeout.is_some() {
            return Err(anyhow!("--timeout does not apply to --backend tinker."));
        }
    }
    if let Some(backend) = args.backend.as_deref() {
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

pub use orx_system::ids::BACKENDS;

pub const FLAVORED_BACKENDS: &[&str] = &["hf", "modal", "slurm", "ray", "vercel", "openresearch"];

pub const FLAVOR_REQUIRED_BACKENDS: &[&str] = &["hf", "modal", "openresearch"];
