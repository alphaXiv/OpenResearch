use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

pub use super::handle::Handle;
use super::SourceSnapshot;
pub(crate) use crate::{Contact, EngineRunState, LaunchSpec, Phase, StoredRun};
pub use orx_host_proto::{ByteRange, FileIdent, LogFile, LogPage};
pub(crate) use store::{LocalExperiment, LocalProject, SlurmDefaults};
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

#[derive(clap::Args, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExpRunArgs {
    #[serde(rename = "experimentId")]
    pub exp_id: String,
    /// Estimate stage and total duration from the parent, and their cost on the chosen compute,
    /// without launching a run.
    #[arg(long)]
    #[serde(skip)]
    pub estimate: bool,
    /// Disk in GB for a `--backend openresearch` instance (default 100).
    #[arg(long)]
    pub disk: Option<i64>,
    /// Provider for a `--backend openresearch` GPU flavor. When omitted, the
    /// cheapest qualified offer is selected.
    #[arg(long)]
    pub provider: Option<String>,
    /// orx-supervised executor: `hf` (Hugging Face Jobs,
    /// billed to your HF account), `modal` (a Modal Sandbox on your own Modal
    /// account, billed per second), `k8s` (a Job on your own Kubernetes
    /// cluster), `ssh` (a detached process on one of your own boxes), `slurm`
    /// (a batch job on your Slurm cluster, submitted via its login node),
    /// `ray` (a job on your Ray cluster, via the Ray Jobs API), `vercel` (a
    /// CPU-only Vercel Sandbox microVM on your own Vercel project), `openresearch`
    /// (an ephemeral OpenResearch GPU/CPU box billed to your org; needs
    /// `orx login`), `tinker` (a local controller using remote Tinker model
    /// compute), or `local` (a detached process on this machine). k8s,
    /// ssh, slurm, ray, openresearch, tinker, and local are local
    /// experiments only. The run engine in the OpenResearch server submits
    /// the job and records its status and logs locally. Omitted on a local experiment: launches on
    /// the configured default compute target, if set.
    #[arg(long)]
    pub backend: Option<String>,
    /// Hardware flavor. With `--backend hf`: t4-small, a10g-small, a100-large,
    /// h200, … With `--backend modal`: a Modal GPU (t4, l4, a10g, a100,
    /// a100-80gb, l40s, h100, h200, or e.g. h100:2) or cpu/cpu-large. With
    /// `--backend slurm`: a GPU request as a GRES spec (h100:2 → --gres=gpu:h100:2;
    /// plain `gpu` → one GPU; `cpu` → none; omitted uses the default flavor, if
    /// the default backend is slurm, else none). With `--backend ray`: optional
    /// entrypoint resources (`cpu:2`, `gpu:1`, `gpu:1,mem:8GiB`; omit to reserve
    /// nothing). With `--backend vercel`: optional vCPUs (cpu = 2, cpu-<n> or
    /// <n>: 1 or an even number up to 32; 2 GB memory each; plans cap this at
    /// 4 on Hobby, 8 on Pro, and 32 on Enterprise). With `--backend openresearch`: a GPU id from `orx compute`
    /// (h100_sxm, or h100_sxm:2 for two) or a CPU flavor (cpu5c/cpu5g/cpu5m, or
    /// cpu5c:32 for the vCPU tier). Not used by k8s (see --manifest) or ssh
    /// (see --host).
    #[arg(long)]
    pub flavor: Option<String>,
    /// The org to bill the box to (with `--backend openresearch`). Omit when
    /// you belong to exactly one org.
    #[arg(long)]
    pub org: Option<String>,
    /// The ~/.ssh/config host alias (SSH defaults to its saved default host), or the
    /// cluster login node (with `--backend slurm`; defaults to the slurm
    /// settings' host).
    #[arg(long)]
    pub host: Option<String>,
    /// Existing running Docker container on the SSH host (name or ID).
    #[arg(long, conflicts_with = "no_container")]
    pub container: Option<String>,
    /// Run directly on the SSH host, overriding its saved container.
    #[arg(long)]
    #[serde(default)]
    pub no_container: bool,
    /// Repo-relative path to the k8s manifest on the experiment branch (with
    /// `--backend k8s`; default .orx/k8s.yaml). The manifest declares the run's
    /// resources — image, GPUs, topology — and orx injects the run script, env
    /// Secret, labels, and a default timeout. See `orx skill` for the contract.
    #[arg(long)]
    pub manifest: Option<String>,
    /// Docker image for the job (with `--backend hf/modal`). Defaults to
    /// python:3.12 on CPU flavors, a CUDA pytorch image otherwise. With
    /// `--backend vercel`, a Vercel Container Registry image (default
    /// vercel/sandbox/python:3.14). With
    /// `--backend k8s`, set the image in the manifest instead.
    #[arg(long)]
    pub image: Option<String>,
    /// Job timeout (with `--backend hf/modal/vercel/k8s/slurm/openresearch`): 90s,
    /// 30m, 4h, 1d. Default 4h (HF's own default is only 30 minutes; Vercel
    /// defaults to 40m on Hobby so a 45-minute session still includes 5 minutes
    /// to read logs and the exit status, and caps a session at 24h otherwise). With
    /// `--backend k8s` it counts from the run's start, excluding the wait for a
    /// node or image, unless the manifest sets activeDeadlineSeconds. With `--backend slurm` it becomes `#SBATCH --time=` and
    /// has no 4h default — unset falls back to the slurm settings, then the
    /// cluster's own limit. With `--backend openresearch` it bounds the run's
    /// wall clock on the box (the box itself is deleted when the run ends).
    /// Not supported with `--backend ray` (Ray Jobs have no time limit).
    #[arg(long)]
    pub timeout: Option<String>,
    /// Cores for the job (with `--backend slurm`): `#SBATCH --cpus-per-task=`.
    /// Omitted falls back to the slurm settings, then the partition default —
    /// which on many clusters is a single core, whatever the GPU request.
    #[arg(long)]
    pub cpus: Option<u32>,
    /// Host memory for the job (with `--backend slurm`): `#SBATCH --mem=`, in
    /// Slurm's own syntax (64G, 4000M, or a bare number for megabytes).
    /// Omitted falls back to the slurm settings, then the partition default,
    /// which is usually `DefMemPerCPU` × the core count — so raising `--cpus`
    /// raises memory with it.
    #[arg(long)]
    pub mem: Option<String>,
    /// Slurm partition for this run; overrides the saved default. Accepts comma-separated names.
    #[arg(long)]
    pub partition: Option<String>,
    /// Slurm quality of service for this run (`#SBATCH --qos=`); overrides the saved default.
    #[arg(long)]
    pub qos: Option<String>,
    /// Slurm nodes to run on (`#SBATCH --nodelist=`), e.g. node[01-04].
    #[arg(long)]
    pub nodelist: Option<String>,
    /// Slurm node features to require (`#SBATCH --constraint=`), e.g. a100&ib.
    #[arg(long)]
    pub constraint: Option<String>,
    /// Slurm nodes to avoid (`#SBATCH --exclude=`), e.g. node07.
    #[arg(long)]
    pub exclude: Option<String>,
    /// An extra `#SBATCH` line for this run, such as --sbatch-arg='--rsc g=1'; repeatable,
    /// written after the saved ones. Options orx writes itself are refused.
    #[arg(long = "sbatch-arg", value_name = "ARG", allow_hyphen_values = true)]
    #[serde(default)]
    pub sbatch_args: Vec<String>,
    /// Launch even when another run is already in flight for this experiment.
    #[arg(long)]
    #[serde(default)]
    pub force: bool,
    /// The chat that ran `orx exp run`, which `orx up` takes from the request's caller.
    #[arg(skip)]
    #[serde(skip)]
    pub chat_session_id: Option<String>,
    #[arg(long, hide = true)]
    pub invocation_context: Option<String>,
    /// The native agent CLI whose shell ran `orx exp run`, read once in that process.
    #[arg(skip)]
    pub agent_origin: Option<String>,
    /// The Codex thread whose turn ran `orx exp run`, read once in that process.
    #[arg(skip)]
    #[serde(default)]
    pub codex_thread_id: Option<String>,
    /// The caller's compute settings, which must be the server's.
    #[arg(skip)]
    #[serde(default)]
    pub caller_config_dir: Option<std::path::PathBuf>,
    /// The caller's interpreter overrides (`ORX_MODAL_PYTHON`, …), which must be the server's.
    #[arg(skip)]
    #[serde(default)]
    pub caller_python_overrides: std::collections::BTreeMap<String, String>,
    /// What the caller's config dir sets for this backend; absent from an orx that sends only
    /// the dir.
    #[arg(skip)]
    #[serde(default)]
    pub caller_compute_settings: Option<std::collections::BTreeMap<String, Option<String>>>,
}

