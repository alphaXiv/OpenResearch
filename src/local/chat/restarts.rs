use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use super::recovery::RecoveryOverrides;
use super::{adoption, news, ChatHost, StopMode, TurnState};
use crate::error::Result;
use crate::store::{Store, StoredChatTurn};

pub async fn keep_turn_leases(
    chat: Arc<ChatHost>,
    data_dir_move_in_progress: Arc<std::sync::atomic::AtomicBool>,
    data_dir_gate: Arc<tokio::sync::Mutex<()>>,
) {
    loop {
        tokio::time::sleep(crate::config::paced(Duration::from_secs(3))).await;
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

async fn stop_turns_whose_lease_was_lost(chat: &Arc<ChatHost>) {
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

impl ChatHost {
    pub async fn interrupt_all(self: &Arc<Self>) {
        let sessions = self.busy_sessions().await;
        futures::future::join_all(sessions.iter().map(|session_id| self.interrupt(session_id)))
            .await;
    }

    pub async fn stop_for_shutdown(self: &Arc<Self>) {
        let sessions = self.busy_sessions().await;
        let stops = sessions.iter().map(|session_id| async move {
            if let Err(error) = self.stop_turn(session_id, StopMode::Shutdown).await {
                eprintln!("orx up: failed to stop turn {session_id} for shutdown: {error}");
            }
        });
        futures::future::join_all(stops).await;
    }

    pub async fn resume_quit_turns(self: &Arc<Self>) {
        self.resuming_quit_turns
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let turns = match Store::open().and_then(|store| store.chat_turns_to_resume()) {
            Ok(turns) => turns,
            Err(error) => {
                eprintln!("orx up: could not read the turns the last server stopped: {error:#}");
                Vec::new()
            }
        };
        self.resume_turns_on_their_own(turns).await;
        self.resuming_quit_turns
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.resume_persisted_queues();
        self.arm_usage_limits();
    }

    async fn resume_turns_on_their_own(self: &Arc<Self>, turns: Vec<StoredChatTurn>) {
        for turn in turns {
            let Some(action) = turn.recovery_action.as_deref() else {
                continue;
            };
            if let Err(error) = self
                .recover_turn(
                    &turn.session_id,
                    &turn.id,
                    action,
                    RecoveryOverrides::default(),
                )
                .await
            {
                eprintln!(
                    "orx up: could not resume turn {} of chat {}: {error:#}",
                    turn.id, turn.session_id
                );
            }
        }
    }

    pub async fn stop_admitting_unless_restart_stops(&self) -> bool {
        let turns = self.turns.lock().await;
        let idle = self.restart_stops(&turns).is_empty();
        if idle {
            self.stop_admitting();
        }
        idle
    }

    pub async fn stopped_by_restart(&self) -> HashSet<String> {
        let turns = self.turns.lock().await;
        self.restart_stops(&turns)
    }

    fn restart_stops(&self, turns: &HashMap<String, TurnState>) -> HashSet<String> {
        let mut sessions: HashSet<String> = turns.keys().cloned().collect();
        sessions.extend(
            self.queued
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, queue)| !queue.is_empty())
                .map(|(session_id, _)| session_id.clone()),
        );
        sessions.extend(
            self.pending_permissions
                .lock()
                .unwrap()
                .values()
                .map(|pending| pending.session_id.clone()),
        );
        let survivors = adoption::Survivors::now();
        sessions.retain(|session_id| !survivors.resume(session_id, turns.get(session_id)));
        sessions
    }

    pub async fn hand_off(self: &Arc<Self>) {
        self.stop_admitting();
        let stopped = self.stopped_by_restart().await;

        let stops = stopped.iter().map(|session_id| async move {
            if let Err(error) = self.stop_turn(session_id, StopMode::Shutdown).await {
                eprintln!("orx up: failed to stop turn {session_id} for a restart: {error}");
            }
            self.end_agents(session_id).await;
        });
        futures::future::join_all(stops).await;
        adoption::stop_kept(
            |owner| match owner {
                Some(
                    crate::keep::Owner::Agent { session_id, .. }
                    | crate::keep::Owner::AgentCommand { session_id, .. },
                ) => stopped.contains(session_id),
                _ => false,
            },
            "a restart stopped its turn",
        )
        .await;

        crate::keep::hand_off();
        for state in self.turns.lock().await.drain().map(|(_, state)| state) {
            if let TurnState::Active(active) = state {
                active.handle.abort();
            }
        }
    }

    pub fn stop_admitting(&self) {
        self.exiting
            .store(true, std::sync::atomic::Ordering::SeqCst);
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

    pub(super) fn claim_durable_turn(&self, session_id: &str) -> bool {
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

    pub(super) fn release_durable_turn(&self, session_id: &str) {
        let token = self.durable_turns.lock().unwrap().remove(session_id);
        if let (Some(token), Ok(store)) = (token, Store::open()) {
            let _ = store.release_chat_turn(session_id, &token);
        }
    }

    fn renew_turn_leases(&self) -> Vec<(String, String)> {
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
