use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::sync::watch;

use crate::attachments::{save_legacy_images, AttachmentRef, LegacyImageAttachment};
use crate::client_turn_conflict;
use crate::ChatEvent;
use crate::{
    build_steer_message, message_transcript, turn_request_hash, AnnotatedText, ChatHost,
    SendTurnRequest, SteerInput, TranscriptDisplay, TurnAdmission, TurnAttachments, TurnSubmission,
};
use agents::api::{OrxDisplay, SteerMessage, TextAnnotation};
use store::StoredQueuedChatMessage;
use store::{Store, StoredChatSession};
use system::error::{anyhow, Result};
use system::now_ms;
use turns::ctx::TurnOverrides;
use turns::launch::held_reply;
use turns::slot::SlotHolder;
use turns::slot::{TurnGuard, TurnState};
use turns::steer::TurnSettings;
use turns::targets::cap_tool_text;

pub struct PendingClientTurnGuard {
    pub host: Arc<ChatHost>,
    pub key: (String, String),
    pub outcome: watch::Sender<Option<bool>>,
    pub finished: bool,
}

#[derive(Clone)]
pub struct PendingClientTurn {
    pub request_hash: String,
    pub turn_id: String,
    pub outcome: watch::Receiver<Option<bool>>,
}

impl PendingClientTurnGuard {
    pub fn finish(mut self) {
        self.finished = true;
        let _ = self.outcome.send(Some(true));
        self.host
            .pending_client_turns
            .lock()
            .unwrap()
            .remove(&self.key);
    }
}

impl Drop for PendingClientTurnGuard {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.outcome.send(Some(false));
        }
        self.host
            .pending_client_turns
            .lock()
            .unwrap()
            .remove(&self.key);
    }
}

pub struct QueueDispatchGuard {
    pub host: Arc<ChatHost>,
    pub session_id: String,
    pub item_id: String,
    pub armed: bool,
}

