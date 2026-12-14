use std::collections::HashSet;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;

use crate::local::chat::queue::QueuedMessage;
use crate::local::chat::{
    client_turn_conflict, turn_request_hash, AnnotatedText, ChatHost, TranscriptDisplay,
    TurnAttachments,
};
use crate::local::harness::api::{OrxDisplay, SteerMessage, WirePart};
use crate::local::turns::ctx::{TurnCtx, TurnOverrides};
use crate::local::turns::{message_event, stored_to_wire};
use store::{Store, StoredChatMessage, StoredChatSession, StoredQueuedChatMessage};
use system::error::{anyhow, Result};
use system::now_ms;

pub struct SteerReceiver {
    pub(crate) rx: mpsc::UnboundedReceiver<SteerMessage>,
    pub(crate) host: Arc<ChatHost>,
    pub(crate) session_id: String,
    pub(crate) _route: Option<SteerRoute>,
}

impl SteerReceiver {
    pub async fn recv(&mut self) -> Option<SteerMessage> {
        self.rx.recv().await
    }
}

impl Drop for SteerReceiver {
    fn drop(&mut self) {
        self.rx.close();
        while let Ok(message) = self.rx.try_recv() {
            self.host.release_steer(&self.session_id, &message.id);
        }
    }
}

pub(crate) struct SteerSink {
    pub(crate) tx: mpsc::UnboundedSender<SteerMessage>,
    pub(crate) settings: TurnSettings,
}

#[derive(Clone, Default)]
pub(crate) struct TurnSettings {
    pub(crate) model: Option<String>,
    pub(crate) service_tier: Option<String>,
    pub(crate) permission_mode: Option<String>,
    pub(crate) plan_mode: bool,
    pub(crate) reasoning_level: Option<String>,
}

impl TurnSettings {
    pub(crate) fn of(ctx: &TurnCtx) -> Self {
        Self {
            model: ctx.model.clone(),
            service_tier: ctx.service_tier.clone(),
            permission_mode: ctx
                .permission_mode
                .and_then(|mode| crate::local::harness::permission_id_for_mode(&ctx.harness, mode)),
            plan_mode: ctx.plan_mode,
            reasoning_level: ctx.reasoning_level.clone(),
        }
    }

    pub(crate) fn accept(&self, overrides: &TurnOverrides) -> bool {
        let matches = |sent: Option<&str>, running: Option<&str>| {
            sent.filter(|value| !value.is_empty())
                .is_none_or(|value| running == Some(value))
        };
        (!overrides.clear_model || self.model.is_none())
            && matches(overrides.model.as_deref(), self.model.as_deref())
            && matches(
                overrides.service_tier.as_deref(),
                self.service_tier.as_deref(),
            )
            && matches(
                overrides.permission_mode.as_deref(),
                self.permission_mode.as_deref(),
            )
            && matches(
                overrides.reasoning_level.as_deref(),
                Some(
                    self.reasoning_level
                        .as_deref()
                        .unwrap_or(crate::local::harness::REASONING_DEFAULT_ID),
                ),
            )
            && overrides
                .plan_mode
                .is_none_or(|mode| mode == self.plan_mode)
    }

    pub(crate) fn accept_queued(
        &self,
        session: &StoredChatSession,
        overrides: &TurnOverrides,
    ) -> bool {
        let effective = TurnOverrides {
            model: if overrides.clear_model {
                None
            } else {
                overrides
                    .model
                    .clone()
                    .filter(|value| !value.is_empty())
                    .or_else(|| session.model.clone().filter(|value| !value.is_empty()))
            },
            clear_model: overrides.clear_model,
            service_tier: overrides
                .service_tier
                .clone()
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    session
                        .service_tier
                        .clone()
                        .filter(|value| !value.is_empty())
                }),
            permission_mode: overrides
                .permission_mode
                .clone()
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    session
                        .permission_mode
                        .clone()
                        .filter(|value| !value.is_empty())
                }),
            permission_revision: overrides.permission_revision,
            plan_mode: Some(overrides.plan_mode.unwrap_or(session.plan_mode)),
            plan_revision: overrides.plan_revision,
            reasoning_level: overrides
                .reasoning_level
                .clone()
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    session
                        .reasoning_level
                        .clone()
                        .filter(|value| !value.is_empty())
                }),
        };
        self.accept(&effective)
    }
}

pub(crate) struct SteerRoute {
    pub(crate) host: Arc<ChatHost>,
    pub(crate) session_id: String,
    pub(crate) tx: mpsc::UnboundedSender<SteerMessage>,
}

impl Drop for SteerRoute {
    fn drop(&mut self) {
        let removed = {
            let mut steering = self.host.steering.lock().unwrap();
            if steering
                .get(&self.session_id)
                .is_some_and(|sink| sink.tx.same_channel(&self.tx))
            {
                steering.remove(&self.session_id);
                true
            } else {
                false
            }
        };
        if removed
            && self
                .host
                .queued
                .lock()
                .unwrap()
                .get(&self.session_id)
                .is_some_and(|q| !q.is_empty())
        {
            self.host.emit_queued(&self.session_id);
        }
    }
}

