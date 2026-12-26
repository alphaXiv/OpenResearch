mod account;
mod driver;
mod install;
mod process;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use agents_acp::process::host::host;
use agents_contract::transcript::{PromptAnswer, WirePrompt};
use agents_contract::HarnessInfo;
use agents_contract::{
    Account, AgentSpec, Background, CompactInput, DetectInput, Driver, EndReason, InterruptOutcome,
    SessionHost, SessionRef, SkillPaths, TurnHost, TurnInput,
};
use agents_contract::{Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
pub use driver::{invocation_sample_id, normalize_tool, proposed_plan, without_hook_notice};
use process::SPEC;
pub use process::{approvals_path, stop_error_path, COPY};
use system::error::{anyhow, Result};

pub struct Antigravity;

#[async_trait]
impl Account for Antigravity {
    fn candidates(&self) -> Vec<PathBuf> {
        process::agy_candidates()
    }

    async fn read_plan(
        &self,
        account: &agents_contract::usage::Reader,
        _home: Option<PathBuf>,
    ) -> agents_contract::usage::Read {
        account::read_plan(&account.bin).await
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(
            HarnessInfo::new(SPEC.id.clone(), SPEC.name.as_ref()),
            input.snapshot,
        )
        .await
    }

    fn login_completed(&self) -> Option<fn(&str) -> bool> {
        Some(|output| output.contains("Antigravity CLI") && output.contains("for shortcuts"))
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

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionHost>) -> Result<()> {
        driver::adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionHost>,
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
        SkillPaths::new(process::config_home(), process::native_skill_roots())
    }

    fn background(&self) -> Option<&dyn Background> {
        Some(host().as_ref())
    }
}
