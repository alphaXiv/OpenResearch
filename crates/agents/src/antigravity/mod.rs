mod account;
mod driver;
mod spec;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::acp::process::host::host;
use crate::contract::HarnessInfo;
use crate::contract::{
    Account, AgentSpec, CompactInput, DetectInput, Driver, EndReason, InterruptOutcome,
    SessionEvents, SessionRef, SkillPaths, TurnHost, TurnInput,
};
use crate::contract::{Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use crate::transcript::{PromptAnswer, WirePrompt};
pub use driver::{invocation_sample_id, normalize_tool, without_hook_notice};
use spec::SPEC;
pub use spec::{approvals_path, stop_error_path, COPY};
use system::error::{anyhow, Result};

pub struct Antigravity;

#[async_trait]
impl Account for Antigravity {
    fn candidates(&self) -> Vec<PathBuf> {
        spec::agy_candidates()
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(
            HarnessInfo::new(SPEC.id.as_ref(), SPEC.name.as_ref()),
            input.snapshot,
        )
        .await
    }
}

#[async_trait]
impl Driver for Antigravity {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnHost) -> TurnResult {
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
        _native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        host().stop_and_settle_steers(session_id, steers).await
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        driver::adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        driver::compact(input, events).await
    }

    async fn one_shot(&self, _request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        Err(if tools {
            anyhow!("{} cannot run one-shot requests", SPEC.name)
        } else {
            anyhow!("{} cannot run a request without tools", SPEC.name)
        })
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().stop(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    async fn stop_idle(&self, session_id: &str) -> Result<()> {
        host().stop(session_id).await;
        Ok(())
    }

    fn skills(&self) -> SkillPaths {
        SkillPaths::new(spec::config_home(), spec::native_skill_roots())
    }
}
