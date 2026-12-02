use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::attachments::{ImageAttachment, TextAnnotation};
use super::steering::{SteerMessage, TurnSettings};
use super::targets::cap_tool_text;
use super::turn_ctx::TurnOverrides;
use super::{
    client_turn_conflict, delegation, expand_slash_skills, message_request_hash,
    message_transcript, prepare_project_slash_worktree, AnnotatedText, ChatHost, QueuedMessage,
    SendMessageResult, SendTurnRequest, StopMode, TranscriptDisplay, TurnAdmission,
    TurnAttachments, TurnGuard, TurnState, TurnSubmission,
};
use crate::error::{anyhow, Result};
use crate::store::{now_ms, Store, StoredChatSession, StoredQueuedChatMessage};

struct QueueDispatchGuard {
    host: Arc<ChatHost>,
    session_id: String,
    item_id: String,
    armed: bool,
}

impl QueueDispatchGuard {
    fn begin_locked(host: Arc<ChatHost>, session_id: &str, item_id: &str) -> Self {
        host.queue_dispatch_in_flight
            .lock()
            .unwrap()
            .insert(session_id.to_string(), item_id.to_string());
        Self {
            host,
            session_id: session_id.to_string(),
            item_id: item_id.to_string(),
            armed: true,
        }
    }

    fn finish_locked(&mut self, clear_suppression: bool) {
        let removed = {
            let mut in_flight = self.host.queue_dispatch_in_flight.lock().unwrap();
            if in_flight.get(&self.session_id) == Some(&self.item_id) {
                in_flight.remove(&self.session_id);
                true
            } else {
                false
            }
        };
        if removed {
            if clear_suppression {
                self.host
                    .queue_dispatch_suppressed
                    .lock()
                    .unwrap()
                    .remove(&self.session_id);
            }
            self.host
                .queue_dispatch_cancelled
                .lock()
                .unwrap()
                .remove(&self.session_id);
        }
        self.armed = false;
    }
}

impl Drop for QueueDispatchGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let host = self.host.clone();
        let _mutation = host.queue_persistence.lock().unwrap();
        self.finish_locked(true);
    }
}

pub(super) fn new_queued_id() -> String {
    format!("q_{}", uuid::Uuid::new_v4())
}

fn queued_label(m: &QueuedMessage) -> String {
    let display_text = m
        .orx
        .first()
        .map(|orx| orx.text.as_str())
        .or(m.transcript_text.as_deref())
        .unwrap_or(&m.text);
    if !display_text.trim().is_empty() || m.images.is_empty() {
        return display_text.to_string();
    }
    let n = m.images.len();
    format!("{n} attachment{}", if n == 1 { "" } else { "s" })
}

fn queued_steer_ineligible_reason(
    m: &QueuedMessage,
    session: Option<&StoredChatSession>,
    settings: Option<&TurnSettings>,
) -> Option<&'static str> {
    if m.dispatch_error.is_some() {
        return Some("This queued message must be retried or removed.");
    }
    if !m.images.is_empty() || !m.annotations.is_empty() {
        return Some("Messages with attachments wait for the next turn.");
    }
    if m.agent.is_some() {
        return Some("Messages that switch agents wait for the next turn.");
    }
    if m.text.trim().is_empty() || m.orx.len() > 1 || m.transcript_text.as_deref() == Some("") {
        return Some("This queued message cannot steer the current turn.");
    }
    let Some(settings) = settings else {
        return Some("No running turn can be steered right now.");
    };
    let Some(session) = session else {
        return Some("Could not verify this chat's current settings.");
    };
    if !settings.accept_queued(session, &m.overrides) {
        return Some("This queued message changes turn settings and waits for the next turn.");
    }
    None
}

