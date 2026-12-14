use crate::store::StoreExt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::future::BoxFuture;
use futures::FutureExt;
use serde_json::Value;

use super::{delegation, stored_to_wire, ChatHost, TurnCtx};
use crate::error::{anyhow, Error, Result};
use crate::keep::KeptHandle;
use crate::local::harness::api::{
    CompactInput, ContextUsage, DeliveryState, InvocationIdentity, LateUsage, OrxDisplay, OrxMcp,
    SessionEvents, Settle, SteerMessage, TokenUsage, TurnInput, TurnSink, WireMessage, WirePart,
    Workspace,
};
use crate::local::harness::CompactCtx;
use crate::local::model::LocalProject;
use crate::store::{Store, StoredChatMessage};

struct ChatEvents(Arc<ChatHost>);

pub(crate) fn session_events(host: &Arc<ChatHost>) -> Arc<dyn SessionEvents> {
    Arc::new(ChatEvents(host.clone()))
}

fn orx_mcp(session_id: &str, up_port: Option<u16>) -> Option<OrxMcp> {
    let server = delegation::mcp_server(session_id, up_port?).ok()?;
    Some(OrxMcp {
        command: server.command,
        args: server.args.iter().map(ToString::to_string).collect(),
        env: server
            .env
            .iter()
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect(),
        tool_timeout_secs: delegation::TOOL_TIMEOUT_SECONDS,
    })
}

fn workspace(
    project: &LocalProject,
    session_id: &str,
    skills_dir: Option<&'static str>,
) -> BoxFuture<'static, Result<Workspace>> {
    let project = project.clone();
    let session_id = session_id.to_string();
    async move {
        let (repo, playbook) = tokio::task::spawn_blocking(move || {
            crate::local::opencode::ensure_playbook(&project, &session_id, skills_dir)
        })
        .await
        .map_err(|e| anyhow!("playbook task failed: {e}"))??;
        let playbook = std::fs::read_to_string(&playbook).unwrap_or_default();
        Ok(Workspace { repo, playbook })
    }
    .boxed()
}

pub(crate) fn settle_interrupted(
    session_id: &str,
    message_id: &str,
    settle: Settle,
) -> Option<WireMessage> {
    let store = Store::open().ok()?;
    let stored = store
        .list_chat_messages(session_id)
        .ok()?
        .into_iter()
        .find(|message| message.id == message_id)?;
    let mut message = stored_to_wire(&stored);
    settle(&mut message.parts);
    store
        .upsert_chat_message(&StoredChatMessage {
            parts_json: serde_json::to_value(&message.parts).ok()?,
            ..stored
        })
        .ok()?;
    Some(message)
}

impl TurnCtx {
    pub(crate) fn agent_input(&self) -> TurnInput {
        TurnInput {
            session_id: self.session_id.clone(),
            turn_id: self.turn_id.clone(),
            message_id: self.assistant.id.clone(),
            profile: self.profile.clone(),
            native_session_id: self.native_session_id.clone(),
            model: self.model.clone(),
            reset_model: self.reset_codex_model,
            service_tier: self.service_tier.clone(),
            permission_mode: self.permission_mode,
            plan_mode: self.plan_mode,
            plan_reset_pending: self.plan_reset_pending,
            reasoning_level: self.reasoning_level.clone(),
            text: self.text.clone(),
            resume: self.resume.clone(),
            orx_mcp: orx_mcp(&self.session_id, self.host.up_port()),
            events: session_events(&self.host),
        }
    }
}

impl CompactCtx {
    pub(crate) fn agent_input(&self, skills_dir: Option<&'static str>) -> CompactInput {
        CompactInput {
            session_id: self.session_id.clone(),
            profile: self.profile.clone(),
            native_session_id: self.native_session_id.clone(),
            model: self.model.clone(),
            permission_mode: self.permission_mode,
            plan_mode: self.plan_mode,
            service_tier: self.service_tier.clone(),
            reasoning_level: self.reasoning_level.clone(),
            orx_mcp: orx_mcp(&self.session_id, self.host.up_port()),
            workspace: workspace(&self.project, &self.session_id, skills_dir),
        }
    }
}

impl TurnSink for TurnCtx {
    fn parts(&mut self) -> &mut Vec<WirePart> {
        &mut self.assistant.parts
    }

    fn upsert(&mut self, part: WirePart) {
        self.upsert_part(part);
    }

    fn append(&mut self, part: &str, delta: &str) {
        self.append_part_text(part, delta);
    }

    fn push_error(&mut self, message: String) {
        TurnCtx::push_error(self, message);
    }

    fn checkpoint(&mut self, keeper: &KeptHandle, offset: u64, state: &Value) -> Result<()> {
        self.flush_at(keeper, offset, state)
    }

    fn maybe_checkpoint(&mut self, keeper: &KeptHandle, offset: u64, state: &Value) {
        self.maybe_flush_at(keeper, offset, state);
    }

