pub use orx_compute::adapters;
pub mod bus;
pub use orx_system::clock;
pub(crate) mod estimate;
pub(crate) mod flags;
pub use orx_compute::handle;
pub use orx_system::locks;
pub(crate) mod media;
pub(crate) mod monitor;
pub mod notify;
pub mod process;
pub mod reconcile;
pub(crate) mod rules;
pub mod runtime;
pub mod submit;
pub use orx_remote::transport;
pub(crate) mod view;
pub(crate) mod watch;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::OwnedMutexGuard;

use crate::error::{anyhow, Result};
use crate::store::{Contact, EngineRunState, Store, StoreExt, StoredRun, SubmissionFence};
use bus::Bus;
use clock::Clock;
use handle::Handle;
pub use orx_host_proto::{ByteRange, FileIdent, LogFile, LogPage};

pub use crate::store::Phase;

pub use orx_compute::api::{
    Backend, CancelOutcome, LaunchError, Observation, Recovery, RunIntent, WatchedRun,
};

fn intent(run: &StoredRun, state: &EngineRunState) -> Result<RunIntent> {
    record(run, state)?.intent()
}

fn record(run: &StoredRun, state: &EngineRunState) -> Result<orx_compute::api::RunRecord> {
    Ok(orx_compute::api::RunRecord {
        run: orx_compute::api::Run {
            id: run.id.clone(),
            command: run.command.clone(),
            backend_json: run.backend_json.clone(),
            commit_sha: run.commit_sha.clone(),
            cancel_requested: run.cancel_requested,
            created_at: run.created_at,
        },
        launch: state
            .launch
            .clone()
            .map(serde_json::from_value)
            .transpose()?,
        spec_digest: state.spec_digest.clone(),
        terminal: phase_of(run)?.is_terminal(),
        started: state.started_at.is_some(),
        cancel_accepted: state.cancel_accepted_at.is_some(),
        live: state.contact == Contact::Live,
        needs_auth_since: match state.contact {
            Contact::NeedsAuth { since, .. } => Some(since),
            _ => None,
        },
    })
}

pub fn contact(contact: orx_compute::api::Contact) -> Contact {
    match contact {
        orx_compute::api::Contact::Live => Contact::Live,
        orx_compute::api::Contact::Unreachable { since, cause } => {
            Contact::Unreachable { since, cause }
        }
        orx_compute::api::Contact::NeedsAuth { since, cause } => {
            Contact::NeedsAuth { since, cause }
        }
    }
}

pub struct Fence<'a> {
    store: &'a Mutex<Store>,
    run: &'a StoredRun,
    attempt: u32,
    taken_at: i64,
}

impl orx_compute::api::Fence for Fence<'_> {
    fn cancelled(&self) -> bool {
        lock(self.store)
            .engine_run_state(&self.run.id)
            .ok()
            .flatten()
            .is_some_and(|state| state.cancel_accepted_at.is_some())
    }

    fn record_submitter(&self, pid: u32) -> Result<()> {
        let submitter = process::identity(pid)
            .ok_or_else(|| anyhow!("Could not read submitter {pid}'s identity"))?;
        let fence = SubmissionFence {
            taken_at: self.taken_at,
            submitter: Some(submitter),
        };
        if lock(self.store).record_submitter(&self.run.id, self.attempt, &fence)? {
            Ok(())
        } else {
            Err(anyhow!(
                "Run {} no longer awaits attempt {}",
                self.run.id,
                self.attempt
            ))
        }
    }

    fn env(&self) -> Result<orx_compute::api::RunEnv> {
        crate::config::run_env(self.run)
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
    clock: Arc<dyn Clock>,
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
    handle::is_engine_row(&run.backend_json)
}

pub fn handle_of(run: &StoredRun) -> Option<Handle> {
    handle::of(&run.backend_json)
}

#[async_trait]
impl orx_compute::api::RunBook for Engine {
    fn record(&self, run_id: &str) -> Result<orx_compute::api::RunRecord> {
        let (run, state) = self.load(run_id)?;
        record(&run, &state)
    }

    fn launch(&self, run_id: &str) -> Result<Option<orx_compute::api::LaunchSpec>> {
        let launch = self
            .store()
            .engine_run_state(run_id)?
            .and_then(|state| state.launch);
        Ok(launch.map(serde_json::from_value).transpose()?)
    }

    fn env(&self, run: &orx_compute::api::Run) -> Result<orx_compute::api::RunEnv> {
        let (stored, _) = self.load(&run.id)?;
        crate::config::run_env(&stored)
    }

    fn try_gate(&self, run_id: &str) -> Option<OwnedMutexGuard<()>> {
        Engine::try_gate(self, run_id)
    }

    fn now_ms(&self) -> i64 {
        self.clock.wall_ms()
    }

    fn set_backend_json(&self, run_id: &str, backend_json: &serde_json::Value) -> Result<()> {
        self.store().set_backend_json(run_id, backend_json)
    }

    fn record_price(&self, run_id: &str, quote: &orx_compute::api::Quote) -> Result<bool> {
        self.store().record_run_price(run_id, quote)
    }

    fn run_patterns(&self, run_id: &str) -> Result<orx_signals::Config> {
        self.store().run_patterns(run_id)
    }

    fn observe(&self, run_id: &str, observation: Observation) -> Result<()> {
        Engine::observe(self, run_id, observation)
    }

    async fn cancel(&self, backend: &dyn Backend, run_id: &str, reason: &str) -> Result<bool> {
        Engine::cancel(self, backend, run_id, reason).await
    }
}
