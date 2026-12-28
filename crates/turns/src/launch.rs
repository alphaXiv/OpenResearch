use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::ctx::TurnCtx;
use crate::db::TurnsDb;
use crate::slot::{ActiveTurn, Reservation, SlotHolder, TurnState};
use crate::steer::SteerReceiver;
use crate::targets::{
    remove_target_pointer_if_matches, target_event_path, target_event_pointer, target_event_start,
};
use crate::{sink, QueueQuery, Turns, Usage};
use agents::contract::DeliveryState;
use store::Store;
use system::error::Result;
use system::now_ms;

impl Turns {
    pub(crate) async fn launch_turn_ctx(
        self: &Arc<Self>,
        ctx: TurnCtx,
        mut guard: Reservation,
    ) -> Result<Option<String>> {
        let sid = ctx.session_id.clone();
        let turn_id = ctx.turn_id.clone();
        let turns = self.slots.lock().await;
        if self.deleting_sessions.lock().unwrap().contains(&sid)
            || !matches!(turns.get(&sid), Some(TurnState::Reserved { .. }))
        {
            drop(turns);
            let _ = Store::open().and_then(|store| TurnsDb(&store).interrupt_chat_turn(&turn_id));
            guard.release_in_place().await;
            return Ok(None);
        }
        self.launch_turn_ctx_locked(ctx, guard, turns)
    }

