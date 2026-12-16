mod account;
mod process;
mod spec;
mod turn;

use std::path::PathBuf;

use async_trait::async_trait;

use crate::api::{
    Agent, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome, PromptAnswer,
    SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use crate::detect::HarnessInfo;
use crate::kit::Turn;
use crate::kit::{
    Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnFailure, TurnOutcome,
    TurnResult,
};
use crate::native_store::{self, NativeStore};
pub use account::CursorStatusError;
use process::cursor_one_shot;
pub use spec::COPY;
use spec::{find_cursor, SPEC};
use std::sync::Arc;
use system::error::{anyhow, Result};
use turn::run_turn;

pub struct Cursor;

#[async_trait]
impl Agent for Cursor {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    fn candidates(&self) -> Vec<PathBuf> {
        spec::cursor_candidates()
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(HarnessInfo::new(&*SPEC.id, &*SPEC.name), input.snapshot).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let mut ctx = Turn {
            input,
            sink,
            steering: None,
            harness: (),
        };
        run_turn(&mut ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.sink.delivery()))
    }

    async fn answer(
        &self,
        _session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        if prompt.kind != "plan" {
            return Ok(ResumeAction::Nothing);
        }
        Ok(crate::kit::plan_answer(answer))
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
        if adoption.resume_at.is_none() || adoption.state["per_turn"] != true {
            return Err(anyhow!("Cursor child has no turn checkpoint"));
        }
        Ok(())
    }

    async fn compact(
        &self,
        _input: CompactInput,
        _events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        Ok(CompactOutcome::Fallback)
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        if !tools {
            return Err(anyhow!("{} cannot run a request without tools", SPEC.name));
        }
        let bin = find_cursor().ok_or_else(|| anyhow!("{} is not installed", SPEC.name))?;
        let text = cursor_one_shot(&bin, request).await?;
        Ok(OneShotReply { text, usage: None })
    }

    async fn end_session(&self, _session_id: &str, _why: EndReason) {}

    async fn shutdown(&self) {}

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::cursor_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        vec![native_store::cursor_skills_dir()]
    }
}
