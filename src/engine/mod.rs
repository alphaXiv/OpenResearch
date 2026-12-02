pub mod adapters;
pub mod bus;
pub mod clock;
pub(crate) mod estimate;
pub(crate) mod flags;
pub mod handle;
pub(crate) mod json;
pub mod legacy;
pub mod locks;
pub(crate) mod media;
pub(crate) mod monitor;
pub mod notify;
pub mod process;
pub mod reconcile;
pub(crate) mod rules;
pub mod runtime;
pub mod ssh_config_cleanup;
pub mod submit;
pub mod transport;
pub(crate) mod view;
pub(crate) mod watch;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::OwnedMutexGuard;

use crate::error::{anyhow, Result};
use crate::jobs::BackendDescriptor;
use crate::store::{Contact, EngineRunState, LaunchSpec, Quote, Store, StoredRun, SubmissionFence};
use bus::Bus;
use clock::Clock;
use handle::Handle;
use locks::RunLocks;
pub use orx_host_proto::{ByteRange, FileIdent, LogFile, LogPage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Submitting,
    Starting,
    Running,
    Done,
    Failed,
    Cancelled,
    Lost,
}

impl Phase {
    pub fn parse(status: &str) -> Option<Self> {
        Some(match status {
            "submitting" => Self::Submitting,
            "starting" => Self::Starting,
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "lost" => Self::Lost,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Submitting => "submitting",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Lost => "lost",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::Submitting => 0,
            Self::Starting => 1,
            Self::Running => 2,
            Self::Done | Self::Failed | Self::Cancelled | Self::Lost => 3,
        }
    }

    pub fn is_terminal(self) -> bool {
        self.rank() == 3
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
    Survivors { count: usize },
    Pending,
    Undelivered { detail: String },
}

#[derive(Debug)]
pub enum LaunchError {
    Rejected { reason: String },
    Blocked { contact: crate::store::Contact },
    Interrupted { detail: String },
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::store::Contact;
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
    fn new(run: StoredRun, state: &EngineRunState) -> Result<Self> {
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

pub struct Fence<'a> {
    store: &'a Mutex<Store>,
    run_id: &'a str,
    attempt: u32,
    taken_at: i64,
}

impl Fence<'_> {
    pub fn cancelled(&self) -> bool {
        lock(self.store)
            .engine_run_state(self.run_id)
            .ok()
            .flatten()
            .is_some_and(|state| state.cancel_accepted_at.is_some())
    }

    /// For a launch done by a child process. Record it before the child can act (e.g. have it
    /// wait on stdin), so recovery after a crash waits for it instead of racing it.
    pub fn record_submitter(&self, pid: u32) -> Result<()> {
        let submitter = process::identity(pid)
            .ok_or_else(|| anyhow!("Could not read submitter {pid}'s identity"))?;
        let fence = SubmissionFence {
            taken_at: self.taken_at,
            submitter: Some(submitter),
        };
        if lock(self.store).record_submitter(self.run_id, self.attempt, &fence)? {
            Ok(())
        } else {
            Err(anyhow!(
                "Run {} no longer awaits attempt {}",
                self.run_id,
                self.attempt
            ))
        }
    }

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
pub trait Backend: Send + Sync {
    async fn launch(&self, intent: &RunIntent, fence: &Fence<'_>) -> Result<Handle, LaunchError>;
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

pub(crate) const ORPHANED_RUN_SETTLE_MS: i64 = 5 * 60 * 1000;

#[derive(Default)]
struct Memory {
    locks: RunLocks,
    gates: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    outages: HashMap<String, Duration>,
    retries: HashMap<String, (u32, Duration)>,
    cancels_sent: HashSet<String>,
    verifying: HashMap<String, Weak<()>>,
    cancel_errors: HashMap<String, String>,
    notify: HashMap<String, u64>,
    logs: HashMap<String, u64>,
}

pub struct Engine {
    store: Mutex<Store>,
    clock: Arc<dyn Clock>,
    pub bus: Bus,
    memory: Mutex<Memory>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Engine {
    pub fn new(store: Store, clock: Arc<dyn Clock>) -> Self {
        Self {
            store: Mutex::new(store),
            clock,
            bus: Bus::new(),
            memory: Mutex::default(),
        }
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        lock(&self.memory)
    }

    fn gate(&self, run_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.memory()
            .gates
            .entry(run_id.into())
            .or_default()
            .clone()
    }

    fn try_gate(&self, run_id: &str) -> Option<OwnedMutexGuard<()>> {
        self.gate(run_id).try_lock_owned().ok()
    }

    fn own(&self, run_id: &str) -> Result<bool> {
        let paths = self.store().supervisor_lock_paths(run_id)?;
        self.memory().locks.acquire(run_id, paths)
    }

    pub fn holds(&self, run_id: &str) -> bool {
        self.memory().locks.holds(run_id)
    }

    pub async fn apply_observations(
        &self,
        backend: &dyn Backend,
        runs: &[WatchedRun],
        observations: Vec<(String, Observation)>,
    ) {
        for (id, observation) in observations {
            if let Err(error) = self.observe(&id, observation) {
                eprintln!("orx up: run {id}: {error:#}");
            }
        }
        for watched in runs {
            let id = &watched.id;
            let settled = async {
                let (run, state) = self.load(id)?;
                let phase = phase_of(&run)?;
                let tombstone = reconcile::is_tombstone(phase, &state.contact);
                if phase.is_terminal() && !tombstone {
                    self.memory().logs.remove(id);
                } else if run.cancel_requested || state.cancel_accepted_at.is_some() || tombstone {
                    self.deliver_cancel(backend, id).await?;
                }
                Ok::<_, crate::error::Error>(())
            };
            if let Err(error) = settled.await {
                eprintln!("orx up: run {id}: {error:#}");
            }
        }
    }

    pub fn delivering_cancel(&self, run_id: &str) -> bool {
        self.memory()
            .verifying
            .get(run_id)
            .is_some_and(|attempt| attempt.strong_count() > 0)
    }

    pub async fn deliver_cancel(&self, backend: &dyn Backend, run_id: &str) -> Result<()> {
        if !self.own(run_id)? {
            return Ok(());
        }
        let (run, state) = self.load(run_id)?;
        let phase = phase_of(&run)?;
        let wanted = reconcile::is_tombstone(phase, &state.contact)
            || (matches!(phase, Phase::Starting | Phase::Running)
                && self.store().accept_run_cancel(run_id, None)?.is_some());
        let Some(handle) = handle_of(&run) else {
            return Ok(());
        };
        let deliverable = matches!(
            state.contact,
            Contact::Live | Contact::Unreconciled { .. } | Contact::Stopping { .. }
        ) || matches!(&handle, Handle::OpenResearch { .. })
            || matches!(&handle, Handle::Legacy { descriptor } if descriptor.kind == "openresearch_job");
        if !wanted || !deliverable {
            return Ok(());
        }
        let verifying = Arc::new(());
        {
            let _decisions = self.store();
            let mut memory = self.memory();
            if !memory.cancels_sent.insert(run_id.to_string()) {
                return Ok(());
            }
            memory
                .verifying
                .insert(run_id.to_string(), Arc::downgrade(&verifying));
        }
        let watched = WatchedRun {
            id: run.id.clone(),
            handle,
        };
        let outcome = if reconcile::is_tombstone(phase, &state.contact) {
            backend.cleanup(&watched).await
        } else {
            backend.cancel(&watched).await
        };
        let refused = match &outcome {
            CancelOutcome::Undelivered { detail } if !phase.is_terminal() => Some(detail.clone()),
            _ => None,
        };
        let changed = {
            let mut memory = self.memory();
            if matches!(outcome, CancelOutcome::Undelivered { .. }) {
                memory.cancels_sent.remove(run_id);
            }
            match refused {
                Some(detail) => {
                    memory.cancel_errors.insert(run_id.into(), detail.clone()) != Some(detail)
                }
                None => memory.cancel_errors.remove(run_id).is_some(),
            }
        };
        if changed {
            self.bus.publish(bus::RunEvent::Changed {
                run_id: run_id.into(),
                phase,
                contact: state.contact.clone(),
                cancelling: true,
            });
        }
        self.apply_cancel(&run, outcome)
    }

    pub fn cancel_error(&self, run_id: &str) -> Option<String> {
        self.memory().cancel_errors.get(run_id).cloned()
    }

    fn load(&self, run_id: &str) -> Result<(StoredRun, EngineRunState)> {
        load(&self.store(), run_id)
    }
}

fn load(store: &Store, run_id: &str) -> Result<(StoredRun, EngineRunState)> {
    let missing = || anyhow!("Run {run_id} not found");
    let run = store.get_run(run_id)?.ok_or_else(missing)?;
    let state = store.engine_run_state(run_id)?.ok_or_else(missing)?;
    Ok((run, state))
}

fn phase_of(run: &StoredRun) -> Result<Phase> {
    Phase::parse(&run.status).ok_or_else(|| anyhow!("Unknown run status: {}", run.status))
}

pub fn is_engine_row(run: &StoredRun) -> bool {
    serde_json::from_str::<EngineRow>(&run.backend_json)
        .is_ok_and(|row| row.kind.as_deref() == Some("engine"))
}

#[derive(serde::Deserialize)]
struct EngineRow {
    #[serde(default, deserialize_with = "json::lenient")]
    kind: Option<String>,
    #[serde(default)]
    handle: serde_json::Value,
}

pub fn handle_of(run: &StoredRun) -> Option<Handle> {
    if let Ok(row) = serde_json::from_str::<EngineRow>(&run.backend_json) {
        if row.kind.as_deref() == Some("engine") {
            return serde_json::from_value(row.handle).ok();
        }
    }
    let descriptor = BackendDescriptor::parse(&run.backend_json).ok()?;
    descriptor.job_id.is_some().then(|| Handle::Legacy {
        descriptor: Box::new(descriptor),
    })
}
