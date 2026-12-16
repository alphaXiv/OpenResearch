mod account;
mod spec;
mod turn;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::acp::process::host::host;
use crate::api::{
    Agent, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome, PromptAnswer,
    SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use crate::detect::HarnessInfo;
use crate::kit::{
    Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnFailure, TurnOutcome,
    TurnResult,
};
pub use spec::{approvals_path, stop_error_path};
use spec::{log_path, SPEC};
use system::error::{anyhow, Result};
use turn::{compact, permission_choice, run_turn, Turn, DIALECT};
pub use turn::{invocation_sample_id, normalize_tool, without_hook_notice};

pub struct Antigravity;

#[async_trait]
impl Agent for Antigravity {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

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

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let session_id = input.session_id.clone();
        let steering = sink.take_steering();
        let mut ctx = Turn {
            input,
            sink,
            steering,
            harness: Some(&DIALECT),
        };
        let mut prompted = false;
        match run_turn(&mut ctx, &mut prompted).await {
            Ok(()) => Ok(TurnOutcome::Completed),
            Err(error) => {
                host().stop(&session_id).await;
                if !prompted && !remote::keep::handing_off() {
                    ctx.sink.release_steers();
                }
                Err(TurnFailure::adapter(error, ctx.sink.delivery()))
            }
        }
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        if prompt.kind == "permission" {
            let id = prompt
                .native_id
                .as_deref()
                .ok_or_else(|| anyhow!("This approval is no longer pending"))?;
            let selected = match answer.answers.as_slice() {
                [selected] => selected.clone(),
                _ => permission_choice(prompt, answer.approve)
                    .ok_or_else(|| anyhow!("Select an agent permission option"))?,
            };
            host().answer(&session.session_id, id, &selected).await?;
            return Ok(ResumeAction::Handled { plan_mode: None });
        }
        if prompt.kind == "question" {
            if answer.approve {
                let (text, shown) = answer.as_written(answer.async_question_text(prompt)?);
                session.events.steer(text, shown).await?;
            }
            return Ok(ResumeAction::Handled { plan_mode: None });
        }
        if prompt.kind != "plan" {
            return Ok(ResumeAction::Nothing);
        }
        if !answer.approve && answer.note.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Ok(ResumeAction::Nothing);
        }
        Ok(ResumeAction::SendMessage {
            text: crate::kit::synthesize_resume("plan", answer).0,
            mode: None,
            plan_mode: Some(!answer.approve),
        })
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
        let log = log_path(&adoption.session_id);
        host().adopt(adoption, events, Some(&log)).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        let native_id = input
            .native_session_id
            .clone()
            .ok_or_else(|| anyhow!("This Antigravity chat has no saved conversation to compact"))?;
        let result = compact(&input, events, &native_id).await;
        if result.is_err() {
            host().stop(&input.session_id).await;
        }
        result.map(|()| CompactOutcome::Native)
    }

    async fn one_shot(&self, _request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        if tools {
            Err(anyhow!("{} cannot run one-shot requests", SPEC.name))
        } else {
            Err(anyhow!("{} cannot run a request without tools", SPEC.name))
        }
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

    fn config_home(&self) -> Option<PathBuf> {
        Some(
            system::config::home_dir()?
                .join(".gemini")
                .join("antigravity-cli"),
        )
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        self.config_home()
            .map(|home| vec![home.join("skills")])
            .unwrap_or_default()
    }
}
