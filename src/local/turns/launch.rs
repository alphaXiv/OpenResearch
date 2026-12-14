use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::mpsc;

use crate::local::chat::{
    session_json_with, ChatHost, SendTurnRequest, TranscriptDisplay, TurnAdmission,
    TurnAttachments, TurnSubmission,
};
use crate::local::harness::api::DeliveryState;
use crate::local::turns::ctx::{TurnCtx, TurnOverrides};
use crate::local::turns::sink;
use crate::local::turns::slot::{ActiveTurn, SlotHolder, TurnGuard, TurnState};
use crate::local::turns::steer::{SteerReceiver, TurnSettings};
use crate::local::turns::targets::{
    remove_target_pointer_if_matches, target_event_path, target_event_pointer, target_event_start,
};
use crate::ui_event::UiEvent;
use store::Store;
use system::error::Result;
use system::now_ms;

impl ChatHost {
    pub(crate) async fn launch_turn_ctx(
        self: &Arc<Self>,
        ctx: TurnCtx,
        mut guard: TurnGuard,
        title_seed: Option<String>,
    ) -> Result<TurnSubmission> {
        let sid = ctx.session_id.clone();
        let turn_id = ctx.turn_id.clone();
        let turns = self.turns.lock().await;
        if self.deleting_sessions.lock().unwrap().contains(&sid)
            || !matches!(turns.get(&sid), Some(TurnState::Reserved { .. }))
        {
            drop(turns);
            let _ = Store::open().and_then(|store| store.interrupt_chat_turn(&turn_id));
            guard.release().await;
            return Ok(TurnSubmission::NotStarted);
        }
        self.launch_turn_ctx_locked(ctx, guard, title_seed, turns)
    }

