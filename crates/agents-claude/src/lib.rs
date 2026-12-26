mod account;
mod driver;
mod install;
mod process;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

pub use account::{observe_detection, overlay_auth};
use agents_contract::options::PermissionMode;
use agents_contract::transcript::{PromptAnswer, WirePrompt};
use agents_contract::Adoption;
use agents_contract::{
    Account, AgentSpec, Background, BackgroundTasks, CompactInput, DetectInput, Driver, EndReason,
    HeldReply, InterruptOutcome, SessionHost, SessionRef, SkillPaths, TurnHost, TurnInput,
};
use agents_contract::{CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use agents_contract::{HarnessAuthState, HarnessInfo};
pub use process::home::isolated_session_files;
pub use process::host::host;
use process::native::check_full_access;
pub use process::native::claude_home;
use process::native::SPEC;
pub use process::native::{find_claude, full_access, profile_args, sign_in_vars, FullAccess, COPY};
use system::error::Result;

pub struct ClaudeCode;

#[async_trait]
impl Account for ClaudeCode {
    fn candidates(&self) -> Vec<PathBuf> {
        process::native::claude_candidates()
    }

    async fn read_plan(
        &self,
        account: &agents_contract::usage::Reader,
        home: Option<PathBuf>,
    ) -> agents_contract::usage::Read {
        account::read_plan(account.bin.clone(), home, account.subscription).await
    }

    fn sign_in_sources(&self, profile: Option<&str>) -> Result<(Vec<PathBuf>, Vec<String>)> {
        account::sign_in_sources(profile)
    }

    fn prepare_profile_home(&self, root: &std::path::Path) -> Result<()> {
        process::home::prepare_profile_home(root)
    }

    fn native_chats(&self) -> Option<&'static dyn agents_contract::native_chats::NativeChats> {
        Some(&account::chats::Chats)
    }

    fn prepare_login_env(
        &self,
        profile: Option<&str>,
    ) -> Result<Vec<(&'static str, std::ffi::OsString)>> {
        profile.map_or(Ok(Vec::new()), process::home::added_account_env)
    }

    fn profile_snapshot(&self, info: &mut HarnessInfo, profile: &str, pending: bool) {
        account::profile_snapshot(info, profile, pending);
    }

    async fn detect_profile(
        &self,
        base: &HarnessInfo,
        home: &std::path::Path,
        identity: agents_contract::ProfileIdentity,
    ) -> HarnessInfo {
        account::detect_profile(base, home, identity).await
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        account::detect_at(
            HarnessInfo::new(SPEC.id.clone(), &*SPEC.name),
            input.snapshot,
        )
        .await
    }

    fn login_refused(&self, profile: Option<&str>, info: &HarnessInfo) -> bool {
        profile.is_none() && (!info.login_eligible || host().auth_snapshot().runtime_rejected)
    }

    fn profile_login_args(&self) -> Vec<String> {
        profile_args().into()
    }

    fn sign_in_finished(&self, profile: Option<&str>) {
        if profile.is_none() {
            host().clear_runtime_rejection();
        }
    }

    fn auth_settled(&self, info: &mut HarnessInfo) -> bool {
        let auth = host().auth_snapshot();
        if !(auth.runtime_rejected
            || auth.credential_conflict
            || matches!(
                auth.state,
                HarnessAuthState::NeedsLogin | HarnessAuthState::Unsupported
            ))
        {
            return false;
        }
        let was_ready = info.agent_ready;
        overlay_auth(info, &auth);
        was_ready && !info.agent_ready
    }

    fn auth_shown(&self, info: &mut HarnessInfo) {
        let mut auth = host().auth_snapshot();
        if auth.state == HarnessAuthState::Ready && (!info.installed || info.install_broken) {
            host().defer_auth_verification(auth.generation);
            auth = host().auth_snapshot();
        }
        overlay_auth(info, &auth);
    }

    fn auth_cached(&self, info: &HarnessInfo) {
        if info.agent_ready && info.auth_state == HarnessAuthState::Ready {
            host().seed_cached_auth(info.auth_method, info.auth_provider.clone());
        }
    }

    fn auth_detected(&self, info: &HarnessInfo, switched_account: bool) {
        if switched_account {
            let auth = host().auth_snapshot();
            host().defer_auth_verification(auth.generation);
        } else {
            observe_detection(info);
        }
    }

    fn before_auth_check(&self) {
        host().reserve_auth_check();
    }

    fn retry_auth(&self) -> bool {
        host().clear_runtime_rejection()
    }

    fn auth_announcement(&self) -> Option<HarnessAuthState> {
        let auth = host().auth_snapshot();
        host()
            .claim_auth_announcement(auth.generation)
            .then_some(auth.state)
    }
}

#[async_trait]
impl Driver for ClaudeCode {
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
        driver::cards::answer(session, prompt, answer).await
    }

    async fn interrupt(
        &self,
        session_id: &str,
        _native_session_id: Option<&str>,
        _steers: &[String],
    ) -> InterruptOutcome {
        host().interrupt_session(session_id).await;
        InterruptOutcome::default()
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

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        process::one_shot::one_shot(request, tools).await
    }

    async fn end_session(&self, session_id: &str, why: EndReason) {
        host().end_session(session_id, why).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    fn check_mode(&self, mode: PermissionMode) -> Result<()> {
        check_full_access(Some(mode))
    }

    async fn stop_idle(&self, session_id: &str) -> Result<()> {
        host().stop_idle(session_id).await
    }

    fn background(&self) -> Option<&dyn Background> {
        Some(self)
    }

    fn start(&self, start: &agents_contract::HostStart) {
        host().start(start.events.clone());
    }

    fn skills(&self) -> SkillPaths {
        SkillPaths {
            plugins: || {
                process::native::installed_plugin_skills_dirs(&process::native::config_home())
            },
            ..SkillPaths::new(
                Some(process::native::config_home()),
                vec![process::native::config_home().join("skills")],
            )
        }
    }
}

#[async_trait]
impl Background for ClaudeCode {
    async fn held_reply(&self, session_id: &str) -> Option<Arc<dyn HeldReply>> {
        let live = host().live(session_id).await?;
        Some(live)
    }

    async fn tasks(&self) -> Vec<BackgroundTasks> {
        host().background_tasks().await
    }

    async fn task_status(
        &self,
        session_id: &str,
        task_id: &str,
    ) -> Result<agents_contract::TaskStatus> {
        host().task_status(session_id, task_id).await
    }

    async fn output(&self, session_id: &str, task_id: &str) -> Result<Option<String>> {
        host().task_output(session_id, task_id).await
    }

    async fn stop(&self, session_id: &str, task_id: &str) -> Result<bool> {
        host().stop_task(session_id, task_id).await
    }

    async fn interrupt(&self, session_id: &str) -> bool {
        host().interrupt_background(session_id).await
    }
}
