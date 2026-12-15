use std::borrow::Cow;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use super::options::OptionChoice;
use super::{
    CompactOutcome, Harness, HarnessAuthState, HarnessInfo, HarnessOptions, OneShot, OneShotReply,
    ResumeAction, TurnFailure, TurnOutcome, TurnResult,
};
use crate::acp::runtime::{host::host, Definition};
use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome,
    NativeOptions, OrxTools, PromptAnswer, SessionEvents, SessionRef, TurnInput, TurnSink,
    WirePrompt,
};
use system::error::{anyhow, Result};

mod auth;
mod cards;
mod config;
mod events;
pub mod runtime;
mod turn;
mod usage;

pub use config::{advertised_models, is_acp_auth_required};
use config::{conclusive_launch_failure, current_model};
use turn::{configure, run_turn};
pub use turn::{open_session, orx_mcp_servers, prompt_session, resumed_session, OpenSession, Turn};

pub const SESSION_SKILLS_DIR: &str = ".agents/skills";

static DISCOVERY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub fn approval_options() -> HarnessOptions {
    HarnessOptions {
        permission_modes: vec![
            OptionChoice::described("ask", "Ask", "Ask before actions that need approval"),
            OptionChoice::described(
                "auto-approve",
                "Full access",
                "Approve each request without asking, except ones that can only be allowed permanently",
            ),
        ],
        default_permission_mode: Some("ask".into()),
        ..HarnessOptions::none()
    }
}

pub struct Acp {
    launch: Definition,
    spec: AgentSpec,
}

impl Acp {
    pub fn new(launch: Definition) -> Self {
        let spec = AgentSpec {
            id: Cow::Owned(launch.id.clone()),
            name: Cow::Owned(launch.name.clone()),
            caps: AgentCaps {
                steering: false,
                resume: true,
                compaction: false,
                one_shot_without_tools: false,
                requires_model: false,
                forks_at_message: false,
                fresh_branches: true,
            },
        };
        Self { launch, spec }
    }

    fn detection(&self) -> HarnessInfo {
        let mut info = HarnessInfo::new(self.id(), self.name());
        info.bin_path = crate::acp::runtime::executable_path(&self.launch.executable)
            .map(|path| path.to_string_lossy().into_owned());
        info.installed = info.bin_path.is_some();
        info.managed = info
            .bin_path
            .as_deref()
            .is_some_and(|bin| super::managed::version_of(std::path::Path::new(bin)).is_some());
        if let Some(preset) = crate::acp::runtime::presets().into_iter().find(|preset| {
            preset.launch.id == self.launch.id
                || (std::path::Path::new(&self.launch.executable)
                    .file_name()
                    .is_some_and(|name| name == preset.launch.executable.as_str())
                    && self.launch.arguments == preset.launch.arguments)
        }) {
            info.setup_url = Some(preset.setup_url);
            info.needs_connection_adapter = preset.needs_connection_adapter;
            info.logo = Some(preset.launch.executable.clone());
            let native_installed = match preset.launch.executable.as_str() {
                "pi-acp" => crate::acp::runtime::executable_path("pi").is_some(),
                "zcode-acp-server" => {
                    crate::acp::runtime::executable_path("zcode").is_some()
                        || system::config::home_dir()
                            .is_some_and(|home| home.join("Applications/ZCode.app").is_dir())
                        || std::path::Path::new("/Applications/ZCode.app").is_dir()
                        || system::config::data_local_dir()
                            .is_some_and(|home| home.join("Programs/ZCode/ZCode.exe").is_file())
                }
                _ => false,
            };
            info.adapter_missing = !info.installed && native_installed;
            info.installed |= native_installed;
        }
        info
    }
}

