use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use crate::keep::KeptHandle;
use crate::local::chat::ChatHost;
use crate::local::harness::api::{
    CompactInput, ContextUsage, DeliveryState, FlushDue, InterruptOutcome, NativeConfiguration,
    NativeUsage, OrxDisplay, OrxMcp, OrxTools, PermissionDecision, PromptAnswer, PromptAnswers,
    Reconcile, SessionEvents, SessionRef, SteerMessage, SteerSource, Steering, TokenCounts,
    TurnInput, TurnSink, UsageEvent, UsageSample, WireMessage, WirePart, WirePrompt,
};
use crate::local::harness::{
    Adoption, CompactCtx, CompactOutcome, Harness, HarnessAuthState, PermissionMode, ResumeAction,
    TurnFailure, TurnResult,
};
use crate::local::turns::ctx::TurnCtx;
use crate::local::turns::steer::SteerReceiver;
use crate::local::turns::stored_to_wire;
use crate::ui_event::UiEvent;
use store::{InvocationIdentity, LocalProject, Store, StoredChatMessage, TokenUsage};
use system::error::{anyhow, Error, Result};

pub(crate) async fn run_turn(harness: &dyn Harness, ctx: &mut TurnCtx) -> TurnResult {
    let Some(agent) = harness.agent() else {
        return harness.run_turn(ctx).await;
    };
    if let Some(model) = ctx.model.as_deref().filter(|_| ctx.resume.is_none()) {
        if let Err(error) = crate::commands::up::model_feed::ensure_offered(model) {
            return Err(TurnFailure::adapter(error, ctx.delivery_state));
        }
    }
    let swarm_answer = match crate::local::swarm::is_swarm_member_session(&ctx.session_id) {
        Ok(member) => member.then(|| crate::local::swarm::SWARM_MEMBER_NO_BLOCKING_QUESTION.into()),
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
        events: session_events(
            &ctx.host,
            &ctx.session_id,
            &ctx.harness,
            Some(ctx.project.clone()),
        ),
    };
    agent.run_turn(input, ctx).await
}

pub(crate) async fn adopt(
    harness: &dyn Harness,
    chat: &Arc<ChatHost>,
    adoption: Adoption,
) -> Result<()> {
    let Some(agent) = harness.agent() else {
        return harness.adopt(chat, adoption).await;
    };
    let events = session_events(chat, &adoption.session_id, harness.id(), None);
    agent.adopt(adoption, events).await
}

