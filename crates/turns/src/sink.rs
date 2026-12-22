use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use crate::compaction::CompactCtx;
use crate::ctx::TurnCtx;
use crate::db::StoredChatMessage;
use crate::db::TurnsDb;
use crate::steer::SteerReceiver;
use crate::{stored_to_wire, Turns};
use agents::contract::{
    Commit, CompactInput, Driver, NativeUsage, OrxMcp, OrxTools, PendingSteer, PromptAnswers,
    Reconcile, Record, Report, SessionRef, SteerFate, SteerSource, Steering, TokenCounts, TurnHost,
    TurnInput, TurnView, UsageEvent, UsageSample, Write,
};
use agents::transcript::{PromptAnswer, SteerMessage, WireMessage, WirePart, WirePrompt};
use agents::{Adoption, CompactOutcome, ResumeAction, TurnFailure, TurnResult};
use store::Store;
use system::error::{anyhow, Result};
use system::usage::TokenUsage;

pub(crate) async fn run_turn(agent: &dyn Driver, ctx: &mut TurnCtx) -> TurnResult {
    if let Some(model) = ctx.model.as_deref().filter(|_| ctx.resume.is_none()) {
        if let Err(error) = (ctx.host.ensure_offered)(model) {
            return Err(TurnFailure::adapter(error, ctx.delivery_state));
        }
    }
    let swarm_answer =
        match crate::permissions::is_swarm_member_session(ctx.host.owners, &ctx.session_id) {
            Ok(member) => {
                member.then(|| crate::permissions::SWARM_MEMBER_NO_BLOCKING_QUESTION.into())
            }
            Err(error) => return Err(TurnFailure::adapter(error, ctx.delivery_state)),
        };
    let input = TurnInput {
        session_id: ctx.session_id.clone(),
        project_id: ctx.project.id.clone(),
        turn_id: ctx.turn_id.clone(),
        profile: ctx.profile.clone(),
        text: ctx.text.clone(),
        native_session_id: ctx.native_session_id.clone(),
        native_fork_at: ctx.native_fork_at.clone(),
        continuation: ctx.continuation,
        reset_native_model: ctx.reset_native_model,
        model: ctx.model.clone(),
        service_tier: ctx.service_tier.clone(),
        permission_mode: ctx.permission_mode,
        plan_mode: ctx.plan_mode,
        plan_reset_pending: ctx.plan_reset_pending,
        reasoning_level: ctx.reasoning_level.clone(),
        resume: ctx.resume.clone(),
        swarm_answer,
        tools: orx_tools(&ctx.host, &ctx.session_id),
        steering: ctx.steering.take().map(Steering::new),
        readonly_orx: ctx.host.readonly_orx,
        skills_fingerprint: ctx.host.skills_fingerprint,
        events: ctx.host.observer().session_events(
            &ctx.session_id,
            &ctx.harness,
            Some(ctx.project.clone()),
        ),
    };
    agent.run_turn(input, ctx).await
}

pub(crate) async fn adopt(agent: &dyn Driver, chat: &Arc<Turns>, adoption: Adoption) -> Result<()> {
    let events = chat
        .observer()
        .session_events(&adoption.session_id, &agent.spec().id, None);
    agent.adopt(adoption, events).await
}

pub(crate) async fn compact(
    agent: &dyn Driver,
    ctx: &CompactCtx,
    harness_id: &agents::Harness,
) -> Result<CompactOutcome> {
    let input = CompactInput {
        session_id: ctx.session_id.clone(),
        project_id: ctx.project.id.clone(),
        profile: ctx.profile.clone(),
        native_session_id: ctx.native_session_id.clone(),
        model: ctx.model.clone(),
        reasoning_level: ctx.reasoning_level.clone(),
        permission_mode: ctx.permission_mode,
        plan_mode: ctx.plan_mode,
        service_tier: ctx.service_tier.clone(),
        tools: orx_tools(&ctx.host, &ctx.session_id),
        skills_fingerprint: ctx.host.skills_fingerprint,
    };
    let events =
        ctx.host
            .observer()
            .session_events(&ctx.session_id, harness_id, Some(ctx.project.clone()));
    agent.compact(input, events).await
}