pub enum SteerQueuedOutcome {
    Steered,
    Conflict(&'static str),
}

fn reset_exhausted_queued_message(message: &QueuedMessage) -> Option<QueuedMessage> {
    if !queued_delivery_exhausted(message) {
        return None;
    }
    let mut reset = message.clone();
    reset.dispatch_attempts = 0;
    reset.dispatch_error = None;
    reset.next_retry_at = None;
    Some(reset)
}

fn queued_delivery_exhausted(message: &QueuedMessage) -> bool {
    message.dispatch_error.is_some() && message.next_retry_at.is_none()
}

fn persisted_queue_delay(next_retry_at: Option<i64>, now: i64) -> Duration {
    Duration::from_millis(
        next_retry_at
            .map(|next| next.saturating_sub(now))
            .unwrap_or(0)
            .max(0) as u64,
    )
}

impl ChatHost {
    pub fn queued_count(&self) -> usize {
        self.queued
            .lock()
            .unwrap()
            .values()
            .map(VecDeque::len)
            .sum()
    }

    pub(super) fn drains_queue(&self, session_id: &str) -> bool {
        if self.exiting.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        let cancelled = self
            .queue_dispatch_cancelled
            .lock()
            .unwrap()
            .contains(session_id);
        let suppressed = self
            .queue_dispatch_suppressed
            .lock()
            .unwrap()
            .contains(session_id);
        let queued = self
            .queued
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|queue| !queue.is_empty());
        !cancelled && !suppressed && queued && !self.holds_queue(session_id)
    }

