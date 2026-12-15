use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

pub use super::handle::Handle;
use super::SourceSnapshot;
pub(crate) use ::api::compute::{
    Contact, EngineRunState, LaunchSpec, LocalExperiment, LocalProject, Phase, SlurmDefaults,
    StoredRun,
};
pub use orx_host_proto::{ByteRange, FileIdent, LogFile, LogPage};
use system::error::{anyhow, Result};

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

#[derive(Debug, Clone, Default)]
pub struct RunSpec {
    pub exp_id: String,
    pub backend: Option<String>,
    pub flavor: Option<String>,
    pub image: Option<String>,
    pub timeout: Option<String>,
    pub host: Option<String>,
    pub container: Option<String>,
    pub no_container: bool,
    pub manifest: Option<String>,
    pub org: Option<String>,
    pub disk: Option<i64>,
    pub provider: Option<String>,
    pub cpus: Option<u32>,
    pub mem: Option<String>,
    pub partition: Option<String>,
    pub qos: Option<String>,
    pub nodelist: Option<String>,
    pub constraint: Option<String>,
    pub exclude: Option<String>,
    pub sbatch_args: Vec<String>,
    pub caller_python_overrides: BTreeMap<String, String>,
    pub project: RunProject,
}

#[derive(Debug, Clone, Default)]
pub struct RunProject {
    pub id: String,
    pub repo_path: String,
    pub k8s_namespace: Option<String>,
    pub slurm: SlurmDefaults,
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
    pub run: StoredRun,
    pub launch: LaunchSpec,
    pub spec_digest: String,
}

impl RunIntent {
    pub fn new(run: StoredRun, state: &EngineRunState) -> Result<Self> {
        let launch = state
            .launch
            .clone()
            .ok_or_else(|| anyhow!("Run {} has no launch intent", run.id))?;
        Ok(Self {
            run,
            launch,
            spec_digest: state.spec_digest.clone().unwrap_or_default(),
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

pub const PREPARATION_BUDGET: Duration = Duration::from_secs(10 * 60);

pub fn phase_of(run: &StoredRun) -> Result<Phase> {
    Phase::parse(&run.status).ok_or_else(|| anyhow!("Unknown run status: {}", run.status))
}

#[derive(Debug)]
pub struct HostGone(pub String);

impl std::fmt::Display for HostGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HostGone {}

#[async_trait]
pub trait Ledger: Send + Sync {
    fn load(&self, run_id: &str) -> Result<(StoredRun, EngineRunState)>;
    fn try_gate(&self, run_id: &str) -> Option<OwnedMutexGuard<()>>;
    fn wall_ms(&self) -> i64;
    fn hold(&self, run_id: &str);
    fn set_backend_json(&self, run_id: &str, backend_json: &serde_json::Value) -> Result<()>;
    fn record_run_price(&self, run_id: &str, quote: &Quote) -> Result<bool>;
    fn launch_spec(&self, run_id: &str) -> Result<Option<LaunchSpec>>;
    fn observe(&self, run_id: &str, observation: Observation) -> Result<()>;
    async fn cancel(&self, backend: &dyn Backend, run_id: &str, reason: &str) -> Result<bool>;
    async fn collect_signals(
        &self,
        data: &Path,
        backend: &dyn Backend,
        run: &WatchedRun,
        terminal: bool,
        now: i64,
    ) -> Result<bool>;
    fn signals_delayed(&self, data: &Path, run_id: &str, cause: &str) -> Result<()>;
    fn host_gone(&self, data: &Path, run_id: &str, cause: &str) -> Result<()>;
    async fn collect_log(
        &self,
        data: &Path,
        backend: &dyn Backend,
        run: &WatchedRun,
        progressed: &mut bool,
    ) -> Result<()>;
    fn kept_page(
        &self,
        directory: &Path,
        run_id: &str,
        range: ByteRange,
        expected: Option<&FileIdent>,
    ) -> Result<LogPage>;
    fn seal_kept_log(&self, data_dir: &Path, run_id: &str) -> Result<()>;
}

#[async_trait]
pub trait Backend: Send + Sync {
    async fn launch(&self, intent: &RunIntent, fence: &dyn Fence) -> Result<Handle, LaunchError>;
    async fn recover(&self, intent: &RunIntent) -> Recovery;
    async fn recover_with_cancel(
        &self,
        intent: &RunIntent,
        _cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Recovery {
        self.recover(intent).await
    }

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

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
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

#[derive(Debug, Clone)]
pub struct StagedSource(pub SourceSnapshot);

#[async_trait]
// async-trait marks its boxed futures `#[must_use]`; clippy 1.99 flags that generated code.
#[allow(clippy::double_must_use)]
pub trait ComputeBackend: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    async fn preflight(&self, spec: &RunSpec) -> Result<Preflight>;
    async fn stage_source(
        &self,
        project: &LocalProject,
        experiment: &LocalExperiment,
    ) -> Result<StagedSource>;
    async fn prepare(
        &self,
        spec: &RunSpec,
        source: &SourceSnapshot,
        run_id: &str,
        command: &str,
    ) -> Result<LaunchSpec>;
}