impl ChatHost {
    pub(crate) fn register_steering(
        self: &Arc<Self>,
        session_id: &str,
        tx: mpsc::UnboundedSender<SteerMessage>,
        settings: TurnSettings,
    ) -> SteerRoute {
        self.steering.lock().unwrap().insert(
            session_id.to_string(),
            SteerSink {
                tx: tx.clone(),
                settings,
            },
        );
        if self
            .queued
            .lock()
            .unwrap()
            .get(session_id)
            .is_some_and(|q| !q.is_empty())
        {
            self.emit_queued(session_id);
        }
        SteerRoute {
            host: self.clone(),
            session_id: session_id.to_string(),
            tx,
        }
    }

    pub(crate) fn queue_steer(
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
            || self.deleting_sessions.lock().unwrap().contains(session_id)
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
            message.display.clone()
        } else {
            message.text.clone()
        };
        let messages = vec![AnnotatedText {
            text: text.clone(),
            annotations: Vec::new(),
        }];
        let transcript = TranscriptDisplay {
            text: None,
            annotations: None,
            orx: orx.clone(),
            record_user_message: true,
        };
        let overrides = TurnOverrides::default();
        let images = TurnAttachments::Uploaded(Vec::new());
        let queued = QueuedMessage {
            id: id.clone(),
            client_turn_id: client_turn_id.clone(),
            request_hash: turn_request_hash(&messages, &transcript, &overrides, &images)?,
            text,
            transcript_text: None,
            orx,
            overrides,
            images: Vec::new(),
            annotations: Vec::new(),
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

    pub(crate) fn hold_steers(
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

    pub(crate) fn release_steers_except(
        self: &Arc<Self>,
        session_id: &str,
        keep: &HashSet<String>,
    ) {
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

    pub(crate) fn take_pending_steer(&self, session_id: &str, steer_id: &str) -> bool {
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

    pub(crate) fn requeue_released_steers(self: &Arc<Self>, session_id: &str) {
        if let Err(error) = self.refresh_persisted_queue(session_id) {
            eprintln!("orx up: could not queue unread steers in chat {session_id}: {error}");
        }
        self.resume_persisted_queues();
    }

    pub(crate) fn block_stop_steer(&self, session_id: &str, steer_id: &str, reason: &str) -> bool {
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

    pub(crate) fn record_stop_steers(
        &self,
        session_id: &str,
        message_id: &str,
        read: &[SteerMessage],
        retained: &[SteerMessage],
        unknown: &[SteerMessage],
        unknown_reason: Option<&str>,
    ) -> bool {
        let recorded = Store::open().and_then(|store| {
            let _write = self.msg_write.lock().unwrap();
            let (stored, existed) = match store.get_chat_message(message_id)? {
                Some(stored) => (stored, true),
                None => (
                    StoredChatMessage {
                        id: message_id.to_string(),
                        session_id: session_id.to_string(),
                        role: "assistant".into(),
                        parts_json: json!([]),
                        created_at: now_ms(),
                        completed_at: Some(now_ms()),
                        parent_id: None,
                        base_native_session_id: None,
                        result_native_session_id: None,
                        result_native_message_id: None,
                        native_harness: None,
                    },
                    false,
                ),
            };
            let mut message = stored_to_wire(&stored);
            message.parts.extend(read.iter().map(|steer| WirePart {
                orx: steer.orx.clone(),
                ..WirePart::steer(format!("steer-{}", uuid::Uuid::new_v4()), &steer.display)
            }));
            for steer in retained {
                message.parts.push(WirePart::tool(
                    format!("steer-retained-{}", uuid::Uuid::new_v4()),
                    "error",
                    "error",
                    Some(format!(
                        "OpenCode kept a steered message in its inbox after stop; it will run on the next turn: \"{}\"",
                        steer.display
                    )),
                ));
            }
            for steer in unknown {
                let detail = unknown_reason
                    .map(|reason| format!(" ({reason})"))
                    .unwrap_or_default();
                message.parts.push(WirePart::tool(
                    format!("steer-unknown-{}", uuid::Uuid::new_v4()),
                    "error",
                    "error",
                    Some(format!(
                        "Could not confirm whether the agent received or cancelled a steered message after stop{detail}: \"{}\"",
                        steer.display
                    )),
                ));
            }
            let updated = StoredChatMessage {
                parts_json: serde_json::to_value(&message.parts)?,
                ..stored
            };
            if existed {
                store.upsert_chat_message(&updated)?;
            } else {
                message.parent_id = store.upsert_chat_message_on_branch(&updated)?;
            }
            Ok(message)
        });
        match recorded {
            Ok(message) => {
                self.emit(message_event(&message, session_id));
                true
            }
            Err(error) => {
                eprintln!(
                    "orx up: could not show the steers settled before chat {session_id} stopped: {error:#}"
                );
                false
            }
        }
    }
}

pub(crate) fn send_live_steer(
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
