pub mod acp;
pub mod antigravity;
pub mod claude;
pub mod cursor;
pub mod opencode;

pub use orx_agents::harness::*;
pub use orx_agents::harness::{api, codex, detect, managed, options, selection, title};

use crate::store::TurnStoreExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;

use crate::chat::{ResumeCtx, SteerReceiver, TurnCtx};
use crate::error::{anyhow, Result};
use crate::harness::api::{PromptAnswer, SteerMessage, WirePrompt};
use crate::store::Store;

use api::Agent;
pub use api::{
    one_line, orx_retry_delay, should_synthesize_plan, synthesize_resume, OneShotAuthError,
    SetupFailure, Waited, ORX_MAX_ATTEMPTS, ORX_RETRY_BUDGET, SKIPPED_QUESTION_MESSAGE,
    TURN_WATCHDOG,
};
pub use api::{
    Adoption, CompactOutcome, OneShot, OneShotQuality, OneShotReply, ResumeAction, TurnFailure,
    TurnOutcome, TurnResult,
};
pub use claude::question_prompt;
pub use detect::{HarnessAuthState, HarnessId, HarnessInfo};
pub use options::{HarnessOptions, PermissionMode, REASONING_DEFAULT_ID};
pub use selection::{
    catalog_default, catalog_entry, concrete_model, resolve_entry, resolve_model, resolve_models,
    selected_model, ModelSelectionError,
};

pub(crate) fn native_recovery_snapshot(session_id: &str, current_turn_id: &str) -> Result<String> {
    let store = Store::open()?;
    let session = store
        .get_chat_session(session_id)?
        .ok_or_else(|| anyhow!("chat session not found"))?;
    let current_user_id = store
        .get_chat_turn(session_id, current_turn_id)?
        .and_then(|turn| turn.user_message_id);
    let window = session
        .context_usage_json
        .as_ref()
        .and_then(|usage| usage["contextWindow"].as_u64());
    crate::chat::handoff::context(&store, &session, current_user_id.as_deref(), None, window)
}

pub(crate) fn native_recovery_context(ctx: &TurnCtx, harness: &str) -> Result<Option<String>> {
    let snapshot = native_recovery_snapshot(&ctx.session_id, &ctx.turn_id)?;
    Ok((!snapshot.is_empty()).then(|| format!(
        "<orx-recovery-context>\nThe native {harness} session was unavailable. Continue from the saved conversation and inspect completed work before repeating actions.\n{snapshot}\n</orx-recovery-context>"
    )))
}

#[async_trait]
#[allow(clippy::double_must_use)]
pub trait Harness: Send + Sync {
    fn id(&self) -> &str;

    fn name(&self) -> &str;

    fn supports_chat(&self) -> bool {
        false
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        None
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        self.detect().await
    }

    async fn run_turn(&self, _ctx: &mut TurnCtx) -> TurnResult {
        Err(TurnFailure {
            kind: "unsupported",
            message: format!("{} cannot run chat turns", self.id()),
            delivery: api::DeliveryState::Rejected,
        })
    }

    fn supports_steering(&self) -> bool {
        false
    }

    fn supports_resume(&self) -> bool {
        false
    }

    async fn adopt(&self, _chat: &Arc<crate::chat::TurnHost>, _adoption: Adoption) -> Result<()> {
        Err(anyhow!("{} cannot take back a kept agent", self.name()))
    }

    fn supports_compaction(&self) -> bool {
        false
    }

    async fn compact(&self, _ctx: &CompactCtx) -> Result<CompactOutcome> {
        Ok(CompactOutcome::Fallback)
    }

    fn options(&self) -> HarnessOptions {
        HarnessOptions::none()
    }

    async fn generate_name(
        &self,
        prompt: &str,
        model: Option<&str>,
        profile: Option<&str>,
    ) -> Option<String> {
        let model = if self.id() == "opencode" {
            Some(model.filter(|model| !model.trim().is_empty())?)
        } else {
            None
        };
        let request = OneShot {
            profile,
            model,
            ..title::title_request(prompt)
        };
        let raw = self.one_shot(request).await.ok()?;
        title::sanitize_title(&raw)
    }

    async fn one_shot(&self, request: OneShot<'_>) -> Result<String> {
        ONE_SHOTS.run(self.name(), self.run_one_shot(request)).await
    }

    async fn run_one_shot(&self, _request: OneShot<'_>) -> Result<String> {
        Err(anyhow!("{} cannot run one-shot requests", self.name()))
    }

