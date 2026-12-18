#![forbid(clippy::disallowed_methods, clippy::disallowed_macros)]

mod bus;
mod chat;
pub mod commands;
mod db;
mod env;
pub mod estimate;
pub mod experiments;
pub mod flags;
mod ledger;
mod locks;
pub mod logs;
pub mod media;
pub mod monitor;
pub mod notify;
pub mod process;
mod reconcile;
mod remote_cleanup;
pub mod resolve;
mod rules;
pub mod run;
mod runtime;
mod signals;
pub mod spend;
pub mod submit;
pub mod view;
pub mod watch;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;

use crate::db::RunsDb;
use bus::Bus;
pub use bus::RunEvent;
pub use chat::{ChatActiveRun, ChatShownRun, ChatShownRunList, NoticeOutcome, SessionExperiments};
pub use commands::{Find, Runs};
use compute::backend::{
    phase_of, Backend, ByteRange, Fence, FileIdent, LaunchError, LogFile, LogPage, Observation,
    Recovery, RunIntent, Stop, StopProof, WatchedRun,
};
use compute::handle::{handle_of, is_engine_row, Handle};
pub use compute::Phase;
use compute::{Contact, EngineRunState, StoredRun, SubmissionFence};
pub use db::{
    chat_has_active_run, chat_report_notices, chat_report_runs, chats_launched_run_since,
    chats_results_since, chats_with_pending_notices, chats_with_run_after_ended,
    cleanup_orphaned_run_artifacts, count_active_runs, experiments, first_run_end,
    is_terminal_status, retire_legacy_runs, AfterQuit, OrphanPass, PendingWork, RunNotice,
    RunTables, StopBy, StopContext, FLAG_DELIVERY_UNCONFIRMED, INCOMPLETE_SIGNAL_NOTICE,
    ORPHAN_PASS_BUDGET, SIGNAL_AVAILABILITY_PREFIX, TERMINAL, WATCH_FLAG,
};
pub use runtime::{ComputeAction, ComputeArgs, PromptEndpoint};
use store::Store;
use system::clock::Clock;
use system::error::{anyhow, Result};

pub(crate) struct StoreFence<'a> {
    store: &'a Mutex<Store>,
    run_id: &'a str,
    attempt: u32,
    taken_at: i64,
}

impl Fence for StoreFence<'_> {
    fn cancelled(&self) -> bool {
        RunsDb(&lock(self.store))
            .engine_run_state(self.run_id)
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
        if RunsDb(&lock(self.store)).record_submitter(self.run_id, self.attempt, &fence)? {
            Ok(())
        } else {
            Err(anyhow!(
                "Run {} no longer awaits attempt {}",
                self.run_id,
                self.attempt
            ))
        }
    }
}

#[derive(Default)]
struct Memory {
    gates: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    outages: HashMap<String, Duration>,
    retries: HashMap<String, (u32, Duration)>,
    cancels_sent: HashSet<String>,
    verifying: HashMap<String, Weak<()>>,
    notify: HashMap<String, u64>,
    logs: HashMap<String, u64>,
    cancel_errors: HashMap<String, String>,
}

pub(crate) struct Engine {
    store: Mutex<Store>,
    clock: Arc<dyn Clock>,
    pub bus: Bus,
    memory: Mutex<Memory>,
    owners: store::Owners,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Engine {
    pub fn new(store: Store, clock: Arc<dyn Clock>, owners: store::Owners) -> Self {
        Self {
            store: Mutex::new(store),
            clock,
            bus: Bus::new(),
            memory: Mutex::default(),
            owners,
        }
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        lock(&self.memory)
    }

    pub(crate) fn cancel_error(&self, run_id: &str) -> Option<String> {
        self.memory().cancel_errors.get(run_id).cloned()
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
                && RunsDb(&self.store())
                    .accept_run_stop(run_id, None, None)?
                    .is_some());
        let Some(handle) = handle_of(&run) else {
            return Ok(());
        };
        let deliverable = matches!(
            state.contact,
            Contact::Live | Contact::Unreconciled { .. } | Contact::Stopping { .. }
        ) || handle.is_rental();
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
        let what = if reconcile::is_tombstone(phase, &state.contact) {
            Stop::Leftovers
        } else {
            Stop::Run
        };
        let outcome = backend.stop(&watched, what).await;
        let refused = match &outcome {
            StopProof::Undelivered { detail } if !phase.is_terminal() => Some(detail.clone()),
            _ => None,
        };
        let changed = {
            let mut memory = self.memory();
            if matches!(outcome, StopProof::Undelivered { .. }) {
                memory.cancels_sent.remove(run_id);
            }
            let errors = &mut memory.cancel_errors;
            match refused {
                Some(detail) => errors.insert(run_id.into(), detail.clone()) != Some(detail),
                None => errors.remove(run_id).is_some(),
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

    pub(crate) fn notices_queued(&self, chats: Vec<String>) {
        if !chats.is_empty() {
            self.bus.publish(bus::RunEvent::Notices { chats });
        }
    }

    fn load(&self, run_id: &str) -> Result<(StoredRun, EngineRunState)> {
        load(&self.store(), run_id)
    }
}

fn load(store: &Store, run_id: &str) -> Result<(StoredRun, EngineRunState)> {
    let missing = || anyhow!("Run {run_id} not found");
    let run = RunsDb(store).get_run(run_id)?.ok_or_else(missing)?;
    let state = RunsDb(store)
        .engine_run_state(run_id)?
        .ok_or_else(missing)?;
    Ok((run, state))
}
