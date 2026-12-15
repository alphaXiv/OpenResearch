use std::borrow::Cow;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use super::{
    CompactOutcome, Harness, HarnessInfo, HarnessOptions, OneShot, OneShotReply, ResumeAction,
    TurnFailure, TurnOutcome, TurnResult,
};
use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome,
    NativeOptions, OrxTools, PromptAnswer, SessionEvents, SessionRef, TurnInput, TurnSink,
    WirePrompt,
};
use system::error::{anyhow, Result};

mod account;
pub(crate) mod process;
pub(crate) mod spec;
pub(crate) mod turn;

use process::host::host;
use process::{advertised_models, current_model};
pub use spec::approval_options;
use spec::{Definition, SESSION_SKILLS_DIR};
use turn::{configure, run_turn, Turn};

pub mod runtime {
    pub use crate::acp::process::{stop_one_shots, test_connection, TestResult};
    pub use crate::acp::spec::{
        catalog_definitions, definitions, executable_path, presets, registered_definitions, remove,
        same_launch, save, telemetry_id, user_executable_path, Definition, Preset,
    };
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
}

#[async_trait]
impl Agent for Acp {
    fn spec(&self) -> &AgentSpec {
        &self.spec
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect(&self.launch, input.snapshot).await
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        let session_id = input.session_id.clone();
        let steering = sink.take_steering();
        let mut turn = Turn {
            input,
            sink,
            steering,
            harness: None,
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
        host().adopt(adoption, events, None).await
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
            text: process::one_shot(&self.launch, request).await?,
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