impl QueueDispatchGuard {
    pub fn begin_locked(host: Arc<ChatHost>, session_id: &str, item_id: &str) -> Self {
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

    pub fn finish_locked(&mut self, clear_suppression: bool) {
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

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub id: String,
    pub client_turn_id: String,
    pub request_hash: String,
    pub text: String,
    pub transcript_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orx: Vec<OrxDisplay>,
    pub overrides: TurnOverrides,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<LegacyImageAttachment>,
    pub annotations: Vec<TextAnnotation>,
    #[serde(default)]
    pub dispatch_attempts: u32,
    #[serde(default)]
    pub dispatch_error: Option<String>,
    #[serde(default)]
    pub next_retry_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<store::StoredAgentSelection>,
}

pub fn legacy_opening_message(
    session_id: &str,
    text: String,
    created_at: i64,
    brief_recorded: bool,
) -> Result<store::StoredQueuedChatMessage> {
    let id = format!("legacy_spawn_{session_id}");
    let transcript_text = brief_recorded.then(String::new);
    let overrides = TurnOverrides::default();
    let messages = vec![AnnotatedText {
        text: text.clone(),
        annotations: Vec::new(),
    }];
    let request_hash = turn_request_hash(
        &messages,
        &TranscriptDisplay {
            text: transcript_text.clone(),
            annotations: None,
            orx: Vec::new(),
            record_user_message: !brief_recorded,
        },
        &overrides,
        &TurnAttachments::Attached(Vec::new()),
    )?;
    let payload = QueuedMessage {
        id: id.clone(),
        client_turn_id: id.clone(),
        request_hash: request_hash.clone(),
        text,
        transcript_text,
        orx: Vec::new(),
        overrides,
        attachments: Vec::new(),
        images: Vec::new(),
        annotations: Vec::new(),
        dispatch_attempts: 0,
        dispatch_error: None,
        next_retry_at: None,
        agent: None,
    };
    Ok(store::StoredQueuedChatMessage {
        id: id.clone(),
        session_id: session_id.to_string(),
        client_turn_id: id,
        request_hash,
        payload_json: serde_json::to_value(&payload)?,
        created_at,
    })
}

pub fn new_queued_id() -> String {
    format!("q_{}", uuid::Uuid::new_v4())
}

pub fn queued_label(m: &QueuedMessage) -> String {
    let display_text = m
        .orx
        .first()
        .map(|orx| orx.text.as_str())
        .or(m.transcript_text.as_deref())
        .unwrap_or(&m.text);
    let n = m.attachments.len() + m.images.len();
    if !display_text.trim().is_empty() || n == 0 {
        return display_text.to_string();
    }
    format!("{n} attachment{}", if n == 1 { "" } else { "s" })
}

pub fn queued_steer_ineligible_reason(
    m: &QueuedMessage,
    session: Option<&StoredChatSession>,
    settings: Option<&TurnSettings>,
) -> Option<&'static str> {
    if m.dispatch_error.is_some() {
        return Some("This queued message must be retried or removed.");
    }
    if m.agent.is_some() {
        return Some("Messages that switch agents wait for the next turn.");
    }
    if (m.text.trim().is_empty()
        && m.attachments.is_empty()
        && m.images.is_empty()
        && m.annotations.is_empty())
        || m.orx.len() > 1
        || m.transcript_text.as_deref() == Some("")
    {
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
    Started,
    Conflict(&'static str),
}

pub enum EditQueuedOutcome {
    Edited,
    Conflict(&'static str),
}

fn queued_editable(message: &QueuedMessage) -> bool {
    message.orx.is_empty()
        && message.transcript_text.is_none()
        && message.attachments.is_empty()
        && message.images.is_empty()
        && message.dispatch_attempts == 0
        && message.dispatch_error.is_none()
}

pub fn reset_exhausted_queued_message(message: &QueuedMessage) -> Option<QueuedMessage> {
    if !queued_delivery_exhausted(message) {
        return None;
    }
    let mut reset = message.clone();
    reset.dispatch_attempts = 0;
    reset.dispatch_error = None;
    reset.next_retry_at = None;
    Some(reset)
}

pub fn queued_delivery_exhausted(message: &QueuedMessage) -> bool {
    message.dispatch_error.is_some() && message.next_retry_at.is_none()
}

pub fn persisted_queue_delay(next_retry_at: Option<i64>, now: i64) -> Duration {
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

    pub fn drains_queue(&self, session_id: &str) -> bool {
        if self.turns.exiting.load(std::sync::atomic::Ordering::SeqCst) {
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

    pub fn queued_agent_switch(&self, session_id: &str) -> Option<store::StoredAgentSelection> {
        self.queued
            .lock()
            .unwrap()
            .get(session_id)?
            .iter()
            .find_map(|message| message.agent.clone())
    }

    pub fn queued_items(&self, session_id: &str) -> Vec<Value> {
        let settings = self
            .turns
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
        let session = if has_queued {
            Store::open()
                .and_then(|store| store.get_chat_session(session_id))
                .unwrap_or_else(|error| {
                    eprintln!(
                        "orx up: could not read the agent for chat {session_id}'s queue: {error:#}"
                    );
                    None
                })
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
                        let target = session.as_ref().map(|session| {
                            let (harness, profile, model) = m.usage_target(session);
                            json!({ "harness": harness, "profile": profile, "model": model })
                        });
                        json!({
                            "id": m.id,
                            "text": queued_label(m),
                            "target": target,
                            "planMode": m.overrides.plan_mode,
                            "canSteer": queued_steer_ineligible_reason(m, session.as_ref(), settings.as_ref()).is_none(),
                            "canEdit": queued_editable(m),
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
                let mut entry = json!({
                    "id": steer.id,
                    "text": steer.display,
                    "orx": steer.orx,
                    "dispatchState": "steering",
                });
                if !steer.attachments.is_empty() {
                    entry["images"] = json!(steer
                        .attachments
                        .iter()
                        .map(|a| a.file_name.as_str())
                        .collect::<Vec<_>>());
                }
                if !steer.annotations.is_empty() {
                    entry["annotations"] = json!(steer
                        .annotations
                        .iter()
                        .map(|a| a.text.trim())
                        .collect::<Vec<_>>());
                }
                entry
            }));
        }
        items
    }

    pub fn emit_queued(&self, session_id: &str) {
        self.emit(ChatEvent::ChatQueued {
            session_id: session_id.to_string(),
            items: self.queued_items(session_id),
        });
    }

    pub fn refresh_persisted_queue(&self, session_id: &str) -> Result<()> {
        let _mutation = self.queue_persistence.lock().unwrap();
        self.refresh_persisted_queue_locked(session_id, &Store::open()?)
    }

    pub fn refresh_persisted_queue_locked(&self, session_id: &str, store: &Store) -> Result<()> {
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
            .filter_map(|row| QueuedMessage::deserialize(&row.payload_json).ok())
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
            .turns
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
                    || self.holds_queue(&session_id)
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

    pub fn kick_queue(self: &Arc<Self>, session_id: String, delay: Duration) {
        let host = self.clone();
        tokio::spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let should_drain = {
                let mut turns = host.turns.slots.lock().await;
                if host
                    .turns
                    .deleting_sessions
                    .lock()
                    .unwrap()
                    .contains(&session_id)
                    || turns.contains_key(&session_id)
                    || !host.turns.claim_durable_turn(&session_id)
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

    pub async fn edit_queued(
        self: &Arc<Self>,
        session_id: &str,
        item_id: &str,
        text: &str,
    ) -> Result<EditQueuedOutcome> {
        let lock = self
            .submission_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _submission = lock.lock().await;
        let _mutation = self.queue_persistence.lock().unwrap();
        if self.steer_pending(session_id, item_id) {
            return Ok(EditQueuedOutcome::Conflict(
                "This queued message is already being sent.",
            ));
        }
        let store = Store::open()?;
        {
            let mut map = self.queued.lock().unwrap();
            let Some(item) = map
                .get_mut(session_id)
                .and_then(|queue| queue.iter_mut().find(|message| message.id == item_id))
            else {
                return Ok(EditQueuedOutcome::Conflict(
                    "This queued message was already sent or removed.",
                ));
            };
            if !queued_editable(item) {
                return Ok(EditQueuedOutcome::Conflict(
                    "This queued message can't be edited.",
                ));
            }
            if text.trim().is_empty() {
                return Ok(EditQueuedOutcome::Conflict(
                    "A queued message can't be empty. Remove it instead.",
                ));
            }
            let mut edited = item.clone();
            edited.text = text.to_string();
            store.update_queued_chat_message(item_id, &serde_json::to_value(&edited)?)?;
            *item = edited;
        }
        self.emit_queued(session_id);
        Ok(EditQueuedOutcome::Edited)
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
            store.update_queued_chat_message(item_id, &serde_json::to_value(&reset)?)?;
            queue[index] = reset;
            attempts
        };
        self.queue_dispatch_suppressed
            .lock()
            .unwrap()
            .remove(session_id);
        drop(_mutation);
        self.emit_queued(session_id);
        account::telemetry::capture(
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
        let session = Store::open()?
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let settings = self
            .turns
            .steering
            .lock()
            .unwrap()
            .get(session_id)
            .map(|sink| sink.settings.clone());
        if settings.is_none() && !self.turns.is_busy(session_id).await {
            return self.start_queued_now(session_id, item_id, &session).await;
        }
        if let Some(reason) =
            queued_steer_ineligible_reason(&item, Some(&session), settings.as_ref())
        {
            return Ok(SteerQueuedOutcome::Conflict(reason));
        }
        let mut attachments = item.attachments.clone();
        if !item.images.is_empty() {
            attachments.extend(save_legacy_images(&item.images)?);
        }
        let message = build_steer_message(
            &session,
            SteerInput {
                id: item.id.clone(),
                text: item.text.clone(),
                transcript_text: item.transcript_text.clone(),
                orx: item.orx.first().cloned(),
                attachments,
                annotations: item.annotations.clone(),
                client_turn_id: Some(item.client_turn_id.clone()),
            },
        )
        .await?;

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
                || self
                    .turns
                    .deleting_sessions
                    .lock()
                    .unwrap()
                    .contains(session_id)
            {
                return Ok(SteerQueuedOutcome::Conflict(
                    "This queued message is no longer waiting.",
                ));
            }
            let sink = {
                let steering = self.turns.steering.lock().unwrap();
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

    async fn start_queued_now(
        self: &Arc<Self>,
        session_id: &str,
        item_id: &str,
        session: &StoredChatSession,
    ) -> Result<SteerQueuedOutcome> {
        let candidate = {
            let queued = self.queued.lock().unwrap();
            queued
                .get(session_id)
                .and_then(|q| q.iter().find(|m| m.id == item_id))
                .cloned()
        };
        let Some(candidate) = candidate else {
            return Ok(SteerQueuedOutcome::Conflict(
                "This queued message is no longer waiting.",
            ));
        };
        if candidate.dispatch_error.is_some() {
            return Ok(SteerQueuedOutcome::Conflict(
                "This queued message must be retried or removed.",
            ));
        }
        if candidate.held(&Store::open()?, session)? {
            return Ok(SteerQueuedOutcome::Conflict(
                "This chat is waiting for its usage limit to reset.",
            ));
        }
        let Some(mut guard) = TurnGuard::claim(&self.turns, session_id, None).await else {
            return Ok(SteerQueuedOutcome::Conflict(
                "This chat is already running.",
            ));
        };
        let popped = {
            let _mutation = self.queue_persistence.lock().unwrap();
            if self
                .queue_dispatch_in_flight
                .lock()
                .unwrap()
                .get(session_id)
                .map(String::as_str)
                == Some(item_id)
            {
                Err("This queued message is already starting.")
            } else if self
                .queue_dispatch_cancelled
                .lock()
                .unwrap()
                .contains(session_id)
                || self
                    .turns
                    .deleting_sessions
                    .lock()
                    .unwrap()
                    .contains(session_id)
            {
                Err("This queued message is no longer waiting.")
            } else {
                let _plan_changes = self.plan_changes.lock().unwrap();
                let _permission_changes = self.permission_changes.lock().unwrap();
                let mut map = self.queued.lock().unwrap();
                let removed = map.get_mut(session_id).and_then(|q| {
                    let pos = q.iter().position(|m| m.id == item_id)?;
                    q.remove(pos)
                });
                if map.get(session_id).is_some_and(VecDeque::is_empty) {
                    map.remove(session_id);
                }
                match removed {
                    Some(item) => {
                        let cleanup =
                            QueueDispatchGuard::begin_locked(self.clone(), session_id, &item.id);
                        self.queue_dispatch_suppressed
                            .lock()
                            .unwrap()
                            .insert(session_id.to_string());
                        Ok((item, cleanup))
                    }
                    None => Err("This queued message is no longer waiting."),
                }
            }
        };
        let (item, dispatch_cleanup) = match popped {
            Ok(pair) => pair,
            Err(reason) => {
                guard.release().await;
                return Ok(SteerQueuedOutcome::Conflict(reason));
            }
        };
        if let Err(error) = self.unpause(session_id, None).await {
            eprintln!("orx up: chat {session_id} stays paused after Send now: {error:#}");
        }
        self.dispatch_queued_item(session_id, item, guard, dispatch_cleanup)
            .await;
        Ok(SteerQueuedOutcome::Started)
    }

    pub fn drain_queue<'a>(
        self: &'a Arc<Self>,
        session_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            {
                let mut turns = self.turns.slots.lock().await;
                if !matches!(turns.get(session_id), Some(TurnState::Draining)) {
                    return;
                }
                turns.insert(
                    session_id.to_string(),
                    TurnState::Reserved { turn_id: None },
                );
            }
            let mut guard = TurnGuard::adopt(&self.turns, session_id);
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
                    || self.turns.exiting.load(std::sync::atomic::Ordering::SeqCst)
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
            let dispatch_cleanup = dispatch_cleanup.expect("popped queue item has cleanup");
            self.dispatch_queued_item(session_id, item, guard, dispatch_cleanup)
                .await;
        })
    }

    async fn dispatch_queued_item(
        self: &Arc<Self>,
        session_id: &str,
        item: QueuedMessage,
        mut guard: TurnGuard,
        mut dispatch_cleanup: QueueDispatchGuard,
    ) {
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
            Some(agent) => self.take_over_agent(session_id, agent).await,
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
                let legacy = if item.images.is_empty() {
                    Ok(Vec::new())
                } else {
                    save_legacy_images(&item.images)
                };
                match legacy {
                    Err(error) => {
                        guard.release().await;
                        Err(error)
                    }
                    Ok(legacy) => {
                        let mut attachments = item.attachments.clone();
                        attachments.extend(legacy);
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
                                images: TurnAttachments::Attached(attachments),
                                admission: TurnAdmission::Preclaimed(guard),
                                client_turn_id: Some(item.client_turn_id.clone()),
                                request_hash: Some(item.request_hash.clone()),
                                continuation: false,
                            },
                        )
                        .await
                    }
                }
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
                    let deleting = self
                        .turns
                        .deleting_sessions
                        .lock()
                        .unwrap()
                        .contains(session_id);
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
                let deleting = self
                    .turns
                    .deleting_sessions
                    .lock()
                    .unwrap()
                    .contains(session_id);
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
                    account::telemetry::capture(
                        "chat_retry_started",
                        json!({
                            "harness": &harness,
                            "owner": "orx",
                            "reason": "queue_dispatch",
                            "attempt": item.dispatch_attempts,
                        }),
                    );
                }
                let retry_delay =
                    agents::orx_retry_delay(&item.client_turn_id, item.dispatch_attempts, None);
                item.next_retry_at = retry_delay.map(|delay| now_ms() + delay.as_millis() as i64);
                if retry_delay.is_none() {
                    account::telemetry::capture(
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
                    if let Ok(payload) = serde_json::to_value(&item) {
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
                            let mut turns = host.turns.slots.lock().await;
                            if host
                                .turns
                                .deleting_sessions
                                .lock()
                                .unwrap()
                                .contains(&session_id)
                                || turns.contains_key(&session_id)
                                || !host.turns.claim_durable_turn(&session_id)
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
    }
}

impl ChatHost {
    pub fn queue_steer(
        &self,
        session_id: &str,
        message: &SteerMessage,
        store: &Store,
    ) -> Result<()> {
        let _mutation = self.queue_persistence.lock().unwrap();
        if self
            .queue_dispatch_cancelled
            .lock()
            .unwrap()
            .contains(session_id)
            || self
                .turns
                .deleting_sessions
                .lock()
                .unwrap()
                .contains(session_id)
        {
            return Ok(());
        }
        let id = message.id.clone();
        let client_turn_id = format!("ct_{}", uuid::Uuid::new_v4());
        let steer_client_turn_id = message.client_turn_id.clone();
        let orx: Vec<OrxDisplay> = message
            .orx
            .iter()
            .map(|source| OrxDisplay {
                text: message.display.clone(),
                source: source.clone(),
            })
            .collect();
        let text = if orx.is_empty() {
            message
                .raw_text
                .clone()
                .unwrap_or_else(|| message.display.clone())
        } else {
            message.text.clone()
        };
        let attachments: Vec<AttachmentRef> = message
            .attachments
            .iter()
            .map(|a| AttachmentRef {
                file_name: a.file_name.clone(),
                display_name: a.display_name.clone(),
            })
            .collect();
        let annotations = message.annotations.clone();
        let transcript_text = if orx.is_empty() {
            message_transcript(&text, &annotations).text
        } else {
            None
        };
        let messages = vec![AnnotatedText {
            text: text.clone(),
            annotations: annotations.clone(),
        }];
        let transcript = TranscriptDisplay {
            text: transcript_text.clone(),
            annotations: None,
            orx: orx.clone(),
            record_user_message: true,
        };
        let overrides = TurnOverrides::default();
        let images = TurnAttachments::Attached(attachments.clone());
        let queued = QueuedMessage {
            id: id.clone(),
            client_turn_id: client_turn_id.clone(),
            request_hash: turn_request_hash(&messages, &transcript, &overrides, &images)?,
            text,
            transcript_text,
            orx,
            overrides,
            attachments,
            images: Vec::new(),
            annotations,
            dispatch_attempts: 0,
            dispatch_error: None,
            next_retry_at: None,
            agent: None,
        };
        let payload_json = serde_json::to_value(&queued)?;
        store.insert_queued_chat_message(&StoredQueuedChatMessage {
            id,
            session_id: session_id.to_string(),
            client_turn_id,
            request_hash: queued.request_hash,
            payload_json,
            created_at: message.sent_at,
        })?;
        self.pending_steers
            .lock()
            .unwrap()
            .entry(session_id.to_string())
            .or_default()
            .push(message.clone());
        self.last_steered_at
            .lock()
            .unwrap()
            .insert(session_id.to_string(), system::now_ms());
        if let Err(error) = self.refresh_persisted_queue_locked(session_id, store) {
            eprintln!("orx up: could not reload the queue of chat {session_id}: {error}");
        }
        if let Some(id) = steer_client_turn_id.as_deref() {
            if let Err(error) = store.finish_steer(session_id, id) {
                eprintln!(
                    "orx up: could not confirm queued steer {id} in chat {session_id}: {error}"
                );
            }
        }
        Ok(())
    }

    pub fn steer_pending(&self, session_id: &str, steer_id: &str) -> bool {
        self.pending_steers
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|pending| pending.iter().any(|steer| steer.id == steer_id))
    }

    pub fn hold_steers(
        &self,
        session_id: &str,
        steers: Vec<SteerMessage>,
    ) -> Result<Vec<SteerMessage>> {
        let _mutation = self.queue_persistence.lock().unwrap();
        let store = Store::open()?;
        let rows: HashSet<String> = store
            .list_queued_chat_messages_for_session(session_id)?
            .into_iter()
            .map(|row| row.id)
            .collect();
        let held: Vec<SteerMessage> = steers
            .into_iter()
            .filter(|steer| rows.contains(&steer.id) && !self.steer_pending(session_id, &steer.id))
            .collect();
        if held.is_empty() {
            return Ok(held);
        }
        self.pending_steers
            .lock()
            .unwrap()
            .entry(session_id.to_string())
            .or_default()
            .extend(held.iter().cloned());
        self.refresh_persisted_queue_locked(session_id, &store)?;
        Ok(held)
    }

    pub fn steered_since(&self, session_id: &str, since: i64) -> bool {
        self.last_steered_at
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|at| *at >= since)
    }

    pub fn forget_steer(&self, session_id: &str, steer_id: &str) -> bool {
        let _mutation = self.queue_persistence.lock().unwrap();
        if !self.steer_pending(session_id, steer_id) {
            return true;
        }
        if let Err(error) =
            Store::open().and_then(|store| store.consume_queued_steer_message(steer_id))
        {
            eprintln!(
                "orx up: could not remove read steer {steer_id} in chat {session_id}: {error}"
            );
            return false;
        }
        self.take_pending_steer(session_id, steer_id);
        self.emit_queued(session_id);
        true
    }

    pub fn release_steer(self: &Arc<Self>, session_id: &str, steer_id: &str) {
        if self.take_pending_steer(session_id, steer_id) {
            self.requeue_released_steers(session_id);
        }
    }

    pub fn release_steers_except(self: &Arc<Self>, session_id: &str, keep: &HashSet<String>) {
        let to_release: Vec<String> = self
            .pending_steers
            .lock()
            .unwrap()
            .get(session_id)
            .into_iter()
            .flatten()
            .filter(|steer| !keep.contains(&steer.id))
            .map(|steer| steer.id.clone())
            .collect();
        for id in to_release {
            self.release_steer(session_id, &id);
        }
    }

    pub fn release_steers(self: &Arc<Self>, session_id: &str) {
        if self
            .pending_steers
            .lock()
            .unwrap()
            .remove(session_id)
            .is_some()
        {
            self.requeue_released_steers(session_id);
        }
    }

    pub fn take_pending_steer(&self, session_id: &str, steer_id: &str) -> bool {
        let mut pending = self.pending_steers.lock().unwrap();
        let Some(steers) = pending.get_mut(session_id) else {
            return false;
        };
        let before = steers.len();
        steers.retain(|steer| steer.id != steer_id);
        let taken = steers.len() != before;
        if steers.is_empty() {
            pending.remove(session_id);
        }
        taken
    }

    pub fn requeue_released_steers(self: &Arc<Self>, session_id: &str) {
        if let Err(error) = self.refresh_persisted_queue(session_id) {
            eprintln!("orx up: could not queue unread steers in chat {session_id}: {error}");
        }
        self.resume_persisted_queues();
    }

    pub fn block_stop_steer(&self, session_id: &str, steer_id: &str, reason: &str) -> bool {
        let _mutation = self.queue_persistence.lock().unwrap();
        let blocked = Store::open().and_then(|store| {
            let Some(row) = store
                .list_queued_chat_messages_for_session(session_id)?
                .into_iter()
                .find(|row| row.id == steer_id)
            else {
                return Ok(());
            };
            let mut item = QueuedMessage::deserialize(&row.payload_json)?;
            item.dispatch_error = Some(reason.to_string());
            item.next_retry_at = None;
            store.update_queued_chat_message(&row.id, &serde_json::to_value(&item)?)?;
            Ok(())
        });
        match blocked {
            Ok(()) => {
                self.take_pending_steer(session_id, steer_id);
                let _ = Store::open()
                    .and_then(|store| self.refresh_persisted_queue_locked(session_id, &store));
                true
            }
            Err(error) => {
                eprintln!(
                    "orx up: could not block unsettled steer {steer_id} in chat {session_id}: {error:#}"
                );
                false
            }
        }
    }
}

pub fn send_live_steer(
    host: &Arc<ChatHost>,
    store: &Store,
    session_id: &str,
    client_turn_id: Option<&str>,
    request_hash: &str,
    sink: &mpsc::UnboundedSender<SteerMessage>,
    message: SteerMessage,
) -> Result<bool> {
    if let Some(id) = client_turn_id {
        if !store.claim_steer(session_id, id, request_hash)? {
            let Some((hash, delivered)) = store.steer_receipt(session_id, id)? else {
                return Ok(false);
            };
            if hash != request_hash {
                return Err(client_turn_conflict());
            }
            if delivered {
                return Ok(true);
            }
            return Err(anyhow!("Steering delivery could not be confirmed"));
        }
    }
    if let Err(error) = host.queue_steer(session_id, &message, store) {
        if let Some(id) = client_turn_id {
            store.discard_steer(session_id, id)?;
        }
        return Err(error);
    }
    let steer_id = message.id.clone();
    if sink.send(message).is_err() {
        host.release_steer(session_id, &steer_id);
    }
    Ok(true)
}

impl ChatHost {
    pub async fn record_continuation(self: &Arc<Self>, session_id: &str) {
        let Some(mut guard) = TurnGuard::claim(&self.turns, session_id, None).await else {
            return;
        };
        if !held_reply(session_id)
            .await
            .is_some_and(|held| held.claim())
        {
            guard.release().await;
            return;
        }
        self.record_claimed_continuation(session_id, guard).await;
    }

    pub async fn record_claimed_continuation(self: &Arc<Self>, session_id: &str, guard: TurnGuard) {
        let request = SendTurnRequest {
            messages: Vec::new(),
            prepared_input: Some(String::new()),
            replace_settings: false,
            transcript: TranscriptDisplay {
                text: Some(String::new()),
                annotations: None,
                orx: Vec::new(),
                record_user_message: false,
            },
            overrides: TurnOverrides::default(),
            images: TurnAttachments::Attached(Vec::new()),
            admission: TurnAdmission::Preclaimed(guard),
            client_turn_id: None,
            request_hash: None,
            continuation: true,
        };
        if let Err(error) = self.send_message_showing(session_id, request).await {
            eprintln!("orx up: could not record the continuation of chat {session_id}: {error}");
        }
    }

    pub async fn start_slot_holder(self: &Arc<Self>, session_id: &str, next: SlotHolder) {
        match next {
            SlotHolder::Queue => self.drain_queue(session_id).await,
            SlotHolder::HeldReply => self.record_held_continuation(session_id),
            SlotHolder::None => {}
        }
    }

    pub fn record_held_continuation(self: &Arc<Self>, session_id: &str) {
        let chat = self.clone();
        let session_id = session_id.to_string();
        tokio::spawn(async move {
            let guard = TurnGuard::adopt(&chat.turns, &session_id);
            chat.record_claimed_continuation(&session_id, guard).await;
        });
    }
}
