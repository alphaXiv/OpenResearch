mod account;
mod process;
mod spec;
mod turn;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::api::{
    Agent, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome, PromptAnswer,
    SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use crate::detect::HarnessInfo;
use crate::kit::{
    synthesize_resume, Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult,
};
use crate::native_store::{self, NativeStore};
pub use account::{codex_luna, consume_reset, AccountError, ResetOutcome};
use account::{detect, plugin_skills_dirs};
pub use process::host::host;
use process::{codex_exec_one_shot, codex_one_shot};
pub use process::{reroute_key, running_turn_model};
pub use spec::find_codex;
use spec::SPEC;
use system::error::{anyhow, Result};
use turn::{interrupt, reply_to_prompt, run_turn};

pub struct Codex;

#[async_trait]
impl Agent for Codex {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    fn candidates(&self) -> Vec<PathBuf> {
        spec::codex_candidates()
    }

    async fn read_plan(
        &self,
        account: &crate::usage::Reader,
        home: Option<PathBuf>,
    ) -> crate::usage::Read {
        let profile = account.profile.as_deref();
        account::read_plan(host(), profile, &account.bin, home.as_deref()).await
    }

    fn sign_in_sources(&self, profile: Option<&str>) -> Result<(Vec<PathBuf>, Vec<String>)> {
        account::sign_in_sources(profile)
    }

    fn profile_snapshot(&self, info: &mut HarnessInfo, profile: &str, pending: bool) {
        account::profile_snapshot(info, profile, pending);
    }

    async fn detect_profile(
        &self,
        base: &HarnessInfo,
        home: &std::path::Path,
        identity: crate::profiles::ProfileIdentity,
    ) -> HarnessInfo {
        account::detect_profile(base, home, identity).await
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

    fn start(&self, _events: Arc<dyn crate::api::HostEvents>) {
        host().start_reaper();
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

    fn extra_skill_targets(&self) -> Vec<(PathBuf, &'static str)> {
        vec![(
            native_store::codex_home(NativeStore::Legacy)
                .join("prompts")
                .join("orx.md"),
            crate::kit::CODEX_PROMPT,
        )]
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        plugin_skills_dirs()
    }
}
