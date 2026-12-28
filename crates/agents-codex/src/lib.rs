mod account;
mod driver;
mod install;
mod process;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

pub use account::{codex_luna, consume_reset, AccountError, ResetOutcome};
use account::{detect, plugin_skills_dirs};
use agents_contract::transcript::{PromptAnswer, WirePrompt};
use agents_contract::HarnessInfo;
use agents_contract::{
    Account, AgentSpec, Background, BackgroundTasks, CompactInput, DetectInput, Driver, EndReason,
    HeldReply, InterruptOutcome, SessionHost, SessionRef, SkillPaths, TurnHost, TurnInput,
};
use agents_contract::{Adoption, CompactOutcome, OneShot, OneShotReply, ResumeAction, TurnResult};
use driver::{interrupt, run_turn};
pub use process::home::{codex_spawned_threads, isolated_session_files};
pub use process::host::host;
use process::native::SPEC;
pub use process::native::{find_codex, COPY};
pub use process::running_turn_attribution;
use system::error::Result;

pub struct Codex;

#[async_trait]
impl Account for Codex {
    fn candidates(&self) -> Vec<PathBuf> {
        process::native::codex_candidates()
    }

    async fn read_plan(
        &self,
        account: &agents_contract::usage::Reader,
        home: Option<PathBuf>,
    ) -> agents_contract::usage::Read {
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

    fn native_chats(&self) -> Option<&'static dyn agents_contract::native_chats::NativeChats> {
        Some(&account::chats::Chats)
    }

    fn prepare_login_env(
        &self,
        profile: Option<&str>,
    ) -> Result<Vec<(&'static str, std::ffi::OsString)>> {
        let home = process::home::prepare_login_folder(profile)?;
        Ok(Vec::from_iter(home.map(|home| ("CODEX_HOME", home.into()))))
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

    async fn login_changed(&self, profile: Option<&str>) {
        if profile.is_none() && process::home::login_separate_from_terminal() {
            host().close_first_account_clients().await;
        }
    }

    async fn detect(&self, input: &DetectInput) -> Option<HarnessInfo> {
        detect(input.snapshot).await
    }

    fn login_args(&self, browser_elsewhere: bool) -> Vec<String> {
        if browser_elsewhere {
            vec!["--device-auth".into()]
        } else {
            Vec::new()
        }
    }
}

#[async_trait]
impl Driver for Codex {
    fn spec(&self) -> &AgentSpec {
        &SPEC
    }

    async fn run_turn(&self, input: TurnInput, sink: &mut dyn TurnHost) -> TurnResult {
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

    async fn adopt(&self, adoption: Adoption, events: Arc<dyn SessionHost>) -> Result<()> {
        host().adopt(adoption, events).await
    }

    async fn compact(
        &self,
        input: CompactInput,
        events: Arc<dyn SessionHost>,
    ) -> Result<CompactOutcome> {
        driver::compact::run(input, events).await
    }

    async fn one_shot(&self, request: OneShot<'_>, tools: bool) -> Result<OneShotReply> {
        process::one_shot(request, tools).await
    }

    fn background(&self) -> Option<&dyn Background> {
        Some(self)
    }

    async fn end_session(&self, session_id: &str, _why: EndReason) {
        host().kill_session(session_id).await;
    }

    async fn shutdown(&self) {
        host().shutdown().await;
    }

    fn start(&self, _start: &agents_contract::HostStart) {
        process::home::unlink_terminal_login();
        host().start_reaper();
    }

    fn skills(&self) -> SkillPaths {
        SkillPaths {
            config_home: Some(process::native::config_home()),
            roots: process::native::native_skill_roots(),
            target: process::native::skill_target(),
            extra_targets: process::native::extra_skill_targets(),
            plugins: plugin_skills_dirs,
        }
    }
}

#[async_trait]
impl Background for Codex {
    async fn held_reply(&self, _session_id: &str) -> Option<Arc<dyn HeldReply>> {
        None
    }

    async fn tasks(&self) -> Vec<BackgroundTasks> {
        host().background_tasks().await
    }

    async fn task_status(
        &self,
        session_id: &str,
        task_id: &str,
    ) -> Result<agents_contract::TaskStatus> {
        let client = host().client_for(session_id).await.ok_or_else(|| {
            system::error::anyhow!("Codex session has no live app-server to check this task.")
        })?;
        let thread_id = client.resumed_thread().ok_or_else(|| {
            system::error::anyhow!("Codex session has no native thread to check this task.")
        })?;
        let terminals = client.list_background_terminals(&thread_id).await?;
        Ok(agents_contract::TaskStatus {
            owner: client.keeper().id().to_owned(),
            running: terminals
                .iter()
                .any(|terminal| terminal.process_id == task_id),
        })
    }

    async fn output(&self, session_id: &str, task_id: &str) -> Result<Option<String>> {
        let client = host().client_for(session_id).await.ok_or_else(|| {
            system::error::anyhow!("Codex session has no live app-server to read this task.")
        })?;
        let Some(thread_id) = client.resumed_thread() else {
            return Err(system::error::anyhow!(
                "Codex session has no live native thread to inspect background output."
            ));
        };
        let terminals = client.list_background_terminals(&thread_id).await?;
        let Some(terminal) = terminals
            .iter()
            .find(|terminal| terminal.process_id == task_id)
        else {
            return Ok(None);
        };
        client.background_output(&terminal.item_id).map(Some).ok_or_else(|| {
            system::error::anyhow!(
                "Codex has not streamed output for this background terminal; native terminal storage does not expose it."
            )
        })
    }

    async fn stop(&self, session_id: &str, task_id: &str) -> Result<bool> {
        let client = host().client_for(session_id).await.ok_or_else(|| {
            system::error::anyhow!("Codex session has no live app-server to stop this task.")
        })?;
        let Some(thread_id) = client.resumed_thread() else {
            return Err(system::error::anyhow!(
                "Codex session has no live native thread to stop a background terminal."
            ));
        };
        let terminals = client.list_background_terminals(&thread_id).await?;
        if !terminals
            .iter()
            .any(|terminal| terminal.process_id == task_id)
        {
            return Ok(false);
        }
        let stopped = client
            .terminate_background_terminal(&thread_id, task_id)
            .await?;
        if stopped {
            client.refresh_background_terminals().await?;
        }
        Ok(stopped)
    }

    async fn interrupt(&self, session_id: &str) -> bool {
        let Some(client) = host().client_for(session_id).await else {
            return false;
        };
        let Some(thread_id) = client.resumed_thread() else {
            return false;
        };
        let terminals = match client.list_background_terminals(&thread_id).await {
            Ok(terminals) => terminals,
            Err(error) => {
                eprintln!("orx up: could not list Codex background terminals: {error:#}");
                return false;
            }
        };
        let mut stopped = false;
        for terminal in terminals {
            match client
                .terminate_background_terminal(&thread_id, &terminal.process_id)
                .await
            {
                Ok(true) => stopped = true,
                Ok(false) => {}
                Err(error) => {
                    eprintln!("orx up: could not stop Codex background terminal: {error:#}");
                    return false;
                }
            }
        }
        if stopped {
            if let Err(error) = client.refresh_background_terminals().await {
                eprintln!("orx up: could not refresh Codex background terminals: {error:#}");
            }
        }
        stopped
    }
}
