mod account;
mod cards;
mod config;
mod events;
mod hooks;
mod turn;
mod usage;

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;

use super::acp::Turn;
use super::detect::{HarnessAuthState, HarnessInfo};
use super::options::{HarnessOptions, OptionChoice, PlanActivation};
use super::{
    Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction, TurnFailure,
    TurnOutcome, TurnResult,
};
use crate::acp::runtime::host::host;
use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome,
    PromptAnswer, SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use account::{agy_model_list, is_signed_out_message};
use cards::permission_choice;
pub(crate) use cards::{question_parts, question_shown_before};
use config::find_agy_working;
pub use config::{agy_candidates, find_agy};
pub use events::{normalize_tool, without_hook_notice};
pub use hooks::{approvals_path, stop_error_path};
use system::error::{anyhow, Result};
pub use turn::log_path;
use turn::{compact, run_turn};
pub use usage::invocation_sample_id;

const AGY_REINSTALL: &str =
    "Reinstall Antigravity CLI via curl -fsSL https://antigravity.google/cli/install.sh | bash";

pub struct Antigravity;

static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("antigravity"),
    name: Cow::Borrowed("Google Antigravity"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: false,
        requires_model: false,
        forks_at_message: false,
        fresh_branches: false,
    },
};

#[async_trait]
impl Agent for Antigravity {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        let snapshot = input.snapshot;
        let mut info = HarnessInfo::new(SPEC.id.as_ref(), SPEC.name.as_ref());
        super::detect::record_selected(
            &mut info,
            snapshot,
            "antigravity",
            find_agy,
            find_agy_working(),
        )
        .await;
        if snapshot && info.installed {
            return Some(info);
        }
        if info.installed && !info.install_broken {
            if let Some(bin) = info.bin_path.as_deref().map(Path::new) {
                match super::detect::timed_probe("antigravity", "models", agy_model_list(bin)).await
                {
                    Ok(models) => {
                        info.authenticated = true;
                        info.auth_state = HarnessAuthState::Ready;
                        info.auth_method = Some("oauth");
                        info.configured_model = system::config::home_dir()
                            .and_then(|home| {
                                super::detect::read_json(
                                    home.join(".gemini/antigravity-cli/settings.json"),
                                )
                            })
                            .and_then(|settings| settings["model"].as_str().map(str::to_owned));
                        info = info.with_models(models);
                    }
                    Err(error) => {
                        let message = error.to_string();
                        info.auth_state = if is_signed_out_message(&message) {
                            HarnessAuthState::NeedsLogin
                        } else {
                            HarnessAuthState::Unknown
                        };
                        info.models_failed = true;
                        info.agent_note = Some(message);
                    }
                }
            }
        }
        info.agent_ready = info.ready();
        if info.agent_ready {
            info.supports_steering = true;
            return Some(info);
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note(AGY_REINSTALL));
        } else if info.installed && info.agent_note.is_none() {
            info.agent_note = Some(
                "Sign in by running `agy` in your terminal, then re-check this agent.".to_string(),
            );
        } else if !info.installed {
            info.agent_note = Some(
                "Install Antigravity CLI with `curl -fsSL https://antigravity.google/cli/install.sh | bash`, then sign in with `agy`."
                    .to_string(),
            );
        }
        Some(info)
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let session_id = input.session_id.clone();
        let steering = sink.take_steering();
        let mut ctx = Turn {
            input,
            sink,
            steering,
            antigravity: true,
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
            text: super::synthesize_resume("plan", answer).0,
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
        host().adopt(adoption, events).await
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

    async fn one_shot(&self, _request: OneShot<'_>, _tools: bool) -> Result<OneShotReply> {
        Err(anyhow!("{} cannot run one-shot requests", SPEC.name))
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
}

#[async_trait]
impl Harness for Antigravity {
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

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    fn supports_compaction(&self) -> bool {
        SPEC.caps.compaction
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none().with_permission_choices(
            vec![
                OptionChoice::described(
                    "default",
                    "Ask for approval",
                    "Ask before changes; allow read-only planning",
                ),
                OptionChoice::described(
                    "bypass",
                    "Bypass permissions",
                    "Allow commands and skip tool confirmation prompts",
                ),
            ],
            "bypass",
            PlanActivation::Command,
        )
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

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(super::acp::SESSION_SKILLS_DIR)
    }
}