    pub fn queued_items(&self, session_id: &str) -> Vec<Value> {
        let settings = self
            .steering
            .lock()
            .unwrap()
            .get(session_id)
            .map(|sink| sink.settings.clone());
        let has_queued = self
            .queued
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|q| !q.is_empty());
        let session = if settings.is_some() && has_queued {
            Store::open()
                .ok()
                .and_then(|store| store.get_chat_session(session_id).ok().flatten())
        } else {
            None
        };
        let mut items: Vec<Value> = self
            .queued
            .lock()
            .unwrap()
            .get(session_id)
            .map(|q| {
                q.iter()
                    .map(|m| {
                        let error = m.dispatch_error.clone().map(|mut error| {
                            cap_tool_text(&mut error);
                            error
                        });
                        json!({
                            "id": m.id,
                            "text": queued_label(m),
                            "planMode": m.overrides.plan_mode,
                            "canSteer": queued_steer_ineligible_reason(m, session.as_ref(), settings.as_ref()).is_none(),
                            "dispatchState": if error.is_some() {
                                if m.next_retry_at.is_some() { "retrying" } else { "blocked" }
                            } else { "queued" },
                            "nextRetryAt": m.next_retry_at,
                            "error": error,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(steers) = self.pending_steers.lock().unwrap().get(session_id) {
            items.extend(steers.iter().map(|steer| {
                json!({
                    "id": steer.id,
                    "text": steer.display,
                    "orx": steer.orx,
                    "dispatchState": "steering",
                })
            }));
        }
        items
    }

    fn queued_json(&self, session_id: &str) -> Value {
        json!({ "sessionId": session_id, "items": self.queued_items(session_id) })
    }

    pub(super) fn emit_queued(&self, session_id: &str) {
        self.emit("chat.queued", self.queued_json(session_id));
    }

    pub(super) fn refresh_persisted_queue(&self, session_id: &str) -> Result<()> {
        let _mutation = self.queue_persistence.lock().unwrap();
        self.refresh_persisted_queue_locked(session_id, &Store::open()?)
    }

    pub(super) fn refresh_persisted_queue_locked(
        &self,
        session_id: &str,
        store: &Store,
    ) -> Result<()> {
        if self
            .queue_dispatch_cancelled
            .lock()
            .unwrap()
            .contains(session_id)
        {
            return Err(anyhow!("queued messages are being cancelled"));
        }
        let in_flight = self
            .queue_dispatch_in_flight
            .lock()
            .unwrap()
            .get(session_id)
            .cloned();
        let restored = store
            .list_queued_chat_messages_for_session(session_id)?
            .into_iter()
            .filter_map(|row| serde_json::from_str::<QueuedMessage>(&row.payload_json).ok())
            .filter(|message| in_flight.as_deref() != Some(message.id.as_str()))
            .filter(|message| !self.steer_pending(session_id, &message.id))
            .collect::<VecDeque<_>>();
        let exhausted = restored.front().is_some_and(queued_delivery_exhausted);
        let mut queued = self.queued.lock().unwrap();
        if restored.is_empty() {
            queued.remove(session_id);
        } else {
            queued.insert(session_id.to_string(), restored);
        }
        drop(queued);
        if in_flight.is_none() {
            let mut suppressed = self.queue_dispatch_suppressed.lock().unwrap();
            if exhausted {
                suppressed.insert(session_id.to_string());
            } else {
                suppressed.remove(session_id);
            }
        }
        self.emit_queued(session_id);
        Ok(())
    }

    pub fn resume_persisted_queues(self: &Arc<Self>) {
        if self
            .resuming_quit_turns
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let candidates = {
            let queued = self.queued.lock().unwrap();
            queued
                .iter()
                .filter_map(|(session_id, queue)| {
                    let item = queue.front()?;
                    Some((
                        session_id.clone(),
                        item.next_retry_at,
                        queued_delivery_exhausted(item),
                    ))
                })
                .collect::<Vec<_>>()
        };
        let pending = candidates
            .into_iter()
            .filter_map(|(session_id, next_retry_at, exhausted)| {
                if exhausted
                    || self
                        .queue_dispatch_cancelled
                        .lock()
                        .unwrap()
                        .contains(&session_id)
                    || self
                        .queue_dispatch_suppressed
                        .lock()
                        .unwrap()
                        .contains(&session_id)
                {
                    None
                } else {
                    Some((session_id, persisted_queue_delay(next_retry_at, now_ms())))
                }
            })
            .collect::<Vec<_>>();
        for (session_id, delay) in pending {
            self.kick_queue(session_id, delay);
        }
    }

    pub(super) fn kick_queue(self: &Arc<Self>, session_id: String, delay: Duration) {
        let host = self.clone();
        tokio::spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let should_drain = {
                let mut turns = host.turns.lock().await;
                if host.deleting_sessions.lock().unwrap().contains(&session_id)
                    || turns.contains_key(&session_id)
                    || !host.claim_durable_turn(&session_id)
                {
                    false
                } else {
                    turns.insert(session_id.clone(), TurnState::Draining);
                    true
                }
            };
            if should_drain {
                host.drain_queue(&session_id).await;
            }
        });
    }

    pub fn clear_queue(&self, session_id: &str) -> Result<()> {
        let _mutation = self.queue_persistence.lock().unwrap();
        self.queue_dispatch_cancelled
            .lock()
            .unwrap()
            .insert(session_id.to_string());
        self.queue_dispatch_suppressed
            .lock()
            .unwrap()
            .remove(session_id);
        if let Err(error) = Store::open()
            .and_then(|store| store.delete_queued_chat_messages_for_session(session_id))
        {
            if !self
                .queue_dispatch_in_flight
                .lock()
                .unwrap()
                .contains_key(session_id)
            {
                self.queue_dispatch_cancelled
                    .lock()
                    .unwrap()
                    .remove(session_id);
            }
            return Err(error);
        }
        self.last_steered_at.lock().unwrap().remove(session_id);
        let had_steers = self
            .pending_steers
            .lock()
            .unwrap()
            .remove(session_id)
            .is_some();
        let had = self
            .queued
            .lock()
            .unwrap()
            .remove(session_id)
            .is_some_and(|q| !q.is_empty());
        if had || had_steers {
            self.emit_queued(session_id);
        }
        if !self
            .queue_dispatch_in_flight
            .lock()
            .unwrap()
            .contains_key(session_id)
        {
            self.queue_dispatch_cancelled
                .lock()
                .unwrap()
                .remove(session_id);
        }
        Ok(())
    }

    pub fn cancel_queued(self: &Arc<Self>, session_id: &str, item_id: &str) -> Result<bool> {
        let _mutation = self.queue_persistence.lock().unwrap();
        let store = Store::open()?;
        let (removed, exhausted_head) = {
            let mut map = self.queued.lock().unwrap();
            let Some(q) = map.get_mut(session_id) else {
                return Ok(false);
            };
            if !q.iter().any(|message| message.id == item_id) {
                return Ok(false);
            }
            store.delete_queued_chat_message(item_id)?;
            let before = q.len();
            q.retain(|m| m.id != item_id);
            let removed = q.len() != before;
            if q.is_empty() {
                map.remove(session_id);
            }
            let exhausted_head = map
                .get(session_id)
                .and_then(|queue| queue.front())
                .is_some_and(queued_delivery_exhausted);
            (removed, exhausted_head)
        };
        if removed
            && !self
                .queue_dispatch_in_flight
                .lock()
                .unwrap()
                .contains_key(session_id)
            && !self
                .queue_dispatch_cancelled
                .lock()
                .unwrap()
                .contains(session_id)
        {
            let mut suppressed = self.queue_dispatch_suppressed.lock().unwrap();
            if exhausted_head {
                suppressed.insert(session_id.to_string());
            } else {
                suppressed.remove(session_id);
            }
        }
        drop(_mutation);
        if removed {
            self.emit_queued(session_id);
            self.resume_persisted_queues();
        }
        Ok(removed)
    }

    pub fn retry_queued(self: &Arc<Self>, session_id: &str, item_id: &str) -> Result<bool> {
        let _mutation = self.queue_persistence.lock().unwrap();
        if self
            .queue_dispatch_in_flight
            .lock()
            .unwrap()
            .contains_key(session_id)
            || self
                .queue_dispatch_cancelled
                .lock()
                .unwrap()
                .contains(session_id)
        {
            return Ok(false);
        }
        let store = Store::open()?;
        let harness = store
            .get_chat_session(session_id)
            .ok()
            .flatten()
            .map(|session| session.harness)
            .unwrap_or_else(|| "unknown".into());
        let exhausted_attempts = {
            let mut map = self.queued.lock().unwrap();
            let Some(queue) = map.get_mut(session_id) else {
                return Ok(false);
            };
            let Some(index) = queue.iter().position(|message| message.id == item_id) else {
                return Ok(false);
            };
            if index != 0 {
                return Ok(false);
            }
            let Some(reset) = reset_exhausted_queued_message(&queue[index]) else {
                return Ok(false);
            };
            let attempts = queue[index].dispatch_attempts;
            store.update_queued_chat_message(item_id, &serde_json::to_string(&reset)?)?;
            queue[index] = reset;
            attempts
        };
        self.queue_dispatch_suppressed
            .lock()
            .unwrap()
            .remove(session_id);
        drop(_mutation);
        self.emit_queued(session_id);
        crate::telemetry::capture(
            "chat_recovery_action",
            json!({
                "harness": harness,
                "owner": "orx",
                "reason": "queue_dispatch",
                "attempt": exhausted_attempts,
                "action": "retry",
            }),
        );
        self.resume_persisted_queues();
        Ok(true)
    }

    pub async fn steer_queued(
        self: &Arc<Self>,
        session_id: &str,
        item_id: &str,
    ) -> Result<SteerQueuedOutcome> {
        let lock = self
            .submission_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _submission = lock.lock().await;
        if self.steer_pending(session_id, item_id) {
            return Ok(SteerQueuedOutcome::Steered);
        }
        let item = {
            let queued = self.queued.lock().unwrap();
            let Some(item) = queued
                .get(session_id)
                .and_then(|q| q.iter().find(|m| m.id == item_id))
                .cloned()
            else {
                return Ok(SteerQueuedOutcome::Conflict(
                    "This queued message is no longer waiting.",
                ));
            };
            item
        };
        let store = Store::open()?;
        let session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let settings = self
            .steering
            .lock()
            .unwrap()
            .get(session_id)
            .map(|sink| sink.settings.clone());
        if let Some(reason) =
            queued_steer_ineligible_reason(&item, Some(&session), settings.as_ref())
        {
            return Ok(SteerQueuedOutcome::Conflict(reason));
        }
        let project = store.get_local_project(&session.project_id)?;
        let worktree = project
            .as_ref()
            .map(|project| {
                crate::local::git::existing_session_worktree_path(&store, project, session_id)
            })
            .transpose()?;
        let orx = item.orx.first().cloned();
        if orx.is_none() {
            if let (Some(project), Some(worktree)) = (&project, &worktree) {
                prepare_project_slash_worktree(project, &item.text, session_id, worktree).await;
            }
        }
        let expanded_text = if orx.is_some() {
            item.text.clone()
        } else {
            project
                .map(|project| {
                    let text = expand_slash_skills(
                        &project,
                        &item.text,
                        Some(&session.harness),
                        worktree.as_deref(),
                    );
                    delegation::expand_refs(&store, &text).unwrap_or(text)
                })
                .unwrap_or_else(|| item.text.clone())
        };
        let display = orx.as_ref().map_or_else(
            || {
                item.transcript_text
                    .clone()
                    .unwrap_or_else(|| item.text.clone())
            },
            |orx| orx.text.clone(),
        );
        let message = SteerMessage {
            id: item.id.clone(),
            text: expanded_text,
            display,
            client_turn_id: Some(item.client_turn_id.clone()),
            orx: orx.map(|orx| orx.source),
            sent_at: now_ms(),
        };

        let sink_tx = {
            let _mutation = self.queue_persistence.lock().unwrap();
            if self.steer_pending(session_id, item_id) {
                return Ok(SteerQueuedOutcome::Steered);
            }
            if self
                .queue_dispatch_in_flight
                .lock()
                .unwrap()
                .get(session_id)
                .map(String::as_str)
                == Some(item_id)
            {
                return Ok(SteerQueuedOutcome::Conflict(
                    "This queued message is already starting.",
                ));
            }
            if self
                .queue_dispatch_cancelled
                .lock()
                .unwrap()
                .contains(session_id)
                || self.deleting_sessions.lock().unwrap().contains(session_id)
            {
                return Ok(SteerQueuedOutcome::Conflict(
                    "This queued message is no longer waiting.",
                ));
            }
            let sink = {
                let steering = self.steering.lock().unwrap();
                steering
                    .get(session_id)
                    .map(|sink| (sink.tx.clone(), sink.settings.clone()))
            };
            let current_session = Store::open()?.get_chat_session(session_id)?;
            let mut queued = self.queued.lock().unwrap();
            let Some(q) = queued.get_mut(session_id) else {
                return Ok(SteerQueuedOutcome::Conflict(
                    "This queued message is no longer waiting.",
                ));
            };
            let Some(pos) = q.iter().position(|m| m.id == item_id) else {
                return Ok(SteerQueuedOutcome::Conflict(
                    "This queued message is no longer waiting.",
                ));
            };
            if let Some(reason) = queued_steer_ineligible_reason(
                &q[pos],
                current_session.as_ref(),
                sink.as_ref().map(|(_, settings)| settings),
            ) {
                return Ok(SteerQueuedOutcome::Conflict(reason));
            }
            let (tx, _) = sink.expect("checked in queued_steer_ineligible_reason");
            q.remove(pos);
            if q.is_empty() {
                queued.remove(session_id);
            }
            drop(queued);
            self.pending_steers
                .lock()
                .unwrap()
                .entry(session_id.to_string())
                .or_default()
                .push(message.clone());
            self.last_steered_at
                .lock()
                .unwrap()
                .insert(session_id.to_string(), now_ms());
            self.emit_queued(session_id);
            tx
        };

        if sink_tx.send(message).is_err() {
            self.release_steer(session_id, item_id);
            return Ok(SteerQueuedOutcome::Conflict(
                "No running turn can be steered right now.",
            ));
        }
        Ok(SteerQueuedOutcome::Steered)
    }

    #[expect(clippy::too_many_arguments)]
    pub async fn take_over(
        self: &Arc<Self>,
        session_id: &str,
        agent: crate::store::StoredAgentSelection,
        text: String,
        overrides: TurnOverrides,
        images: Vec<ImageAttachment>,
        annotations: Vec<TextAnnotation>,
        client_turn_id: Option<String>,
    ) -> Result<SendMessageResult> {
        let lock = self
            .submission_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _submission = lock.lock().await;
        let client_turn_id = client_turn_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| format!("ct_{}", uuid::Uuid::new_v4()));
        let request_hash = message_request_hash(&text, &overrides, &images, &annotations)?;
        let running = match self.turns.lock().await.get(session_id) {
            Some(TurnState::Active(active)) => Some(active.turn_id.clone()),
            Some(TurnState::Reserved { turn_id }) => turn_id.clone(),
            _ => None,
        };
        {
            let _mutation = self.queue_persistence.lock().unwrap();
            let store = Store::open()?;
            if let Some(turn) = store.get_chat_turn_by_client_id(session_id, &client_turn_id)? {
                return Ok(SendMessageResult {
                    turn_id: turn.id,
                    queued: false,
                    existing: true,
                });
            }
            let queue = store.list_queued_chat_messages_for_session(session_id)?;
            if let Some(row) = queue
                .iter()
                .find(|row| row.client_turn_id == client_turn_id)
            {
                if row.request_hash != request_hash {
                    return Err(client_turn_conflict());
                }
                return Ok(SendMessageResult {
                    turn_id: client_turn_id,
                    queued: true,
                    existing: true,
                });
            }
            let transcript_text = message_transcript(&text, &annotations).text;
            let message = QueuedMessage {
                id: new_queued_id(),
                client_turn_id: client_turn_id.clone(),
                request_hash: request_hash.clone(),
                text,
                transcript_text,
                orx: Vec::new(),
                overrides,
                images,
                annotations,
                dispatch_attempts: 0,
                dispatch_error: None,
                next_retry_at: None,
                agent: Some(agent),
            };
            let ahead_of_queue = queue.first().map_or_else(now_ms, |row| row.created_at - 1);
            store.insert_queued_chat_message(&StoredQueuedChatMessage {
                id: message.id.clone(),
                session_id: session_id.to_string(),
                client_turn_id: client_turn_id.clone(),
                request_hash,
                payload_json: serde_json::to_string(&message)?,
                created_at: ahead_of_queue,
            })?;
            self.refresh_persisted_queue_locked(session_id, &store)?;
        }
        let stopped = match running {
            Some(turn_id) => {
                self.stop_turn(session_id, StopMode::TakeOver(turn_id))
                    .await?
            }
            None => false,
        };
        if !stopped {
            self.resume_persisted_queues();
        }
        Ok(SendMessageResult {
            turn_id: client_turn_id,
            queued: true,
            existing: false,
        })
    }

    async fn take_over_agent(
        self: &Arc<Self>,
        session_id: &str,
        item_id: &str,
        agent: crate::store::StoredAgentSelection,
    ) -> Result<()> {
        let session = Store::open()?
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let switched = if session.harness == agent.harness && session.profile_id == agent.profile {
            None
        } else {
            Some(self.switch_agent(session, agent).await?)
        };
        {
            let store = Store::open()?;
            let _mutation = self.queue_persistence.lock().unwrap();
            for row in store.list_queued_chat_messages_for_session(session_id)? {
                let Ok(mut message) = serde_json::from_str::<QueuedMessage>(&row.payload_json)
                else {
                    continue;
                };
                if row.id == item_id || message.agent.is_some() {
                    continue;
                }
                message.overrides = TurnOverrides::default();
                store.update_queued_chat_message(&row.id, &serde_json::to_string(&message)?)?;
            }
            self.refresh_persisted_queue_locked(session_id, &store)?;
        }
        if let Some(session) = switched {
            self.emit_session(Some(session)).await;
        }
        Ok(())
    }

    pub(super) fn drain_queue<'a>(
        self: &'a Arc<Self>,
        session_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            {
                let mut turns = self.turns.lock().await;
                if !matches!(turns.get(session_id), Some(TurnState::Draining)) {
                    return;
                }
                turns.insert(
                    session_id.to_string(),
                    TurnState::Reserved { turn_id: None },
                );
            }
            let mut guard = TurnGuard::adopt(self, session_id);
            if self.refresh_persisted_queue(session_id).is_err() {
                guard.release().await;
                return;
            }
            let (item, dispatch_cleanup) = {
                let _mutation = self.queue_persistence.lock().unwrap();
                let cancelled = self
                    .queue_dispatch_cancelled
                    .lock()
                    .unwrap()
                    .contains(session_id);
                let suppressed = self
                    .queue_dispatch_suppressed
                    .lock()
                    .unwrap()
                    .contains(session_id);
                if cancelled
                    || suppressed
                    || self.exiting.load(std::sync::atomic::Ordering::SeqCst)
                    || self.holds_queue(session_id)
                {
                    (None, None)
                } else {
                    let _plan_changes = self.plan_changes.lock().unwrap();
                    let _permission_changes = self.permission_changes.lock().unwrap();
                    let mut map = self.queued.lock().unwrap();
                    let item = map.get_mut(session_id).and_then(VecDeque::pop_front);
                    if map.get(session_id).is_some_and(VecDeque::is_empty) {
                        map.remove(session_id);
                    }
                    let cleanup = item.as_ref().map(|item| {
                        QueueDispatchGuard::begin_locked(self.clone(), session_id, &item.id)
                    });
                    if item.is_some() {
                        self.queue_dispatch_suppressed
                            .lock()
                            .unwrap()
                            .insert(session_id.to_string());
                    }
                    (item, cleanup)
                }
            };
            let Some(item) = item else {
                guard.release().await;
                return;
            };
            let mut dispatch_cleanup = dispatch_cleanup.expect("popped queue item has cleanup");
            let overrides = item.overrides.clone();
            if let Some(plan_mode) = overrides.plan_mode {
                if let Ok(store) = Store::open() {
                    if let Ok(Some(current)) = store.get_chat_session(session_id) {
                        let reset_pending = !plan_mode
                            && current.harness == "codex"
                            && (current.plan_mode || current.plan_reset_pending);
                        if store
                            .set_chat_session_plan_state(session_id, plan_mode, reset_pending)
                            .is_ok()
                        {
                            self.emit_session(store.get_chat_session(session_id).ok().flatten())
                                .await;
                        }
                    }
                }
            }
            self.emit_queued(session_id);
            let messages = vec![AnnotatedText {
                text: item.text.clone(),
                annotations: item.annotations.clone(),
            }];
            let switched = match item.agent.clone() {
                Some(agent) => self.take_over_agent(session_id, &item.id, agent).await,
                None => Ok(()),
            };
            if let Err(error) = &switched {
                eprintln!("orx up: chat {session_id} could not switch agents: {error:#}");
            }
            let send_result = match switched {
                Err(error) => {
                    guard.release().await;
                    Err(error)
                }
                Ok(()) => {
                    self.send_message_showing(
                        session_id,
                        SendTurnRequest {
                            messages,
                            prepared_input: None,
                            replace_settings: false,
                            transcript: TranscriptDisplay {
                                text: item.transcript_text.clone(),
                                annotations: None,
                                orx: item.orx.clone(),
                                record_user_message: true,
                            },
                            overrides,
                            images: TurnAttachments::Uploaded(item.images.clone()),
                            admission: TurnAdmission::Preclaimed(guard),
                            client_turn_id: Some(item.client_turn_id.clone()),
                            request_hash: Some(item.request_hash.clone()),
                            continuation: false,
                        },
                    )
                    .await
                }
            };
            match send_result {
                Ok(TurnSubmission::NotStarted) => {
                    let requeued = {
                        let _mutation = self.queue_persistence.lock().unwrap();
                        let cancelled = self
                            .queue_dispatch_cancelled
                            .lock()
                            .unwrap()
                            .contains(session_id);
                        let deleting = self.deleting_sessions.lock().unwrap().contains(session_id);
                        dispatch_cleanup.finish_locked(true);
                        !cancelled
                            && !deleting
                            && Store::open()
                                .and_then(|store| {
                                    self.refresh_persisted_queue_locked(session_id, &store)
                                })
                                .is_ok()
                    };
                    if requeued {
                        self.resume_persisted_queues();
                    }
                }
                Ok(_) => {
                    {
                        let _mutation = self.queue_persistence.lock().unwrap();
                        dispatch_cleanup.finish_locked(true);
                        if let Ok(store) = Store::open() {
                            let _ = store.delete_queued_chat_message(&item.id);
                        }
                    }
                    self.resume_persisted_queues();
                }
                Err(err) => {
                    let _mutation = self.queue_persistence.lock().unwrap();
                    let cancelled = self
                        .queue_dispatch_cancelled
                        .lock()
                        .unwrap()
                        .contains(session_id);
                    let deleting = self.deleting_sessions.lock().unwrap().contains(session_id);
                    if cancelled || deleting {
                        dispatch_cleanup.finish_locked(true);
                        return;
                    }
                    let suppression = self.queue_dispatch_suppressed.lock().unwrap();
                    let mut item = item;
                    item.dispatch_attempts += 1;
                    let mut dispatch_error = err.to_string();
                    cap_tool_text(&mut dispatch_error);
                    item.dispatch_error = Some(dispatch_error);
                    let harness = Store::open()
                        .ok()
                        .and_then(|store| store.get_chat_session(session_id).ok().flatten())
                        .map(|session| session.harness)
                        .unwrap_or_else(|| "unknown".into());
                    if item.dispatch_attempts == 1 {
                        crate::telemetry::capture(
                            "chat_retry_started",
                            json!({
                                "harness": &harness,
                                "owner": "orx",
                                "reason": "queue_dispatch",
                                "attempt": item.dispatch_attempts,
                            }),
                        );
                    }
                    let retry_delay = crate::local::harness::orx_retry_delay(
                        &item.client_turn_id,
                        item.dispatch_attempts,
                        None,
                    );
                    item.next_retry_at =
                        retry_delay.map(|delay| now_ms() + delay.as_millis() as i64);
                    if retry_delay.is_none() {
                        crate::telemetry::capture(
                            "chat_retry_exhausted",
                            json!({
                                "harness": &harness,
                                "owner": "orx",
                                "reason": "queue_dispatch",
                                "attempt": item.dispatch_attempts,
                            }),
                        );
                    }
                    if let Ok(store) = Store::open() {
                        if let Ok(payload) = serde_json::to_string(&item) {
                            let _ = store.update_queued_chat_message(&item.id, &payload);
                        }
                    }
                    let retry_identity = (item.id.clone(), item.next_retry_at);
                    let mut queued = self.queued.lock().unwrap();
                    let queue = queued.entry(session_id.to_string()).or_default();
                    queue.push_front(item);
                    drop(queued);
                    dispatch_cleanup.finish_locked(false);
                    drop(suppression);
                    self.emit_queued(session_id);
                    eprintln!("orx up: queued-message dispatch blocked: {err}");
                    if let Some(delay) = retry_delay {
                        let host = self.clone();
                        let session_id = session_id.to_string();
                        tokio::spawn(async move {
                            tokio::time::sleep(delay).await;
                            let still_pending = host
                                .queued
                                .lock()
                                .unwrap()
                                .get(&session_id)
                                .and_then(|queue| queue.front())
                                .is_some_and(|item| {
                                    (item.id.as_str(), item.next_retry_at)
                                        == (retry_identity.0.as_str(), retry_identity.1)
                                });
                            if !still_pending {
                                return;
                            }
                            host.queue_dispatch_suppressed
                                .lock()
                                .unwrap()
                                .remove(&session_id);
                            let should_drain = {
                                let mut turns = host.turns.lock().await;
                                if host.deleting_sessions.lock().unwrap().contains(&session_id)
                                    || turns.contains_key(&session_id)
                                    || !host.claim_durable_turn(&session_id)
                                {
                                    false
                                } else {
                                    turns.insert(session_id.clone(), TurnState::Draining);
                                    true
                                }
                            };
                            if should_drain {
                                host.drain_queue(&session_id).await;
                            }
                        });
                    }
                }
            }
        })
    }
}
