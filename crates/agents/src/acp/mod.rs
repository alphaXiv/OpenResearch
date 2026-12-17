use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::accounts::installs::Copies;
use crate::contract::HarnessInfo;
use crate::contract::{
    Account, AgentSpec, CompactInput, DetectInput, Driver, EndReason, InterruptOutcome,
    NativeConfig, NativeOptions, OrxTools, SessionEvents, SessionRef, SkillPaths, TurnInput,
    TurnSink,
};
use crate::contract::{CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use crate::transcript::{PromptAnswer, WirePrompt};
use system::error::{anyhow, Result};

mod account;
pub(crate) mod driver;
pub(crate) mod process;
pub(crate) mod spec;

use driver::configure;
use process::host::host;
pub use spec::{approval_options, Definition};

pub use process::{stop_one_shots, test_connection, TestResult};
pub use spec::{
    catalog_definitions, definitions, executable_path, presets, registered_definitions, remove,
    same_launch, save, save_key, telemetry_id, user_executable_path, Preset, COPIES,
};
pub struct Acp {
    launch: Definition,
    spec: AgentSpec,
    copies: Copies,
}

impl Acp {
    pub fn new(launch: Definition, copies: Copies) -> Self {
        Self {
            spec: spec::agent_spec(&launch),
            launch,
            copies,
        }
    }
}

#[async_trait]
impl Account for Acp {
    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect(&self.launch, input.snapshot, self.copies).await
    }
}

#[async_trait]
impl Driver for Acp {
    fn spec(&self) -> &AgentSpec {
        &self.spec
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnSink) -> TurnResult {
        driver::run(input, sink, &self.spec, &self.launch, self.copies).await
    }

    async fn answer(
        &self,
        session: &SessionRef,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        driver::answer(session, prompt, answer).await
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
        adoption: crate::contract::Adoption,
        events: Arc<dyn SessionEvents>,
    ) -> Result<()> {
        host().adopt(adoption, events, None, self.copies).await
    }

    async fn compact(
        &self,
        _input: CompactInput,
        _events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        Ok(CompactOutcome::Fallback)
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        process::one_shot(&self.launch, request, tools, self.copies).await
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

    fn skills(&self) -> SkillPaths {
        SkillPaths::new(None, Vec::new())
    }

    fn native_config(&self) -> Option<&dyn NativeConfig> {
        Some(self)
    }
}

#[async_trait]
impl NativeConfig for Acp {
    fn options(&self, configuration: &Value) -> NativeOptions {
        process::native_options(configuration)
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
        configure(&self.launch, self.copies, session, tools, option_id, value).await
    }
}