    fn one_shot_honours_model(&self) -> bool {
        true
    }

    fn runs_without_tools(&self) -> bool {
        false
    }

    async fn one_shot_without_tools(&self, _request: OneShot<'_>) -> Result<OneShotReply> {
        Err(anyhow!(
            "{} cannot run a request without tools",
            self.name()
        ))
    }

    async fn resume_from_prompt(
        &self,
        _ctx: &ResumeCtx,
        _prompt: &WirePrompt,
        _answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        Ok(ResumeAction::Nothing)
    }

    fn config_home(&self) -> Option<PathBuf> {
        None
    }

    fn skill_target(&self) -> Option<PathBuf> {
        Some(
            self.native_skill_roots()
                .first()?
                .join("orx")
                .join("SKILL.md"),
        )
    }

    fn skill_shim(&self) -> Option<&'static str> {
        None
    }

    fn extra_skill_targets(&self) -> Vec<(PathBuf, &'static str)> {
        Vec::new()
    }

    fn is_installed_locally(&self) -> bool {
        self.config_home().map(|h| h.exists()).unwrap_or(false)
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        Vec::new()
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        None
    }
}

struct Bridged(&'static dyn Agent);

#[async_trait]
impl Harness for Bridged {
    fn id(&self) -> &str {
        self.0.spec().id
    }

    fn name(&self) -> &str {
        self.0.spec().name
    }

    fn supports_chat(&self) -> bool {
        self.0.spec().caps.chat
    }

    async fn detect(&self) -> Option<HarnessInfo> {
        self.0.detect(false).await
    }

    async fn detect_snapshot(&self) -> Option<HarnessInfo> {
        self.0.detect(true).await
    }

    async fn run_turn(&self, ctx: &mut TurnCtx) -> TurnResult {
        let input = ctx.agent_input();
        self.0.run_turn(input, ctx).await
    }

    fn supports_steering(&self) -> bool {
        self.0.spec().caps.steering
    }

    fn supports_resume(&self) -> bool {
        self.0.spec().caps.resume
    }

    async fn adopt(&self, chat: &Arc<crate::chat::TurnHost>, adoption: Adoption) -> Result<()> {
        self.0
            .adopt(adoption, crate::chat::session_events(chat))
            .await
    }

    fn supports_compaction(&self) -> bool {
        self.0.spec().caps.compaction
    }

    async fn compact(&self, ctx: &CompactCtx) -> Result<CompactOutcome> {
        let input = ctx.agent_input(self.0.spec().skills.session_dir);
        self.0
            .compact(input, crate::chat::session_events(&ctx.host))
            .await
    }

    fn options(&self) -> HarnessOptions {
        self.0.spec().options.clone()
    }

    async fn run_one_shot(&self, request: OneShot<'_>) -> Result<String> {
        Ok(self.0.one_shot(request, true).await?.text)
    }

    fn one_shot_honours_model(&self) -> bool {
        self.0.spec().caps.one_shot_honours_model
    }

    fn runs_without_tools(&self) -> bool {
        self.0.spec().caps.runs_without_tools
    }

    async fn one_shot_without_tools(&self, request: OneShot<'_>) -> Result<OneShotReply> {
        self.0.one_shot(request, false).await
    }

    async fn resume_from_prompt(
        &self,
        ctx: &ResumeCtx,
        prompt: &WirePrompt,
        answer: &PromptAnswer,
    ) -> Result<ResumeAction> {
        let session = api::SessionRef {
            session_id: ctx.session_id.clone(),
            native_session_id: ctx.native_session_id.clone(),
            events: crate::chat::session_events(&ctx.host),
        };
        self.0.answer(&session, prompt, answer).await
    }

    fn config_home(&self) -> Option<PathBuf> {
        self.0.config_home()
    }

    fn skill_target(&self) -> Option<PathBuf> {
        self.0.skill_target()
    }

    fn skill_shim(&self) -> Option<&'static str> {
        self.0.spec().skills.shim
    }

    fn extra_skill_targets(&self) -> Vec<(PathBuf, &'static str)> {
        self.0.extra_skill_targets()
    }

    fn native_skill_roots(&self) -> Vec<PathBuf> {
        self.0.native_skill_roots()
    }

    fn plugin_skills_dirs(&self) -> Vec<(String, PathBuf)> {
        self.0.plugin_skills_dirs()
    }

    fn session_skills_dir(&self) -> Option<&'static str> {
        self.0.spec().skills.session_dir
    }
}