#[async_trait]
impl Agent for Acp {
    fn spec(&self) -> &AgentSpec {
        &self.spec
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        if input.snapshot {
            return Some(self.detection());
        }
        super::managed::select(&self.launch.id).await;
        let mut info = self.detection();
        if info.adapter_missing {
            auth::detect(&self.launch, &mut info).await;
            return Some(info);
        }
        if !info.installed && info.setup_url.is_some() {
            return Some(info);
        }
        let _discovery = DISCOVERY_SLOTS.acquire().await.ok()?;
        match crate::acp::runtime::test_connection(&self.launch).await {
            Ok(connection) => {
                info.installed = true;
                info.agent_ready = true;
                info.version = info
                    .bin_path
                    .as_deref()
                    .and_then(|bin| super::managed::version_of(std::path::Path::new(bin)))
                    .map(|version| version.to_string())
                    .or_else(|| connection.agent_info["version"].as_str().map(str::to_owned));
                auth::detect(&self.launch, &mut info).await;
                match crate::acp::runtime::discover_models(&self.launch).await {
                    Ok(configuration) => {
                        info.configured_model = current_model(&configuration).map(str::to_owned);
                        let models = advertised_models(&configuration);
                        if !models.is_empty() {
                            info.models = models;
                        }
                    }
                    Err(error) if is_acp_auth_required(&error) => {
                        info.agent_ready = false;
                        info.auth_state = HarnessAuthState::NeedsLogin;
                        info.agent_note = Some(error.to_string());
                    }
                    Err(error) => {
                        info.models_failed = true;
                        if info.agent_ready {
                            info.agent_note = Some(format!("Could not load agent models: {error}"));
                        }
                    }
                }
            }
            Err(error) => {
                if is_acp_auth_required(&error) {
                    info.auth_state = HarnessAuthState::NeedsLogin;
                } else if conclusive_launch_failure(&error) {
                    info.install_broken = true;
                }
                info.agent_note = Some(error.to_string());
            }
        }
        Some(info)
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let session_id = input.session_id.clone();
        let steering = sink.take_steering();
        let mut turn = Turn {
            input,
            sink,
            steering,
            antigravity: false,
        };
        match run_turn(&mut turn, &self.launch).await {
            Ok(()) => Ok(TurnOutcome::Completed),
            Err(error) => {
                host().stop(&session_id).await;
                Err(TurnFailure::adapter(error, turn.sink.delivery()))
            }
        }
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        let id = prompt
            .native_id
            .as_deref()
            .ok_or_else(|| anyhow!("This approval is no longer pending"))?;
        let [selected] = answer.answers.as_slice() else {
            return Err(anyhow!("Select an agent permission option"));
        };
        host().answer(&session.session_id, id, selected).await?;
        Ok(ResumeAction::Handled { plan_mode: None })
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        host().stop_and_settle_steers(session_id, steers).await
    }

    async fn adopt(&self, adoption: super::Adoption, events: Arc<dyn SessionEvents>) -> Result<()> {
        host().adopt(adoption, events).await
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
            return Err(anyhow!(
                "{} cannot run a request without tools",
                self.launch.name
            ));
        }
        Ok(OneShotReply {
            text: crate::acp::runtime::one_shot(&self.launch, request).await?,
            usage: None,
        })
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

    fn native_options(&self, configuration: &Value) -> Option<NativeOptions> {
        Some(NativeOptions {
            model: current_model(configuration).map(str::to_owned),
            models: advertised_models(configuration),
        })
    }

    fn missing_prompt(&self) -> Result<()> {
        Err(anyhow!(
            "This agent permission request is no longer pending"
        ))
    }

    async fn configure(
        &self,
        session: &SessionRef,
        tools: OrxTools,
        option_id: &str,
        value: &str,
    ) -> Result<()> {
        configure(&self.launch, session, tools, option_id, value).await
    }
}

#[async_trait]
impl Harness for Acp {
    fn id(&self) -> &str {
        &self.launch.id
    }
    fn name(&self) -> &str {
        &self.launch.name
    }
    fn supports_chat(&self) -> bool {
        true
    }

    fn agent(&self) -> Option<&dyn Agent> {
        Some(self)
    }

    fn options(&self) -> HarnessOptions {
        approval_options()
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        Some(SESSION_SKILLS_DIR)
    }

    fn supports_resume(&self) -> bool {
        self.spec.caps.resume
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(Agent::one_shot(self, request, true).await?.text)
    }
}
