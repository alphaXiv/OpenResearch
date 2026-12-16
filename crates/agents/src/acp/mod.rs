use std::borrow::Cow;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::api::{
    Agent, AgentCaps, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome,
    NativeOptions, OrxTools, PromptAnswer, SessionEvents, SessionRef, TurnInput, TurnSink,
    WirePrompt,
};
use crate::detect::HarnessInfo;
use crate::kit::{
    CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnFailure, TurnOutcome, TurnResult,
};
use system::error::{anyhow, Result};

mod account;
pub(crate) mod process;
pub(crate) mod spec;
pub(crate) mod turn;

use process::host::host;
use process::{advertised_models, current_model};
use spec::SESSION_SKILLS_DIR;
pub use spec::{approval_options, Definition};
use turn::{configure, run_turn, Turn};

pub use process::{stop_one_shots, test_connection, TestResult};
pub use spec::{
    catalog_definitions, definitions, executable_path, install_copies, presets,
    registered_definitions, remove, same_launch, save, telemetry_id, user_executable_path, Preset,
    COPIES,
};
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
                one_shot_honours_model: true,
                requires_model: false,
                forks_at_message: false,
                fresh_branches: true,
                service_tiers: false,
                plan_reset: false,
                spells_variants: false,
                context_suffix: false,
                flagship: None,
            },
            options: approval_options,
            session_skills_dir: SESSION_SKILLS_DIR,
            skill_shim: None,
            login: None,
            update: None,
            plan_provider: None,
            profile_prefix: None,
            model_maker: None,
            aliases: &[],
            sign_in_hosts: &[],
            wait_limit_secs: None,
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

    async fn adopt(
        &self,
        adoption: crate::kit::Adoption,
        events: Arc<dyn SessionEvents>,
    ) -> Result<()> {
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
