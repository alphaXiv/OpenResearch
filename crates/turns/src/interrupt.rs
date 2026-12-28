use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use crate::compaction::fail_running_compaction;
use crate::db::TurnsDb;
use crate::slot::TurnState;
use crate::steer::StoppedSteers;
use crate::targets::{reconcile_target_file, remove_target_pointer_if_matches, target_event_path};
use crate::{sink, stored_to_wire, QueueQuery, Release, Turns};
use agents::transcript::{SteerMessage, WireMessage, WirePart};
use store::Store;
use system::error::Result;
use system::now_ms;

pub enum Stop {
    Cancel,
    Hold,
    User,
    TakeOver(String),
}

impl Turns {
    pub async fn stop(self: &Arc<Self>, session_id: &str, how: Stop) -> Result<bool> {
        let mode = match how {
            Stop::Cancel => StopMode::Cancel,
            Stop::Hold => StopMode::Hold,
            Stop::User => StopMode::User,
            Stop::TakeOver(turn_id) => StopMode::TakeOver(turn_id),
        };
        self.stop_turn(session_id, mode).await
    }

    pub fn lift_hold(&self, session_id: &str) -> bool {
        self.stopped.lock().unwrap().remove(session_id)
    }

    pub async fn interrupt_all(self: &Arc<Self>) {
        let sessions = self.busy().await;
        futures::future::join_all(
            sessions
                .iter()
                .map(|session_id| self.stop_turn(session_id, StopMode::Cancel)),
        )
        .await;
    }

    pub async fn stop_for_shutdown(self: &Arc<Self>) {
        let sessions = self.busy().await;
        let stops = sessions.iter().map(|session_id| async move {
            if let Err(error) = self.stop_turn(session_id, StopMode::Shutdown).await {
                eprintln!("orx up: failed to stop turn {session_id} for shutdown: {error}");
            }
        });
        futures::future::join_all(stops).await;
    }

    pub async fn interrupt_agent(&self, session_id: &str) -> Result<()> {
        let Some(session) = self
            .owners
            .chats
            .get_chat_session(&Store::open()?, session_id)?
        else {
            return Ok(());
        };
        if let Some(agent) = agents::agent(&session.harness) {
            agent
                .interrupt(session_id, session.native_session_id.as_deref(), &[])
                .await;
        }
        Ok(())
    }

