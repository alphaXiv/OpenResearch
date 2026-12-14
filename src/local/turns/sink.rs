use std::collections::HashSet;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use serde_json::Value;

use crate::local::turns::compaction::CompactCtx;
use crate::local::turns::ctx::TurnCtx;
use crate::local::turns::steer::SteerReceiver;
use crate::local::turns::{stored_to_wire, Turns};
use agents::api::{
    CompactInput, ContextUsage, DeliveryState, FlushDue, InterruptOutcome, NativeUsage, OrxMcp,
    OrxTools, PromptAnswer, PromptAnswers, Reconcile, SessionRef, SteerMessage, SteerSource,
    Steering, TokenCounts, TurnInput, TurnSink, UsageEvent, UsageSample, WireMessage, WirePart,
    WirePrompt,
};
use agents::{Adoption, CompactOutcome, Harness, ResumeAction, TurnFailure, TurnResult};
use remote::keep::KeptHandle;
use store::{Store, StoredChatMessage, TokenUsage};
use system::error::{anyhow, Error, Result};

pub(crate) async fn run_turn(harness: &dyn Harness, ctx: &mut TurnCtx) -> TurnResult {
    let Some(agent) = harness.agent() else {
        return Err(TurnFailure {
            kind: "unsupported",
            message: format!("{} cannot run chat turns", harness.id()),
            delivery: DeliveryState::Rejected,
        });
    };
    if let Some(model) = ctx.model.as_deref().filter(|_| ctx.resume.is_none()) {
        if let Err(error) =
            crate::local::turns::hooks::hooks().and_then(|hooks| hooks.ensure_offered(model))
        {
            return Err(TurnFailure::adapter(error, ctx.delivery_state));
        }
    }
    let swarm_answer =
        match crate::local::turns::permissions::is_swarm_member_session(&ctx.session_id) {
            Ok(member) => member.then(|| {
                crate::local::turns::permissions::SWARM_MEMBER_NO_BLOCKING_QUESTION.into()
            }),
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
        reset_native_model: ctx.reset_codex_model,
        model: ctx.model.clone(),
        service_tier: ctx.service_tier.clone(),
        permission_mode: ctx.permission_mode,
        plan_mode: ctx.plan_mode,
        plan_reset_pending: ctx.plan_reset_pending,
        reasoning_level: ctx.reasoning_level.clone(),
        resume: ctx.resume.clone(),
        swarm_answer,
        tools: orx_tools(&ctx.host, &ctx.session_id),
        events: ctx.host.observer().session_events(
            &ctx.session_id,
            &ctx.harness,
            Some(ctx.project.clone()),
        ),
    };
    agent.run_turn(input, ctx).await
}

pub(crate) async fn adopt(
    harness: &dyn Harness,
    chat: &Arc<Turns>,
    adoption: Adoption,
) -> Result<()> {
    let Some(agent) = harness.agent() else {
        return Err(anyhow!("{} cannot take back a kept agent", harness.name()));
    };
    let events = chat
        .observer()
        .session_events(&adoption.session_id, harness.id(), None);
    agent.adopt(adoption, events).await
}

pub(crate) async fn compact(
    harness: &dyn Harness,
    ctx: &CompactCtx,
    harness_id: &str,
) -> Result<CompactOutcome> {
    let Some(agent) = harness.agent() else {
        return Ok(CompactOutcome::Fallback);
    };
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
    harness: &dyn Harness,
    ctx: &crate::local::turns::answer::ResumeCtx,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<ResumeAction> {
    let Some(agent) = harness.agent() else {
        return Ok(ResumeAction::Nothing);
    };
    let session = SessionRef {
        session_id: ctx.session_id.clone(),
        native_session_id: ctx.native_session_id.clone(),
        events: ctx
            .host
            .observer()
            .session_events(&ctx.session_id, harness.id(), None),
    };
    agent.answer(&session, prompt, answer).await
}

pub(crate) async fn interrupt(
    harness: &dyn Harness,
    session_id: &str,
    native_session_id: Option<&str>,
    steers: &[String],
) -> Option<InterruptOutcome> {
    let agent = harness.agent()?;
    Some(agent.interrupt(session_id, native_session_id, steers).await)
}

pub(crate) async fn compact_ready(
    harness: &dyn Harness,
    session_id: &str,
    model: Option<&str>,
    native_session_id: Option<&str>,
) -> Result<()> {
    match harness.agent() {
        Some(agent) => {
            agent
                .compact_ready(session_id, model, native_session_id)
                .await
        }
        None => Ok(()),
    }
}

pub(crate) async fn configure(
    host: &Arc<Turns>,
    session: &store::StoredChatSession,
    option_id: &str,
    value: &str,
) -> Result<()> {
    let harness = session_harness(&session.harness, &session.id)
        .ok_or_else(|| anyhow!("This chat's agent is no longer configured"))?;
    let agent = harness
        .agent()
        .ok_or_else(|| anyhow!("This agent has no options to change"))?;
    let reference = SessionRef {
        session_id: session.id.clone(),
        native_session_id: session.native_session_id.clone(),
        events: host
            .observer()
            .session_events(&session.id, &session.harness, None),
    };
    agent
        .configure(&reference, orx_tools(host, &session.id), option_id, value)
        .await
}

pub(crate) fn native_sessions(harness: &str) -> Result<Vec<String>> {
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
        for message in store.list_chat_messages(&id)? {
            ids.extend(message.base_native_session_id);
            ids.extend(message.result_native_session_id);
        }
    }
    Ok(ids)
}

