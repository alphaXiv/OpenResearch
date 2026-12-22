use std::sync::Arc;

use serde_json::json;
use tokio::sync::mpsc;

use crate::ctx::{TurnCtx, TurnOverrides};
use crate::db::StoredChatMessage;
use crate::{stored_to_wire, Release, TurnEvent, Turns};
use agents::transcript::{SteerMessage, WirePart};
use store::{Store, StoredChatSession};
use system::now_ms;

#[derive(Default)]
pub(crate) struct StoppedSteers {
    pub agent: String,
    pub read: Vec<SteerMessage>,
    pub retained: Vec<SteerMessage>,
    pub unknown: Vec<SteerMessage>,
    pub unknown_reason: Option<String>,
}

pub(crate) struct SteerReceiver {
    pub(crate) rx: mpsc::UnboundedReceiver<SteerMessage>,
    pub(crate) host: Arc<Turns>,
    pub(crate) session_id: String,
    pub(crate) _route: Option<SteerRoute>,
}

impl Drop for SteerReceiver {
    fn drop(&mut self) {
        self.rx.close();
        while let Ok(message) = self.rx.try_recv() {
            self.host
                .observer()
                .release_steers(&self.session_id, Release::One(&message.id));
        }
    }
}

#[derive(Clone)]
pub struct LiveSteer {
    tx: mpsc::UnboundedSender<SteerMessage>,
    settings: TurnSettings,
}

impl LiveSteer {
    pub fn sender(&self) -> &mpsc::UnboundedSender<SteerMessage> {
        &self.tx
    }

    pub fn settings(&self) -> &TurnSettings {
        &self.settings
    }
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
    pub(crate) fn of(ctx: &TurnCtx) -> Self {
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
            && (!overrides.clear_reasoning_level || self.reasoning_level.is_none())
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
            clear_reasoning_level: overrides.clear_reasoning_level,
            reasoning_level: if overrides.clear_reasoning_level {
                None
            } else {
                overrides
                    .reasoning_level
                    .clone()
                    .filter(|value| !value.is_empty())
                    .or_else(|| {
                        session
                            .reasoning_level
                            .clone()
                            .filter(|value| !value.is_empty())
                    })
            },
        };
        self.accept(&effective)
    }
}

pub(crate) struct SteerRoute {
    host: Arc<Turns>,
    session_id: String,
    tx: mpsc::UnboundedSender<SteerMessage>,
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

pub struct Steering<'a>(&'a Arc<Turns>);

impl Steering<'_> {
    pub fn live(&self, session_id: &str) -> Option<LiveSteer> {
        self.0.steering.lock().unwrap().get(session_id).cloned()
    }

    pub async fn configure(
        &self,
        session: &StoredChatSession,
        option_id: &str,
        value: &str,
    ) -> system::error::Result<()> {
        self.0.configure(session, option_id, value).await
    }
}

impl Turns {
    pub fn steering(self: &Arc<Self>) -> Steering<'_> {
        Steering(self)
    }

    pub(crate) fn register_steering(
        self: &Arc<Self>,
        session_id: &str,
        tx: mpsc::UnboundedSender<SteerMessage>,
        settings: TurnSettings,
    ) -> SteerRoute {
        self.steering.lock().unwrap().insert(
            session_id.to_string(),
            LiveSteer {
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

    pub(crate) fn record_stop_steers(
        &self,
        session_id: &str,
        message_id: &str,
        stopped: &StoppedSteers,
    ) -> bool {
        let StoppedSteers {
            agent,
            read,
            retained,
            unknown,
            unknown_reason,
        } = stopped;
        let recorded = Store::open().and_then(|store| {
            let _write = self.msg_write.lock().unwrap();
            let (stored, existed) = match Turns::message(&store, message_id)? {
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
                        "{agent} kept a steered message in its inbox after stop; it will run on the next turn: \"{}\"",
                        steer.display
                    )),
                ));
            }
            for steer in unknown {
                let detail = unknown_reason
                    .as_deref()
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
                Turns::upsert_message(&store, self.owners, &updated)?;
            } else {
                message.parent_id = Turns::upsert_message_on_branch(&store, self.owners, &updated)?;
            }
            Ok(message)
        });
        match recorded {
            Ok(message) => {
                self.emit(TurnEvent::message(&message, session_id));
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
