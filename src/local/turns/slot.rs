use std::sync::Arc;
use std::time::Duration;

use crate::local::chat::settings::stamp_turn_revisions;
use crate::local::chat::{news, ChatHost};
use crate::local::turns::adoption;
use crate::local::turns::ctx::TurnOverrides;
use crate::local::turns::interrupt::StopMode;
use crate::local::turns::launch::held_reply;
use store::Store;
use system::error::{anyhow, Result};

pub(crate) struct ActiveTurn {
    pub(crate) handle: tokio::task::JoinHandle<()>,
    pub(crate) message_id: String,
    pub(crate) turn_id: String,
}

pub(crate) enum TurnState {
    Reserved { turn_id: Option<String> },
    Switching,
    Draining,
    Active(ActiveTurn),
    Cancelling,
}

pub(crate) struct TurnGuard {
    pub(crate) host: Arc<ChatHost>,
    pub(crate) session_id: String,
    pub(crate) armed: bool,
}

impl TurnGuard {
    pub(crate) fn adopt(host: &Arc<ChatHost>, session_id: &str) -> Self {
        Self {
            host: host.clone(),
            session_id: session_id.to_string(),
            armed: true,
        }
    }

    pub(crate) async fn claim(
        host: &Arc<ChatHost>,
        session_id: &str,
        overrides: Option<&mut TurnOverrides>,
    ) -> Option<Self> {
        if host.deleting_sessions.lock().unwrap().contains(session_id) {
            return None;
        }
        let mut turns = host.turns.lock().await;
        if host.deleting_sessions.lock().unwrap().contains(session_id)
            || turns.contains_key(session_id)
        {
            return None;
        }
        if !host.claim_durable_turn(session_id) {
            return None;
        }
        turns.insert(
            session_id.to_string(),
            TurnState::Reserved { turn_id: None },
        );
        if let Some(overrides) = overrides {
            let mut plan_changes = host.plan_changes.lock().unwrap();
            let mut permission_changes = host.permission_changes.lock().unwrap();
            stamp_turn_revisions(
                overrides,
                session_id,
                &mut plan_changes,
                &mut permission_changes,
            );
        }
        Some(Self {
            host: host.clone(),
            session_id: session_id.to_string(),
            armed: true,
        })
    }

    pub(crate) async fn claim_idle(
        host: &Arc<ChatHost>,
        session_id: &str,
        reservation: TurnState,
    ) -> Option<Self> {
        if host.deleting_sessions.lock().unwrap().contains(session_id) {
            return None;
        }
        let mut turns = host.turns.lock().await;
        let queued = host.queued.lock().unwrap();
        if host.deleting_sessions.lock().unwrap().contains(session_id)
            || turns.contains_key(session_id)
            || queued
                .get(session_id)
                .is_some_and(|messages| !messages.is_empty())
            || (matches!(reservation, TurnState::Reserved { .. })
                && host.stopped.lock().unwrap().contains(session_id))
        {
            return None;
        }
        if !host.claim_durable_turn(session_id) {
            return None;
        }
        turns.insert(session_id.to_string(), reservation);
        Some(Self {
            host: host.clone(),
            session_id: session_id.to_string(),
            armed: true,
        })
    }

    pub(crate) fn defuse(mut self) {
        self.armed = false;
    }

    pub(crate) async fn release(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let held = held_reply(&self.session_id).await;
        let delegator = Store::open()
            .ok()
            .and_then(|store| ChatHost::delegator(&store, &self.session_id));
        let next = {
            let mut turns = self.host.turns.lock().await;
            if !matches!(
                turns.get(&self.session_id),
                Some(TurnState::Reserved { .. } | TurnState::Switching)
            ) {
                return;
            }
            let drains = self.host.drains_queue(&self.session_id);
            let next = self
                .host
                .pass_slot(&mut turns, &self.session_id, drains, held.as_deref());
            self.host
                .emit_busy(&self.session_id, next != SlotHolder::None, delegator);
            next
        };
        self.host.start_slot_holder(&self.session_id, next).await;
    }
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let host = self.host.clone();
        let session_id = self.session_id.clone();
        tokio::spawn(async move { TurnGuard::adopt(&host, &session_id).release().await });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotHolder {
    Queue,
    HeldReply,
    None,
}

impl ChatHost {
    pub async fn busy_sessions(&self) -> Vec<String> {
        self.turns.lock().await.keys().cloned().collect()
    }

