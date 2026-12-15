mod account;
mod cards;
mod config;
mod events;
mod one_shot;
mod turn;
mod usage;

use std::path::PathBuf;

use async_trait::async_trait;

use super::detect::{nonempty_str, read_json, HarnessAuthState, HarnessInfo};
use super::options::{HarnessOptions, OptionChoice, PlanActivation};
use super::{
    Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction, TurnFailure,
    TurnOutcome, TurnResult,
};
use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome,
    PromptAnswer, SessionEvents, SessionRef, TurnInput, TurnSink, WirePrompt,
};
use crate::native_store::{self, NativeStore};
use account::cursor_spec_probes;
pub use account::CursorStatusError;
use config::{apply_auth, bundled_launch, cursor_configured_model, find_cursor_working};
pub use config::{cursor_candidates, find_cursor};
use one_shot::cursor_one_shot;
use std::sync::Arc;
use system::error::{anyhow, Result};
use turn::{run_turn, Turn};

const CURSOR_REINSTALL: &str = "Reinstall it from cursor.com/install";

pub struct Cursor;

impl Cursor {
    async fn detect_at(&self, snapshot: bool) -> Option<HarnessInfo> {
        let mut info = HarnessInfo::new(self.id(), self.name());
        let mut spec = None;
        if snapshot {
            super::detect::record_selected(
                &mut info,
                true,
                "cursor",
                find_cursor,
                find_cursor_working(),
            )
            .await;
        } else {
            let mut candidates: Option<Vec<PathBuf>> = None;
            let shim_pick = if super::managed::installed("cursor").is_some() {
                None
            } else {
                super::detect::remembered_bin("cursor")
                    .and_then(|b| bundled_launch(&b).map(|l| (b, l)))
                    .or_else(|| {
                        let discovered = cursor_candidates();
                        let pick = super::detect::selected_bin("cursor", discovered.clone())
                            .and_then(|b| bundled_launch(&b).map(|l| (b, l)))
                            .or_else(|| {
                                discovered
                                    .iter()
                                    .find_map(|c| bundled_launch(c).map(|l| (c.clone(), l)))
                            });
                        candidates = Some(discovered);
                        pick
                    })
            };
            let (selected, probes) = match shim_pick {
                Some((bin, launch)) => {
                    super::detect::remember_selected("cursor", &bin);
                    let probes = cursor_spec_probes(bin.clone()).await;
                    (
                        Some((bin, super::detect::BinProbe::Answered(launch.version))),
                        Some(probes),
                    )
                }
                None => {
                    super::detect::select_and_speculate(
                        "cursor",
                        candidates.unwrap_or_else(cursor_candidates),
                        None,
                        cursor_spec_probes,
                    )
                    .await
                }
            };
            if let Some((bin, probe)) = selected {
                info.record_bin(&bin, probe);
            }
            spec = probes;
        }
        let (status, models, details) = match spec {
            Some((status, models, details)) => (Some(status), models, details),
            None => (None, None, None),
        };
        if info.installed && !info.install_broken {
            apply_auth(&mut info, status.and_then(Result::ok));
            if info.auth_state == HarnessAuthState::Unknown {
                info.cursor_status_error = status.and_then(Result::err);
            }
        }

        info.agent_ready = info.ready();
        if info.agent_ready {
            if let Some(details) = details {
                info.account = nonempty_str(&details, "userEmail").or(info.account);
                info.plan = nonempty_str(&details, "subscriptionTier").or(info.plan);
            }
            if models.is_none() && !snapshot {
                info.models_failed = true;
                info.agent_note = Some(
                    "Could not load Cursor models. Re-check this agent or update Cursor."
                        .to_string(),
                );
            }
            let (models, default) = models.unwrap_or_default();
            info.configured_model =
                read_json(native_store::cursor_home(NativeStore::Legacy).join("cli-config.json"))
                    .as_ref()
                    .and_then(cursor_configured_model)
                    .or(default);
            info = info.with_models(models);
            info.catalog_empty = !snapshot && !info.models_failed && info.models.is_empty();
        } else if info.install_broken {
            info.agent_note = Some(info.broken_note(CURSOR_REINSTALL));
        } else if info.installed {
            info.agent_note = Some(if info.auth_state == HarnessAuthState::Unknown {
                "Could not check Cursor sign-in status. Re-check when connected.".to_string()
            } else {
                "Sign in with `agent login`, then re-check this agent.".to_string()
            });
        } else {
            info.agent_note = Some(
                "Install Cursor CLI with `curl https://cursor.com/install -fsS | bash`, then sign in with `agent login`."
                    .to_string(),
            );
        }
        Some(info)
    }
}

static SPEC: AgentSpec = AgentSpec {
    id: std::borrow::Cow::Borrowed("cursor"),
    name: std::borrow::Cow::Borrowed("Cursor"),
    caps: AgentCaps {
        steering: false,
        resume: true,
        compaction: true,
        one_shot_without_tools: false,
        forks_at_message: false,
        fresh_branches: false,
        requires_model: false,
    },
};

#[async_trait]
impl Agent for Cursor {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        self.detect_at(input.snapshot).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let mut ctx = Turn { input, sink };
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
            (super::synthesize_resume("plan", answer).0, true)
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
}

#[async_trait]
impl Harness for Cursor {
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

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    fn supports_compaction(&self) -> bool {
        SPEC.caps.compaction
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, true).await?.text)
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none().with_permission_choices(
            vec![
                OptionChoice::described("ask", "Ask", "Answer questions without changing files"),
                OptionChoice::described("auto", "Auto", "Allow commands unless explicitly denied"),
                OptionChoice::described(
                    "full-access",
                    "Full access",
                    "Allow commands and disable the sandbox",
                ),
            ],
            "auto",
            PlanActivation::Command,
        )
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(native_store::cursor_home(NativeStore::Legacy))
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        vec![native_store::cursor_skills_dir()]
    }

    fn skill_shim(&self) -> Option<&'static str> {
        Some(super::CLAUDE_SKILL)
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(".cursor/skills")
    }
}