    pub(crate) async fn stop_turn(
        self: &Arc<Self>,
        session_id: &str,
        mode: StopMode,
    ) -> Result<bool> {
        let takeover = matches!(mode, StopMode::TakeOver(_));
        let user = mode == StopMode::User || takeover;
        let cancel = user || matches!(mode, StopMode::Cancel | StopMode::Hold);
        let mut active = {
            let mut turns = self.slots.lock().await;
            if let StopMode::TakeOver(turn_id) = &mode {
                let running = match turns.get(session_id) {
                    Some(TurnState::Active(active)) => Some(&active.turn_id),
                    Some(TurnState::Reserved { turn_id, .. }) => turn_id.as_ref(),
                    _ => None,
                };
                if running != Some(turn_id) {
                    return Ok(false);
                }
            }
            if matches!(mode, StopMode::User | StopMode::Hold) {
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
                    .observer()
                    .queue_state(session_id, QueueQuery::Dispatching)
            {
                return Ok(false);
            }
            match std::mem::replace(state, TurnState::Cancelling) {
                TurnState::Active(active) => Some(active),
                TurnState::Reserved { turn_id, .. } => {
                    if let Some(turn_id) = turn_id.filter(|_| cancel) {
                        if let Ok(store) = Store::open() {
                            let _ = TurnsDb(&store).interrupt_chat_turn(&turn_id);
                        }
                    }
                    None
                }
                TurnState::Draining => None,
                switching @ TurnState::Switching(_) => {
                    *state = switching;
                    return Ok(false);
                }
                TurnState::Cancelling => return Ok(false),
            }
        };
        if let Some(active) = active.as_mut() {
            if cancel {
                if let Ok(store) = Store::open() {
                    let _ = TurnsDb(&store).interrupt_chat_turn(&active.turn_id);
                }
            }
            let saving = !matches!(mode, StopMode::LeaseLost(_))
                && active.stop.take().is_some_and(|stop| stop.send(()).is_ok());
            if !saving {
                active.handle.abort();
            }
        }
        let host = self.clone();
        let session_id = session_id.to_string();
        let settlement = tokio::spawn(async move {
            if let Some(active) = active.as_mut() {
                let _ = (&mut active.handle).await;
                if let Err(error) = Store::open().and_then(|store| {
                    host.write_messages(&store, |messages| {
                        if let Some(stored) = Turns::message(&store, &active.message_id)? {
                            let mut assistant = stored_to_wire(&stored);
                            assistant.completed_at = Some(now_ms());
                            assistant.parts.retain(|part| part.id != "turn-retry");
                            fail_running_compaction(&mut assistant.parts);
                            messages.save(&session_id, assistant)?;
                        }
                        Ok(())
                    })
                }) {
                    eprintln!(
                        "orx up: could not seal stopped message {}: {error:#}",
                        active.message_id
                    );
                }
            }
            host.cancel_pending_permissions(&session_id);
            let mut stopped = StoppedSteers::default();
            let native_shutdown = async {
                if let Ok(store) = Store::open() {
                    if let Ok(Some(session)) =
                        host.owners.chats.get_chat_session(&store, &session_id)
                    {
                        if let Some(harness) =
                            sink::session_harness(host.owners.chats, &session.harness, &session_id)
                        {
                            let steers: Vec<String> = host
                                .observer()
                                .pending_steers(&session_id)
                                .into_iter()
                                .map(|steer| steer.id)
                                .collect();
                            stopped.agent = harness.spec().name.to_string();
                            let outcome = harness
                                .interrupt(
                                    &session_id,
                                    session.native_session_id.as_deref(),
                                    &steers,
                                )
                                .await;
                            let pending: Vec<SteerMessage> =
                                host.observer().pending_steers(&session_id);
                            stopped.read = pending
                                .iter()
                                .filter(|steer| outcome.read.contains(&steer.id))
                                .cloned()
                                .collect();
                            stopped.retained = pending
                                .iter()
                                .filter(|steer| outcome.retained.contains(&steer.id))
                                .cloned()
                                .collect();
                            stopped.unknown = pending
                                .into_iter()
                                .filter(|steer| outcome.unknown.contains(&steer.id))
                                .collect();
                            stopped.unknown_reason = outcome.unknown_reason;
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
                if mode == StopMode::Shutdown {
                    if let Err(error) = Store::open()
                        .and_then(|store| TurnsDb(&store).fail_chat_turn_for_quit(&active.turn_id))
                    {
                        eprintln!(
                            "orx up: the next start will not resume turn {}: {error:#}",
                            active.turn_id
                        );
                    }
                }
                let _ = Store::open().and_then(|store| {
                    TurnsDb(&store).finalize_turn_usage(
                        &active.turn_id,
                        if cancel { "cancelled" } else { "failed" },
                    )
                });
                account::telemetry::retry_outbox(host.owners);
                if let Err(error) = reconcile_target_file(&host, &session_id, &active.message_id) {
                    eprintln!(
                        "orx up: could not settle tool targets in chat {session_id}: {error:#}"
                    );
                }
                if let Some(reconcile) = interrupted_items {
                    if let Err(error) = sink::reconcile_interrupted(
                        &host,
                        &session_id,
                        &active.message_id,
                        reconcile,
                    ) {
                        eprintln!("orx up: could not save interrupted output in chat {session_id}: {error:#}");
                    }
                }
                let recorded_notices = if !stopped.read.is_empty()
                    || !stopped.retained.is_empty()
                    || !stopped.unknown.is_empty()
                {
                    host.record_stop_steers(&session_id, &active.message_id, &stopped)
                } else {
                    true
                };
                for steer in &stopped.read {
                    if recorded_notices {
                        host.observer().steer_consumed(&session_id, &steer.id);
                    } else {
                        host.observer().forget_steer(&session_id, &steer.id);
                    }
                }
                if recorded_notices {
                    for steer in stopped.retained.iter().chain(&stopped.unknown) {
                        host.observer().forget_steer(&session_id, &steer.id);
                    }
                    host.observer().release_steers(&session_id, Release::All);
                } else {
                    let mut still_held = HashSet::new();
                    for steer in &stopped.retained {
                        let reason = retained_reason(&stopped.agent, &steer.display);
                        if !host.observer().block_steer(&session_id, &steer.id, &reason) {
                            still_held.insert(steer.id.clone());
                        }
                    }
                    for steer in &stopped.unknown {
                        let detail = stopped
                            .unknown_reason
                            .as_deref()
                            .map(|reason| format!(" ({reason})"))
                            .unwrap_or_default();
                        let reason = format!(
                            "Could not confirm whether the agent received or cancelled this steered message after stop{detail}: \"{}\"",
                            steer.display
                        );
                        if !host.observer().block_steer(&session_id, &steer.id, &reason) {
                            still_held.insert(steer.id.clone());
                        }
                    }
                    host.observer()
                        .release_steers(&session_id, Release::AllExcept(&still_held));
                }
                let _ = std::fs::remove_file(target_event_path(&session_id, &active.message_id));
                remove_target_pointer_if_matches(&session_id, &active.message_id);
            } else {
                for steer in &stopped.read {
                    host.observer().forget_steer(&session_id, &steer.id);
                }
                for steer in &stopped.retained {
                    let reason = retained_reason(&stopped.agent, &steer.display);
                    let _ = host.observer().block_steer(&session_id, &steer.id, &reason);
                }
                for steer in &stopped.unknown {
                    let detail = stopped
                        .unknown_reason
                        .as_deref()
                        .map(|reason| format!(" ({reason})"))
                        .unwrap_or_default();
                    let reason = format!(
                        "Could not confirm whether the agent received or cancelled this steered message after stop{detail}: \"{}\"",
                        steer.display
                    );
                    let _ = host.observer().block_steer(&session_id, &steer.id, &reason);
                }
            }
            let _ = host.permissions().resolve_stale_prompts(&session_id);
            if user {
                host.record_interruption(&session_id);
                host.observer()
                    .notify(crate::Notice::StoppedByUser(&session_id))
                    .await;
            }
            host.finish_turn(&session_id, None, takeover).await;
        });
        let _ = settlement.await;
        Ok(true)
    }

    fn record_interruption(&self, session_id: &str) {
        let msg = WireMessage {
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
        if let Err(error) = Store::open().and_then(|store| {
            self.write_messages(&store, |messages| messages.save(session_id, msg))
        }) {
            eprintln!("orx up: could not record interruption in chat {session_id}: {error:#}");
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

fn retained_reason(agent: &str, display: &str) -> String {
    format!(
        "{agent} kept this steered message in its inbox after stop; do not resend unless you confirm it did not run: \"{display}\""
    )
}