    pub async fn is_busy(&self, session_id: &str) -> bool {
        self.turns.lock().await.contains_key(session_id)
    }

    pub async fn while_idle<T>(
        &self,
        session_ids: &[String],
        f: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let turns = self.turns.lock().await;
        for session_id in session_ids {
            if turns.contains_key(session_id) || Store::open()?.chat_turn_leased(session_id)? {
                return Err(anyhow!(
                    "Wait for the running chats to finish, then try again."
                ));
            }
        }
        f()
    }

    pub fn release_turn_leases(&self) {
        let claims = std::mem::take(&mut *self.durable_turns.lock().unwrap());
        let Ok(store) = Store::open() else {
            return;
        };
        for (session_id, token) in claims {
            let _ = store.release_chat_turn(&session_id, &token);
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
        if !matches!(store.claim_chat_turn(session_id, &token, &held), Ok(true)) {
            return false;
        }
        claims.insert(session_id.to_string(), token);
        true
    }

    pub(crate) fn release_durable_turn(&self, session_id: &str) {
        let token = self.durable_turns.lock().unwrap().remove(session_id);
        if let (Some(token), Ok(store)) = (token, Store::open()) {
            let _ = store.release_chat_turn(session_id, &token);
        }
    }

    pub(crate) fn renew_turn_leases(&self) -> Vec<(String, String)> {
        let claims = self.durable_turns.lock().unwrap().clone();
        let Ok(store) = Store::open() else {
            return Vec::new();
        };
        let mut lost = Vec::new();
        for (session_id, token) in claims {
            if matches!(store.renew_chat_turn(&session_id, &token), Ok(false)) {
                lost.push((session_id, token));
            }
        }
        lost
    }

    pub(crate) fn held_turn_leases(&self) -> Vec<String> {
        self.durable_turns
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    pub async fn reconcile_expired_turn_leases(self: &Arc<Self>) -> Result<()> {
        if crate::keep::handing_off() {
            return Ok(());
        }
        let turns = adoption::resume_turns(self, false).await?;
        self.resume_turns_on_their_own(turns).await;
        self.resume_persisted_queues();
        Ok(())
    }
}

pub async fn keep_turn_leases(
    chat: Arc<ChatHost>,
    data_dir_move_in_progress: Arc<std::sync::atomic::AtomicBool>,
    data_dir_gate: Arc<tokio::sync::Mutex<()>>,
) {
    loop {
        tokio::time::sleep(system::config::paced(Duration::from_secs(3))).await;
        if data_dir_move_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
            continue;
        }
        let _data_dir_guard = data_dir_gate.lock().await;
        if data_dir_move_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
            continue;
        }
        stop_turns_whose_lease_was_lost(&chat).await;
        let Ok(store) = Store::open() else { continue };
        if let Err(err) = news::deliver_news(&chat, store, Some(&data_dir_move_in_progress)).await {
            eprintln!("orx up: news watcher: {err}");
        }
    }
}

pub(crate) async fn stop_turns_whose_lease_was_lost(chat: &Arc<ChatHost>) {
    let lost = chat.renew_turn_leases();
    for (session_id, token) in &lost {
        let _ = chat
            .stop_turn(session_id, StopMode::LeaseLost(token.clone()))
            .await;
    }
    if lost.is_empty() {
        return;
    }
    if let Err(error) = chat.reconcile_expired_turn_leases().await {
        eprintln!("orx up: could not reconcile chat turns whose lease was lost: {error}");
    }
}
