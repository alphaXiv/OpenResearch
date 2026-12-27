use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use crate::ctx::{turn_ctx_from_stored, TurnCtx, TurnOverrides};
use crate::db::StoredChatTurn;
use crate::interrupt::StopMode;
use crate::{LeaseGate, Turns};
use agents::contract::DeliveryState;
use agents::transcript::WireMessage;
use store::{LocalProject, Store, StoredChatSession};
use system::error::Result;

pub(crate) struct ActiveTurn {
    pub(crate) handle: tokio::task::JoinHandle<()>,
    pub(crate) stop: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) message_id: String,
    pub(crate) turn_id: String,
}

pub(crate) enum TurnState {
    Reserved {
        turn_id: Option<String>,
        token: uuid::Uuid,
    },
    Switching(uuid::Uuid),
    Draining,
    Active(ActiveTurn),
    Cancelling,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Occupied {
    Running { turn_id: Option<String> },
    Switching,
    Draining,
    Stopping,
}

impl Occupied {
    fn of(state: &TurnState) -> Self {
        match state {
            TurnState::Reserved { turn_id, .. } => Occupied::Running {
                turn_id: turn_id.clone(),
            },
            TurnState::Active(active) => Occupied::Running {
                turn_id: Some(active.turn_id.clone()),
            },
            TurnState::Switching(_) => Occupied::Switching,
            TurnState::Draining => Occupied::Draining,
            TurnState::Cancelling => Occupied::Stopping,
        }
    }
}

pub enum Reserve<'a> {
    Turn(Option<&'a mut TurnOverrides>),
    Idle { allow_queued: bool },
    Switch,
    Drain,
    TakeDrain,
}

pub struct Admission<'a> {
    host: &'a Arc<Turns>,
    slots: tokio::sync::MutexGuard<'a, HashMap<String, TurnState>>,
    session_id: &'a str,
}

impl<'a> Admission<'a> {
    pub fn deleting(&self) -> bool {
        self.host
            .deleting_sessions
            .lock()
            .unwrap()
            .contains(self.session_id)
    }

    pub fn occupied(&self) -> Option<Occupied> {
        self.slots.get(self.session_id).map(Occupied::of)
    }

    pub fn claim_lease(&self) -> bool {
        self.host.claim_durable_turn(self.session_id)
    }

    pub fn reserve(&mut self) -> Reservation {
        Reservation::reserve(self.host, self.session_id, &mut self.slots)
    }

    pub fn launching(self, guard: Reservation, turn_id: &str) -> Option<Launching<'a>> {
        let Admission {
            host, mut slots, ..
        } = self;
        if !guard.bind_locked(&mut slots, turn_id) {
            guard.defuse();
            return None;
        }
        Some(Launching { slots, host, guard })
    }
}

pub struct Launching<'a> {
    slots: tokio::sync::MutexGuard<'a, HashMap<String, TurnState>>,
    host: &'a Arc<Turns>,
    guard: Reservation,
}

impl Launching<'_> {
    pub fn reservation(&self) -> &Reservation {
        &self.guard
    }

    pub fn launch(self, start: TurnStart) -> Result<Option<String>> {
        self.host
            .launch_turn_ctx_locked(start.0, self.guard, self.slots)
    }
}

pub struct TurnStart(TurnCtx);

impl TurnStart {
    pub fn delivering(mut self, delivery: DeliveryState, continuation: bool) -> Self {
        self.0.delivery_state = delivery;
        self.0.continuation = continuation;
        self
    }

    pub fn session_id(&self) -> &str {
        &self.0.session_id
    }

    pub fn harness(&self) -> &agents::Harness {
        &self.0.harness
    }

    pub fn model(&self) -> Option<&str> {
        self.0.model.as_deref()
    }

    pub fn profile(&self) -> Option<&str> {
        self.0.profile.as_deref()
    }
}

pub struct Reservation {
    host: Arc<Turns>,
    session_id: String,
    token: uuid::Uuid,
    armed: bool,
}

impl Reservation {
    pub(crate) fn reserve(
        host: &Arc<Turns>,
        session_id: &str,
        slots: &mut HashMap<String, TurnState>,
    ) -> Self {
        let guard = Self::adopt(host, session_id);
        slots.insert(
            session_id.to_string(),
            TurnState::Reserved {
                turn_id: None,
                token: guard.token,
            },
        );
        guard
    }

