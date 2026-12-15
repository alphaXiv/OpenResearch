mod account;
mod cards;
mod config;
mod events;
pub mod host;
mod one_shot;
mod review;
pub mod signin;
mod turn;
mod usage;

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use super::detect::HarnessInfo;
use super::options::{HarnessOptions, OptionChoice, PlanActivation};
use super::{
    Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction, TurnFailure,
    TurnOutcome, TurnResult,
};
use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome,
    PromptAnswer, SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use crate::kit::Turn as Ctx;
use crate::opencode::host::host;
use cards::{plan_exit_transition, reply_inline};
pub use config::{delete_found_provider, is_found_provider_id, FoundProvider, FoundProviderGone};
pub use events::to_wire_part;
use one_shot::selected_generation_model;
use system::error::{anyhow, Result};

pub struct OpenCode;

static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("opencode"),
    name: Cow::Borrowed("OpenCode"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        forks_at_message: false,
        requires_model: true,
        fresh_branches: false,
    },
};

#[async_trait]
impl Agent for OpenCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        self.detect_at(input).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let steering = sink.take_steering();
        let mut ctx = Ctx {
            input,
            sink,
            steering,
            harness: (),
        };
        turn::run_turn(&mut ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.sink.delivery()))
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        if let Some(plan_mode) = plan_exit_transition(prompt, answer) {
            session.events.set_plan_mode(plan_mode).await?;
            if let Err(err) = reply_inline(session, prompt, answer).await {
                let _ = session.events.set_plan_mode(true).await;
                return Err(err);
            }
            return Ok(ResumeAction::Handled { plan_mode: None });
        }
        reply_inline(session, prompt, answer).await?;
        Ok(ResumeAction::Handled { plan_mode: None })
    }

    async fn interrupt(
        &self,
        session_id: &str,
        native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        match native_session_id {
            Some(native_id) => host().interrupt(session_id, native_id, steers).await,
            None => InterruptOutcome::default(),
        }
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        turn::compact(input, events).await
    }

    async fn one_shot(&self, request: OneShot<'_>, _tools: bool) -> Result<OneShotReply> {
        let _in_use = super::managed::OPENCODE_IN_USE.read().await;
        let model = selected_generation_model(request.model)?.to_owned();
        let binary = crate::opencode::host::resolve_binary().await?;
        let message = format!("{}\n\n{}", request.system, request.prompt);
        let text =
            one_shot::generate(binary, Some(model.clone()), message, request.timeout).await?;
        if text.trim().is_empty() {
            return Err(anyhow!("{model} answered with no text"));
        }
        Ok(OneShotReply { text, usage: None })
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().kill_session(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    async fn compact_ready(
        &self,
        session_id: &str,
        model: Option<&str>,
        native_session_id: Option<&str>,
    ) -> Result<()> {
        turn::compact_ready(session_id, model, native_session_id).await
    }
}

#[async_trait]
impl Harness for OpenCode {
    fn id(&self) -> &'static str {
        &SPEC.id
    }

    fn name(&self) -> &'static str {
        &SPEC.name
    }

    fn supports_chat(&self) -> bool {
        true
    }

    fn agent(&self) -> Option<&dyn Agent> {
        Some(self)
    }

    fn supports_compaction(&self) -> bool {
        SPEC.caps.compaction
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, false).await?.text)
    }

    fn runs_without_tools(&self) -> bool {
        SPEC.caps.one_shot_without_tools
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        Agent::one_shot(self, request, false).await
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none().with_permission_choices(
            vec![
                OptionChoice::described("manual", "Manual", "Always ask before making changes"),
                OptionChoice::described(
                    "auto",
                    "Auto",
                    "Uses the same model to review each command, and asks you when unsure",
                ),
                OptionChoice::described(
                    "auto-approve",
                    "Full access",
                    "Approve every request without asking, except actions you have denied",
                ),
            ],
            "auto-approve",
            PlanActivation::Command,
        )
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(super::xdg_config_home().join("opencode"))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        self.config_home()
            .map(|home| vec![home.join("skills")])
            .unwrap_or_default()
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(".opencode/skills")
    }
}

pub async fn install_shim() -> Result<()> {
    let target = OpenCode
        .skill_target()
        .ok_or_else(|| anyhow!("OpenCode has no skill folder"))?;
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&target, super::CLAUDE_SKILL).await?;
    Ok(())
}
