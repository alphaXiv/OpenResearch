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
use process::cursor_one_shot;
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
        if !answer.approve && answer.note.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Ok(ResumeAction::Nothing);
        }
        let note = answer.note.as_deref().filter(|s| !s.trim().is_empty());
        let (text, plan_mode) = if answer.approve {
            let mut text = "Implement the plan.".to_string();
            if let Some(note) = note {
                text.push_str(&format!("\n\nAdditional guidance: {note}"));
            }
            (text, false)
        } else {
            (crate::kit::synthesize_resume("plan", answer).0, true)
        };
        Ok(ResumeAction::SendMessage {
            text,
            mode: None,
            plan_mode: Some(plan_mode),
        })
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
