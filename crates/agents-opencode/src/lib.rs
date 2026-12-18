mod account;
mod driver;
mod install;
mod process;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

pub use account::providers::{delete_found_provider, FoundProviderGone};
pub use account::{model_server, signin};
use agents_contract::transcript::{PromptAnswer, WirePrompt};
use agents_contract::HarnessInfo;
use agents_contract::{
    Account, AgentSpec, CompactInput, DetectInput, Driver, EndReason, InterruptOutcome,
    SessionHost, SessionRef, SkillPaths, TurnHost, TurnInput,
};
use agents_contract::{Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
pub use driver::to_wire_part;
use process::native::SPEC;
pub use process::native::{local_models, opencode_db, COPY};
pub use process::{
    delete_opencode_sessions, host, opencode_has_session, opencode_relocation, opencode_session,
    prepare_database, prepare_opencode, resolve_binary, resolve_binary_at, user_binary,
    AgentStatus, OpenCodeRelocation, ResolvedBinary, IN_USE,
};
pub use process::{sweep_opencode, DatabaseLease};
use system::error::Result;

pub struct OpenCode;

#[async_trait]
impl Account for OpenCode {
    fn candidates(&self) -> Vec<PathBuf> {
        process::native::opencode_candidates()
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(input).await
    }

    fn model_override(&self) -> Option<String> {
        host().model_override().map(str::to_owned)
    }

    fn accepts_provider(&self, provider: &str) -> bool {
        local_models::is_provider_id(provider)
    }

    async fn sign_in_lease(&self) -> Result<Option<agents_contract::SignInLease>> {
        let binary = resolve_binary().await?;
        let db = prepare_opencode(agents_shared::native_store::NativeStore::Isolated)?;
        let lease = prepare_database(&binary, &db).await?;
        let env = ("OPENCODE_DB", lease.path().as_os_str().to_owned());
        Ok(Some(agents_contract::SignInLease::new(env, lease)))
    }
}

#[async_trait]
impl Driver for OpenCode {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnHost) -> TurnResult {
        driver::run(input, sink).await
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
        native_session_id: Option<&str>,
        steers: &[String],
    ) -> InterruptOutcome {
        driver::interrupt(session_id, native_session_id, steers).await
    }

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionHost>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionHost>,
    ) -> Result<CompactOutcome> {
        driver::compact(input, events).await
    }

    async fn one_shot(&self, request: OneShot<'_>, _tools: bool) -> Result<OneShotReply> {
        process::one_shot(request).await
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
        driver::compact_ready(session_id, model, native_session_id).await
    }

    fn start(&self, start: &agents_contract::HostStart) {
        let host = process::host();
        host.set_model_override(start.model_override.clone());
        host.set_native_session_ids(start.native_session_ids.clone());
        host.start_reaper();
    }

    fn skills(&self) -> SkillPaths {
        SkillPaths::new(
            Some(process::native::config_home()),
            vec![process::native::native_skill_root()],
        )
    }
}