    pub(crate) fn owns(&self, state: Option<&TurnState>) -> bool {
        matches!(state, Some(TurnState::Reserved { token, .. }) if *token == self.token)
    }

    fn adopt(host: &Arc<Turns>, session_id: &str) -> Self {
        Self {
            host: host.clone(),
            session_id: session_id.to_string(),
            token: uuid::Uuid::new_v4(),
            armed: true,
        }
    }

    pub(crate) async fn claim(
        host: &Arc<Turns>,
        session_id: &str,
        overrides: Option<&mut TurnOverrides>,
    ) -> Option<Self> {
        if host.deleting_sessions.lock().unwrap().contains(session_id) {
            return None;
        }
        let mut turns = host.slots.lock().await;
        if host.deleting_sessions.lock().unwrap().contains(session_id)
            || turns.contains_key(session_id)
        {
            return None;
        }
        if !host.claim_durable_turn(session_id) {
            return None;
        }
        let guard = Self::reserve(host, session_id, &mut turns);
        if let Some(overrides) = overrides {
            host.observer().reserved(session_id, overrides);
        }
        Some(guard)
    }

    pub(crate) async fn claim_idle(
        host: &Arc<Turns>,
        session_id: &str,
        switching: bool,
        allow_queued: bool,
    ) -> Option<Self> {
        if host.deleting_sessions.lock().unwrap().contains(session_id) {
            return None;
        }
        let mut turns = host.slots.lock().await;
        if host.deleting_sessions.lock().unwrap().contains(session_id)
            || turns.contains_key(session_id)
            || !allow_queued
                && host
                    .observer()
                    .queued_sessions()
                    .iter()
                    .any(|queued| queued == session_id)
            || (!switching
                && (host.stopped.lock().unwrap().contains(session_id)
                    || host
                        .observer()
                        .queue_state(session_id, crate::QueueQuery::Paused)))
        {
            return None;
        }
        if !host.claim_durable_turn(session_id) {
            return None;
        }
        if switching {
            let guard = Self::adopt(host, session_id);
            turns.insert(session_id.to_string(), TurnState::Switching(guard.token));
            Some(guard)
        } else {
            Some(Self::reserve(host, session_id, &mut turns))
        }
    }

    pub(crate) fn defuse(mut self) {
        self.armed = false;
    }

    pub async fn release(mut self) {
        self.release_in_place().await;
    }

    pub(crate) async fn release_in_place(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let held = self.host.held_reply(&self.session_id).await;
        let delegator = Store::open()
            .ok()
            .and_then(|store| self.host.delegator(&store, &self.session_id));
        let next = {
            let mut turns = self.host.slots.lock().await;
            let slot = turns.get(&self.session_id);
            if !self.owns(slot)
                && !matches!(slot, Some(TurnState::Switching(token)) if *token == self.token)
            {
                return;
            }
            let drains = self
                .host
                .observer()
                .queue_state(&self.session_id, crate::QueueQuery::Drains);
            let next = self
                .host
                .pass_slot(&mut turns, &self.session_id, drains, held.as_deref());
            if !matches!(next, SlotHolder::HeldReply(_)) {
                self.host.clear_bridge_prompted(&self.session_id);
            }
            self.host.emit_busy(
                &self.session_id,
                !matches!(next, SlotHolder::None),
                delegator,
            );
            next
        };
        self.host
            .observer()
            .notify(crate::Notice::SlotPassed {
                session_id: &self.session_id,
                next,
                ended: false,
            })
            .await;
    }
}

impl Reservation {
    pub fn announce(&self, delegator: Option<String>) {
        self.host.emit_busy(&self.session_id, true, delegator);
    }

    fn bind_locked(&self, slots: &mut HashMap<String, TurnState>, turn_id: &str) -> bool {
        if let Some(TurnState::Reserved {
            turn_id: reserved,
            token,
        }) = slots.get_mut(&self.session_id)
        {
            if *token == self.token {
                *reserved = Some(turn_id.to_string());
                return true;
            }
        }
        false
    }

    pub async fn bind(&self, turn_id: &str) {
        self.bind_locked(&mut *self.host.slots.lock().await, turn_id);
    }