    pub(crate) fn launch_turn_ctx_locked(
        self: &Arc<Self>,
        mut ctx: TurnCtx,
        guard: Reservation,
        mut turns: tokio::sync::MutexGuard<'_, HashMap<String, TurnState>>,
    ) -> Result<Option<String>> {
        let sid = ctx.session_id.clone();
        let turn_id = ctx.turn_id.clone();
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
        if agents::agent(&ctx.harness).is_some_and(|agent| agent.spec().caps.steering) {
            let (tx, rx) = mpsc::unbounded_channel();
            let planning =
                ctx.plan_mode || ctx.permission_mode == Some(agents::PermissionMode::Plan);
            let route = self.register_steering(&sid, tx, planning);
            ctx.steering = Some(SteerReceiver {
                rx,
                host: self.clone(),
                session_id: sid.clone(),
                _route: Some(route),
            });
        }
        if !resumed {
            TurnsDb(&Store::open()?).begin_usage_execution(
                &ctx.usage_execution_id,
                &ctx.turn_id,
                &ctx.harness,
            )?;
        }
        let started = std::time::Instant::now();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            if !resumed {
                ctx.attempt_count = 1;
            }
            if let Ok(true) = Store::open().and_then(|store| {
                TurnsDb(&store).update_chat_turn_progress(
                    ctx.host.owners,
                    &ctx.turn_id,
                    "running",
                    ctx.delivery_state.as_str(),
                    ctx.attempt_count,
                    None,
                )
            }) {
                ctx.host.observer().turn_accepted(&ctx.turn_id);
            }
            let profile = ctx
                .profile
                .as_deref()
                .map(|id| agents::profiles::home(id, &ctx.harness))
                .transpose();
            if !resumed {
                ctx.warn_unguarded_git().await;
            }
            let result = match profile {
                Err(error) => Err(agents::TurnFailure {
                    kind: "profile_removed",
                    message: error.to_string(),
                    delivery: DeliveryState::NotSent,
                }),
                Ok(_) => match sink::session_harness(
                    ctx.host.owners.chats,
                    &ctx.harness,
                    &ctx.session_id,
                ) {
                    Some(harness) => tokio::select! {
                        biased;
                        Ok(()) = stopped => {
                            if let Err(error) = ctx.flush() {
                                eprintln!(
                                    "orx up: could not save the end of stopped turn {}: {error:#}",
                                    ctx.turn_id
                                );
                            }
                            return;
                        }
                        result = sink::run_turn(harness.as_ref(), &mut ctx) => result,
                    },
                    None => Err(agents::TurnFailure {
                        kind: "unknown_harness",
                        message: agents::unknown_agent(&ctx.harness).to_string(),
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
                Ok(agents::TurnOutcome::Completed) => ctx.terminal_error.take(),
            };
            let usage_outcome = if failure.is_some() { "failed" } else { "done" };
            let mut limited_at = None;
            let mut signed_out = false;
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
                        Turns::fail_turn(
                            &store,
                            &ctx.turn_id,
                            ctx.delivery_state.as_str(),
                            &kind,
                            &message,
                            Some(action),
                        )
                    })
                    .unwrap_or(false);
                if changed {
                    match agents::failure_cause(&kind, &message) {
                        Some(agents::FailureCause::UsageLimit) => {
                            limited_at = Some(failed_at);
                            if ctx.usage_resets.account.is_none()
                                && ctx.usage_resets.model.is_none()
                            {
                                ctx.usage_resets.account = agents::usage::exhausted_until(
                                    &ctx.harness,
                                    ctx.profile.as_deref(),
                                );
                            }
                        }
                        Some(agents::FailureCause::SignIn) => signed_out = true,
                        _ => {}
                    }
                    ctx.push_turn_failure(&kind, message, action);
                    if let Some(retry) = ctx.exhausted_retry(&retry_owner, &kind) {
                        account::telemetry::capture(account::telemetry::Event::ChatRetryExhausted(
                            retry,
                        ));
                    }
                }
                changed
            } else if let Ok(store) = Store::open() {
                ctx.clear_retry_status();
                TurnsDb(&store)
                    .complete_chat_turn(ctx.host.owners, &ctx.turn_id)
                    .unwrap_or(false)
            } else {
                false
            };
            if _terminal_won {
                let _ = Store::open().and_then(|store| {
                    TurnsDb(&store).finalize_turn_usage(&ctx.turn_id, usage_outcome)
                });
            }
            account::telemetry::retry_outbox(ctx.host.owners);
            ctx.assistant.completed_at = Some(now_ms());
            let _ = ctx.flush();
            if let Some(path) = ctx.target_event_path.as_ref() {
                let _ = std::fs::remove_file(path);
            }
            remove_target_pointer_if_matches(&ctx.session_id, &ctx.assistant.id);
            if let Some(usage) = &ctx.context_usage {
                if let (Ok(store), Ok(json)) = (Store::open(), serde_json::to_value(usage)) {
                    let _ = TurnsDb(&store).set_chat_session_context_usage(&ctx.session_id, &json);
                }
            }
            let account = (&ctx.harness, ctx.profile.as_deref());
            let model = ctx.model.as_deref();
            if signed_out {
                ctx.host
                    .observer()
                    .notify(crate::Notice::SignedOut(&ctx.session_id))
                    .await;
            }
            if let Some(since) = limited_at {
                if let Some(reset) = ctx.usage_resets.account.filter(|at| *at > now_ms()) {
                    ctx.host.observer().usage(
                        account,
                        None,
                        Usage::Limited {
                            reset_at: reset,
                            since,
                        },
                    );
                }
                if let (Some(model), Some(reset)) =
                    (model, ctx.usage_resets.model.filter(|at| *at > now_ms()))
                {
                    ctx.host.observer().usage(
                        account,
                        Some(model),
                        Usage::Limited {
                            reset_at: reset,
                            since,
                        },
                    );
                }
            } else if _terminal_won && usage_outcome == "done" && !resumed {
                ctx.host
                    .observer()
                    .usage(account, model, Usage::Succeeded { started });
            }
            ctx.host
                .finish_turn(&ctx.session_id, Some(&ctx.assistant.id), true)
                .await;
            ctx.host
                .observer()
                .notify(crate::Notice::DrainQueue(&ctx.session_id))
                .await;
        });
        self.stopped.lock().unwrap().remove(&sid);
        turns.insert(
            sid,
            TurnState::Active(ActiveTurn {
                handle: task,
                stop: Some(stop),
                message_id,
                turn_id: active_turn_id,
            }),
        );
        guard.defuse();
        Ok(Some(turn_id))
    }

    pub(crate) async fn finish_turn(
        self: &Arc<Self>,
        session_id: &str,
        message_id: Option<&str>,
        to_queue: bool,
    ) {
        let should_finish = {
            let turns = self.slots.lock().await;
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
        self.clear_bridge_prompted(session_id);
        let (session, delegator) = if let Ok(store) = Store::open() {
            let _ = TurnsDb(&store).touch_chat_session(self.owners, session_id);
            let session = self
                .owners
                .chats
                .get_chat_session(&store, session_id)
                .ok()
                .flatten()
                .map(|session| self.observer().session_view(Some(&store), &session));
            (session, self.delegator(&store, session_id))
        } else {
            (None, None)
        };
        let held = self.held_reply(session_id).await;
        let next = {
            let refreshed = match self.observer().refresh_queue(session_id) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!(
                        "orx up: could not reload the queued messages of chat {session_id}, so they wait: {error:#}"
                    );
                    false
                }
            };
            let mut turns = self.slots.lock().await;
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
            let drains = to_queue
                && refreshed
                && self.observer().queue_state(session_id, QueueQuery::Drains);
            let next = self.pass_slot(&mut turns, session_id, drains, held.as_deref());
            let busy = !matches!(next, SlotHolder::None);
            if let Some(session) = session {
                session(busy);
            }
            self.emit_busy(session_id, busy, delegator);
            next
        };
        self.observer()
            .notify(crate::Notice::SlotPassed {
                session_id,
                next,
                ended: true,
            })
            .await;
    }

    pub(crate) fn pass_slot(
        self: &Arc<Self>,
        turns: &mut HashMap<String, TurnState>,
        session_id: &str,
        drains: bool,
        held: Option<&dyn agents::contract::HeldReply>,
    ) -> SlotHolder {
        let admitting = !self.exiting.load(std::sync::atomic::Ordering::SeqCst)
            && !self.deleting_sessions.lock().unwrap().contains(session_id);
        let next: SlotHolder<()> = if drains {
            SlotHolder::Queue
        } else if admitting && held.is_some_and(agents::contract::HeldReply::claim) {
            SlotHolder::HeldReply(())
        } else {
            SlotHolder::None
        };
        match next {
            SlotHolder::Queue => {
                turns.insert(session_id.to_string(), TurnState::Draining);
                SlotHolder::Queue
            }
            SlotHolder::HeldReply(()) => {
                turns.insert(
                    session_id.to_string(),
                    TurnState::Reserved { turn_id: None },
                );
                SlotHolder::HeldReply(Reservation::adopt(self, session_id))
            }
            SlotHolder::None => {
                self.release_durable_turn(session_id);
                turns.remove(session_id);
                SlotHolder::None
            }
        }
    }

    pub async fn held_reply(
        &self,
        session_id: &str,
    ) -> Option<Arc<dyn agents::contract::HeldReply>> {
        if self
            .observer()
            .queue_state(session_id, QueueQuery::WaitingForSignIn)
        {
            return None;
        }
        for background in agents::builtin_agents()
            .into_iter()
            .filter_map(|agent| agent.background())
        {
            if let Some(held) = background.held_reply(session_id).await {
                return Some(held);
            }
        }
        None
    }
}

pub async fn interrupt_background(session_id: &str) -> bool {
    for background in agents::builtin_agents()
        .into_iter()
        .filter_map(|agent| agent.background())
    {
        if background.interrupt(session_id).await {
            return true;
        }
    }
    false
}
