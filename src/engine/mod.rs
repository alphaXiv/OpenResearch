pub mod bus;
pub(crate) mod estimate;
pub(crate) mod flags;
pub mod locks;
pub(crate) mod media;
pub(crate) mod monitor;
pub mod notify;
pub mod process;
pub mod reconcile;
pub(crate) mod rules;
pub mod runtime;
pub(crate) mod signals;
pub mod submit;
pub(crate) mod view;
pub(crate) mod watch;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;

use crate::compute::api::{
    Backend, ByteRange, CancelOutcome, FileIdent, LaunchError, LogFile, LogPage, Observation,
    Recovery, RunIntent, WatchedRun,
};
use crate::compute::handle::{handle_of, is_engine_row, Handle};
use bus::Bus;
pub use store::Phase;
use store::{Contact, EngineRunState, Store, StoredRun, SubmissionFence};
use system::clock::Clock;
use system::error::{anyhow, Result};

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

#[derive(Default)]
struct Memory {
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
    pub(crate) clock: Arc<dyn Clock>,
    pub bus: Bus,
    memory: Mutex<Memory>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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

    pub(crate) fn store(&self) -> MutexGuard<'_, Store> {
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

    pub(crate) fn try_gate(&self, run_id: &str) -> Option<OwnedMutexGuard<()>> {
        self.gate(run_id).try_lock_owned().ok()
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
                Ok::<_, system::error::Error>(())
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
        locks::hold(run_id);
        let (run, state) = self.load(run_id)?;
        let phase = phase_of(&run)?;
        let wanted = reconcile::is_tombstone(phase, &state.contact)
            || (matches!(phase, Phase::Starting | Phase::Running)
                && self.store().accept_run_stop(run_id, None, None)?.is_some());
        let Some(handle) = handle_of(&run) else {
            return Ok(());
        };
        let deliverable = matches!(
            state.contact,
            Contact::Live | Contact::Unreconciled { .. } | Contact::Stopping { .. }
        ) || matches!(&handle, Handle::OpenResearch { .. });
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

    pub(crate) fn load(&self, run_id: &str) -> Result<(StoredRun, EngineRunState)> {
        load(&self.store(), run_id)
    }
}

fn load(store: &Store, run_id: &str) -> Result<(StoredRun, EngineRunState)> {
    let missing = || anyhow!("Run {run_id} not found");
    let run = store.get_run(run_id)?.ok_or_else(missing)?;
    let state = store.engine_run_state(run_id)?.ok_or_else(missing)?;
    Ok((run, state))
}

pub(crate) fn phase_of(run: &StoredRun) -> Result<Phase> {
    Phase::parse(&run.status).ok_or_else(|| anyhow!("Unknown run status: {}", run.status))
}
