use std::sync::Arc;

use serde_json::json;

use super::attachments::rebase_prepared_attachment_paths;
use super::turn_ctx::{turn_ctx_from_stored, TurnOverrides};
use super::wire::{
    message_json, stored_to_wire, upsert_preserving_children, WireMessage, WirePart,
};
use super::{
    handoff, AnnotatedText, ChatHost, SendMessageResult, SendTurnRequest, TranscriptDisplay,
    TurnAdmission, TurnAttachments, TurnGuard, TurnState, TurnSubmission,
};
use crate::error::{anyhow, Result};
use crate::store::{now_ms, Store, StoredChatMessage, StoredChatTurn};

#[derive(Debug, Default)]
pub struct RecoveryOverrides {
    pub model: Option<Option<String>>,
    pub service_tier: Option<Option<String>>,
    pub permission_mode: Option<Option<String>>,
    pub plan_mode: Option<bool>,
    pub reasoning_level: Option<Option<String>>,
}

impl RecoveryOverrides {
    fn apply_to(self, settings: &mut TurnOverrides) {
        if let Some(model) = self.model {
            settings.model = model;
        }
        if let Some(service_tier) = self.service_tier {
            settings.service_tier = service_tier;
        }
        if let Some(permission_mode) = self.permission_mode {
            settings.permission_mode = permission_mode;
        }
        if let Some(plan_mode) = self.plan_mode {
            settings.plan_mode = Some(plan_mode);
        }
        if let Some(reasoning_level) = self.reasoning_level {
            settings.reasoning_level = reasoning_level;
        }
    }
}

pub(super) fn materialize_unfinished_turns(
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
        let mut message = match store.get_chat_message(&turn.assistant_message_id)? {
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
            parts_json: serde_json::to_string(&message.parts)?,
            created_at: message.created_at,
            completed_at: message.completed_at,
            parent_id: message.parent_id.clone(),
            base_native_session_id: None,
            result_native_session_id: None,
            result_native_message_id: None,
            native_harness: None,
        };
        if store.upsert_chat_recovery_message_if_actionable(&turn.id, &stored)? {
            messages.push((turn.session_id, message));
        }
    }
    Ok(messages)
}

