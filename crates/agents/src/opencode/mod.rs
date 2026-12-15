mod account;
mod cards;
mod config;
mod events;
pub mod host;
mod one_shot;
mod review;
pub mod signin;
mod turn;
mod usage;

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use super::detect::{BinProbe, HarnessAuthState, HarnessInfo};
use super::options::{HarnessOptions, OptionChoice, PlanActivation};
use super::{
    Adoption, CompactOutcome, Harness, OneShot, OneShotReply, ResumeAction, TurnFailure,
    TurnOutcome, TurnResult,
};
use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome,
    PromptAnswer, SessionEvents, SessionRef, Steering, TurnInput, TurnSink, WirePrompt,
};
use crate::native_store::{self, NativeStore};
use crate::opencode::host::{find_opencode, host, Launch};
use cards::{plan_exit_transition, reply_inline};
pub use config::{delete_found_provider, is_found_provider_id, FoundProvider, FoundProviderGone};
use config::{
    found_providers, local_providers, opencode_providers, provider_enabled, snapshot_config,
};
pub use events::to_wire_part;
use one_shot::selected_generation_model;
use system::error::{anyhow, Result};

pub struct OpenCode;

impl OpenCode {
    async fn detect_at(&self, input: &DetectInput) -> Option<HarnessInfo> {
        let snapshot = input.snapshot;
        let mut info = HarnessInfo::new(self.id(), self.name());
        let mut config = Value::Null;
        if let Ok(discovered) = find_opencode() {
            if snapshot {
                info.record_bin(&discovered, BinProbe::Unknown);
                config = snapshot_config().0;
            } else {
                match super::detect::timed_probe(
                    "opencode",
                    "resolve",
                    crate::opencode::host::resolve_binary(),
                )
                .await
                {
                    Ok(binary) => {
                        info.record_bin(
                            &binary.path,
                            BinProbe::Answered(Some(binary.version.clone())),
                        );
                        return Some(account::detect(binary, info, input.offer_free_models).await);
                    }
                    Err(error)
                        if error
                            .downcast_ref::<crate::opencode::host::VersionCheckTimedOut>()
                            .is_some()
                            || error
                                .downcast_ref::<std::io::Error>()
                                .is_some_and(|e| !super::detect::is_broken_spawn_io(e)) =>
                    {
                        info.record_bin(&discovered, BinProbe::Unknown);
                        info.agent_note = Some(error.to_string());
                        info.found_providers = found_providers([], &Value::Null);
                        return Some(info);
                    }
                    Err(error) => info.record_bin(&discovered, BinProbe::Broken(error.to_string())),
                }
            }
        }
        let providers: Vec<_> = opencode_providers()
            .into_iter()
            .filter(|id| provider_enabled(&config, id))
            .collect();
        if !providers.is_empty() {
            info.authenticated = true;
            info.auth_method = Some("oauth");
            info.account = Some(providers.join(", "));
        }
        const PROVIDER_KEYS: &[(&str, &str)] = &[
            ("anthropic", "ANTHROPIC_API_KEY"),
            ("openai", "OPENAI_API_KEY"),
            ("openrouter", "OPENROUTER_API_KEY"),
            ("google", "GEMINI_API_KEY"),
            ("google", "GOOGLE_API_KEY"),
            ("groq", "GROQ_API_KEY"),
            ("xai", "XAI_API_KEY"),
            ("deepseek", "DEEPSEEK_API_KEY"),
        ];
        if !info.authenticated
            && (crate::local_models::configures_remote()
                || PROVIDER_KEYS.iter().any(|(id, key)| {
                    provider_enabled(&config, id) && super::detect::api_key(key).is_some()
                }))
        {
            info.authenticated = true;
            info.auth_method = Some("apiKey");
        }
        if !info.authenticated && !local_providers(&config).is_empty() {
            info.auth_method = Some("local");
        }
        if info.install_broken {
            info.agent_note = Some(info.broken_note("Reinstall it"));
        } else if !info.installed {
            info.agent_note = Some(
                "Install OpenCode, then configure a local model or sign in with `opencode auth login`."
                    .to_string(),
            );
        }
        if info.authenticated {
            info.auth_state = HarnessAuthState::Ready;
        }
        if let Err(error) = crate::local_models::read() {
            info.agent_note = Some(error.to_string());
        }
        info.found_providers = found_providers([], &Value::Null);
        Some(info)
    }
}

static SPEC: AgentSpec = AgentSpec {
    id: Cow::Borrowed("opencode"),
    name: Cow::Borrowed("OpenCode"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        forks_at_message: false,
        requires_model: true,
        fresh_branches: false,
    },
};

