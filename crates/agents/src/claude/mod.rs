mod account;
mod process;
mod spec;
mod turn;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use super::detect::HarnessInfo;
use super::options::PermissionMode;
use super::Adoption;
use super::{
    CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnFailure, TurnOutcome, TurnResult,
};
use crate::api::{
    Agent, AgentSpec, BackgroundTasks, CompactInput, DetectInput, EndReason, HeldReply, HostEvents,
    InterruptOutcome, PromptAnswer, SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use crate::kit::Turn;
use crate::native_store::{self, NativeStore};
pub(crate) use account::apply_local_identity;
pub use account::{claude_default_model, read_plan};
pub use account::{detect_profile, login_eligible, overlay_auth};
pub use process::auth::{
    auth_barrier_sequence, auth_recovery_note, current_auth_state, login_eligible_state,
    parse_auth_status, AuthProbe,
};
pub use process::host::{host, AuthSnapshot};
pub(crate) use spec::claude_candidates;
pub(super) use spec::CLAUDE_CREDENTIAL_VARS;
use spec::SPEC;
pub use spec::{
    check_full_access, claude_permission_mode, full_access, uses_permission_bridge,
    write_mcp_config, FullAccess, RootBypassUnconfirmed,
};
pub use spec::{find_claude, profile_args, CLAUDE_ENTRYPOINT};
use system::error::Result;
pub use turn::cards::{
    question_prompt, should_synthesize_plan, synthesize_resume, SKIPPED_QUESTION_MESSAGE,
};

pub struct ClaudeCode;

#[async_trait]
impl Agent for ClaudeCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(HarnessInfo::new(&*SPEC.id, &*SPEC.name), input.snapshot).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let steering = sink.take_steering();
        let mut ctx = Turn {
            input,
            sink,
            steering,
            harness: (),
        };
        turn::run_turn(&mut ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.delivery_state()))
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        turn::cards::answer(session, prompt, answer).await
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        _steers: &[String],
    ) -> InterruptOutcome {
        host().interrupt_session(session_id).await;
        InterruptOutcome::default()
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

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        process::one_shot::one_shot(request, tools).await
    }

    async fn end_session(&self, session_id: &str, why: EndReason) {
        match why {
            EndReason::Deleted => host().forget_session(session_id).await,
            EndReason::Ended | EndReason::Moved => host().kill_session(session_id).await,
        }
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    fn start(&self, events: Arc<dyn HostEvents>) {
        host().start(events);
    }

    fn check_mode(&self, mode: PermissionMode) -> Result<()> {
        check_full_access(Some(mode))
    }

    async fn stop_idle(&self, session_id: &str) -> Result<()> {
        host().stop_idle(session_id).await
    }

    async fn held_reply(&self, session_id: &str) -> Option<Arc<dyn HeldReply>> {
        let live = host().live(session_id).await?;
        Some(live)
    }

    async fn background_tasks(&self) -> Vec<BackgroundTasks> {
        host().background_tasks().await
    }

    async fn stop_background(&self, session_id: &str, task_id: &str) -> Result<bool> {
        host().stop_task(session_id, task_id).await
    }

    async fn interrupt_background(&self, session_id: &str) -> bool {
        host().interrupt_background(session_id).await
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::claude_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        self.config_home()
            .map(|home| vec![home.join("skills")])
            .unwrap_or_default()
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        self.config_home()
            .map(|home| spec::installed_plugin_skills_dirs(&home))
            .unwrap_or_default()
    }
}
