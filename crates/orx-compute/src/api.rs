use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

use crate::error::{anyhow, Result};
use crate::handle::ApiAccount;
pub use crate::handle::Handle;
pub use crate::jobs::BackendDescriptor;
pub use orx_host_proto::{ByteRange, FileIdent, LogFile, LogPage};

pub const DEFAULT_ROOT: &str = "~/.orx/engine";
pub const PREPARATION_BUDGET: Duration = Duration::from_secs(10 * 60);

pub fn engine_root(remote_root: Option<&str>) -> String {
    remote_root.map_or_else(|| DEFAULT_ROOT.into(), |root| format!("{root}/engine"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchSpec {
    pub kind: String,
    pub target: Option<String>,
    pub options: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub amount_micros: u64,
    pub per: Per,
    pub currency: String,
    pub source: String,
    pub quoted_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Per {
    Minute,
    Hour,
}

impl Per {
    pub fn millis(self) -> u64 {
        match self {
            Self::Minute => 60_000,
            Self::Hour => 3_600_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Contact {
    Live,
    Unreachable { since: i64, cause: String },
    NeedsAuth { since: i64, cause: String },
}

pub trait Repo: Send + Sync {
    fn file_at(&self, revision: &str, path: &str) -> Result<String>;
}

#[derive(Clone, Default)]
pub struct RunSpec {
    pub experiment_id: String,
    pub project_id: Option<String>,
    pub repo: Option<std::sync::Arc<dyn Repo>>,
    pub slurm_account: Option<String>,
    pub slurm_partition: Option<String>,
    pub slurm_qos: Option<String>,
    pub k8s_namespace: Option<String>,
    pub backend: Option<String>,
    pub flavor: Option<String>,
    pub org: Option<String>,
    pub host: Option<String>,
    pub container: Option<String>,
    pub no_container: bool,
    pub manifest: Option<String>,
    pub image: Option<String>,
    pub timeout: Option<String>,
    pub cpus: Option<u32>,
    pub mem: Option<String>,
    pub partition: Option<String>,
    pub qos: Option<String>,
    pub nodelist: Option<String>,
    pub constraint: Option<String>,
    pub exclude: Option<String>,
    pub sbatch_args: Vec<String>,
    pub disk: Option<i64>,
    pub provider: Option<String>,
    pub caller_python_overrides: std::collections::BTreeMap<String, String>,
}

impl RunSpec {
    pub fn labels(&self, run_id: &str) -> Result<HashMap<String, String>> {
        let project = self
            .project_id
            .clone()
            .ok_or_else(|| anyhow!("Local experiment {} not found.", self.experiment_id))?;
        Ok(HashMap::from([
            ("or_run".to_string(), run_id.to_string()),
            ("or_experiment".to_string(), self.experiment_id.clone()),
            ("or_project".to_string(), project),
        ]))
    }
}

#[derive(Debug, Clone)]
pub struct Run {
    pub id: String,
    pub command: String,
    pub backend_json: serde_json::Value,
    pub commit_sha: Option<String>,
    pub cancel_requested: bool,
    pub created_at: i64,
}

#[derive(Debug, Default)]
pub struct RunEnv {
    pub saved: HashMap<String, String>,
    pub context: Vec<(String, String)>,
}

impl RunEnv {
    pub fn launch(self) -> HashMap<String, String> {
        let mut env = self.saved;
        env.extend(self.context);
        if let Ok(token) = crate::jobs::huggingface::resolve_token() {
            env.entry("HF_TOKEN".to_string()).or_insert(token);
        }
        env
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    NotFound,
    Gone {
        reason: String,
    },
    Queued {
        detail: Option<String>,
    },
    Running {
        started_at: Option<i64>,
    },
    Exited {
        started_at: Option<i64>,
        finished_at: Option<i64>,
        code: Option<i32>,
        signal: Option<i32>,
    },
    Cancelled {
        started_at: Option<i64>,
        finished_at: Option<i64>,
        code: Option<i32>,
        signal: Option<i32>,
    },
    CancelReceipt {
        finished_at: Option<i64>,
        code: Option<i32>,
        remaining: usize,
        note: Option<Vec<u32>>,
    },
    Failed {
        started_at: Option<i64>,
        finished_at: Option<i64>,
        reason: String,
    },
    Lost {
        reason: String,
    },
    Unreachable {
        cause: String,
    },
    NeedsAuth {
        cause: String,
    },
    Unreconciled {
        detail: String,
    },
    Notify {
        len: u64,
    },
    Log {
        len: u64,
    },
    Lingering {
        pids: Vec<u32>,
    },
}

impl Observation {
    pub fn ends_run(&self) -> bool {
        matches!(
            self,
            Self::Exited { .. }
                | Self::Cancelled { .. }
                | Self::CancelReceipt { .. }
                | Self::Failed { .. }
                | Self::Lost { .. }
                | Self::Gone { .. }
        )
    }
}

#[derive(Debug)]
pub enum Recovery {
    Found(Handle),
    Absent,
    Unknown { detail: String },
    Blocked { contact: Contact },
}

#[derive(Debug)]
pub enum CancelOutcome {
    Verified,
    Pending,
    Undelivered { detail: String },
}

#[derive(Debug)]
pub enum LaunchError {
    Rejected { reason: String },
    Blocked { contact: Contact },
    Interrupted { detail: String },
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected { reason: text } | Self::Interrupted { detail: text } => {
                f.write_str(text)
            }
            Self::Blocked {
                contact: Contact::Unreachable { cause, .. } | Contact::NeedsAuth { cause, .. },
            } => f.write_str(cause),
            Self::Blocked { .. } => f.write_str("The launch was not sent; it is retried."),
        }
    }
}

#[derive(Debug)]
pub struct RunIntent {
    pub run: Run,
    pub launch: LaunchSpec,
    pub spec_digest: String,
}

#[derive(Debug)]
pub struct RunRecord {
    pub run: Run,
    pub launch: Option<LaunchSpec>,
    pub spec_digest: Option<String>,
    pub terminal: bool,
    pub started: bool,
    pub cancel_accepted: bool,
    pub live: bool,
    pub needs_auth_since: Option<i64>,
}

impl RunRecord {
    pub fn intent(self) -> Result<RunIntent> {
        let launch = self
            .launch
            .ok_or_else(|| anyhow!("Run {} has no launch intent", self.run.id))?;
        Ok(RunIntent {
            run: self.run,
            launch,
            spec_digest: self.spec_digest.unwrap_or_default(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct WatchedRun {
    pub id: String,
    pub handle: Handle,
}

pub trait Fence: Send + Sync {
    fn cancelled(&self) -> bool;
    /// For a launch done by a child process. Record it before the child can act (e.g. have it
    /// wait on stdin), so recovery after a crash waits for it instead of racing it.
    fn record_submitter(&self, pid: u32) -> Result<()>;
    fn env(&self) -> Result<RunEnv>;
}

impl dyn Fence + '_ {
    pub async fn record_child(&self, child: &mut tokio::process::Child) -> Result<()> {
        let recorded = match child.id() {
            Some(pid) => self.record_submitter(pid),
            None => Err(anyhow!("The launcher exited before it could be fenced")),
        };
        if recorded.is_err() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        recorded
    }
}

#[async_trait]
pub trait RunBook: Send + Sync {
    fn record(&self, run_id: &str) -> Result<RunRecord>;
    fn launch(&self, run_id: &str) -> Result<Option<LaunchSpec>>;
    fn env(&self, run: &Run) -> Result<RunEnv>;
    fn try_gate(&self, run_id: &str) -> Option<OwnedMutexGuard<()>>;
    fn now_ms(&self) -> i64;
    fn set_backend_json(&self, run_id: &str, backend_json: &serde_json::Value) -> Result<()>;
    fn record_price(&self, run_id: &str, quote: &Quote) -> Result<bool>;
    fn run_patterns(&self, run_id: &str) -> Result<orx_signals::Config>;
    fn observe(&self, run_id: &str, observation: Observation) -> Result<()>;
    async fn cancel(&self, backend: &dyn Backend, run_id: &str, reason: &str) -> Result<bool>;
}

#[async_trait]
pub trait Backend: Send + Sync {
    async fn launch(&self, intent: &RunIntent, fence: &dyn Fence) -> Result<Handle, LaunchError>;
    async fn recover(&self, intent: &RunIntent, fence: &dyn Fence) -> Recovery;

    async fn observe(&self, runs: &[WatchedRun], budget: Duration) -> Vec<(String, Observation)>;
    async fn cancel(&self, run: &WatchedRun) -> CancelOutcome;
    async fn cleanup(&self, run: &WatchedRun) -> CancelOutcome {
        self.cancel(run).await
    }
    async fn finish(&self, _run: &WatchedRun) -> Result<()> {
        Ok(())
    }
    async fn quote(&self, _run: &WatchedRun, _launch: &LaunchSpec) -> Result<Option<Quote>> {
        Ok(None)
    }
    async fn unwatch(&self, _run: &WatchedRun) {}
    fn forget_logs(&self, _forgotten: &dyn Fn(&str) -> bool) {}
    async fn drain_log(&self, _run: &WatchedRun) -> Result<()> {
        Ok(())
    }
    async fn signals(
        &self,
        _run: &WatchedRun,
        _terminal: bool,
        _previous: Option<&orx_signals::Snapshot>,
    ) -> Result<Option<(orx_signals::Snapshot, Option<(i64, i64)>)>> {
        Ok(None)
    }
    async fn configure_signals(
        &self,
        _run: &WatchedRun,
        _config: &orx_signals::Config,
    ) -> Result<()> {
        Ok(())
    }
    async fn read_log(
        &self,
        run: &WatchedRun,
        file: LogFile,
        range: ByteRange,
        ident: Option<&FileIdent>,
    ) -> Result<LogPage>;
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
    pub fn of_kind(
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
                crate::adapters::api::provider(kind)?;
                Self::Api {
                    provider: kind.into(),
                    account: ApiAccount { target, context },
                }
            }
        })
    }

    pub fn of_launch(launch: &LaunchSpec) -> Result<Self> {
        let root = launch.options["root"].as_str().unwrap_or(DEFAULT_ROOT);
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
                engine_root(descriptor.remote_root.as_deref()),
                descriptor.context.clone(),
            )?,
        })
    }

    pub fn budget(&self) -> Duration {
        match self {
            Self::Ssh { .. } | Self::Slurm { .. } => Duration::from_secs(25),
            Self::Api { provider, .. } if provider == "k8s_job" => Duration::from_secs(25),
            Self::Local => crate::config::paced(Duration::from_secs(1)),
            _ => Duration::from_secs(10),
        }
    }
}
