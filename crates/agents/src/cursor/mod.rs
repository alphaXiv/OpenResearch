mod account;
mod driver;
mod process;
mod spec;

use std::path::PathBuf;

use async_trait::async_trait;

use crate::contract::HarnessInfo;
use crate::contract::{
    Account, AgentSpec, CompactInput, DetectInput, Driver, EndReason, InterruptOutcome,
    SessionEvents, SessionRef, SkillPaths, TurnInput, TurnSink,
};
use crate::contract::{Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use crate::native_store::NativeStore;
use crate::transcript::{PromptAnswer, WirePrompt};
pub use account::CursorStatusError;
pub(crate) use process::isolated_session_files;
pub use spec::COPY;
use spec::{cursor_home, cursor_skills_dir, SPEC};
use std::sync::Arc;
use system::error::Result;

pub struct Cursor;

#[async_trait]
impl Account for Cursor {
    fn candidates(&self) -> Vec<PathBuf> {
        spec::cursor_candidates()
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(HarnessInfo::new(&*SPEC.id, &*SPEC.name), input.snapshot).await
    }
}

#[async_trait]
impl Driver for Cursor {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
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

    async fn adopt(&self, adoption: Adoption, _events: Arc<dyn SessionEvents>) -> Result<()> {
        process::adopt(&adoption)
    }

    async fn compact(
        &self,
        _input: CompactInput,
        _events: Arc<dyn SessionEvents>,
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