    pub fn prepare(
        &self,
        store: &Store,
        session: &StoredChatSession,
        project: LocalProject,
        turn: &StoredChatTurn,
        assistant: WireMessage,
    ) -> Result<TurnStart> {
        turn_ctx_from_stored(self.host.clone(), store, session, project, turn, assistant)
            .map(TurnStart)
    }

    pub fn prepare_with_text(
        &self,
        text: String,
        session: &StoredChatSession,
        project: LocalProject,
        turn: &StoredChatTurn,
        assistant: WireMessage,
    ) -> Result<TurnStart> {
        crate::ctx::turn_ctx_from_text(self.host.clone(), text, session, project, turn, assistant)
            .map(TurnStart)
    }

    pub async fn launch(self, start: TurnStart) -> Result<Option<String>> {
        let host = self.host.clone();
        host.launch_turn_ctx(start.0, self).await
    }

    pub async fn compact_then<F, Fut>(
        self,
        plan: crate::compaction::ResumeCompaction,
        resume: F,
    ) -> std::result::Result<(), Reservation>
    where
        F: FnOnce(Reservation) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let host = self.host.clone();
        host.spawn_resume_compaction(plan, self, resume).await
    }

    pub fn plan_compaction(
        &self,
        store: &Store,
        flag_wake: bool,
    ) -> Option<crate::compaction::ResumeCompaction> {
        self.host
            .plan_resume_compaction(store, &self.session_id, flag_wake)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let host = self.host.clone();
        let session_id = self.session_id.clone();
        let token = self.token;
        tokio::spawn(async move {
            Self {
                host,
                session_id,
                token,
                armed: true,
            }
            .release()
            .await;
        });
    }
}

pub enum SlotHolder<R = Reservation> {
    Queue,
    HeldReply(R),
    None,
}

pub struct DeletionLease {
    host: Arc<Turns>,
    session_id: String,
}

impl DeletionLease {
    pub async fn end_chat(&self) {
        let _ = self
            .host
            .stop_turn(&self.session_id, StopMode::Cancel)
            .await;
        agents::end_session(&self.session_id, agents::contract::EndReason::Ended).await;
        self.host
            .respond_locks
            .lock()
            .await
            .remove(&self.session_id);
    }
}

impl Drop for DeletionLease {
    fn drop(&mut self) {
        self.host
            .deleting_sessions
            .lock()
            .unwrap()
            .remove(&self.session_id);
    }
}

impl Turns {
    pub async fn reserve(
        self: &Arc<Self>,
        session_id: &str,
        kind: Reserve<'_>,
    ) -> Option<Reservation> {
        match kind {
            Reserve::Turn(overrides) => Reservation::claim(self, session_id, overrides).await,
            Reserve::Idle { allow_queued } => {
                Reservation::claim_idle(self, session_id, false, allow_queued).await
            }
            Reserve::Switch => Reservation::claim_idle(self, session_id, true, true).await,
            Reserve::Drain => {
                let mut turns = self.slots.lock().await;
                if self.deleting_sessions.lock().unwrap().contains(session_id)
                    || turns.contains_key(session_id)
                    || self
                        .observer()
                        .queue_state(session_id, crate::QueueQuery::WaitingForSignIn)
                    || !self.claim_durable_turn(session_id)
                {
                    None
                } else {
                    turns.insert(session_id.to_string(), TurnState::Draining);
                    let mut drained = Reservation::adopt(self, session_id);
                    drained.armed = false;
                    Some(drained)
                }
            }
            Reserve::TakeDrain => {
                let mut turns = self.slots.lock().await;
                if !matches!(turns.get(session_id), Some(TurnState::Draining)) {
                    return None;
                }
                Some(Reservation::reserve(self, session_id, &mut turns))
            }
        }
    }

    pub async fn admit<'a>(self: &'a Arc<Self>, session_id: &'a str) -> Admission<'a> {
        Admission {
            host: self,
            slots: self.slots.lock().await,
            session_id,
        }
    }