    pub(crate) fn launch_turn_ctx_locked(
        self: &Arc<Self>,
        mut ctx: TurnCtx,
        guard: TurnGuard,
        title_seed: Option<String>,
        mut turns: tokio::sync::MutexGuard<'_, HashMap<String, TurnState>>,
    ) -> Result<TurnSubmission> {
        let sid = ctx.session_id.clone();
        let turn_id = ctx.turn_id.clone();
        let harness = ctx.harness.clone();
        let model = ctx.model.clone();
        let profile = ctx.profile.clone();
        let resumed = ctx.resume.is_some();
        if resumed {
            let path = target_event_path(&sid, &ctx.assistant.id);
            if let Err(error) = std::fs::write(
                target_event_pointer(&sid),
                path.to_string_lossy().as_bytes(),
            ) {
                eprintln!(
                    "orx up: could not point chat {sid}'s tools at {}: {error}",
                    path.display()
                );
            }
            ctx.target_event_path = Some(path);
        } else {
            let (target_path, target_event_offset) = target_event_start(&sid, &ctx.assistant.id);
            ctx.target_event_path = Some(target_path);
            ctx.target_event_offset = target_event_offset;
        }
        let message_id = ctx.assistant.id.clone();
        let active_turn_id = turn_id.clone();
        if crate::local::harness::supports_steering(&ctx.harness) {
            let (tx, rx) = mpsc::unbounded_channel();
            let route = self.register_steering(&sid, tx, TurnSettings::of(&ctx));
            ctx.steering = Some(SteerReceiver {
                rx,
                host: self.clone(),
                session_id: sid.clone(),
                _route: Some(route),
            });
        }
        if !resumed {
            Store::open()?.begin_usage_execution(
                &ctx.usage_execution_id,
                &ctx.turn_id,
                &ctx.harness,
            )?;
        }
        let task = tokio::spawn(async move {
            if !resumed {
                ctx.attempt_count = 1;
            }
            let _ = Store::open().and_then(|store| {
                store.update_chat_turn_progress(
                    &ctx.turn_id,
                    "running",
                    ctx.delivery_state.as_str(),
                    ctx.attempt_count,
                    None,
                )
            });
            let profile = ctx
                .profile
                .as_deref()
                .map(|id| crate::local::agent_profiles::home(id, &ctx.harness))
                .transpose();
            let result = match profile {
                Err(error) => Err(crate::local::harness::TurnFailure {
                    kind: "profile_removed",
                    message: error.to_string(),
                    delivery: DeliveryState::NotSent,
                }),
                Ok(_) => match sink::session_harness(&ctx.harness, &ctx.session_id) {
                    Some(harness) => sink::run_turn(harness.as_ref(), &mut ctx).await,
                    None => Err(crate::local::harness::TurnFailure {
                        kind: "unknown_harness",
                        message: format!("unknown agent: {}", ctx.harness),
                        delivery: DeliveryState::Rejected,
                    }),
                },
            };
            drop(ctx.steering.take());
            let failure = match result {
                Err(error) => {
                    ctx.delivery_state = error.delivery;
                    Some(
                        ctx.terminal_error
                            .take()
                            .unwrap_or_else(|| (error.kind.to_string(), error.message)),
                    )
                }
                Ok(crate::local::harness::TurnOutcome::Completed) => ctx.terminal_error.take(),
            };
            let usage_outcome = if failure.is_some() { "failed" } else { "done" };
            let mut limited_until = None;
            let _terminal_won = if let Some((kind, message)) = failure {
                let action = ctx.delivery_state.recovery_action();
                let retry_owner = ctx
                    .retry_owner
                    .as_deref()
                    .unwrap_or_else(|| {
                        if kind.ends_with("_terminal") {
                            "native"
                        } else {
                            "orx"
                        }
                    })
                    .to_string();
                let failed_at = now_ms();
                let changed = Store::open()
                    .and_then(|store| {
                        store.fail_chat_turn(
                            &ctx.turn_id,
                            ctx.delivery_state.as_str(),
                            &kind,
                            &message,
                            Some(action),
                        )
                    })
                    .unwrap_or(false);
                if changed {
                    ctx.push_turn_failure(&kind, message.clone(), action);
                    if crate::local::harness::failure_cause(&kind, &message)
                        == Some(crate::local::harness::FailureCause::UsageLimit)
                    {
                        limited_until = ctx
                            .usage_reset_at
                            .or_else(|| {
                                crate::local::usage::exhausted_until(
                                    &ctx.harness,
                                    ctx.profile.as_deref(),
                                )
                            })
                            .filter(|reset_at| *reset_at > now_ms())
                            .map(|reset_at| (reset_at, failed_at));
                    }
                    if let Some(properties) = ctx.exhausted_retry_properties(&retry_owner, &kind) {
                        account::telemetry::capture("chat_retry_exhausted", properties);
                    }
                }
                changed
            } else if let Ok(store) = Store::open() {
                ctx.clear_retry_status();
                store.complete_chat_turn(&ctx.turn_id).unwrap_or(false)
            } else {
                false
            };
            if _terminal_won {
                let _ = Store::open()
                    .and_then(|store| store.finalize_turn_usage(&ctx.turn_id, usage_outcome));
            }
            account::telemetry::retry_outbox();
            ctx.assistant.completed_at = Some(now_ms());
            let _ = ctx.flush();
            if let Some(path) = ctx.target_event_path.as_ref() {
                let _ = std::fs::remove_file(path);
            }
            remove_target_pointer_if_matches(&ctx.session_id, &ctx.assistant.id);
            if let Some(usage) = &ctx.context_usage {
                if let (Ok(store), Ok(json)) = (Store::open(), serde_json::to_value(usage)) {
                    let _ = store.set_chat_session_context_usage(&ctx.session_id, &json);
                }
            }
            let account = (ctx.harness.as_str(), ctx.profile.as_deref());
            match limited_until {
                Some((reset_at, since)) => ctx.host.hold_for_usage_limit(account, reset_at, since),
                None if _terminal_won && usage_outcome == "done" => {
                    ctx.host.lift_usage_limit(account)
                }
                None => {}
            }
            ctx.host
                .finish_turn(&ctx.session_id, Some(&ctx.assistant.id), true)
                .await;
            ctx.host.drain_queue(&ctx.session_id).await;
        });
        self.stopped.lock().unwrap().remove(&sid);
        turns.insert(
            sid.clone(),
            TurnState::Active(ActiveTurn {
                handle: task,
                message_id,
                turn_id: active_turn_id,
            }),
        );
        if let Some(seed) = title_seed {
            self.spawn_title_generation(sid, harness, seed, model, profile);
        }
        guard.defuse();
        Ok(TurnSubmission::Started(turn_id))
    }

