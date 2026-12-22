use serde::{Deserialize, Serialize};

use crate::api::StoredRun;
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
    Pbs {
        host: String,
        root: String,
        job: Option<String>,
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
            | Handle::Pbs {
                root, job: None, ..
            }
            | Handle::Slurm {
                root, job: None, ..
            },
        ) => Some(format!("{}/runs/{run_id}", root.trim_end_matches('/'))),
        Some(Handle::Pbs { job: Some(job), .. } | Handle::Slurm { job: Some(job), .. }) => {
            Some(job.clone())
        }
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
