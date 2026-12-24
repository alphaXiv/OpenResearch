pub mod huggingface;
pub mod kubernetes;
pub mod localbox;
pub(crate) mod managed_env;
pub mod modal;
pub mod openresearch;
pub mod ray;
pub mod slurm;
pub mod ssh;
pub mod tinker;
pub mod vercel;

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use system::error::{anyhow, Result};

pub const PYTHONUNBUFFERED: &str = "PYTHONUNBUFFERED";

pub const PYTHONIOENCODING: &str = "PYTHONIOENCODING";

pub fn default_python_env(env: &HashMap<String, String>) -> HashMap<String, String> {
    let mut env = env.clone();
    env.entry(PYTHONUNBUFFERED.to_string())
        .or_insert_with(|| "1".to_string());
    env.entry(PYTHONIOENCODING.to_string())
        .or_insert_with(|| "utf-8".to_string());
    env
}

pub fn caller_python_overrides() -> BTreeMap<String, String> {
    [modal::MODAL_ENV, vercel::VERCEL_ENV]
        .iter()
        .filter_map(|env| env.override_var)
        .filter_map(|var| Some((var.to_string(), std::env::var(var).ok()?)))
        .filter(|(_, python)| !python.trim().is_empty())
        .collect()
}

#[derive(Debug, Deserialize)]
pub struct Refused {
    pub status: Option<u16>,
    pub message: String,
}

/// Yields the run's source as `git archive` writes it, for the Python launchers.
const SOURCE_PY: &str = r#"
def _source(spec):
    import subprocess, tempfile
    with tempfile.TemporaryFile() as errors:
        git = subprocess.Popen(spec["source"], stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=errors)
        for chunk in iter(lambda: git.stdout.read(1 << 20), b""):
            yield chunk
        if git.wait() != 0:
            errors.seek(0)
            raise RuntimeError("git archive failed: " + errors.read().decode(errors="replace").strip())
"#;

const LAUNCHER_REFUSED: i32 = 6;

fn launcher_refusal(code: Option<i32>, stderr: &str) -> Option<Refused> {
    if code != Some(LAUNCHER_REFUSED) {
        return None;
    }
    serde_json::from_str(stderr.trim()).ok()
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendDescriptor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_container: Option<remote::ssh::ContainerRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rental_lease: Option<account::rental::Rental>,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flavor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_port: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus_per_task: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_root: Option<String>,
    /// Fields a newer orx wrote, kept so an older supervisor's rewrite doesn't drop them.
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

impl BackendDescriptor {
    pub fn from_value(json: &serde_json::Value) -> Result<Self> {
        Self::deserialize(json).map_err(|e| anyhow!("Unreadable backend descriptor: {e}"))
    }

    pub fn k8s_ref(&self) -> Result<(&str, &str)> {
        if self.kind != "k8s_job" {
            return Err(anyhow!("Unsupported backend kind: {}", self.kind));
        }
        match (self.namespace.as_deref(), self.job_id.as_deref()) {
            (Some(ns), Some(id)) => Ok((ns, id)),
            _ => Err(anyhow!(
                "Backend descriptor is missing namespace/jobName — was the job submitted?"
            )),
        }
    }

    pub fn vercel_ref(&self) -> Result<(&str, &str)> {
        if self.kind != "vercel_job" {
            return Err(anyhow!("Unsupported backend kind: {}", self.kind));
        }
        match (self.namespace.as_deref(), self.job_id.as_deref()) {
            (Some(name), Some(pid)) => Ok((name, pid)),
            _ => Err(anyhow!(
                "Backend descriptor is missing the Vercel sandbox name/process id — was the job submitted?"
            )),
        }
    }

    pub fn is_slurm(&self) -> bool {
        self.kind == "slurm_job"
    }

    pub fn slurm_ref(&self) -> Result<(&str, &str)> {
        if !self.is_slurm() {
            return Err(anyhow!("Unsupported backend kind: {}", self.kind));
        }
        match (self.namespace.as_deref(), self.job_id.as_deref()) {
            (Some(host), Some(id)) => Ok((host, id)),
            _ => Err(anyhow!(
                "Backend descriptor is missing the slurm host/job id — was the job submitted?"
            )),
        }
    }

    pub fn ssh_ref(&self) -> Result<(&str, &str)> {
        if self.kind != "ssh_job" {
            return Err(anyhow!("Unsupported backend kind: {}", self.kind));
        }
        match (self.namespace.as_deref(), self.job_id.as_deref()) {
            (Some(host), Some(dir)) => Ok((host, dir)),
            _ => Err(anyhow!(
                "Backend descriptor is missing the ssh host/dir — was the job submitted?"
            )),
        }
    }

    pub fn openresearch_ref(&self) -> Result<(&str, &str)> {
        if self.kind != "openresearch_job" {
            return Err(anyhow!("Unsupported backend kind: {}", self.kind));
        }
        match (self.namespace.as_deref(), self.job_id.as_deref()) {
            (Some(org), Some(id)) => Ok((org, id)),
            _ => Err(anyhow!(
                "Backend descriptor is missing the org/sandbox id — was the box provisioned?"
            )),
        }
    }

    pub fn openresearch_ssh_target(&self) -> Option<remote::ssh::SshTarget> {
        if self.kind != "openresearch_job" {
            return None;
        }
        let host = self.ssh_host.as_deref()?;
        let user = self.ssh_user.as_deref()?;
        let port = u16::try_from(self.ssh_port?).ok()?;
        let mut target = remote::ssh::SshTarget::host_port(
            format!("{user}@{host}"),
            port,
            remote::ssh::HostKeyPolicy::Ephemeral,
        );
        target.managed_generation = Some(self.job_id.clone()?);
        Some(target)
    }
}
