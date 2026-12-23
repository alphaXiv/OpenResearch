use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::json;

use crate::adoption::{self, Survivors};
use crate::db::StoredChatTurn;
use crate::interrupt::StopMode;
use crate::slot::TurnState;
use crate::{stored_to_wire, Turns};
use agents::transcript::{upsert_preserving_children, WireMessage, WirePart};
use store::Store;
use system::error::Result;

pub enum Adopt {
    Kept { reachable: bool },
    Expired,
}

impl Turns {
    pub async fn stop_kept(&self) {
        adoption::stop_kept(|_| true, "orx up stopped").await;
    }

    pub async fn stop_kept_for_data_dir_move(&self) {
        adoption::stop_kept(
            |owner| !matches!(owner, Some(keep::Owner::Terminal { .. })),
            "the data directory moved",
        )
        .await;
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

    pub async fn stop_admitting_unless_restart_stops(&self) -> bool {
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
        let survivors = Survivors::now(self.owners.chats);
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

    pub fn stop_admitting(&self) {
        self.exiting
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

pub(crate) fn materialize_unfinished_turns(
    host: &Turns,
    store: &Store,
    turns: Vec<StoredChatTurn>,
) -> Result<()> {
    for turn in turns {
        host.write_messages(store, |messages| {
            let Some(turn) = crate::db::get_chat_turn(store, &turn.session_id, &turn.id)? else {
                return Ok(());
            };
            if turn.state != "failed" || turn.recovered_by_turn_id.is_some() {
                return Ok(());
            }
            let Some(action) = turn.recovery_action.as_deref() else {
                return Ok(());
            };
            let mut message = match Turns::message(store, &turn.assistant_message_id)? {
                Some(stored) => stored_to_wire(&stored),
                None => WireMessage {
                    id: turn.assistant_message_id.clone(),
                    role: "assistant".into(),
                    parts: Vec::new(),
                    created_at: turn.created_at,
                    completed_at: None,
                    parent_id: turn.user_message_id,
                },
            };

            let input = [
                ("turnId", json!(turn.id)),
                ("errorKind", json!(turn.error_kind)),
                ("recoveryAction", json!(action)),
            ];
            let mut error = turn.error_message;
            if let Some(text) = &mut error {
                crate::targets::cap_tool_text(text);
            }
            let current = message
                .parts
                .iter()
                .find(|part| part.id == "turn-recovery")
                .and_then(|part| part.state.as_ref())
                .filter(|state| state.status == "error" && state.error == error)
                .and_then(|state| state.input.as_ref())
                .is_some_and(|stored| input.iter().all(|(key, value)| stored[*key] == *value));
            if current && !message.parts.iter().any(|part| part.id == "turn-retry") {
                return Ok(());
            }

            message.parts.retain(|part| part.id != "turn-retry");
            let mut part = WirePart::tool("turn-recovery", "error", "error", error);
            if let Some(state) = part.state.as_mut() {
                state.input = Some(input.into_iter().collect());
            }
            crate::classify_turn_failure(&mut part);
            upsert_preserving_children(&mut message.parts, part);
            messages.save(&turn.session_id, message)?;
            Ok(())
        })?;
    }
    Ok(())
}