pub(crate) async fn compact(
    harness: &dyn Harness,
    ctx: &CompactCtx,
    harness_id: &str,
) -> Result<CompactOutcome> {
    let Some(agent) = harness.agent() else {
        return harness.compact(ctx).await;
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
    let events = session_events(
        &ctx.host,
        &ctx.session_id,
        harness_id,
        Some(ctx.project.clone()),
    );
    agent.compact(input, events).await
}

pub(crate) async fn answer(
    harness: &dyn Harness,
    ctx: &crate::local::turns::answer::ResumeCtx,
    prompt: &WirePrompt,
    answer: &PromptAnswer,
) -> Result<ResumeAction> {
    let Some(agent) = harness.agent() else {
        return harness.resume_from_prompt(ctx, prompt, answer).await;
    };
    let session = SessionRef {
        session_id: ctx.session_id.clone(),
        native_session_id: ctx.native_session_id.clone(),
        events: session_events(&ctx.host, &ctx.session_id, harness.id(), None),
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
    host: &Arc<ChatHost>,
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
        events: session_events(host, &session.id, &session.harness, None),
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
    crate::local::harness::resolve(id, launch)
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

fn orx_tools(host: &ChatHost, session_id: &str) -> OrxTools {
    let mcp = host
        .up_port()
        .and_then(|port| crate::local::chat::delegation::mcp_server(session_id, port).ok())
        .map(|server| OrxMcp {
            command: server.command,
            args: server.args.iter().map(ToString::to_string).collect(),
            env: server
                .env
                .iter()
                .map(|(name, value)| (name.to_string(), value.clone()))
                .collect(),
            tool_timeout_secs: crate::local::chat::delegation::TOOL_TIMEOUT_SECONDS,
        });
    OrxTools {
        mcp,
        alphaxiv_write_tools: crate::commands::alphaxiv_mcp::WRITE_TOOLS.to_vec(),
        alphaxiv_read_tools: crate::commands::alphaxiv_mcp::RESEARCH_TOOLS
            .iter()
            .chain(crate::commands::alphaxiv_mcp::LIBRARY_READ_TOOLS)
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

fn record_unowned(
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

struct ChatEvents {
    host: Weak<ChatHost>,
    session_id: String,
    harness: String,
    project: Option<LocalProject>,
}

fn session_events(
    host: &Arc<ChatHost>,
    session_id: &str,
    harness: &str,
    project: Option<LocalProject>,
) -> Arc<dyn SessionEvents> {
    Arc::new(ChatEvents {
        host: Arc::downgrade(host),
        session_id: session_id.to_string(),
        harness: harness.to_string(),
        project,
    })
}

impl ChatEvents {
    fn host(&self) -> Result<Arc<ChatHost>> {
        self.host.upgrade().ok_or_else(|| {
            anyhow!(
                "OpenResearch stopped before chat {} finished",
                self.session_id
            )
        })
    }

    fn project(&self) -> Result<LocalProject> {
        if let Some(project) = &self.project {
            return Ok(project.clone());
        }
        let store = Store::open()?;
        let session = store
            .get_chat_session(&self.session_id)?
            .ok_or_else(|| anyhow!("chat {} is gone", self.session_id))?;
        store
            .get_local_project(&session.project_id)?
            .ok_or_else(|| anyhow!("the project of chat {} is gone", self.session_id))
    }
}

#[async_trait]
impl SessionEvents for ChatEvents {
    fn session_id(&self) -> &str {
        &self.session_id
    }

    fn prepare_command(&self, command: &mut tokio::process::Command) -> Result<()> {
        let up_port = self.host.upgrade().and_then(|host| host.up_port());
        crate::local::turns::env::set_chat_session_env(
            command,
            &self.session_id,
            &self.harness,
            up_port,
        )
    }

    async fn playbook(&self, skills_dir: Option<&'static str>) -> Result<(PathBuf, String)> {
        let project = self.project()?;
        let session_id = self.session_id.clone();
        let (repo, playbook) = tokio::task::spawn_blocking(move || {
            crate::local::opencode::ensure_playbook(&project, &session_id, skills_dir)
        })
        .await
        .map_err(|e| anyhow!("playbook task failed: {e}"))??;
        let playbook_md = std::fs::read_to_string(&playbook).unwrap_or_default();
        Ok((repo, playbook_md))
    }

    async fn playbook_file(&self, skills_dir: Option<&'static str>) -> Result<(PathBuf, PathBuf)> {
        let project = self.project()?;
        let session_id = self.session_id.clone();
        tokio::task::spawn_blocking(move || {
            crate::local::opencode::ensure_playbook(&project, &session_id, skills_dir)
        })
        .await
        .map_err(|e| anyhow!("playbook task failed: {e}"))?
    }

    fn up_port(&self) -> Option<u16> {
        self.host.upgrade().and_then(|host| host.up_port())
    }

    fn agent_token(&self) -> String {
        crate::local::chat::delegation::agent_token(&self.session_id)
    }

    fn delegated(&self) -> bool {
        Store::open()
            .and_then(|store| store.delegation(&self.session_id))
            .is_ok_and(|delegation| delegation.parent.is_some())
    }

    fn invocation_context(&self, model: &str) -> Result<String> {
        let identity = InvocationIdentity {
            harness: self.harness.clone(),
            model: model.to_string(),
            provider: None,
        };
        identity.validate()?;
        Ok(serde_json::to_string(&identity)?)
    }

    async fn resolved_model(&self, profile: Option<&str>, model: &str) -> Option<String> {
        let host = self.host.upgrade()?;
        let catalog = host.harnesses.lock().await;
        let (_, payload) = catalog.as_ref()?;
        crate::local::harness::catalog_entry(payload, &self.harness, profile)?["models"]
            .as_array()?
            .iter()
            .find(|entry| entry["id"].as_str() == Some(model))?["resolvedModel"]
            .as_str()
            .map(str::to_owned)
    }

    fn record_reroute(&self, key: &str, model: &str) {
        let identity = InvocationIdentity {
            harness: self.harness.clone(),
            model: model.to_string(),
            provider: None,
        };
        if let Err(error) =
            Store::open().and_then(|store| store.record_native_reroute(key, &identity))
        {
            eprintln!("orx up: could not record {} reroute: {error}", self.harness);
        }
    }

    fn rerouted_model(&self, key: &str) -> Option<String> {
        let identity = Store::open()
            .ok()?
            .native_invocation_identity(&self.harness, key);
        Some(identity.ok()??.model)
    }

    fn idle_usage(&self, events: &[UsageEvent]) -> Result<()> {
        let store = Store::open()?;
        for event in events {
            record_unowned(&store, &self.harness, &self.session_id, event)?;
        }
        Ok(())
    }

    fn idle_output(
        &self,
        keeper: &KeptHandle,
        offset: u64,
        events: &[UsageEvent],
        saved: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        self.idle_usage(events)?;
        saved()?;
        keeper.ack(offset);
        Ok(())
    }

    fn closed(&self) {
        let prefix = format!("{}-late:{}:", self.harness, self.session_id);
        if let Err(error) =
            Store::open().and_then(|store| store.finalize_usage_turns(&prefix, "cancelled"))
        {
            eprintln!(
                "orx up: could not close {} sub-agent usage: {error}",
                self.harness
            );
        }
    }

    async fn is_busy(&self) -> bool {
        match self.host.upgrade() {
            Some(host) => host.is_busy(&self.session_id).await,
            None => false,
        }
    }

    fn resolve_zombie_prompt(&self, prompt_id: &str) {
        if let Some(host) = self.host.upgrade() {
            host.resolve_zombie_prompt(&self.session_id, prompt_id);
        }
    }

    async fn steer(&self, text: String, shown: Option<OrxDisplay>) -> Result<()> {
        self.host()?
            .steer_message(
                &self.session_id,
                text,
                Default::default(),
                Vec::new(),
                Vec::new(),
                None,
                shown,
            )
            .await?;
        Ok(())
    }

    fn steer_pending(&self, steer_id: &str) -> bool {
        self.host
            .upgrade()
            .is_some_and(|host| host.steer_pending(&self.session_id, steer_id))
    }

    fn release_steer(&self, steer_id: &str) {
        if let Some(host) = self.host.upgrade() {
            host.release_steer(&self.session_id, steer_id);
        }
    }

    fn mint_gate(&self, plan: bool, bypass: bool) -> String {
        match self.host.upgrade() {
            Some(host) => host.mint_gate_token(&self.session_id, plan, bypass),
            None => uuid::Uuid::new_v4().to_string(),
        }
    }

    fn restore_gate(&self, token: &str, plan: bool, bypass: bool) {
        if let Some(host) = self.host.upgrade() {
            host.restore_gate_token(&self.session_id, token, plan, bypass);
        }
    }

    fn settle_permission(&self, prompt_id: &str, decision: PermissionDecision) -> Result<()> {
        self.host()?.settle_permission(prompt_id, decision)
    }

    fn permission_mode(&self) -> Result<Option<PermissionMode>> {
        let session = Store::open()?.get_chat_session(&self.session_id)?;
        Ok(session
            .and_then(|session| session.permission_mode)
            .and_then(|id| PermissionMode::from_id(&id)))
    }

    async fn permission_mode_changed(
        &self,
        previous: PermissionMode,
        mode: PermissionMode,
    ) -> Result<()> {
        self.host()?
            .sync_permission_mode(&self.session_id, &self.harness, previous, mode)
            .await
    }

    fn background_changed(&self) {
        if let Some(host) = self.host.upgrade() {
            host.emit(UiEvent::ChatBackground {
                session_id: self.session_id.clone(),
            });
        }
    }

    fn continuation(&self) {
        if let Some(host) = self.host.upgrade() {
            let session_id = self.session_id.clone();
            tokio::spawn(async move { host.record_continuation(&session_id).await });
        }
    }

    fn auth_changed(&self, state: HarnessAuthState) {
        if let Some(host) = self.host.upgrade() {
            host.emit(UiEvent::HarnessAuth {
                harness: self.harness.clone(),
                auth_state: state,
            });
        }
    }

    fn workdir(&self) -> Result<PathBuf> {
        let project = self.project()?;
        crate::local::git::existing_session_worktree_path(
            &Store::open()?,
            &project,
            &self.session_id,
        )
    }

    fn saved_parts(&self) -> Result<Vec<WirePart>> {
        let mut parts = Vec::new();
        for message in Store::open()?.list_chat_messages(&self.session_id)? {
            parts.extend(serde_json::from_value::<Vec<WirePart>>(message.parts_json)?);
        }
        Ok(parts)
    }

    fn resolve_stale_prompts(&self) -> Result<()> {
        self.host()?.resolve_stale_prompts(&self.session_id, true)
    }

    async fn set_plan_mode(&self, plan_mode: bool) -> Result<()> {
        self.host()?
            .set_plan_mode(&self.session_id, plan_mode)
            .await?;
        Ok(())
    }

    fn review_model(&self) -> Result<Option<String>> {
        Ok(Store::open()?.ui_state()?.opencode_review_model)
    }

    fn title(&self, title: &str, busy: bool) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        let Ok(store) = Store::open() else {
            return;
        };
        if store
            .set_chat_session_title_if_placeholder(&self.session_id, title)
            .unwrap_or(false)
        {
            self.emit_session(&store, busy);
        }
    }

    fn permission_id(&self) -> Result<Option<String>> {
        let session = Store::open()?
            .get_chat_session(&self.session_id)?
            .ok_or_else(|| anyhow!("chat session not found"))?;
        Ok(session
            .permission_mode
            .filter(|_| session.harness == self.harness))
    }

    fn handed_off(&self) -> Result<bool> {
        let store = Store::open()?;
        let session = store
            .get_chat_session(&self.session_id)?
            .ok_or_else(|| anyhow!("chat {} is gone", self.session_id))?;
        Ok(crate::local::turns::handoff::position_for(&store, &session)?.switched)
    }

    fn invocation_models(&self, since: i64) -> Result<Vec<String>> {
        Store::open()?.chat_invocation_models(&self.harness, &self.session_id, since)
    }

    fn native_configuration(&self) -> Result<Option<Value>> {
        Ok(Store::open()?
            .acp_session_state(&self.session_id)?
            .map(|state| state.configuration))
    }

    fn configure_natively(&self, change: NativeConfiguration<'_>) -> Result<()> {
        let store = Store::open()?;
        match change {
            NativeConfiguration::Replace(configuration) => {
                store.set_acp_configuration(&self.session_id, configuration)?
            }
            NativeConfiguration::Update(update) => {
                store.apply_acp_configuration_update(&self.session_id, update)?
            }
            NativeConfiguration::Set { path, value } => {
                store.set_acp_configuration_value(&self.session_id, path, value)?
            }
        }
        Ok(())
    }

    fn session_changed(&self, busy: bool) {
        if let Ok(store) = Store::open() {
            self.emit_session(&store, busy);
        }
    }

    async fn reserve(&self) -> Result<Box<dyn Send>> {
        let guard =
            crate::local::turns::slot::TurnGuard::claim(&self.host()?, &self.session_id, None)
                .await
                .ok_or_else(|| {
                    anyhow!("Chat is busy; try changing the option again after the turn finishes")
                })?;
        Ok(Box::new(guard))
    }
}

impl ChatEvents {
    fn emit_session(&self, store: &Store, busy: bool) {
        if let (Some(host), Ok(Some(session))) = (
            self.host.upgrade(),
            store.get_chat_session(&self.session_id),
        ) {
            host.emit(crate::ui_event::UiEvent::ChatSession {
                session: crate::local::chat::session_json(&session, busy),
            });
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
        crate::local::usage::observed(&self.host, &self.harness, self.profile.as_deref());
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
        self.host.steer_pending(&self.session_id, steer_id)
    }

    fn release_steer(&mut self, steer_id: &str) {
        self.host.release_steer(&self.session_id, steer_id);
    }

    fn release_steers(&mut self) {
        self.host.release_steers(&self.session_id);
    }

    fn record_steer(&mut self, steer: &SteerMessage) {
        TurnCtx::record_steer(self, steer);
    }

    fn pending_steer(&self, sent: &dyn Fn(&SteerMessage) -> bool) -> Option<SteerMessage> {
        TurnCtx::pending_steer(self, sent)
    }

    fn hold_steers(&mut self, steers: Vec<SteerMessage>) -> Result<Vec<SteerMessage>> {
        self.host.hold_steers(&self.session_id, steers)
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
        crate::local::harness::native_recovery_context(self, agent)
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
        self.host.forget_steer(&self.session_id, steer_id);
    }

    fn block_stop_steer(&mut self, steer_id: &str, reason: &str) -> bool {
        self.host
            .block_stop_steer(&self.session_id, steer_id, reason)
    }

    fn release_steers_except(&mut self, keep: &HashSet<String>) {
        self.host.release_steers_except(&self.session_id, keep);
    }

    fn record_steer_at(&mut self, steer: &SteerMessage, index: usize) {
        TurnCtx::record_steer_at(self, steer, index);
    }

    fn started_at(&self) -> i64 {
        self.assistant.created_at
    }
}