pub(crate) async fn answer(
    agent: &dyn Driver,
    ctx: &crate::answer::ResumeCtx,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<ResumeAction> {
    let session = SessionRef {
        session_id: ctx.session_id.clone(),
        native_session_id: ctx.native_session_id.clone(),
        skills_fingerprint: ctx.host.skills_fingerprint,
        events: ctx
            .host
            .observer()
            .session_events(&ctx.session_id, &agent.spec().id, None),
    };
    agent.answer(&session, prompt, answer).await
}

impl Turns {
    pub(crate) async fn configure(
        self: &Arc<Self>,
        session: &store::StoredChatSession,
        option_id: &str,
        value: &str,
    ) -> Result<()> {
        let agent = session_harness(self.owners.chats, &session.harness, &session.id)
            .ok_or_else(|| anyhow!("This chat's agent is no longer configured"))?;
        let reference = SessionRef {
            session_id: session.id.clone(),
            native_session_id: session.native_session_id.clone(),
            skills_fingerprint: self.skills_fingerprint,
            events: self
                .observer()
                .session_events(&session.id, &session.harness, None),
        };
        match agent.native_config() {
            Some(native) => {
                native
                    .configure(&reference, orx_tools(self, &session.id), option_id, value)
                    .await
            }
            None => Err(anyhow!("This agent has no options to change")),
        }
    }
}

pub fn session_harness(
    chats: &dyn store::ChatTables,
    id: &agents::Harness,
    session_id: &str,
) -> Option<agents::AgentRef> {
    if !id.is_acp() {
        return agents::agent(id);
    }
    let state = Turns::ensure_native_state(&Store::open().ok()?, chats, session_id).ok()??;
    agents::AcpSessionState::parse(state)
        .and_then(|state| agents::launched(id, state.launch))
        .inspect_err(|error| {
            eprintln!("orx up: chat {session_id} cannot start its ACP agent: {error:#}")
        })
        .ok()
        .flatten()
}

pub(crate) fn reconcile_interrupted(
    owners: store::Owners,
    session_id: &str,
    message_id: &str,
    reconcile: Reconcile,
) -> Option<WireMessage> {
    let store = Store::open().ok()?;
    let stored = Turns::messages(&store, session_id)
        .ok()?
        .into_iter()
        .find(|message| message.id == message_id)?;
    let mut message = stored_to_wire(&stored);
    reconcile(&mut message.parts);
    Turns::upsert_message(
        &store,
        owners,
        &StoredChatMessage {
            parts_json: serde_json::to_value(&message.parts).ok()?,
            ..stored
        },
    )
    .ok()?;
    Some(message)
}

fn orx_tools(host: &Turns, session_id: &str) -> OrxTools {
    let mcp = host.env.mcp_server(session_id).ok().map(|server| OrxMcp {
        command: server.command,
        args: server.args.iter().map(ToString::to_string).collect(),
        env: server
            .env
            .iter()
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect(),
        tool_timeout_secs: crate::env::TOOL_TIMEOUT_SECONDS,
    });
    OrxTools {
        mcp,
        alphaxiv_write_tools: account::alphaxiv::WRITE_TOOLS.to_vec(),
        alphaxiv_read_tools: account::alphaxiv::RESEARCH_TOOLS
            .iter()
            .chain(account::alphaxiv::LIBRARY_READ_TOOLS)
            .copied()
            .collect(),
    }
}

fn token_usage(counts: &TokenCounts) -> TokenUsage {
    TokenUsage {
        input_tokens: counts.input_tokens,
        output_tokens: counts.output_tokens,
        cache_read_tokens: counts.cache_read_tokens,
        cache_write_tokens: counts.cache_write_tokens,
        reasoning_tokens: counts.reasoning_tokens,
    }
}

fn sample(
    sample: UsageSample,
) -> (
    String,
    Option<String>,
    TokenUsage,
    Option<system::usage::Cost>,
) {
    (
        sample.id,
        sample.provider,
        token_usage(&sample.tokens),
        sample
            .cost_usd
            .and_then(|dollars| system::usage::Cost::of(dollars, "USD")),
    )
}

fn late_execution(harness: &agents::Harness, session_id: &str, scope: &str, turn: &str) -> String {
    format!("{harness}-late:{session_id}:{scope}:{turn}")
}

pub fn record_native_invocation(
    store: &Store,
    owners: store::Owners,
    call_id: &str,
    identity: &crate::db::InvocationIdentity,
    conversation: &str,
    sample: Option<(&str, &str)>,
) -> Result<()> {
    TurnsDb(store).record_native_invocation(owners, call_id, identity, Some(conversation))?;
    if let Some((execution, sample_id)) = sample {
        TurnsDb(store).record_usage_sample(
            execution,
            sample_id,
            crate::db::UsageSource {
                harness: &identity.harness,
                model: Some(&identity.model),
                provider: None,
            },
            &Default::default(),
            crate::db::SampleCost::Unreported { one_request: false },
        )?;
    }
    Ok(())
}

pub fn record_unowned(
    store: &Store,
    harness: &agents::Harness,
    session_id: &str,
    event: &UsageEvent,
) -> Result<()> {
    match event {
        UsageEvent::TurnEnded {
            scope,
            turn,
            outcome,
        } => TurnsDb(store)
            .finalize_turn_usage(&late_execution(harness, session_id, scope, turn), outcome),
        UsageEvent::Tokens {
            scope,
            turn,
            model,
            total,
            last,
        } => {
            let total = token_usage(total);
            if TurnsDb(store).cumulative_counted(harness, scope, turn, &total)? {
                return Ok(());
            }
            let execution = late_execution(harness, session_id, scope, turn);
            TurnsDb(store).begin_usage_execution(&execution, &execution, harness)?;
            TurnsDb(store).record_cumulative_usage(
                &execution,
                crate::db::UsageSource {
                    harness,
                    model: model.as_deref(),
                    provider: None,
                },
                scope,
                turn,
                &total,
                &token_usage(last),
            )
        }
    }
}

impl SteerSource for SteerReceiver {
    fn poll_steer(&mut self, cx: &mut Context<'_>) -> Poll<Option<SteerMessage>> {
        self.rx.poll_recv(cx)
    }
}

impl TurnHost for TurnCtx {
    fn view(&self) -> TurnView<'_> {
        TurnView {
            message_id: &self.assistant.id,
            started_at: self.assistant.created_at,
            delivery: self.delivery_state,
            usage_attempt: self.attempt_count_for_usage(),
            context_usage: self.context_usage.as_ref(),
            usage_resets: &self.usage_resets,
            retry_remaining: self.orx_retry_remaining(),
            commit_due: TurnCtx::flush_due(self),
        }
    }

    fn parts(&mut self) -> &mut Vec<WirePart> {
        &mut self.assistant.parts
    }

    fn upsert(&mut self, part: WirePart) {
        self.upsert_part(part);
    }

    fn write(&mut self, write: Write<'_>) {
        match write {
            Write::Text { part_id, delta } => self.append_part_text(part_id, delta),
            Write::Error(message) => TurnCtx::push_error(self, message),
        }
    }

    fn commit(&mut self, commit: Commit<'_>) -> Result<()> {
        match commit {
            Commit::Message => self.flush(),
            Commit::Checkpoint {
                keeper,
                offset,
                state,
            } => self.flush_at(keeper, offset, state),
            Commit::CheckpointIfDue {
                keeper,
                offset,
                state,
            } => {
                self.maybe_flush_at(keeper, offset, state);
                Ok(())
            }
        }
    }

    fn report(&mut self, report: Report<'_>) {
        match report {
            Report::Usage(event) => match event {
                UsageEvent::Tokens {
                    scope,
                    turn,
                    model,
                    total,
                    last,
                } => self.record_cumulative_usage(
                    &scope,
                    &turn,
                    model.as_deref(),
                    token_usage(&total),
                    token_usage(&last),
                ),
                event @ UsageEvent::TurnEnded { .. } => {
                    if let Err(error) = Store::open().and_then(|store| {
                        record_unowned(&store, &self.harness, &self.session_id, &event)
                    }) {
                        eprintln!("orx up: could not close {} usage: {error}", self.harness);
                    }
                }
            },
            Report::Sample(usage) => {
                let model = usage.model.clone();
                let (id, provider, tokens, cost) = sample(usage);
                self.record_native_usage(&id, model.as_deref(), provider.as_deref(), tokens, cost);
            }
            Report::Samples {
                prefix,
                scope,
                samples,
            } => {
                let samples: Vec<_> = samples.into_iter().map(sample).collect();
                self.record_native_aggregate(prefix, scope, &samples);
            }
            Report::Native(usage) => {
                let Some(execution) = self.usage_execution_id() else {
                    return;
                };
                match usage {
                    NativeUsage::Prompts(samples) => {
                        if let Err(error) = Store::open().and_then(|store| {
                            TurnsDb(&store).record_acp_prompt_usage(
                                execution,
                                &self.harness,
                                &samples,
                            )
                        }) {
                            eprintln!("orx up: could not persist ACP token usage: {error}");
                        }
                    }
                    NativeUsage::SessionCost {
                        native_session,
                        cost,
                        restored,
                    } => {
                        if let Err(error) = Store::open().and_then(|store| {
                            TurnsDb(&store).record_acp_cost(
                                execution,
                                &self.harness,
                                &native_session,
                                &cost,
                                restored,
                            )
                        }) {
                            eprintln!("orx up: could not persist ACP cost: {error}");
                        }
                    }
                }
            }
            Report::Context(usage) => {
                self.report_usage(usage);
            }
            Report::CompactAt(compact_at) => {
                self.report_compact_at(compact_at);
            }
            Report::PlanLimitsChanged => {
                let host = self.host.clone();
                agents::usage::observed(&self.harness, self.profile.as_deref(), move || {
                    host.emit(crate::TurnEvent::UsageChanged {})
                });
            }
            Report::NativeSessionSeen(id) => self.set_native_session_id(id),
            Report::NativeSessionDropped => self.native_session_id = None,
            Report::NativeMessage(id) => {
                self.native_message_id = Some(id.to_string());
            }
            Report::FinalTextTail => {
                self.mark_final_text_tail();
            }
            Report::Failed { kind, message } => self.mark_terminal_failure(kind, message),
            Report::SetupFailed { kind, error } => self.mark_setup_failure(kind, error),
            Report::FailureCleared => self.terminal_error = None,
            Report::UsageResets(resets) => self.usage_resets = resets,
            Report::ModelSwitched(model) => self.model = Some(model.to_string()),
            Report::NativeRetry {
                reason,
                attempt,
                next_retry_at,
            } => self.show_retry_status("native", reason, attempt, None, next_retry_at),
            Report::RetryCleared => self.clear_retry_status(),
            Report::NativeRetryExhausted => self.mark_native_retry_exhausted(),
            Report::RetryPaused(paused) => {
                if let Some(started) = self.orx_retry_started.as_mut() {
                    *started += paused;
                }
            }
        }
    }

    fn record(&mut self, record: Record<'_>) -> Result<()> {
        match record {
            Record::Delivery(delivery) => TurnCtx::persist_delivery(self, delivery),
            Record::NativeSession(Some(id)) => self.persist_native_session_id(id),
            Record::NativeSession(None) => {
                self.native_session_id = None;
                self.native_fork_at = None;
                TurnsDb(&Store::open()?).set_chat_session_native_id(
                    self.host.owners,
                    &self.session_id,
                    None,
                )
            }
            Record::UsageAttempt(prefix) => {
                let Some(execution) = self.usage_execution_id() else {
                    return Ok(());
                };
                TurnsDb(&Store::open()?).begin_native_usage_attempt(
                    execution,
                    prefix,
                    &self.harness,
                    self.native_session_id.as_deref(),
                )
            }
            Record::PlanResetApplied => {
                if self.plan_reset_pending {
                    TurnsDb(&Store::open()?).clear_chat_session_plan_reset(&self.session_id)?;
                    self.plan_reset_pending = false;
                }
                Ok(())
            }
            Record::StalePrompts => self
                .host
                .permissions()
                .resolve_stale_prompts(&self.session_id, true),
        }
    }

    fn replay(&self, agent: &str) -> Result<Option<String>> {
        crate::native_recovery_context(self, agent)
    }

    fn back_off(&mut self, reason: &str, explicit: Option<Duration>) -> Option<Duration> {
        let (retry_number, delay) = self.schedule_orx_retry(explicit)?;
        self.show_retry_status(
            "orx",
            reason,
            retry_number as i64 + 1,
            Some(agents::ORX_MAX_ATTEMPTS as i64),
            Some(system::now_ms() + delay.as_millis() as i64),
        );
        Some(delay)
    }

    fn steer(&mut self, fate: SteerFate<'_>) {
        match fate {
            SteerFate::Delivered(steer) => TurnCtx::record_steer(self, steer),
            SteerFate::DeliveredAt(steer, index) => TurnCtx::record_steer_at(self, steer, index),
            SteerFate::Released(steer_id) => {
                self.host
                    .observer()
                    .release_steers(&self.session_id, crate::Release::One(steer_id));
            }
            SteerFate::ReleasedAll => self
                .host
                .observer()
                .release_steers(&self.session_id, crate::Release::All),
            SteerFate::ReleasedExcept(keep) => {
                self.host
                    .observer()
                    .release_steers(&self.session_id, crate::Release::AllExcept(keep));
            }
            SteerFate::Forgotten(steer_id) => {
                self.host
                    .observer()
                    .forget_steer(&self.session_id, steer_id);
            }
        }
    }

    fn block_steer(&mut self, steer_id: &str, reason: &str) -> bool {
        self.host
            .observer()
            .block_steer(&self.session_id, steer_id, reason)
    }

    fn pending_steer(&self, which: PendingSteer<'_>) -> Option<SteerMessage> {
        match which {
            PendingSteer::Id(steer_id) => self
                .host
                .observer()
                .pending_steers(&self.session_id)
                .into_iter()
                .find(|steer| steer.id == steer_id),
            PendingSteer::Unread(sent) => TurnCtx::pending_steer(self, sent),
        }
    }

    fn hold_steers(&mut self, steers: Vec<SteerMessage>) -> Result<Vec<SteerMessage>> {
        self.host.observer().hold_steers(&self.session_id, steers)
    }

    fn permission_pending(&self) -> bool {
        self.host.has_pending_permission(&self.session_id)
    }

    fn prompted(&self) -> bool {
        self.host.bridge_prompted(&self.session_id)
    }

    fn take_prompted(&mut self) -> bool {
        self.host.take_bridge_prompted(&self.session_id)
    }

    fn answers(&self) -> PromptAnswers {
        PromptAnswers::new(&self.session_id, self.host.prompt_answered.subscribe())
    }
}
