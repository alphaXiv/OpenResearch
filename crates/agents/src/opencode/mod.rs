mod account;
pub mod process;
mod spec;
mod turn;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use super::detect::HarnessInfo;
use super::options::HarnessOptions;
use super::{
    Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction, TurnFailure,
    TurnOutcome, TurnResult,
};
use crate::api::{
    Agent, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome, PromptAnswer,
    SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use crate::kit::Turn as Ctx;
pub use account::signin;
pub use process as host;
use process::host;
use spec::SPEC;
pub use spec::{delete_found_provider, is_found_provider_id, FoundProvider, FoundProviderGone};
use system::error::Result;
pub use turn::to_wire_part;

pub struct OpenCode;

#[async_trait]
impl Agent for OpenCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(input).await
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
        turn::answer(session, prompt, answer).await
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
        process::one_shot(request).await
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
        spec::options()
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(spec::config_home())
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        vec![spec::native_skill_root()]
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(spec::SESSION_SKILLS_DIR)
    }
}