pub(crate) fn session_harness(id: &str, session_id: &str) -> Option<Box<dyn Harness>> {
    let launch = if id.starts_with("acp:") {
        let state = Store::open()
            .ok()?
            .ensure_acp_session_state(session_id)
            .ok()??;
        Some(state.launch)
    } else {
        None
    };
    agents::resolve(id, launch)
}

pub(crate) fn reconcile_interrupted(
    session_id: &str,
    message_id: &str,
    reconcile: Reconcile,
) -> Option<WireMessage> {
    let store = Store::open().ok()?;
    let stored = store
        .list_chat_messages(session_id)
        .ok()?
        .into_iter()
        .find(|message| message.id == message_id)?;
    let mut message = stored_to_wire(&stored);
    reconcile(&mut message.parts);
    store
        .upsert_chat_message(&StoredChatMessage {
            parts_json: serde_json::to_value(&message.parts).ok()?,
            ..stored
        })
        .ok()?;
    Some(message)
}

fn orx_tools(host: &Turns, session_id: &str) -> OrxTools {
    let mcp = host
        .up_port
        .get()
        .copied()
        .and_then(|port| crate::local::turns::env::mcp_server(session_id, port).ok())
        .map(|server| OrxMcp {
            command: server.command,
            args: server.args.iter().map(ToString::to_string).collect(),
            env: server
                .env
                .iter()
                .map(|(name, value)| (name.to_string(), value.clone()))
                .collect(),
            tool_timeout_secs: crate::local::turns::env::TOOL_TIMEOUT_SECONDS,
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

fn sample(sample: UsageSample) -> (String, Option<String>, TokenUsage, Option<store::Cost>) {
    (
        sample.id,
        sample.provider,
        token_usage(&sample.tokens),
        sample
            .cost_usd
            .and_then(|dollars| store::Cost::of(dollars, "USD")),
    )
}

fn late_execution(harness: &str, session_id: &str, scope: &str, turn: &str) -> String {
    format!("{harness}-late:{session_id}:{scope}:{turn}")
}

pub(crate) fn record_unowned(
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
        } => store.finalize_turn_usage(&late_execution(harness, session_id, scope, turn), outcome),
        UsageEvent::Tokens {
            scope,
            turn,
            model,
            total,
            last,
        } => {
            let total = token_usage(total);
            if store.cumulative_counted(harness, scope, turn, &total)? {
                return Ok(());
            }
            let execution = late_execution(harness, session_id, scope, turn);
            store.begin_usage_execution(&execution, &execution, harness)?;
            store.record_cumulative_usage(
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

impl TurnSink for TurnCtx {
    fn message_id(&self) -> &str {
        &self.assistant.id
    }

    fn parts(&mut self) -> &mut Vec<WirePart> {
        &mut self.assistant.parts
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
        Box::pin(TurnCtx::flush_due(self))
    }

    fn native_session(&mut self, id: Option<&str>) {
        match id {
            Some(id) => self.set_native_session_id(id),
            None => self.native_session_id = None,
        }
    }

    fn forget_native_session(&mut self) -> Result<()> {
        self.native_session_id = None;
        self.native_fork_at = None;
        Store::open()?.set_chat_session_native_id(&self.session_id, None)
    }

    fn native_message(&mut self, id: &str) {
        self.native_message_id = Some(id.to_string());
    }

    fn usage(&mut self, event: UsageEvent) {
        match event {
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
        }
    }

    fn usage_attempt(&self) -> i64 {
        self.attempt_count_for_usage()
    }

    fn begin_usage_attempt(&mut self, prefix: &str) -> Result<()> {
        let Some(execution) = self.usage_execution_id() else {
            return Ok(());
        };
        Store::open()?.begin_native_usage_attempt(
            execution,
            prefix,
            &self.harness,
            self.native_session_id.as_deref(),
        )
    }

    fn usage_sample(&mut self, usage: UsageSample) {
        let model = usage.model.clone();
        let (id, provider, tokens, cost) = sample(usage);
        self.record_native_usage(&id, model.as_deref(), provider.as_deref(), tokens, cost);
    }

    fn usage_samples(&mut self, prefix: &str, scope: &str, samples: Vec<UsageSample>) {
        let samples: Vec<_> = samples.into_iter().map(sample).collect();
        self.record_native_aggregate(prefix, scope, &samples);
    }

    fn context_usage(&mut self, usage: ContextUsage) {
        self.report_usage(usage);
    }

    fn current_context_usage(&self) -> Option<ContextUsage> {
        self.context_usage.clone()
    }

    fn compact_at(&mut self, compact_at: Option<u64>) {
        self.report_compact_at(compact_at);
    }

    fn usage_reset_at(&mut self, reset_at: i64) {
        self.mark_usage_reset_at(reset_at);
    }

    fn clear_usage_reset_at(&mut self) {
        self.usage_reset_at = None;
    }

    fn plan_limits_changed(&mut self) {
        let host = self.host.clone();
        agents::usage::observed(&self.harness, self.profile.as_deref(), move || {
            host.emit(crate::local::turns::TurnEvent::UsageChanged {})
        });
    }

    fn plan_reset_applied(&mut self) -> Result<()> {
        if self.plan_reset_pending {
            Store::open()?.clear_chat_session_plan_reset(&self.session_id)?;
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

    fn schedule_retry(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        self.schedule_orx_retry(explicit)
    }

    fn retry_remaining(&self) -> Option<Duration> {
        self.orx_retry_remaining()
    }

    fn pause_retry_budget(&mut self, paused: Duration) {
        if let Some(started) = self.orx_retry_started.as_mut() {
            *started += paused;
        }
    }

    fn show_retry(
        &mut self,
        owner: &str,
        reason: &str,
        attempt: i64,
        max_attempts: Option<i64>,
        next_retry_at: Option<i64>,
    ) {
        self.show_retry_status(owner, reason, attempt, max_attempts, next_retry_at);
    }

    fn clear_retry(&mut self) {
        self.clear_retry_status();
    }

    fn native_retry_exhausted(&mut self) {
        self.mark_native_retry_exhausted();
    }

    fn take_steering(&mut self) -> Option<Steering> {
        self.steering.take().map(Steering::new)
    }

    fn steer_pending(&self, steer_id: &str) -> bool {
        self.host
            .observer()
            .steer_pending(&self.session_id, steer_id)
    }

    fn release_steer(&mut self, steer_id: &str) {
        self.host
            .observer()
            .release_steer(&self.session_id, steer_id);
    }

    fn release_steers(&mut self) {
        self.host.observer().release_steers(&self.session_id);
    }

    fn record_steer(&mut self, steer: &SteerMessage) {
        TurnCtx::record_steer(self, steer);
    }

    fn pending_steer(&self, sent: &dyn Fn(&SteerMessage) -> bool) -> Option<SteerMessage> {
        TurnCtx::pending_steer(self, sent)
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

    fn resolve_stale_prompts(&mut self) -> Result<()> {
        self.host.resolve_stale_prompts(&self.session_id, true)
    }

    fn recovery_context(&self, agent: &str) -> Result<Option<String>> {
        crate::local::turns::native_recovery_context(self, agent)
    }

    fn persist_native_session(&mut self, id: &str) -> Result<()> {
        self.persist_native_session_id(id)
    }

    fn native_usage(&mut self, usage: NativeUsage) {
        let Some(execution) = self.usage_execution_id() else {
            return;
        };
        match usage {
            NativeUsage::Prompts(samples) => {
                if let Err(error) = Store::open().and_then(|store| {
                    store.record_acp_prompt_usage(execution, &self.harness, &samples)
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
                    store.record_acp_cost(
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

    fn final_text_tail(&mut self) {
        self.mark_final_text_tail();
    }

    fn prompt_answers(&self) -> PromptAnswers {
        PromptAnswers::new(&self.session_id, self.host.prompt_answered.subscribe())
    }

    fn forget_steer(&mut self, steer_id: &str) {
        self.host
            .observer()
            .forget_steer(&self.session_id, steer_id);
    }

    fn block_stop_steer(&mut self, steer_id: &str, reason: &str) -> bool {
        self.host
            .observer()
            .block_stop_steer(&self.session_id, steer_id, reason)
    }

    fn release_steers_except(&mut self, keep: &HashSet<String>) {
        self.host
            .observer()
            .release_steers_except(&self.session_id, keep);
    }

    fn record_steer_at(&mut self, steer: &SteerMessage, index: usize) {
        TurnCtx::record_steer_at(self, steer, index);
    }

    fn started_at(&self) -> i64 {
        self.assistant.created_at
    }
}