impl ExpRunArgs {
    pub fn run_spec(&self) -> RunSpec {
        RunSpec {
            exp_id: self.exp_id.clone(),
            backend: self.backend.clone(),
            flavor: self.flavor.clone(),
            image: self.image.clone(),
            timeout: self.timeout.clone(),
            host: self.host.clone(),
            container: self.container.clone(),
            no_container: self.no_container,
            manifest: self.manifest.clone(),
            org: self.org.clone(),
            disk: self.disk,
            provider: self.provider.clone(),
            cpus: self.cpus,
            mem: self.mem.clone(),
            partition: self.partition.clone(),
            qos: self.qos.clone(),
            nodelist: self.nodelist.clone(),
            constraint: self.constraint.clone(),
            exclude: self.exclude.clone(),
            sbatch_args: self.sbatch_args.clone(),
            caller_python_overrides: self.caller_python_overrides.clone(),
            project: Default::default(),
        }
    }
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
pub enum StopProof {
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

type Env = HashMap<String, String>;

#[derive(Debug, Clone, Copy)]
pub struct RunEnv {
    pub saved: fn(&StoredRun) -> Result<Env>,
    pub context: fn(&StoredRun, &Env) -> Vec<(String, String)>,
}

#[derive(Debug)]
pub struct RunIntent {
    pub run: StoredRun,
    pub launch: LaunchSpec,
    pub spec_digest: String,
    pub env: RunEnv,
}

impl RunIntent {
    pub fn new(run: StoredRun, state: &EngineRunState, env: RunEnv) -> Result<Self> {
        let launch = state
            .launch
            .clone()
            .ok_or_else(|| anyhow!("Run {} has no launch intent", run.id))?;
        Ok(Self {
            run,
            launch,
            spec_digest: state.spec_digest.clone().unwrap_or_default(),
            env,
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

pub enum Stop {
    Run,
    Leftovers,
}

#[derive(Clone, Copy)]
pub enum Release<'a> {
    Draining(&'a WatchedRun),
    OutputKept(&'a WatchedRun),
    Unwatched(&'a WatchedRun),
    Forgotten(&'a (dyn Fn(&str) -> bool + Sync)),
}

#[derive(Clone, Copy)]
pub enum Fold<'a> {
    Configure(&'a orx_signals::Config),
    Read {
        terminal: bool,
        previous: Option<&'a orx_signals::Snapshot>,
    },
}

pub type Folded = (orx_signals::Snapshot, Option<(i64, i64)>);

#[async_trait]
pub trait Backend: Send + Sync {
    async fn launch(&self, intent: &RunIntent, fence: &dyn Fence) -> Result<Handle, LaunchError>;
    async fn recover(&self, intent: &RunIntent, fence: &dyn Fence) -> Recovery;
    async fn observe(&self, runs: &[WatchedRun], budget: Duration) -> Vec<(String, Observation)>;
    async fn stop(&self, run: &WatchedRun, what: Stop) -> StopProof;
    async fn read_log(
        &self,
        run: &WatchedRun,
        file: LogFile,
        range: ByteRange,
        ident: Option<&FileIdent>,
    ) -> Result<LogPage>;
    async fn quote(&self, _run: &WatchedRun, _launch: &LaunchSpec) -> Result<Option<Quote>> {
        Ok(None)
    }
    async fn signals(&self, _run: &WatchedRun, _fold: Fold<'_>) -> Result<Option<Folded>> {
        Ok(None)
    }
    async fn release(&self, _why: Release<'_>) -> Result<()> {
        Ok(())
    }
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

#[async_trait]
// async-trait marks its boxed futures `#[must_use]`; clippy 1.99 flags that generated code.
#[allow(clippy::double_must_use)]
pub(crate) trait ComputeBackend: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    async fn preflight(&self, spec: &RunSpec) -> Result<Preflight>;
    async fn stage_source(
        &self,
        project: &LocalProject,
        experiment: &LocalExperiment,
    ) -> Result<SourceSnapshot>;
    async fn prepare(
        &self,
        spec: &RunSpec,
        source: &SourceSnapshot,
        run_id: &str,
        command: &str,
    ) -> Result<LaunchSpec>;
}