    fn flush_due(&self) -> BoxFuture<'static, ()> {
        TurnCtx::flush_due(self).boxed()
    }

    fn native_session(&mut self, id: &str) {
        self.set_native_session_id(id);
    }

    fn forget_native_session(&mut self) {
        self.native_session_id = None;
    }

    fn delivery(&self) -> DeliveryState {
        self.delivery_state()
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

    fn setup_failed(&mut self, kind: &'static str, error: &Error) {
        self.mark_setup_failure(kind, error);
    }

    fn native_retry_exhausted(&mut self) {
        self.mark_native_retry_exhausted();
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

    fn schedule_retry(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        self.schedule_orx_retry(explicit)
    }

    fn retry_remaining(&self) -> Option<Duration> {
        self.orx_retry_remaining()
    }

    fn context_usage(&mut self, usage: ContextUsage) {
        self.report_usage(usage);
    }

    fn cumulative_usage(
        &mut self,
        scope: &str,
        turn: &str,
        model: Option<&str>,
        total: TokenUsage,
        last: TokenUsage,
    ) {
        self.record_cumulative_usage(scope, turn, model, total, last);
    }

    fn plan_usage_changed(&mut self) {
        crate::local::usage::observed(&self.host, &self.harness, self.profile.as_deref());
    }

    fn usage_reset_at(&mut self, reset_at: i64) {
        self.mark_usage_reset_at(reset_at);
    }

    fn next_steer(&mut self) -> BoxFuture<'_, SteerMessage> {
        crate::local::harness::next_steer(&mut self.steering).boxed()
    }

    fn stop_steering(&mut self) {
        self.steering = None;
        self.host.release_steers(&self.session_id);
    }

    fn steer_pending(&self, steer: &str) -> bool {
        self.host.steer_pending(&self.session_id, steer)
    }

    fn release_steer(&mut self, steer: &str) {
        self.host.release_steer(&self.session_id, steer);
    }

    fn record_steer(&mut self, steer: &SteerMessage) {
        TurnCtx::record_steer(self, steer);
    }

    fn resolve_stale_prompts(&mut self) -> Result<()> {
        self.host.resolve_stale_prompts(&self.session_id, true)
    }

    fn clear_plan_reset(&mut self) -> Result<()> {
        Store::open()?.clear_chat_session_plan_reset(&self.session_id)?;
        self.plan_reset_pending = false;
        Ok(())
    }

    fn recovery_context(&self, agent: &str) -> Result<Option<String>> {
        crate::local::harness::native_recovery_context(self, agent)
    }

    fn blocking_question_answer(&self) -> Result<Option<&'static str>> {
        Ok(
            crate::local::swarm::is_swarm_member_session(&self.session_id)?
                .then_some(crate::local::swarm::SWARM_MEMBER_NO_BLOCKING_QUESTION),
        )
    }

    fn workspace(&self, skills_dir: Option<&'static str>) -> BoxFuture<'static, Result<Workspace>> {
        workspace(&self.project, &self.session_id, skills_dir)
    }
}

#[async_trait]
impl SessionEvents for ChatEvents {
    fn agent_env(
        &self,
        cmd: &mut tokio::process::Command,
        session_id: &str,
        harness: &str,
    ) -> Result<()> {
        super::set_chat_session_env(cmd, session_id, harness, self.0.up_port())
    }

    fn late_usage(&self, usage: LateUsage) -> Result<()> {
        let store = Store::open()?;
        match usage {
            LateUsage::Cumulative {
                execution,
                harness,
                usage,
            } => {
                if store.cumulative_counted(harness, &usage.scope, &usage.turn, &usage.total)? {
                    return Ok(());
                }
                store.begin_usage_execution(&execution, &execution, harness)?;
                store.record_cumulative_usage(
                    &execution,
                    harness,
                    &usage.scope,
                    &usage.turn,
                    usage.model.as_deref(),
                    &usage.total,
                    &usage.last,
                    &crate::store::Reports,
                )
            }
            LateUsage::Finalize { execution, outcome } => {
                store.finalize_turn_usage(&execution, outcome)
            }
            LateUsage::FinalizeAll { prefix, outcome } => {
                store.finalize_usage_turns(&prefix, outcome)
            }
        }
    }

    fn reroute(&self, key: &str, identity: &InvocationIdentity) -> Result<()> {
        Store::open()?.record_native_reroute(key, identity)
    }

    fn rerouted(&self, harness: &str, key: &str) -> Option<InvocationIdentity> {
        Store::open()
            .ok()?
            .native_invocation_identity(harness, key)
            .ok()?
    }

    async fn steer(&self, session_id: &str, text: String, shown: Option<OrxDisplay>) -> Result<()> {
        self.0
            .steer_message(
                session_id,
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

    async fn is_busy(&self, session_id: &str) -> bool {
        self.0.is_busy(session_id).await
    }

    fn resolve_zombie_prompt(&self, session_id: &str, prompt_id: &str) {
        self.0.resolve_zombie_prompt(session_id, prompt_id);
    }

    fn alphaxiv_signed_in(&self) -> bool {
        crate::alphaxiv::signed_in()
    }

    fn skills_fingerprint(&self, harness: &str) -> Option<u64> {
        crate::local::user_skills::fingerprint(harness)
    }
}
