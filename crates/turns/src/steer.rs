use std::sync::Arc;

use serde_json::json;
use tokio::sync::mpsc;

use crate::ctx::{TurnCtx, TurnOverrides};
use crate::{message_event, stored_to_wire, Turns};
use agents::transcript::{SteerMessage, WirePart};
use store::{Store, StoredChatMessage, StoredChatSession};
use system::now_ms;

pub struct SteerReceiver {
    pub rx: mpsc::UnboundedReceiver<SteerMessage>,
    pub host: Arc<Turns>,
    pub session_id: String,
    pub _route: Option<SteerRoute>,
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
            self.host
                .observer()
                .release_steer(&self.session_id, &message.id);
        }
    }
}

pub struct SteerSink {
    pub tx: mpsc::UnboundedSender<SteerMessage>,
    pub settings: TurnSettings,
}

#[derive(Clone, Default)]
pub struct TurnSettings {
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub plan_mode: bool,
    pub reasoning_level: Option<String>,
}

impl TurnSettings {
    pub fn of(ctx: &TurnCtx) -> Self {
        Self {
            model: ctx.model.clone(),
            service_tier: ctx.service_tier.clone(),
            permission_mode: ctx.permission_mode.and_then(|mode| {
                agents::harness_options(&ctx.harness)
                    .and_then(|options| options.permission_id_for_mode(mode))
            }),
            plan_mode: ctx.plan_mode,
            reasoning_level: ctx.reasoning_level.clone(),
        }
    }

    pub fn accept(&self, overrides: &TurnOverrides) -> bool {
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
                        .unwrap_or(agents::REASONING_DEFAULT_ID),
                ),
            )
            && overrides
                .plan_mode
                .is_none_or(|mode| mode == self.plan_mode)
    }

    pub fn accept_queued(&self, session: &StoredChatSession, overrides: &TurnOverrides) -> bool {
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

pub struct SteerRoute {
    pub host: Arc<Turns>,
    pub session_id: String,
    pub tx: mpsc::UnboundedSender<SteerMessage>,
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
        if removed {
            self.host.observer().steering_changed(&self.session_id);
        }
    }
}

impl Turns {
    pub fn register_steering(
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
        self.observer().steering_changed(session_id);
        SteerRoute {
            host: self.clone(),
            session_id: session_id.to_string(),
            tx,
        }
    }

    pub fn record_stop_steers(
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
            message.parts.extend(read.iter().map(|steer| {
                WirePart::from_steer(format!("steer-{}", uuid::Uuid::new_v4()), steer)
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
