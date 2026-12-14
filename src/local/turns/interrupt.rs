use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use crate::local::chat::ChatHost;
use crate::local::harness::api::{EndReason, SteerMessage, WireMessage, WirePart};
use crate::local::turns::compaction::fail_running_compaction;
use crate::local::turns::slot::TurnState;
use crate::local::turns::targets::{
    reconcile_target_file, remove_target_pointer_if_matches, target_event_path,
};
use crate::local::turns::{message_event, sink, stored_to_wire};
use store::{Store, StoredChatMessage};
use system::error::Result;
use system::now_ms;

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

    pub async fn interrupt_agent(&self, session_id: &str) -> Result<()> {
        let Some(session) = Store::open()?.get_chat_session(session_id)? else {
            return Ok(());
        };
        if let Some(agent) = crate::local::harness::chat_harness(&session.harness)
            .as_deref()
            .and_then(|harness| harness.agent())
        {
            agent
                .interrupt(session_id, session.native_session_id.as_deref(), &[])
                .await;
        }
        Ok(())
    }

    pub(crate) async fn end_agents(&self, session_id: &str) {
        crate::local::harness::end_session(session_id, EndReason::Ended).await;
    }

    pub async fn interrupt(self: &Arc<Self>, session_id: &str) -> Result<bool> {
        self.stop_turn(session_id, StopMode::Cancel).await
    }

    pub async fn interrupt_and_hold(self: &Arc<Self>, session_id: &str) -> Result<bool> {
        self.stop_turn(session_id, StopMode::Hold).await
    }

    pub(crate) async fn stop_turn(
        self: &Arc<Self>,
        session_id: &str,
        mode: StopMode,
    ) -> Result<bool> {
        let user = matches!(mode, StopMode::User | StopMode::TakeOver(_));
        let cancel = user || matches!(mode, StopMode::Cancel | StopMode::Hold);
        let active = {
            let mut turns = self.turns.lock().await;
            if let StopMode::TakeOver(turn_id) = &mode {
                let running = match turns.get(session_id) {
                    Some(TurnState::Active(active)) => Some(&active.turn_id),
                    Some(TurnState::Reserved { turn_id }) => turn_id.as_ref(),
                    _ => None,
                };
                if running != Some(turn_id) {
                    return Ok(false);
                }
            }
            if user || mode == StopMode::Hold {
                self.stopped.lock().unwrap().insert(session_id.to_string());
            }
            if let StopMode::LeaseLost(token) = &mode {
                if self.durable_turns.lock().unwrap().get(session_id) != Some(token) {
                    return Ok(false);
                }
            }
            let Some(state) = turns.get_mut(session_id) else {
                return Ok(false);
            };
            if mode == StopMode::User
                && matches!(state, TurnState::Reserved { .. })
                && self
                    .queue_dispatch_in_flight
                    .lock()
                    .unwrap()
                    .contains_key(session_id)
            {
                return Ok(false);
            }
            match std::mem::replace(state, TurnState::Cancelling) {
                TurnState::Active(active) => Some(active),
                TurnState::Reserved { turn_id } => {
                    if let Some(turn_id) = turn_id.filter(|_| cancel) {
                        if let Ok(store) = Store::open() {
                            let _ = store.interrupt_chat_turn(&turn_id);
                        }
                    }
                    None
                }
                TurnState::Draining => None,
                TurnState::Switching => {
                    *state = TurnState::Switching;
                    return Ok(false);
                }
                TurnState::Cancelling => return Ok(false),
            }
        };
        if let Some(active) = active.as_ref() {
            if let Ok(store) = Store::open() {
                if cancel {
                    let _ = store.interrupt_chat_turn(&active.turn_id);
                }
                if let Ok(Some(stored)) = store.get_chat_message(&active.message_id) {
                    let mut assistant = stored_to_wire(&stored);
                    assistant.completed_at = Some(now_ms());
                    assistant.parts.retain(|part| part.id != "turn-retry");
                    fail_running_compaction(&mut assistant.parts);
                    if let Ok(parts_json) = serde_json::to_value(&assistant.parts) {
                        let _ = store.upsert_chat_message(&StoredChatMessage {
                            id: assistant.id.clone(),
                            session_id: session_id.to_string(),
                            role: assistant.role.clone(),
                            parts_json,
                            created_at: assistant.created_at,
                            completed_at: assistant.completed_at,
                            parent_id: assistant.parent_id.clone(),
                            base_native_session_id: None,
                            result_native_session_id: None,
                            result_native_message_id: None,
                            native_harness: None,
                        });
                    }
                    self.emit(message_event(&assistant, session_id));
                }
            }
            active.handle.abort();
        }
        let host = self.clone();
        let session_id = session_id.to_string();
        let settlement = tokio::spawn(async move {
            host.cancel_pending_permissions(&session_id);
            let mut read_steers = Vec::new();
            let mut retained_steers = Vec::new();
            let mut unknown_steers = Vec::new();
            let mut unknown_reason = None;
            let native_shutdown = async {
                if let Ok(store) = Store::open() {
                    if let Ok(Some(session)) = store.get_chat_session(&session_id) {
                        if let Some(harness) = sink::session_harness(&session.harness, &session_id)
                            .filter(|harness| harness.agent().is_some())
                        {
                            let steers: Vec<String> = host
                                .pending_steers
                                .lock()
                                .unwrap()
                                .get(&session_id)
                                .into_iter()
                                .flatten()
                                .map(|steer| steer.id.clone())
                                .collect();
                            let outcome = sink::interrupt(
                                harness.as_ref(),
                                &session_id,
                                session.native_session_id.as_deref(),
                                &steers,
                            )
                            .await
                            .unwrap_or_default();
                            let pending: Vec<SteerMessage> = host
                                .pending_steers
                                .lock()
                                .unwrap()
                                .get(&session_id)
                                .cloned()
                                .unwrap_or_default();
                            read_steers = pending
                                .iter()
                                .filter(|steer| outcome.read.contains(&steer.id))
                                .cloned()
                                .collect();
                            retained_steers = pending
                                .iter()
                                .filter(|steer| outcome.retained.contains(&steer.id))
                                .cloned()
                                .collect();
                            unknown_steers = pending
                                .into_iter()
                                .filter(|steer| outcome.unknown.contains(&steer.id))
                                .collect();
                            unknown_reason = outcome.unknown_reason;
                            return outcome.reconcile;
                        }
                    }
                }
                None
            };
            let interrupted_items = if mode == StopMode::Shutdown {
                drop(native_shutdown);
                None
            } else {
                tokio::time::timeout(Duration::from_secs(10), native_shutdown)
                    .await
                    .ok()
                    .flatten()
            };
            if let Some(active) = active {
                let _ = active.handle.await;
                if mode == StopMode::Shutdown {
                    if let Err(error) = Store::open()
                        .and_then(|store| store.fail_chat_turn_for_quit(&active.turn_id))
                    {
                        eprintln!(
                            "orx up: the next start will not resume turn {}: {error:#}",
                            active.turn_id
                        );
                    }
                }
                let _ = Store::open().and_then(|store| {
                    store.finalize_turn_usage(
                        &active.turn_id,
                        if cancel { "cancelled" } else { "failed" },
                    )
                });
                account::telemetry::retry_outbox();
                let mut message = reconcile_target_file(&session_id, &active.message_id);
                if let Some(reconcile) = interrupted_items {
                    message =
                        sink::reconcile_interrupted(&session_id, &active.message_id, reconcile)
                            .or(message);
                }
                if let Some(message) = message {
                    host.emit(message_event(&message, &session_id));
                }
                let recorded_notices = if !read_steers.is_empty()
                    || !retained_steers.is_empty()
                    || !unknown_steers.is_empty()
                {
                    host.record_stop_steers(
                        &session_id,
                        &active.message_id,
                        &read_steers,
                        &retained_steers,
                        &unknown_steers,
                        unknown_reason.as_deref(),
                    )
                } else {
                    true
                };
                for steer in &read_steers {
                    host.forget_steer(&session_id, &steer.id);
                }
                if recorded_notices {
                    for steer in retained_steers.iter().chain(&unknown_steers) {
                        host.forget_steer(&session_id, &steer.id);
                    }
                    host.release_steers(&session_id);
                } else {
                    let mut still_held = HashSet::new();
                    for steer in &retained_steers {
                        let reason = format!(
                            "OpenCode kept this steered message in its inbox after stop; do not resend unless you confirm it did not run: \"{}\"",
                            steer.display
                        );
                        if !host.block_stop_steer(&session_id, &steer.id, &reason) {
                            still_held.insert(steer.id.clone());
                        }
                    }
                    for steer in &unknown_steers {
                        let detail = unknown_reason
                            .as_deref()
                            .map(|reason| format!(" ({reason})"))
                            .unwrap_or_default();
                        let reason = format!(
                            "Could not confirm whether the agent received or cancelled this steered message after stop{detail}: \"{}\"",
                            steer.display
                        );
                        if !host.block_stop_steer(&session_id, &steer.id, &reason) {
                            still_held.insert(steer.id.clone());
                        }
                    }
                    host.release_steers_except(&session_id, &still_held);
                }
                let _ = std::fs::remove_file(target_event_path(&session_id, &active.message_id));
                remove_target_pointer_if_matches(&session_id, &active.message_id);
            } else {
                for steer in &read_steers {
                    host.forget_steer(&session_id, &steer.id);
                }
                for steer in &retained_steers {
                    let reason = format!(
                        "OpenCode kept this steered message in its inbox after stop; do not resend unless you confirm it did not run: \"{}\"",
                        steer.display
                    );
                    let _ = host.block_stop_steer(&session_id, &steer.id, &reason);
                }
                for steer in &unknown_steers {
                    let detail = unknown_reason
                        .as_deref()
                        .map(|reason| format!(" ({reason})"))
                        .unwrap_or_default();
                    let reason = format!(
                        "Could not confirm whether the agent received or cancelled this steered message after stop{detail}: \"{}\"",
                        steer.display
                    );
                    let _ = host.block_stop_steer(&session_id, &steer.id, &reason);
                }
            }
            let _ = host.resolve_stale_prompts(&session_id, true);
            if user {
                host.record_interruption(&session_id);
                host.stop_delegates_of_stopped(&session_id).await;
            }
            host.finish_turn(&session_id, None, user).await;
        });
        let _ = settlement.await;
        Ok(true)
    }

    pub(crate) fn record_interruption(&self, session_id: &str) {
        let mut msg = WireMessage {
            id: format!("msg_{}", uuid::Uuid::new_v4()),
            role: "assistant".into(),
            parts: vec![WirePart::tool(
                "interrupted",
                "interrupted",
                "completed",
                None,
            )],
            created_at: now_ms(),
            completed_at: None,
            parent_id: None,
        };
        // Marker persistence is best-effort: the abort already happened, and an
        // Err here would surface as a failed Stop on a turn that IS stopped.
        // Broadcasting one that did not persist is not harmless though — with no
        // parent a live client reads it as a new branch root and blanks the
        // transcript down to the marker.
        let persisted = match (Store::open(), serde_json::to_value(&msg.parts)) {
            (Ok(store), Ok(json)) => store
                .upsert_chat_message_on_branch(&StoredChatMessage {
                    id: msg.id.clone(),
                    session_id: session_id.to_string(),
                    role: "assistant".into(),
                    parts_json: json,
                    created_at: msg.created_at,
                    completed_at: msg.completed_at,
                    parent_id: None,
                    base_native_session_id: None,
                    result_native_session_id: None,
                    result_native_message_id: None,
                    native_harness: None,
                })
                .ok(),
            _ => None,
        };
        if let Some(parent) = persisted {
            msg.parent_id = parent;
            self.emit(message_event(&msg, session_id));
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) enum StopMode {
    Cancel,
    Hold,
    User,
    LeaseLost(String),
    Shutdown,
    TakeOver(String),
}
