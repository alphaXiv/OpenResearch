use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use agents_contract::transcript::{PromptAnswer, WirePrompt};
use agents_contract::HarnessInfo;
use agents_contract::{
    Account, AgentSpec, Background, CompactInput, DetectInput, Driver, EndReason, InterruptOutcome,
    NativeConfig, NativeOptions, OrxTools, SessionHost, SessionRef, SkillPaths, TurnHost,
    TurnInput,
};
use agents_contract::{CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use agents_shared::accounts::installs::Copies;
use system::error::{anyhow, Result};

mod account;
pub mod driver;
mod install;
pub mod process;
mod state;

use driver::configure;
use process::host::host;
pub use process::native::Definition;

pub use process::native::{
    catalog_definitions, definitions, executable_path, harness, presets, registered_definitions,
    remove, same_launch, save, save_key, telemetry_id, user_executable_path, Preset, COPIES, SPEC,
};
pub use process::{stop_one_shots, test_connection, TestResult};
pub use state::{definition, start, SessionState};
pub struct Acp {
    launch: Definition,
    spec: AgentSpec,
    copies: Copies,
}

impl Acp {
    pub fn new(launch: Definition, copies: Copies) -> Result<Self> {
        Ok(Self {
            spec: process::native::agent_spec(&launch)?,
            launch,
            copies,
        })
    }
}

#[async_trait]
impl Account for Acp {
    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect(&self.spec.id, &self.launch, input.snapshot, self.copies).await
    }
}

#[async_trait]
impl Driver for Acp {
    fn spec(&self) -> &AgentSpec {
        &self.spec
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnHost) -> TurnResult {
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
        adoption: agents_contract::Adoption,
        events: Arc<dyn SessionHost>,
    ) -> Result<()> {
        host().adopt(adoption, events, None, self.copies).await
    }

    async fn compact(
        &self,
        _input: CompactInput,
        _events: Arc<dyn SessionHost>,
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

    fn background(&self) -> Option<&dyn Background> {
        if process::native::is_gemini_cli(&self.launch) {
            Some(host().as_ref())
        } else {
            None
        }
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
