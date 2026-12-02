use serde::{Deserialize, Serialize};

use crate::error::{anyhow, Result};
use crate::jobs::BackendDescriptor;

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
) -> Result<String> {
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

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Row<'a> {
        kind: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        job_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        source_digest: &'a Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        source_path: &'a Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        source_size: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        handle: Option<&'a Handle>,
    }
    let value = serde_json::to_value(Row {
        kind: "engine",
        job_id,
        source_digest: &metadata.source_digest,
        source_path: &metadata.source_path,
        source_size: metadata.source_size,
        handle,
    })?;
    Ok(serde_json::to_string(&value)?)
}