impl ChatHost {
    pub async fn recover_turn(
        self: &Arc<Self>,
        session_id: &str,
        turn_id: &str,
        action: &str,
        explicit_overrides: RecoveryOverrides,
    ) -> Result<SendMessageResult> {
        let recovery_lock = self
            .recovery_locks
            .lock()
            .await
            .entry(session_id.to_string())
            .or_default()
            .clone();
        let _recovery = recovery_lock.lock().await;
        let store = Store::open()?;
        let mut session = store
            .get_chat_session(session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        let turn = store
            .get_chat_turn(session_id, turn_id)?
            .ok_or_else(|| anyhow!("chat turn not found"))?;
        if let Some(recovered_by) = turn.recovered_by_turn_id.clone() {
            return Ok(SendMessageResult {
                turn_id: recovered_by,
                queued: false,
                existing: true,
            });
        }
        if action == "retry"
            && matches!(
                turn.state.as_str(),
                "preparing" | "retrying" | "running" | "completed"
            )
        {
            return Ok(SendMessageResult {
                turn_id: turn.id,
                queued: false,
                existing: true,
            });
        }
        if !matches!(action, "retry" | "continue") {
            return Err(anyhow!("recovery action must be retry or continue"));
        }
        if turn.state != "failed" || turn.recovery_action.as_deref() != Some(action) {
            return Err(anyhow!("this recovery action is no longer available"));
        }
        if action == "retry" && !matches!(turn.delivery_state.as_str(), "not_sent" | "rejected") {
            return Err(anyhow!("an accepted or uncertain turn cannot be replayed"));
        }
        if action == "continue" && !matches!(turn.delivery_state.as_str(), "accepted" | "unknown") {
            return Err(anyhow!(
                "a turn that was not accepted should be retried instead"
            ));
        }

        let supports_command_plan = crate::local::harness::supports_command_plan(&session.harness);
        let anchor = turn
            .user_message_id
            .as_deref()
            .unwrap_or(&turn.assistant_message_id);
        let original = store.get_chat_message(anchor)?;
        let messages = store.list_chat_messages(session_id)?;
        let agent_switched = messages
            .iter()
            .skip_while(|message| message.id != anchor)
            .skip(1)
            .any(|message| {
                stored_to_wire(message)
                    .parts
                    .iter()
                    .any(|part| part.tool.as_deref() == Some(handoff::SWITCH_TOOL))
            })
            || original
                .as_ref()
                .and_then(|message| message.native_harness.as_deref())
                .is_some_and(|harness| harness != session.harness);
        let mut settings: TurnOverrides = if agent_switched {
            TurnOverrides {
                model: session.model.clone(),
                clear_model: session.model.is_none(),
                service_tier: session.service_tier.clone(),
                permission_mode: session.permission_mode.clone(),
                plan_mode: supports_command_plan.then_some(session.plan_mode),
                reasoning_level: session.reasoning_level.clone(),
                ..TurnOverrides::default()
            }
        } else {
            serde_json::from_str(&turn.settings_json).unwrap_or_default()
        };
        if !supports_command_plan {
            settings.plan_mode = None;
            if explicit_overrides.plan_mode.is_some() {
                return Err(anyhow!("this agent activates Plan through permissions"));
            }
        }
        explicit_overrides.apply_to(&mut settings);
        if let Some(mode) = settings.permission_mode.as_deref() {
            if crate::local::harness::permission_mode_for(&session.harness, mode).is_none() {
                return Err(anyhow!("invalid permission mode for the selected agent"));
            }
        }
        if let Some(tier) = settings.service_tier.as_deref() {
            if crate::local::harness::service_tier_for(&session.harness, tier).is_none() {
                return Err(anyhow!("invalid speed for the selected agent"));
            }
        }
        match action {
            "retry" if !agent_switched => {
                let project = store
                    .get_local_project(&session.project_id)?
                    .ok_or_else(|| anyhow!("project not found"))?;
                let settings_json = serde_json::to_string(&settings)?;
                let mut assistant = store
                    .get_chat_message(&turn.assistant_message_id)?
                    .as_ref()
                    .map(stored_to_wire)
                    .unwrap_or(WireMessage {
                        id: turn.assistant_message_id.clone(),
                        role: "assistant".into(),
                        parts: Vec::new(),
                        created_at: turn.created_at,
                        completed_at: None,
                        parent_id: None,
                    });
                assistant.completed_at = None;
                assistant.created_at = now_ms();
                assistant.parts.retain(|part| {
                    !(matches!(part.id.as_str(), "turn-retry" | "turn-recovery")
                        || part.tool.as_deref() == Some("error")
                            && part
                                .state
                                .as_ref()
                                .is_some_and(|state| state.status == "error"))
                });
                let assistant_parts = serde_json::to_string(&assistant.parts)?;
                let Some(guard) = TurnGuard::claim(self, session_id, None).await else {
                    return Err(anyhow!("session is busy — interrupt it first"));
                };
                if let Some(TurnState::Reserved { turn_id: reserved }) =
                    self.turns.lock().await.get_mut(session_id)
                {
                    *reserved = Some(turn_id.to_string());
                }
                if !store.reset_chat_turn_for_retry(turn_id, assistant.created_at)? {
                    return Err(anyhow!("this recovery action is no longer available"));
                }
                let plan_state = settings.plan_mode.map(|plan_mode| {
                    let reset_pending = !plan_mode
                        && session.harness == "codex"
                        && (session.plan_mode || session.plan_reset_pending);
                    (plan_mode, reset_pending)
                });
                let persist_retry = store
                    .set_chat_session_recovery_settings(
                        session_id,
                        settings.model.as_deref(),
                        settings.service_tier.as_deref(),
                        settings.permission_mode.as_deref(),
                        plan_state,
                        settings.reasoning_level.as_deref(),
                    )
                    .and_then(|()| store.set_chat_turn_settings(turn_id, &settings_json))
                    .and_then(|()| {
                        store.upsert_chat_message(&StoredChatMessage {
                            id: assistant.id.clone(),
                            session_id: session_id.to_string(),
                            role: assistant.role.clone(),
                            parts_json: assistant_parts,
                            created_at: assistant.created_at,
                            completed_at: assistant.completed_at,
                            parent_id: assistant.parent_id.clone(),
                            base_native_session_id: None,
                            result_native_session_id: None,
                            result_native_message_id: None,
                            native_harness: None,
                        })
                    });
                if let Err(error) = persist_retry {
                    let _ = store.fail_chat_turn(
                        turn_id,
                        "not_sent",
                        "recovery_setup",
                        &error.to_string(),
                        Some("retry"),
                    );
                    return Err(error);
                }
                session.model = settings.model.clone();
                session.service_tier = settings.service_tier.clone();
                session.permission_mode = settings.permission_mode.clone();
                if let Some((plan_mode, reset_pending)) = plan_state {
                    session.plan_mode = plan_mode;
                    session.plan_reset_pending = reset_pending;
                }
                session.reasoning_level = settings.reasoning_level.clone();
                self.emit("chat.message", message_json(&assistant, session_id));
                self.emit_busy(session_id, true, Self::delegator(&store, session_id));
                crate::telemetry::capture(
                    "chat_recovery_action",
                    json!({
                        "harness": session.harness,
                        "owner": "orx",
                        "reason": "terminal_turn",
                        "attempt": turn.attempt_count,
                        "action": "retry",
                    }),
                );
                let launched = match turn_ctx_from_stored(
                    self.clone(),
                    &store,
                    &session,
                    project,
                    &turn,
                    assistant,
                ) {
                    Ok(ctx) => self.launch_turn_ctx(ctx, guard, None).await,
                    Err(error) => Err(error),
                };
                let submission = match launched {
                    Ok(submission) => submission,
                    Err(error) => {
                        let _ = store.fail_chat_turn(
                            turn_id,
                            "not_sent",
                            "recovery_launch",
                            &error.to_string(),
                            Some("retry"),
                        );
                        return Err(error);
                    }
                };
                match submission {
                    TurnSubmission::Started(turn_id) | TurnSubmission::Existing(turn_id) => {
                        Ok(SendMessageResult {
                            turn_id,
                            queued: false,
                            existing: false,
                        })
                    }
                    _ => Err(anyhow!("turn was interrupted before it restarted")),
                }
            }
            "retry" | "continue" => {
                let prompt = if action == "retry" {
                    rebase_prepared_attachment_paths(&turn.prepared_input)
                } else {
                    format!(
                    "<orx-recovery>\nA previous turn ended after the request may have been accepted. \
                     Inspect the current repository and transcript state before acting. Do not \
                     repeat completed tool actions. Continue the unfinished request safely.\n\n\
                     Original request:\n{}\n</orx-recovery>",
                    rebase_prepared_attachment_paths(&turn.prepared_input)
                )
                };
                let submission = self
                    .send_message_showing(
                        session_id,
                        SendTurnRequest {
                            messages: vec![AnnotatedText {
                                text: prompt.clone(),
                                annotations: Vec::new(),
                            }],
                            prepared_input: Some(prompt),
                            replace_settings: true,
                            transcript: TranscriptDisplay {
                                text: Some(String::new()),
                                annotations: None,
                                orx: Vec::new(),
                                record_user_message: false,
                            },
                            overrides: settings,
                            images: TurnAttachments::Uploaded(Vec::new()),
                            admission: TurnAdmission::Recovery {
                                previous_client_turn_id: turn.client_turn_id,
                                flag_input: turn.flag_input,
                            },
                            client_turn_id: Some(format!("recover_{turn_id}")),
                            request_hash: None,
                            continuation: false,
                        },
                    )
                    .await?;
                let (recovered_by, existing) = match submission {
                    TurnSubmission::Started(id) => (id, false),
                    TurnSubmission::Existing(id) => (id, true),
                    _ => return Err(anyhow!("recovery turn did not start")),
                };
                if let Some(stored) = store.get_chat_message(&turn.assistant_message_id)? {
                    let mut failed_assistant = stored_to_wire(&stored);
                    failed_assistant
                        .parts
                        .retain(|part| part.id != "turn-recovery" && part.id != "turn-retry");
                    let updated = StoredChatMessage {
                        id: failed_assistant.id.clone(),
                        session_id: session_id.to_string(),
                        role: failed_assistant.role.clone(),
                        parts_json: serde_json::to_string(&failed_assistant.parts)?,
                        created_at: failed_assistant.created_at,
                        completed_at: failed_assistant.completed_at,
                        parent_id: failed_assistant.parent_id.clone(),
                        base_native_session_id: None,
                        result_native_session_id: None,
                        result_native_message_id: None,
                        native_harness: None,
                    };
                    if store.mark_chat_turn_recovered_with_message(
                        turn_id,
                        &recovered_by,
                        &updated,
                    )? {
                        self.emit("chat.message", message_json(&failed_assistant, session_id));
                    }
                } else if !store.mark_chat_turn_recovered(turn_id, &recovered_by)? {
                    return Ok(SendMessageResult {
                        turn_id: recovered_by,
                        queued: false,
                        existing: true,
                    });
                }
                crate::telemetry::capture(
                    "chat_recovery_action",
                    json!({
                        "harness": session.harness,
                        "owner": "orx",
                        "reason": "terminal_turn",
                        "attempt": turn.attempt_count,
                        "action": action,
                    }),
                );
                Ok(SendMessageResult {
                    turn_id: recovered_by,
                    queued: false,
                    existing,
                })
            }
            _ => unreachable!(),
        }
    }
}
