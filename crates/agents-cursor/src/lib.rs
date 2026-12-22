mod account;
mod driver;
mod install;
mod process;

use std::path::PathBuf;

use async_trait::async_trait;

pub use account::CursorStatusError;
use agents_contract::transcript::{PromptAnswer, WirePrompt};
use agents_contract::HarnessInfo;
use agents_contract::{
    Account, AgentSpec, CompactInput, DetectInput, Driver, EndReason, InterruptOutcome,
    SessionHost, SessionRef, SkillPaths, TurnHost, TurnInput,
};
use agents_contract::{Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use agents_shared::native_store::NativeStore;
pub use driver::proposed_plan;
pub use process::isolated_session_files;
pub use process::native::COPY;
use process::native::{cursor_home, cursor_skills_dir, SPEC};
use std::sync::Arc;
use system::error::Result;

pub struct Cursor;

#[async_trait]
impl Account for Cursor {
    fn candidates(&self) -> Vec<PathBuf> {
        process::native::cursor_candidates()
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(
            HarnessInfo::new(SPEC.id.clone(), &*SPEC.name),
            input.snapshot,
        )
        .await
    }
}

#[async_trait]
impl Driver for Cursor {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnHost) -> TurnResult {
        driver::run(input, sink).await
    }

    async fn answer(
        &self,
        _session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        Ok(driver::answer(prompt, answer))
    }

    async fn interrupt(
        &self,
        _session_id: &str,
        _native_session_id: Option<&str>,
        _steers: &[String],
    ) -> InterruptOutcome {
        InterruptOutcome::default()
    }

    async fn adopt(&self, adoption: Adoption, _events: Arc<dyn SessionHost>) -> Result<()> {
        process::adopt(&adoption)
    }

    async fn compact(
        &self,
        _input: CompactInput,
        _events: Arc<dyn SessionHost>,
    ) -> Result<CompactOutcome> {
        Ok(CompactOutcome::Fallback)
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        process::one_shot(request, tools).await
    }

    async fn end_session(&self, _session_id: &str, _why: EndReason) {}

    async fn shutdown(&self) {}

    fn skills(&self) -> SkillPaths {
        SkillPaths::new(
            Some(cursor_home(NativeStore::Legacy)),
            vec![cursor_skills_dir()],
        )
    }
}
