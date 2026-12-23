use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::backend::{LaunchSpec, StoredRun};
use crate::jobs::BackendDescriptor;
use system::error::{anyhow, Result};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ApiAccount {
    pub target: Option<String>,
    pub context: Option<String>,
}

impl ApiAccount {
    pub fn target(&self) -> Result<&str> {
        self.target
            .as_deref()
            .ok_or_else(|| anyhow!("API account has no target"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Handle {
    Ssh {
        host: String,
        root: String,
    },
    Slurm {
        host: String,
        root: String,
        job: Option<String>,
    },
    Local {
        dir: String,
    },
    Tinker {
        dir: String,
    },
    Api {
        provider: String,
        account: ApiAccount,
        ids: Vec<String>,
    },
    OpenResearch {
        descriptor: Box<BackendDescriptor>,
    },
    Legacy {
        descriptor: Box<BackendDescriptor>,
    },
}

pub fn backend_json(
    run_id: &str,
    handle: Option<&Handle>,
    metadata: &BackendDescriptor,
) -> Result<serde_json::Value> {
    let metadata = match handle {
        Some(Handle::Legacy { descriptor } | Handle::OpenResearch { descriptor }) => {
            descriptor.as_ref()
        }
        _ => metadata,
    };

    let job_id = match handle {
        None => None,
        Some(
            Handle::Ssh { root, .. }
            | Handle::Slurm {
                root, job: None, ..
            },
        ) => Some(format!("{}/runs/{run_id}", root.trim_end_matches('/'))),
        Some(Handle::Slurm { job: Some(job), .. }) => Some(job.clone()),
        Some(Handle::Local { dir } | Handle::Tinker { dir }) => Some(dir.clone()),
        Some(Handle::Api { ids, .. }) => ids.first().cloned(),
        Some(Handle::Legacy { descriptor } | Handle::OpenResearch { descriptor }) => {
            descriptor.job_id.clone()
        }
    };

    if handle.is_some() && job_id.as_deref().is_none_or(str::is_empty) {
        return Err(anyhow!("Engine handle has no job id"));
    }

    let mut value = serde_json::json!({ "kind": "engine" });
    if let Some(job_id) = job_id {
        value["jobId"] = job_id.into();
    }
    if let Some(digest) = &metadata.source_digest {
        value["sourceDigest"] = digest.clone().into();
    }
    if let Some(path) = &metadata.source_path {
        value["sourcePath"] = path.clone().into();
    }
    if let Some(size) = metadata.source_size {
        value["sourceSize"] = size.into();
    }
    if let Some(handle) = handle {
        value["handle"] = serde_json::to_value(handle)?;
    }

    Ok(value)
}

pub fn is_engine_row(run: &StoredRun) -> bool {
    run.backend_json["kind"] == "engine"
}

pub fn handle_of(run: &StoredRun) -> Option<Handle> {
    if is_engine_row(run) {
        return Handle::deserialize(run.backend_json.get("handle")?).ok();
    }
    let descriptor = BackendDescriptor::from_value(&run.backend_json).ok()?;
    descriptor.job_id.is_some().then(|| Handle::Legacy {
        descriptor: Box::new(descriptor),
    })
}

pub fn source_delivered(backend: &serde_json::Value) -> bool {
    match backend.get("handle").map(Handle::deserialize) {
        Some(Ok(Handle::Ssh { .. } | Handle::Slurm { .. })) => true,
        Some(Ok(Handle::Api { provider, .. })) => provider != "k8s_job",
        _ => false,
    }
}

pub const BILLED: [&str; 3] = ["openresearch_job", "hf_job", "modal_job"];

pub const LIST_PRICED: [&str; 2] = ["hf_job", "modal_job"];

pub fn machine_cost_unknown(kind: &str) -> bool {
    matches!(
        kind,
        "openresearch_job" | "hf_job" | "modal_job" | "vercel_job"
    )
}

pub fn runs_here(kind: &str) -> bool {
    kind == "local_job"
}

fn over_ssh(kind: &str) -> bool {
    matches!(kind, "ssh_job" | "slurm_job")
}

impl Handle {
    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local { .. } | Self::Tinker { .. })
    }

    pub fn is_hosted(&self) -> bool {
        matches!(self, Self::Api { .. })
    }

    pub fn is_rental(&self) -> bool {
        matches!(self, Self::OpenResearch { .. })
    }

    pub fn rental_box(&self) -> Option<remote::ssh::SshTarget> {
        match self {
            Self::OpenResearch { descriptor } | Self::Legacy { descriptor }
                if descriptor.kind == "openresearch_job" =>
            {
                descriptor.openresearch_ssh_target()
            }
            _ => None,
        }
    }

    pub fn cleanable(&self) -> bool {
        !matches!(self, Self::Legacy { descriptor } if !over_ssh(&descriptor.kind))
    }
}

pub fn run_host(
    run: &StoredRun,
    launch: impl FnOnce() -> Result<Option<LaunchSpec>>,
) -> Result<Option<String>> {
    Ok(match handle_of(run) {
        Some(Handle::Ssh { host, .. } | Handle::Slurm { host, .. }) => Some(host),
        Some(Handle::Legacy { descriptor }) if over_ssh(&descriptor.kind) => descriptor.namespace,
        _ => launch()?
            .filter(|launch| over_ssh(&launch.kind))
            .and_then(|launch| launch.target),
    })
}

pub fn run_dir(run: &StoredRun, containerized: bool) -> Result<Option<(Option<String>, String)>> {
    let engine_dir = |root: &str| {
        let root = root.strip_prefix("~/").unwrap_or(root);
        format!("{root}/runs/{}", run.id)
    };
    Ok(match handle_of(run) {
        Some(Handle::Local { dir } | Handle::Tinker { dir }) => Some((None, dir)),
        Some(Handle::Ssh { host, root }) if !containerized => Some((Some(host), engine_dir(&root))),
        Some(Handle::Slurm { host, root, .. }) => Some((Some(host), engine_dir(&root))),
        Some(Handle::Legacy { descriptor }) => legacy_run_dir(&run.id, &descriptor)?,
        None if !is_engine_row(run) => {
            legacy_run_dir(&run.id, &BackendDescriptor::from_value(&run.backend_json)?)?
        }
        _ => None,
    })
}

fn legacy_run_dir(
    run_id: &str,
    backend: &BackendDescriptor,
) -> Result<Option<(Option<String>, String)>> {
    Ok(Some(match backend.kind.as_str() {
        "local_job" | "tinker_job" => (
            None,
            crate::jobs::localbox::run_dir(run_id)
                .to_string_lossy()
                .into_owned(),
        ),
        "ssh_job" if backend.ssh_container.is_none() => {
            let (host, dir) = backend.ssh_ref()?;
            (Some(host.into()), dir.into())
        }
        "slurm_job" => (
            Some(backend.slurm_ref()?.0.into()),
            crate::jobs::slurm::run_dir(backend.remote_root.as_deref(), run_id),
        ),
        _ => return Ok(None),
    }))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Ssh {
        host: String,
        root: String,
    },
    Slurm {
        host: String,
        root: String,
    },
    Local,
    Api {
        provider: String,
        account: ApiAccount,
    },
    OpenResearch {
        rental: Option<String>,
    },
}

impl Key {
    fn of_kind(
        kind: &str,
        target: Option<String>,
        root: String,
        context: Option<String>,
    ) -> Result<Self> {
        let required_target = || {
            target
                .clone()
                .ok_or_else(|| anyhow!("The {kind} run has no target"))
        };
        Ok(match kind {
            "ssh_job" => Self::Ssh {
                host: required_target()?,
                root,
            },
            "slurm_job" => Self::Slurm {
                host: required_target()?,
                root,
            },
            "local_job" | "tinker_job" => Self::Local,
            "openresearch_job" => Self::OpenResearch { rental: None },
            kind => {
                crate::adapters::hosted::provider(kind)?;
                Self::Api {
                    provider: kind.into(),
                    account: ApiAccount { target, context },
                }
            }
        })
    }

    pub fn of_launch(launch: &LaunchSpec) -> Result<Self> {
        let root = launch.options["root"]
            .as_str()
            .unwrap_or(crate::adapters::ssh::DEFAULT_ROOT);
        let context = launch.options["context"].as_str().map(str::to_owned);
        Self::of_kind(&launch.kind, launch.target.clone(), root.into(), context)
    }

    pub fn of_handle(handle: &Handle) -> Result<Self> {
        Ok(match handle {
            Handle::OpenResearch { descriptor } => Self::OpenResearch {
                rental: descriptor.job_id.clone(),
            },
            Handle::Ssh { host, root } => Self::Ssh {
                host: host.clone(),
                root: root.clone(),
            },
            Handle::Slurm { host, root, .. } => Self::Slurm {
                host: host.clone(),
                root: root.clone(),
            },
            Handle::Local { .. } | Handle::Tinker { .. } => Self::Local,
            Handle::Api {
                provider, account, ..
            } => Self::Api {
                provider: provider.clone(),
                account: account.clone(),
            },
            Handle::Legacy { descriptor } if descriptor.kind == "openresearch_job" => {
                Self::OpenResearch {
                    rental: descriptor.job_id.clone(),
                }
            }
            Handle::Legacy { descriptor } => Self::of_kind(
                &descriptor.kind,
                descriptor.namespace.clone(),
                crate::adapters::ssh::engine_root(descriptor.remote_root.as_deref()),
                descriptor.context.clone(),
            )?,
        })
    }

    pub fn budget(&self) -> Duration {
        match self {
            Self::Ssh { .. } | Self::Slurm { .. } => Duration::from_secs(25),
            Self::Api { provider, .. }
                if matches!(provider.as_str(), "k8s_job" | "modal_job" | "vercel_job") =>
            {
                Duration::from_secs(25)
            }
            Self::Local => system::clock::paced(Duration::from_secs(1)),
            _ => Duration::from_secs(10),
        }
    }
}