    pub fn state(&self) -> State<'_> {
        State(self)
    }

    pub async fn busy(&self) -> Vec<String> {
        self.slots.lock().await.keys().cloned().collect()
    }

    pub(crate) async fn is_busy(&self, session_id: &str) -> bool {
        self.slots.lock().await.contains_key(session_id)
    }

    pub async fn while_idle<T, F: std::future::Future<Output = Result<T>>>(
        &self,
        store: Store,
        session_ids: impl FnOnce(&Store) -> Result<Vec<String>>,
        f: impl FnOnce(Vec<String>) -> F,
    ) -> Result<Option<T>> {
        let turns = self.slots.lock().await;
        let sessions = session_ids(&store)?;
        for session_id in &sessions {
            if turns.contains_key(session_id)
                || self
                    .leases
                    .at(store.data_dir())
                    .chat_turn_leased(session_id)?
            {
                return Ok(None);
            }
        }
        f(sessions).await.map(Some)
    }

    pub fn delete(self: &Arc<Self>, session_id: &str) -> Option<DeletionLease> {
        let mut deleting = self.deleting_sessions.lock().unwrap();
        if !deleting.insert(session_id.to_string()) {
            return None;
        }
        Some(DeletionLease {
            host: self.clone(),
            session_id: session_id.to_string(),
        })
    }

    pub fn release_turn_leases(&self) {
        let claims = std::mem::take(&mut *self.durable_turns.lock().unwrap());
        let Ok(store) = Store::open() else {
            return;
        };
        for (session_id, token) in claims {
            let _ = self
                .leases
                .at(store.data_dir())
                .release_chat_turn(&session_id, &token);
        }
    }

    pub(crate) fn claim_durable_turn(&self, session_id: &str) -> bool {
        if self.exiting.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        let mut claims = self.durable_turns.lock().unwrap();
        if claims.contains_key(session_id) {
            return false;
        }
        let token = uuid::Uuid::new_v4().to_string();
        let Ok(store) = Store::open() else {
            return false;
        };
        let held: Vec<String> = claims.values().cloned().collect();
        if !matches!(
            self.leases
                .at(store.data_dir())
                .claim_chat_turn(session_id, &token, &held),
            Ok(true)
        ) {
            return false;
        }
        claims.insert(session_id.to_string(), token);
        true
    }

    pub(crate) fn release_durable_turn(&self, session_id: &str) {
        let token = self.durable_turns.lock().unwrap().remove(session_id);
        if let (Some(token), Ok(store)) = (token, Store::open()) {
            let _ = self
                .leases
                .at(store.data_dir())
                .release_chat_turn(session_id, &token);
        }
    }

    fn renew_turn_leases(&self) -> Vec<(String, String)> {
        let claims = self.durable_turns.lock().unwrap().clone();
        let Ok(store) = Store::open() else {
            return Vec::new();
        };
        let mut lost = Vec::new();
        for (session_id, token) in claims {
            if matches!(
                self.leases
                    .at(store.data_dir())
                    .renew_chat_turn(&session_id, &token),
                Ok(false)
            ) {
                lost.push((session_id, token));
            }
        }
        lost
    }
}

pub struct State<'a>(&'a Turns);

impl State<'_> {
    pub async fn occupied(&self, session_id: &str) -> Option<Occupied> {
        self.0.slots.lock().await.get(session_id).map(Occupied::of)
    }

    pub fn deleting(&self, session_id: &str) -> bool {
        self.0
            .deleting_sessions
            .lock()
            .unwrap()
            .contains(session_id)
    }

    pub fn held(&self, session_id: &str) -> bool {
        self.0.stopped.lock().unwrap().contains(session_id)
    }

    pub fn exiting(&self) -> bool {
        self.0.exiting.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn held_leases(&self) -> Vec<String> {
        self.0
            .durable_turns
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    pub async fn stopped_by_restart(&self) -> std::collections::HashSet<String> {
        self.0.stopped_by_restart().await
    }
}

pub(crate) async fn keep_leases(turns: Weak<Turns>, gate: LeaseGate) {
    loop {
        tokio::time::sleep(system::clock::paced(Duration::from_secs(3))).await;
        if gate.moving() {
            continue;
        }
        let _data_dir_guard = gate.lock().await;
        if gate.moving() {
            continue;
        }
        let Some(turns) = turns.upgrade() else {
            return;
        };
        let Some(observer) = turns.observer.upgrade() else {
            continue;
        };
        let lost = turns.renew_turn_leases();
        for (session_id, token) in &lost {
            let _ = turns
                .stop_turn(session_id, StopMode::LeaseLost(token.clone()))
                .await;
        }
        if !lost.is_empty() {
            observer.notify(crate::Notice::LeasesLost).await;
        }
    }
}
