use std::collections::HashSet;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use serde_json::Value;

use crate::compaction::CompactCtx;
use crate::ctx::TurnCtx;
use crate::db::StoredChatMessage;
use crate::db::TurnsDb;
use crate::steer::SteerReceiver;
use crate::{stored_to_wire, Turns};
use agents::contract::{
    Commit, CompactInput, DeliveryState, Driver, FlushDue, NativeUsage, OrxMcp, OrxTools,
    PendingSteer, PromptAnswers, PromptQuery, Reconcile, Record, Report, Retry, SessionRef,
    SteerFate, SteerSource, Steering, Steers, TokenCounts, TurnHost, TurnInput, TurnSink, TurnView,
    UsageEvent, UsageSample, Write,
};
use agents::transcript::{
    ContextUsage, PromptAnswer, SteerMessage, WireMessage, WirePart, WirePrompt,
};
use agents::{Adoption, CompactOutcome, ResumeAction, TurnFailure, TurnResult};
use keep::KeptHandle;
use store::Store;
use system::error::{anyhow, Error, Result};
use system::usage::TokenUsage;

pub(crate) async fn run_turn(agent: &dyn Driver, ctx: &mut TurnCtx) -> TurnResult {
    if let Some(model) = ctx.model.as_deref().filter(|_| ctx.resume.is_none()) {
        if let Err(error) = (ctx.host.ensure_offered)(model) {
            return Err(TurnFailure::adapter(error, ctx.delivery_state));
        }
    }
    let swarm_answer = match crate::permissions::is_swarm_member_session(&ctx.session_id) {
        Ok(member) => member.then(|| crate::permissions::SWARM_MEMBER_NO_BLOCKING_QUESTION.into()),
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
    harness_id: &str,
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
        let agent = session_harness(&session.harness, &session.id)
            .ok_or_else(|| anyhow!("This chat's agent is no longer configured"))?;
        let reference = SessionRef {
            session_id: session.id.clone(),
            native_session_id: session.native_session_id.clone(),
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

pub fn native_sessions(harness: &str) -> Result<Vec<String>> {
    let store = Store::open()?;
    let mut ids = Vec::new();
    for (id, _) in store.list_chat_session_project_ids()? {
        let Some(session) = store
            .get_chat_session(&id)?
            .filter(|session| session.harness == harness)
        else {
            continue;
        };
        ids.extend(session.native_session_id);
        for message in TurnsDb(&store).list_chat_messages(&id)? {
            ids.extend(message.base_native_session_id);
            ids.extend(message.result_native_session_id);
        }
    }
    Ok(ids)
}

pub fn session_harness(id: &str, session_id: &str) -> Option<Box<dyn Driver>> {
    if !id.starts_with("acp:") {
        return agents::agent(id);
    }
    let state = TurnsDb(&Store::open().ok()?)
        .ensure_acp_session_state(session_id)
        .ok()??;
    agents::launched(id, state.launch)
}

pub(crate) fn reconcile_interrupted(
    session_id: &str,
    message_id: &str,
    reconcile: Reconcile,
) -> Option<WireMessage> {
    let store = Store::open().ok()?;
    let stored = TurnsDb(&store)
        .list_chat_messages(session_id)
        .ok()?
        .into_iter()
        .find(|message| message.id == message_id)?;
    let mut message = stored_to_wire(&stored);
    reconcile(&mut message.parts);
    TurnsDb(&store)
        .upsert_chat_message(&StoredChatMessage {
            parts_json: serde_json::to_value(&message.parts).ok()?,
            ..stored
        })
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

fn late_execution(harness: &str, session_id: &str, scope: &str, turn: &str) -> String {
    format!("{harness}-late:{session_id}:{scope}:{turn}")
}

pub fn record_unowned(
    store: &Store,
    harness: &str,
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
                harness,
                scope,
                turn,
                model.as_deref(),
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

    fn write(&mut self, write: Write<'_>) {
        match write {
            Write::Part(part) => self.upsert_part(part),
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
            Report::NativeSession(id) => match id {
                Some(id) => self.set_native_session_id(id),
                None => self.native_session_id = None,
            },
            Report::NativeMessage(id) => {
                self.native_message_id = Some(id.to_string());
            }
            Report::FinalTextTail => {
                self.mark_final_text_tail();
            }
            Report::Delivery(delivery) => TurnCtx::mark_delivery(self, delivery),
            Report::Failed { kind, message } => self.mark_terminal_failure(kind, message),
            Report::SetupFailed { kind, error } => self.mark_setup_failure(kind, error),
            Report::FailureCleared => self.terminal_error = None,
            Report::UsageResets(resets) => self.usage_resets = resets,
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
                TurnsDb(&Store::open()?).set_chat_session_native_id(&self.session_id, None)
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
            Record::StalePrompts => self.host.resolve_stale_prompts(&self.session_id, true),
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

    fn steer(&mut self, fate: SteerFate<'_>) -> bool {
        let settle = match fate {
            SteerFate::Delivered(steer) => {
                TurnCtx::record_steer(self, steer);
                return true;
            }
            SteerFate::DeliveredAt(steer, index) => {
                TurnCtx::record_steer_at(self, steer, index);
                return true;
            }
            SteerFate::Released(steer_id) => crate::Settle::Release(crate::Release::One(steer_id)),
            SteerFate::ReleasedAll => crate::Settle::Release(crate::Release::All),
            SteerFate::ReleasedExcept(keep) => {
                crate::Settle::Release(crate::Release::AllExcept(keep))
            }
            SteerFate::Forgotten(steer_id) => crate::Settle::Forget(steer_id),
            SteerFate::Held { steer_id, reason } => crate::Settle::BlockStop { steer_id, reason },
        };
        self.host.observer().settle_steer(&self.session_id, settle)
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

    fn prompts(&mut self, query: PromptQuery) -> bool {
        match query {
            PromptQuery::PermissionPending => self.host.has_pending_permission(&self.session_id),
            PromptQuery::Prompted => self.host.bridge_prompted(&self.session_id),
            PromptQuery::TakePrompted => self.host.take_bridge_prompted(&self.session_id),
        }
    }

    fn answers(&self) -> PromptAnswers {
        PromptAnswers::new(&self.session_id, self.host.prompt_answered.subscribe())
    }
}

impl TurnSink for TurnCtx {
    fn message_id(&self) -> &str {
        &self.assistant.id
    }

    fn started_at(&self) -> i64 {
        self.assistant.created_at
    }

    fn upsert(&mut self, part: WirePart) {
        self.upsert_part(part);
    }

    fn append(&mut self, part_id: &str, delta: &str) {
        self.append_part_text(part_id, delta);
    }

    fn push_error(&mut self, message: String) {
        TurnCtx::push_error(self, message);
    }

    fn save(&mut self) -> Result<()> {
        self.flush()
    }

    fn checkpoint(&mut self, keeper: &KeptHandle, offset: u64, state: &Value) -> Result<()> {
        self.flush_at(keeper, offset, state)
    }

    fn maybe_checkpoint(&mut self, keeper: &KeptHandle, offset: u64, state: &Value) {
        self.maybe_flush_at(keeper, offset, state);
    }

    fn flush_due(&self) -> FlushDue {
        Box::pin(agents::contract::commit_due(TurnCtx::flush_due(self)))
    }

    fn current_context_usage(&self) -> Option<ContextUsage> {
        self.context_usage.clone()
    }

    fn forget_native_session(&mut self) -> Result<()> {
        self.native_session_id = None;
        self.native_fork_at = None;
        TurnsDb(&Store::open()?).set_chat_session_native_id(&self.session_id, None)
    }

    fn persist_native_session(&mut self, id: &str) -> Result<()> {
        self.persist_native_session_id(id)
    }

    fn usage_attempt(&self) -> i64 {
        self.attempt_count_for_usage()
    }

    fn begin_usage_attempt(&mut self, prefix: &str) -> Result<()> {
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

    fn usage_resets(&mut self) -> &mut agents::contract::UsageResets {
        &mut self.usage_resets
    }

    fn plan_reset_applied(&mut self) -> Result<()> {
        if self.plan_reset_pending {
            TurnsDb(&Store::open()?).clear_chat_session_plan_reset(&self.session_id)?;
            self.plan_reset_pending = false;
        }
        Ok(())
    }

    fn delivery(&self) -> DeliveryState {
        self.delivery_state
    }

    fn mark_delivery(&mut self, delivery: DeliveryState) {
        TurnCtx::mark_delivery(self, delivery);
    }

    fn persist_delivery(&mut self, delivery: DeliveryState) -> Result<()> {
        TurnCtx::persist_delivery(self, delivery)
    }

    fn fail(&mut self, kind: &str, message: String) {
        self.mark_terminal_failure(kind, message);
    }

    fn fail_setup(&mut self, kind: &'static str, error: &Error) {
        self.mark_setup_failure(kind, error);
    }

    fn clear_failure(&mut self) {
        self.terminal_error = None;
    }

    fn recovery_context(&self, agent: &str) -> Result<Option<String>> {
        crate::native_recovery_context(self, agent)
    }

    fn retry(&mut self) -> &mut dyn Retry {
        self
    }

    fn steers(&mut self) -> &mut dyn Steers {
        self
    }
}

impl Retry for TurnCtx {
    fn schedule(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        self.schedule_orx_retry(explicit)
    }

    fn remaining(&self) -> Option<Duration> {
        self.orx_retry_remaining()
    }

    fn pause_budget(&mut self, paused: Duration) {
        if let Some(started) = self.orx_retry_started.as_mut() {
            *started += paused;
        }
    }

    fn show(
        &mut self,
        owner: &str,
        reason: &str,
        attempt: i64,
        max_attempts: Option<i64>,
        next_retry_at: Option<i64>,
    ) {
        self.show_retry_status(owner, reason, attempt, max_attempts, next_retry_at);
    }

    fn clear(&mut self) {
        self.clear_retry_status();
    }

    fn native_exhausted(&mut self) {
        self.mark_native_retry_exhausted();
    }
}

impl Steers for TurnCtx {
    fn take(&mut self) -> Option<Steering> {
        self.steering.take().map(Steering::new)
    }

    fn pending(&self, steer_id: &str) -> bool {
        self.host
            .observer()
            .pending_steers(&self.session_id)
            .iter()
            .any(|steer| steer.id == steer_id)
    }

    fn first_pending(&self, sent: &dyn Fn(&SteerMessage) -> bool) -> Option<SteerMessage> {
        TurnCtx::pending_steer(self, sent)
    }

    fn record(&mut self, steer: &SteerMessage) {
        TurnCtx::record_steer(self, steer);
    }

    fn record_at(&mut self, steer: &SteerMessage, index: usize) {
        TurnCtx::record_steer_at(self, steer, index);
    }

    fn hold(&mut self, steers: Vec<SteerMessage>) -> Result<Vec<SteerMessage>> {
        self.host.observer().hold_steers(&self.session_id, steers)
    }

    fn release(&mut self, steer_id: &str) {
        self.host.observer().settle_steer(
            &self.session_id,
            crate::Settle::Release(crate::Release::One(steer_id)),
        );
    }

    fn release_all(&mut self) {
        self.host.observer().settle_steer(
            &self.session_id,
            crate::Settle::Release(crate::Release::All),
        );
    }

    fn release_except(&mut self, keep: &HashSet<String>) {
        self.host.observer().settle_steer(
            &self.session_id,
            crate::Settle::Release(crate::Release::AllExcept(keep)),
        );
    }

    fn forget(&mut self, steer_id: &str) {
        self.host
            .observer()
            .settle_steer(&self.session_id, crate::Settle::Forget(steer_id));
    }

    fn block_stop(&mut self, steer_id: &str, reason: &str) -> bool {
        self.host.observer().settle_steer(
            &self.session_id,
            crate::Settle::BlockStop { steer_id, reason },
        )
    }
}
