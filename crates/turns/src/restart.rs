use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::json;

use crate::adoption::{self, Survivors};
use crate::db::TurnsDb;
use crate::db::{StoredChatMessage, StoredChatTurn};
use crate::interrupt::StopMode;
use crate::slot::TurnState;
use crate::{stored_to_wire, Turns};
use agents::transcript::{upsert_preserving_children, WireMessage, WirePart};
use store::Store;
use system::error::Result;

pub enum Shutdown {
    StopAdmitting,
    StopAdmittingUnlessRestartStops,
    HandOff,
    InterruptAll,
    StopAll,
    StopKept,
    StopKeptForDataDirMove,
    ReleaseLeases,
}

pub enum Adopt {
    Kept { reachable: bool },
    Expired,
}

impl Turns {
    pub async fn shut_down(self: &Arc<Self>, how: Shutdown) -> bool {
        match how {
            Shutdown::StopAdmitting => self.stop_admitting(),
            Shutdown::StopAdmittingUnlessRestartStops => {
                return self.stop_admitting_unless_restart_stops().await
            }
            Shutdown::HandOff => self.hand_off().await,
            Shutdown::InterruptAll => self.interrupt_all().await,
            Shutdown::StopAll => self.stop_for_shutdown().await,
            Shutdown::StopKept => adoption::stop_kept(|_| true, "orx up stopped").await,
            Shutdown::StopKeptForDataDirMove => {
                adoption::stop_kept(
                    |owner| !matches!(owner, Some(keep::Owner::Terminal { .. })),
                    "the data directory moved",
                )
                .await
            }
            Shutdown::ReleaseLeases => self.release_turn_leases(),
        }
        true
    }

    pub async fn adopt(self: &Arc<Self>, how: Adopt) -> Result<Vec<StoredChatTurn>> {
        match how {
            Adopt::Kept { reachable } => {
                adoption::adopt_kept_work(self, reachable).await?;
                Ok(Vec::new())
            }
            Adopt::Expired => adoption::resume_turns(self, false).await,
        }
    }

    async fn stop_admitting_unless_restart_stops(&self) -> bool {
        let turns = self.slots.lock().await;
        let idle = self.restart_stops(&turns).is_empty();
        if idle {
            self.stop_admitting();
        }
        idle
    }

    pub(crate) async fn stopped_by_restart(&self) -> HashSet<String> {
        let turns = self.slots.lock().await;
        self.restart_stops(&turns)
    }

    fn restart_stops(&self, turns: &HashMap<String, TurnState>) -> HashSet<String> {
        let mut sessions: HashSet<String> = turns.keys().cloned().collect();
        sessions.extend(self.observer().queued_sessions());
        sessions.extend(
            self.pending_permissions
                .lock()
                .unwrap()
                .values()
                .map(|pending| pending.session_id.clone()),
        );
        let survivors = Survivors::now();
        sessions.retain(|session_id| !survivors.resume(session_id, turns.get(session_id)));
        sessions
    }

    async fn hand_off(self: &Arc<Self>) {
        self.stop_admitting();
        let stopped = self.stopped_by_restart().await;

        let stops = stopped.iter().map(|session_id| async move {
            if let Err(error) = self.stop_turn(session_id, StopMode::Shutdown).await {
                eprintln!("orx up: failed to stop turn {session_id} for a restart: {error}");
            }
            agents::end_session(session_id, agents::contract::EndReason::Ended).await;
        });
        futures::future::join_all(stops).await;
        adoption::stop_kept(
            |owner| match owner {
                Some(
                    keep::Owner::Agent { session_id, .. }
                    | keep::Owner::AgentCommand { session_id, .. },
                ) => stopped.contains(session_id),
                _ => false,
            },
            "a restart stopped its turn",
        )
        .await;

        keep::hand_off();
        for state in self.slots.lock().await.drain().map(|(_, state)| state) {
            if let TurnState::Active(active) = state {
                active.handle.abort();
            }
        }
    }

    fn stop_admitting(&self) {
        self.exiting
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

pub(crate) fn materialize_unfinished_turns(
    store: &Store,
    turns: Vec<StoredChatTurn>,
) -> Result<Vec<(String, WireMessage)>> {
    let mut messages = Vec::new();
    for turn in turns {
        let action = turn.recovery_action.as_deref().unwrap_or({
            if matches!(turn.delivery_state.as_str(), "not_sent" | "rejected") {
                "retry"
            } else {
                "continue"
            }
        });
        let mut message = match TurnsDb(store).get_chat_message(&turn.assistant_message_id)? {
            Some(stored) => stored_to_wire(&stored),
            None => {
                let parent_id = match &turn.user_message_id {
                    Some(id) => Some(id.clone()),
                    None => store
                        .get_chat_session(&turn.session_id)?
                        .and_then(|session| session.active_leaf_id),
                };
                WireMessage {
                    id: turn.assistant_message_id.clone(),
                    role: "assistant".into(),
                    parts: Vec::new(),
                    created_at: turn.created_at,
                    completed_at: None,
                    parent_id,
                }
            }
        };
        message.parts.retain(|part| part.id != "turn-retry");
        let mut part = WirePart::tool(
            "turn-recovery",
            "error",
            "error",
            turn.error_message.clone(),
        );
        if let Some(state) = part.state.as_mut() {
            state.input = Some(json!({
                "turnId": turn.id,
                "errorKind": turn.error_kind,
                "recoveryAction": action,
            }));
        }
        upsert_preserving_children(&mut message.parts, part);
        let stored = StoredChatMessage {
            id: message.id.clone(),
            session_id: turn.session_id.clone(),
            role: message.role.clone(),
            parts_json: serde_json::to_value(&message.parts)?,
            created_at: message.created_at,
            completed_at: message.completed_at,
            parent_id: message.parent_id.clone(),
            base_native_session_id: None,
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
        };
        if TurnsDb(store).upsert_chat_recovery_message_if_actionable(&turn.id, &stored)? {
            messages.push((turn.session_id, message));
        }
    }
    Ok(messages)
}
