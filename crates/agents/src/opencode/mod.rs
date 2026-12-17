mod account;
mod driver;
mod process;
mod spec;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::contract::HarnessInfo;
use crate::contract::{
    Account, AgentSpec, CompactInput, DetectInput, Driver, EndReason, InterruptOutcome,
    SessionEvents, SessionRef, SkillPaths, TurnInput, TurnSink,
};
use crate::contract::{Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use crate::transcript::{PromptAnswer, WirePrompt};
pub use account::providers::{delete_found_provider, FoundProviderGone};
pub use account::{model_server, signin};
pub use driver::to_wire_part;
pub use process::{
    delete_opencode_sessions, free_port, host, opencode_has_session, opencode_relocation,
    opencode_session, prepare_database, prepare_opencode, provide_chat_sessions, resolve_binary,
    resolve_binary_at, user_binary, AgentStatus, OpenCodeRelocation, ResolvedBinary, IN_USE,
};
pub(crate) use process::{sweep_opencode, DatabaseLease};
use spec::SPEC;
pub use spec::{local_models, opencode_db, COPY};
use system::error::Result;

pub struct OpenCode;

#[async_trait]
impl Account for OpenCode {
    fn candidates(&self) -> Vec<PathBuf> {
        spec::opencode_candidates()
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(input).await
    }
}

#[async_trait]
impl Driver for OpenCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        driver::run(input, sink).await
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        driver::answer(session, prompt, answer).await
    }

    async fn interrupt(
        &self,
        session_id: &str,
        native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        driver::interrupt(session_id, native_session_id, steers).await
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        driver::compact(input, events).await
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
        driver::compact_ready(session_id, model, native_session_id).await
    }

    fn skills(&self) -> SkillPaths {
        SkillPaths::new(Some(spec::config_home()), vec![spec::native_skill_root()])
    }
}
