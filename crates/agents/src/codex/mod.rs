mod account;
mod driver;
mod process;
mod spec;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::contract::HarnessInfo;
use crate::contract::{Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use crate::contract::{
    Agent, AgentSpec, CompactInput, DetectInput, EndReason, InterruptOutcome, SessionEvents,
    SessionRef, TurnInput, TurnSink,
};
use crate::transcript::{PromptAnswer, WirePrompt};
pub use account::{codex_luna, consume_reset, AccountError, ResetOutcome};
use account::{detect, plugin_skills_dirs};
use driver::{interrupt, run_turn};
pub(crate) use process::home::{codex_spawned_threads, isolated_session_files};
pub use process::host::host;
pub use process::{reroute_key, running_turn_model};
use spec::SPEC;
pub use spec::{find_codex, COPY};
use system::error::Result;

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
        account: &crate::contract::usage::Reader,
        home: Option<PathBuf>,
    ) -> crate::contract::usage::Read {
        account::read_plan(
            host(),
            account.profile.as_deref(),
            &account.bin,
            home.as_deref(),
        )
        .await
    }

    fn sign_in_sources(&self, profile: Option<&str>) -> Result<(Vec<PathBuf>, Vec<String>)> {
        account::sign_in_sources(profile)
    }

    fn prepare_profile_home(&self, root: &std::path::Path) -> Result<()> {
        process::home::prepare_profile_home(root)
    }

    fn native_chats(&self) -> Option<&'static dyn crate::contract::native_chats::NativeChats> {
        Some(&account::chats::Chats)
    }

    fn profile_login_env(&self, profile: &str) -> Result<Vec<(&'static str, std::ffi::OsString)>> {
        process::home::profile_login_env(profile)
    }

    fn profile_snapshot(&self, info: &mut HarnessInfo, profile: &str, pending: bool) {
        account::profile_snapshot(info, profile, pending);
    }

    async fn detect_profile(
        &self,
        base: &HarnessInfo,
        home: &std::path::Path,
        identity: crate::contract::ProfileIdentity,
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
        driver::answer(session, prompt, answer).await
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
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionEvents>,
    ) -> Result<CompactOutcome> {
        driver::compact::run(input, events).await
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        process::one_shot(request, tools).await
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().kill_session(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    fn start(&self, _events: Arc<dyn crate::contract::HostEvents>) {
        host().start_reaper();
    }

    fn config_home(&self) -> Option<PathBuf> {
        Some(spec::config_home())
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        spec::native_skill_roots()
    }

    fn skill_target(&self) -> Option<PathBuf> {
        spec::skill_target()
    }

    fn extra_skill_targets(&self) -> Vec<(PathBuf, &'static str)> {
        spec::extra_skill_targets()
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        plugin_skills_dirs()
    }
}