fn permission_options(harness_id: &str) -> Option<HarnessOptions> {
    if harness_id.starts_with("acp:") {
        Some(acp::approval_options())
    } else {
        Some(chat_harness(harness_id)?.options())
    }
}

pub fn permission_mode_for(harness_id: &str, id: &str) -> Option<PermissionMode> {
    permission_options(harness_id)?
        .permission_modes
        .iter()
        .any(|choice| choice.id == id)
        .then(|| PermissionMode::from_id(id))
        .flatten()
}

pub fn effective_permission_id(harness_id: &str, stored: Option<&str>) -> Option<String> {
    let options = permission_options(harness_id)?;
    if let Some(id) = stored.filter(|id| options.permission_modes.iter().any(|c| c.id == *id)) {
        return Some(id.to_string());
    }
    options.default_permission_mode.map(str::to_string)
}

pub async fn next_steer(steering: &mut Option<SteerReceiver>) -> SteerMessage {
    match steering {
        Some(rx) => match rx.recv().await {
            Some(message) => message,
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

pub fn supports_steering(harness_id: &str) -> bool {
    chat_harness(harness_id).is_some_and(|harness| harness.supports_steering())
}

pub fn supports_command_plan(harness_id: &str) -> bool {
    chat_harness(harness_id).and_then(|harness| harness.options().plan_activation)
        == Some(options::PlanActivation::Command)
}

pub fn permission_id_for_mode(harness_id: &str, mode: PermissionMode) -> Option<String> {
    permission_options(harness_id)?
        .permission_modes
        .into_iter()
        .find(|choice| PermissionMode::from_id(&choice.id) == Some(mode))
        .map(|choice| choice.id)
}

pub fn registry() -> Vec<Box<dyn Harness>> {
    registry_with_acp(crate::acp::registered_definitions())
}

pub fn registry_with_acp(definitions: Vec<crate::acp::Definition>) -> Vec<Box<dyn Harness>> {
    let mut harnesses: Vec<Box<dyn Harness>> = Builtin::ALL
        .into_iter()
        .map(|agent| -> Box<dyn Harness> {
            match agent {
                Builtin::Claude => Box::new(claude::ClaudeCode),
                Builtin::Codex => Box::new(Bridged(&codex::Codex)),
                Builtin::OpenCode => Box::new(opencode::OpenCode),
                Builtin::Cursor => Box::new(cursor::Cursor),
                Builtin::Antigravity => Box::new(antigravity::Antigravity),
            }
        })
        .collect();
    harnesses.extend(
        definitions
            .into_iter()
            .map(|definition| Box::new(acp::Acp(definition)) as Box<dyn Harness>),
    );
    harnesses
}

pub static ONE_SHOTS: std::sync::LazyLock<OneShots> = std::sync::LazyLock::new(OneShots::new);

pub struct OneShots {
    pub running: tokio::sync::watch::Sender<usize>,
    pub ended: tokio::sync::watch::Sender<bool>,
}

impl OneShots {
    const GRACE: Duration = Duration::from_secs(5);

    fn new() -> Self {
        Self {
            running: tokio::sync::watch::Sender::new(0),
            ended: tokio::sync::watch::Sender::new(false),
        }
    }

    pub async fn run(
        &self,
        agent: &str,
        answer: impl std::future::Future<Output = Result<String>>,
    ) -> Result<String> {
        struct Running<'a>(&'a tokio::sync::watch::Sender<usize>);
        impl Drop for Running<'_> {
            fn drop(&mut self) {
                self.0.send_modify(|running| *running -= 1);
            }
        }

        let mut ended = self.ended.subscribe();
        self.running.send_modify(|running| *running += 1);
        let _running = Running(&self.running);
        tokio::select! {
            answer = answer => answer,
            _ = ended.wait_for(|ended| *ended) => {
                Err(anyhow!("OpenResearch restarted before {agent} answered"))
            }
        }
    }

    pub async fn finish(&self) {
        let mut running = self.running.subscribe();
        let _ = tokio::time::timeout(Self::GRACE, running.wait_for(|running| *running == 0)).await;
        self.ended.send_replace(true);
        crate::acp::stop_one_shots().await;
    }
}

pub fn compaction_snapshot(session_id: &str) -> Result<String> {
    native_recovery_snapshot(session_id, "")
}

pub struct CompactCtx {
    pub profile: Option<String>,
    pub host: Arc<crate::chat::TurnHost>,
    pub session_id: String,
    pub native_session_id: Option<String>,
    pub model: Option<String>,
    pub project: crate::model::LocalProject,
    pub permission_mode: Option<PermissionMode>,
    pub plan_mode: bool,
    pub service_tier: Option<String>,
    pub reasoning_level: Option<String>,
}

pub fn chat_harness(id: &str) -> Option<Box<dyn Harness>> {
    registry()
        .into_iter()
        .find(|h| h.id() == id && h.supports_chat())
}

pub fn session_harness(id: &str, session_id: &str) -> Option<Box<dyn Harness>> {
    if id.starts_with("acp:") {
        let state = Store::open()
            .ok()?
            .ensure_acp_session_state(session_id)
            .ok()??;
        return (state.launch.id == id)
            .then(|| Box::new(acp::Acp(state.launch)) as Box<dyn Harness>);
    }
    chat_harness(id)
}

pub fn is_chat_harness(id: &str) -> bool {
    registry().iter().any(|h| h.id() == id && h.supports_chat())
}

async fn detect_one(harness: &dyn Harness, snapshot: bool) -> Option<HarnessInfo> {
    let timing = detect::detect_timing();
    let start = std::time::Instant::now();
    let detected = if snapshot {
        harness.detect_snapshot().await
    } else {
        harness.detect().await
    };
    if timing {
        eprintln!(
            "orx detect: {} ({}): {}ms",
            harness.id(),
            if snapshot { "snapshot" } else { "full" },
            start.elapsed().as_millis()
        );
    }
    detected.map(|mut info| {
        if snapshot && (info.installed || info.catalog_pending) {
            info.catalog_pending = true;
            info.agent_ready = false;
            info.supports_steering = false;
        }
        if info.auth_state == HarnessAuthState::Unknown && info.agent_ready {
            info.auth_state = HarnessAuthState::Ready;
        }
        info.options = harness.options();
        info.supports_compaction = harness.supports_compaction();
        info.supports_steering &= harness.supports_steering();
        let configured = info.configured_model.take();
        resolve_model(&mut info, configured.as_deref());
        info
    })
}

pub async fn detect_harness(id: &str) -> Option<HarnessInfo> {
    detect_one(chat_harness(id)?.as_ref(), false).await
}

pub async fn detect_harness_snapshot(id: &str) -> Option<HarnessInfo> {
    detect_one(chat_harness(id)?.as_ref(), true).await
}

pub async fn detect_harnesses() -> Vec<HarnessInfo> {
    detect_all(false).await
}

fn catalog_harnesses() -> impl Iterator<Item = Box<dyn Harness>> {
    registry_with_acp(crate::acp::catalog_definitions())
        .into_iter()
        .filter(|h| h.supports_chat())
}

pub fn detect_harnesses_each() -> impl futures::Stream<Item = (usize, HarnessInfo)> {
    catalog_harnesses()
        .enumerate()
        .map(|(i, h)| async move { detect_one(h.as_ref(), false).await.map(|info| (i, info)) })
        .collect::<futures::stream::FuturesUnordered<_>>()
        .filter_map(std::future::ready)
}

pub async fn detect_harnesses_snapshot() -> Vec<HarnessInfo> {
    detect_all(true).await
}

async fn detect_all(snapshot: bool) -> Vec<HarnessInfo> {
    let futures =
        catalog_harnesses().map(|h| async move { detect_one(h.as_ref(), snapshot).await });
    futures::future::join_all(futures)
        .await
        .into_iter()
        .flatten()
        .collect()
}

pub async fn write_shim(harness: &dyn Harness) -> Result<Vec<PathBuf>> {
    let primary = harness
        .skill_target()
        .ok_or_else(|| anyhow!("{} has no installable skill", harness.name()))?;
    let shim = harness
        .skill_shim()
        .ok_or_else(|| anyhow!("{} has no skill shim", harness.name()))?;
    let mut written = Vec::new();
    for (path, contents) in std::iter::once((primary, shim)).chain(harness.extra_skill_targets()) {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&path, contents).await?;
        written.push(path);
    }
    Ok(written)
}

pub(crate) async fn install_opencode_shim() -> Result<Vec<PathBuf>> {
    let harness = registry()
        .into_iter()
        .find(|h| h.id() == "opencode")
        .ok_or_else(|| anyhow!("opencode harness not registered"))?;
    write_shim(harness.as_ref()).await
}