    pub(crate) async fn finish_turn(
        self: &Arc<Self>,
        session_id: &str,
        message_id: Option<&str>,
        to_queue: bool,
    ) {
        let should_finish = {
            let turns = self.turns.lock().await;
            match (turns.get(session_id), message_id) {
                (Some(TurnState::Active(active)), Some(message_id)) => {
                    active.message_id == message_id
                }
                (Some(TurnState::Cancelling), None) => true,
                _ => false,
            }
        };
        if !should_finish {
            return;
        }
        self.cancel_pending_permissions(session_id);
        let (session, delegator) = if let Ok(store) = Store::open() {
            let _ = store.touch_chat_session(session_id);
            let session = store
                .get_chat_session(session_id)
                .ok()
                .flatten()
                .map(|session| session_json_with(Some(&store), &session, false));
            (session, Self::delegator(&store, session_id))
        } else {
            (None, None)
        };
        let held = held_reply(session_id).await;
        let next = {
            let refreshed = self.refresh_persisted_queue(session_id).is_ok();
            let mut turns = self.turns.lock().await;
            let matches = match (turns.get(session_id), message_id) {
                (Some(TurnState::Active(active)), Some(message_id)) => {
                    active.message_id == message_id
                }
                (Some(TurnState::Cancelling), None) => true,
                _ => false,
            };
            if !matches {
                return;
            }
            let drains = to_queue && refreshed && self.drains_queue(session_id);
            let next = self.pass_slot(&mut turns, session_id, drains, held.as_deref());
            let busy = next != SlotHolder::None;
            if let Some(mut session) = session {
                session["busy"] = Value::Bool(busy);
                self.emit(UiEvent::ChatSession { session });
            }
            self.emit_busy(session_id, busy, delegator);
            next
        };
        self.start_slot_holder(session_id, next).await;
        self.spawn_project_name_suggestion(session_id);
        if next == SlotHolder::None
            && self
                .project_moves_waiting
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            let host = self.clone();
            tokio::spawn(async move { host.apply_project_moves().await });
        }
    }

    pub(crate) async fn record_continuation(self: &Arc<Self>, session_id: &str) {
        let Some(mut guard) = TurnGuard::claim(self, session_id, None).await else {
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

    pub(crate) async fn record_claimed_continuation(
        self: &Arc<Self>,
        session_id: &str,
        guard: TurnGuard,
    ) {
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
            images: TurnAttachments::Uploaded(Vec::new()),
            admission: TurnAdmission::Preclaimed(guard),
            client_turn_id: None,
            request_hash: None,
            continuation: true,
        };
        if let Err(error) = self.send_message_showing(session_id, request).await {
            eprintln!("orx up: could not record the continuation of chat {session_id}: {error}");
        }
    }

    pub(crate) fn pass_slot(
        &self,
        turns: &mut HashMap<String, TurnState>,
        session_id: &str,
        drains: bool,
        held: Option<&dyn crate::local::harness::api::HeldReply>,
    ) -> SlotHolder {
        let admitting = !self.exiting.load(std::sync::atomic::Ordering::SeqCst)
            && !self.deleting_sessions.lock().unwrap().contains(session_id);
        let next = if drains {
            SlotHolder::Queue
        } else if admitting && held.is_some_and(crate::local::harness::api::HeldReply::claim) {
            SlotHolder::HeldReply
        } else {
            SlotHolder::None
        };
        match next {
            SlotHolder::Queue => {
                turns.insert(session_id.to_string(), TurnState::Draining);
            }
            SlotHolder::HeldReply => {
                turns.insert(
                    session_id.to_string(),
                    TurnState::Reserved { turn_id: None },
                );
            }
            SlotHolder::None => {
                self.release_durable_turn(session_id);
                turns.remove(session_id);
            }
        }
        next
    }

    pub(crate) async fn start_slot_holder(self: &Arc<Self>, session_id: &str, next: SlotHolder) {
        match next {
            SlotHolder::Queue => self.drain_queue(session_id).await,
            SlotHolder::HeldReply => self.record_held_continuation(session_id),
            SlotHolder::None => {}
        }
    }

    pub(crate) fn record_held_continuation(self: &Arc<Self>, session_id: &str) {
        let chat = self.clone();
        let session_id = session_id.to_string();
        tokio::spawn(async move {
            let guard = TurnGuard::adopt(&chat, &session_id);
            chat.record_claimed_continuation(&session_id, guard).await;
        });
    }
}

pub(crate) async fn held_reply(
    session_id: &str,
) -> Option<Arc<dyn crate::local::harness::api::HeldReply>> {
    for agent in crate::local::harness::builtin_agents() {
        if let Some(held) = agent.held_reply(session_id).await {
            return Some(held);
        }
    }
    None
}

pub(crate) async fn interrupt_background(session_id: &str) -> bool {
    for agent in crate::local::harness::builtin_agents() {
        if agent.interrupt_background(session_id).await {
            return true;
        }
    }
    false
}