#[async_trait]
impl Agent for OpenCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        self.detect_at(input).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let steering = sink.take_steering();
        let mut ctx = Ctx {
            input,
            sink,
            steering,
        };
        run_turn(&mut ctx)
            .await
            .map(|()| TurnOutcome::Completed)
            .map_err(|error| TurnFailure::adapter(error, ctx.sink.delivery()))
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        if let Some(plan_mode) = plan_exit_transition(prompt, answer) {
            session.events.set_plan_mode(plan_mode).await?;
            if let Err(err) = reply_inline(session, prompt, answer).await {
                let _ = session.events.set_plan_mode(true).await;
                return Err(err);
            }
            return Ok(ResumeAction::Handled { plan_mode: None });
        }
        reply_inline(session, prompt, answer).await?;
        Ok(ResumeAction::Handled { plan_mode: None })
    }

    async fn interrupt(
        &self,
        session_id: &str,
        native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        match native_session_id {
            Some(native_id) => host().interrupt(session_id, native_id, steers).await,
            None => InterruptOutcome::default(),
        }
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        let Some(native_id) = input.native_session_id.as_deref() else {
            return Ok(CompactOutcome::Fallback);
        };
        let launch = Launch {
            project_id: input.project_id.clone(),
            events,
            tools: input.tools.clone(),
            permission_mode: input.permission_mode,
        };
        host()
            .compact(
                &launch,
                &input.session_id,
                native_id,
                input.model.as_deref(),
            )
            .await?;
        Ok(CompactOutcome::Native)
    }

    async fn one_shot(&self, request: OneShot<'_>, _tools: bool) -> Result<OneShotReply> {
        let _in_use = super::managed::OPENCODE_IN_USE.read().await;
        let model = selected_generation_model(request.model)?.to_owned();
        let binary = crate::opencode::host::resolve_binary().await?;
        let message = format!("{}\n\n{}", request.system, request.prompt);
        let text =
            one_shot::generate(binary, Some(model.clone()), message, request.timeout).await?;
        if text.trim().is_empty() {
            return Err(anyhow!("{model} answered with no text"));
        }
        Ok(OneShotReply { text, usage: None })
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().kill_session(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    async fn compact_ready(
        &self,
        session_id: &str,
        model: Option<&str>,
        native_session_id: Option<&str>,
    ) -> Result<()> {
        if model.is_none_or(|model| model.trim().is_empty())
            && (native_session_id.is_none() || host().resident_model(session_id).await.is_none())
        {
            return Err(anyhow!(
                "Select an OpenCode model before compacting this chat"
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl Harness for OpenCode {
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

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, false).await?.text)
    }

    fn runs_without_tools(&self) -> bool {
        SPEC.caps.one_shot_without_tools
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        Agent::one_shot(self, request, false).await
    }

    fn supports_resume(&self) -> bool {
        SPEC.caps.resume
    }

    fn supports_steering(&self) -> bool {
        SPEC.caps.steering
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none().with_permission_choices(
            vec![
                OptionChoice::described("manual", "Manual", "Always ask before making changes"),
                OptionChoice::described(
                    "auto",
                    "Auto",
                    "Uses the same model to review each command, and asks you when unsure",
                ),
                OptionChoice::described(
                    "auto-approve",
                    "Full access",
                    "Approve every request without asking, except actions you have denied",
                ),
            ],
            "auto-approve",
            PlanActivation::Command,
        )
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(super::xdg_config_home().join("opencode"))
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
        Some(".opencode/skills")
    }
}

pub async fn install_shim() -> Result<()> {
    let target = OpenCode
        .skill_target()
        .ok_or_else(|| anyhow!("OpenCode has no skill folder"))?;
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&target, super::CLAUDE_SKILL).await?;
    Ok(())
}

struct Ctx<'a> {
    input: TurnInput,
    sink: &'a mut dyn TurnSink,
    steering: Option<Steering>,
}

impl std::ops::Deref for Ctx<'_> {
    type Target = TurnInput;

    fn deref(&self) -> &TurnInput {
        &self.input
    }
}

impl std::ops::DerefMut for Ctx<'_> {
    fn deref_mut(&mut self) -> &mut TurnInput {
        &mut self.input
    }
}

impl Ctx<'_> {
    fn launch(&self) -> Launch {
        Launch {
            project_id: self.input.project_id.clone(),
            events: self.input.events.clone(),
            tools: self.input.tools.clone(),
            permission_mode: self.input.permission_mode,
        }
    }

    fn checkpoint(
        &mut self,
        keeper: &remote::keep::KeptHandle,
        state: &impl serde::Serialize,
    ) -> Result<()> {
        let state = serde_json::to_value(state)?;
        self.sink.checkpoint(keeper, keeper.start(), &state)
    }

    fn persist_native_session_id(&mut self, id: &str) -> Result<()> {
        self.sink.persist_native_session(id)?;
        self.input.native_session_id = Some(id.to_string());
        Ok(())
    }
}

async fn run_turn(ctx: &mut Ctx<'_>) -> Result<()> {
    let _in_use = super::managed::OPENCODE_IN_USE.read().await;
    host().release_resume(&ctx.session_id).await;
    if let Some(resume) = ctx.resume.take() {
        return turn::resume_turn(ctx, resume).await;
    }
    ctx.sink.resolve_stale_prompts()?;

    let native_session = match ctx.native_session_id.clone() {
        Some(id) => tokio::task::spawn_blocking(move || native_store::opencode_session(&id))
            .await
            .map_err(|error| anyhow!("OpenCode session lookup failed: {error}"))??,
        None => None,
    };
    let store = native_session
        .as_ref()
        .map(|session| session.store)
        .unwrap_or(NativeStore::Isolated);
    if ctx.native_session_id.is_some() && native_session.is_none() {
        if let Some(recovery) = ctx.sink.recovery_context("OpenCode")? {
            ctx.text = format!("{recovery}\n\n{}", ctx.text);
        }
        ctx.native_session_id = None;
    }

    let binary = crate::opencode::host::resolve_binary().await?;
    let database = match native_session {
        Some(session) => session.path,
        None => native_store::prepare_opencode(store)?,
    };
    turn::run_turn(ctx, store, binary, database).await
}
