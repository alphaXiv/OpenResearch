mod account;
mod process;
mod spec;
mod turn;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use super::api::{
    Agent, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome, PromptAnswer,
    SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use super::detect::HarnessInfo;
use super::options::{HarnessOptions, OptionChoice, PlanActivation};
use super::{
    synthesize_resume, Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction,
    TurnResult,
};
use crate::native_store::{self, NativeStore};
pub use account::detect_profile;
pub(crate) use account::read_profile_auth;
pub use account::{codex_luna, consume_reset, read_plan, AccountError, ResetOutcome};
use account::{detect, plugin_skills_dirs};
use process::host::host;
use process::{codex_exec_one_shot, codex_one_shot};
pub use process::{host, reroute_key, running_turn_model};
pub use spec::find_codex;
pub(crate) use spec::{codex_candidates, provider_env_key};
use spec::{CODEX_REASONING_LEVELS, SESSION_SKILLS_DIR, SPEC};
use system::error::{anyhow, Result};
use turn::{interrupt, reply_to_prompt, run_turn};

pub struct Codex;

#[async_trait]
impl Agent for Codex {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        detect(input.snapshot).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        run_turn(input, sink).await
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        match prompt.kind.as_str() {
            "plan" => {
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
                    (synthesize_resume("plan", answer).0, true)
                };
                Ok(ResumeAction::SendMessage {
                    text,
                    mode: None,
                    plan_mode: Some(plan_mode),
                })
            }
            "question" if prompt.native_id.is_none() => {
                if !answer.approve {
                    return Ok(ResumeAction::Handled { plan_mode: None });
                }
                let (text, shown) = answer.as_written(answer.async_question_text(prompt)?);
                session.events.steer(text, shown).await?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            "permission" | "question" => {
                reply_to_prompt(session, prompt, answer).await?;
                Ok(ResumeAction::Handled { plan_mode: None })
            }
            other => Err(anyhow!("codex cannot reply to a `{other}` prompt")),
        }
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        _steers: &[String],
    ) -> InterruptOutcome {
        interrupt(session_id).await
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        if adoption.state["per_turn"] == true {
            return Err(anyhow!(
                "This Codex turn ran through `codex exec`, which OpenResearch no longer runs. Send the message again."
            ));
        }
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        turn::compact::run(input, events).await
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        let bin = find_codex().ok_or_else(|| anyhow!("{} is not installed", SPEC.name))?;
        if tools {
            let text = codex_one_shot(&bin, request).await?;
            Ok(OneShotReply { text, usage: None })
        } else {
            codex_exec_one_shot(&bin, request, true).await
        }
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().kill_session(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    fn start(&self, _events: Arc<dyn super::api::HostEvents>) {
        host().start_reaper();
    }
}

#[async_trait]
impl Harness for Codex {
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

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, true).await?.text)
    }

    fn runs_without_tools(&self) -> bool {
        SPEC.caps.one_shot_without_tools
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        Agent::one_shot(self, request, false).await
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none()
            .with_permission_choices(
                vec![
                    OptionChoice::described(
                        "ask",
                        "Ask for approval",
                        "Ask before commands that need elevated access",
                    ),
                    OptionChoice::described(
                        "approve-for-me",
                        "Approve for me",
                        "Codex reviews approval requests automatically",
                    ),
                    OptionChoice::described(
                        "full-access",
                        "Full access",
                        "Run without sandbox or approval prompts",
                    ),
                ],
                "approve-for-me",
                PlanActivation::Command,
            )
            .with_reasoning_levels(&CODEX_REASONING_LEVELS)
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::codex_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        [
            system::config::home_dir().map(|home| home.join(".agents/skills")),
            self.config_home().map(|home| home.join("skills")),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn skill_target(&self) -> Option<PathBuf> {
        Some(
            system::config::home_dir()?
                .join(".agents")
                .join("skills")
                .join("orx")
                .join("SKILL.md"),
        )
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn extra_skill_targets(&self) -> Vec<(PathBuf, &'static str)> {
        vec![(
            native_store::codex_home(NativeStore::Legacy)
                .join("prompts")
                .join("orx.md"),
            super::CODEX_PROMPT,
        )]
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(SESSION_SKILLS_DIR)
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        plugin_skills_dirs()
    }
}
