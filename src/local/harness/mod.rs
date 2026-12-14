pub(crate) mod acp;
pub(crate) mod antigravity;
pub mod api;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod cursor;
mod detect;
pub(crate) mod managed;
pub(crate) mod opencode;
mod options;
mod plan_gate;
mod selection;
pub(crate) mod title;

use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;

use crate::local::harness::api::{DeliveryState, PromptAnswer, SteerMessage, WirePrompt};
use crate::local::turns::answer::ResumeCtx;
use crate::local::turns::ctx::TurnCtx;
use crate::local::turns::steer::SteerReceiver;
use store::Store;
use system::error::{anyhow, Error, Result};

pub(crate) use claude::{
    question_prompt, should_synthesize_plan, synthesize_resume, SKIPPED_QUESTION_MESSAGE,
};
pub(crate) use codex::codex_luna;
pub(crate) use detect::{detect_spawn_output_timed, spawn_retrying_busy, unique as unique_bins};
pub use detect::{HarnessAuthState, HarnessInfo, ModelInfo};
pub use options::{HarnessOptions, PermissionMode, PlanActivation, REASONING_DEFAULT_ID};
pub use plan_gate::command_is_readonly;
pub use plan_gate::decide as plan_gate_decide;
pub use plan_gate::subcommand as plan_gate_subcommand;
pub(crate) use selection::{
    catalog_default, catalog_entry, concrete_model, resolve_entry, resolve_model, resolve_models,
    selected_model, ModelSelectionError,
};

pub(crate) const TURN_WATCHDOG: Duration = Duration::from_secs(30 * 60);

pub(crate) const ORX_MAX_RETRIES: u32 = 3;
pub(crate) const ORX_MAX_ATTEMPTS: u32 = ORX_MAX_RETRIES + 1;
pub(crate) const ORX_RETRY_BUDGET: Duration = Duration::from_secs(15);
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
    crate::local::turns::handoff::context(
        &store,
        &session,
        current_user_id.as_deref(),
        None,
        window,
    )
}

pub(crate) fn native_recovery_context(ctx: &TurnCtx, harness: &str) -> Result<Option<String>> {
    let snapshot = native_recovery_snapshot(&ctx.session_id, &ctx.turn_id)?;
    Ok((!snapshot.is_empty()).then(|| format!(
        "<orx-recovery-context>\nThe native {harness} session was unavailable. Continue from the saved conversation and inspect completed work before repeating actions.\n{snapshot}\n</orx-recovery-context>"
    )))
}

pub(crate) fn orx_retry_delay(
    turn_id: &str,
    retry_number: u32,
    explicit: Option<Duration>,
) -> Option<Duration> {
    if retry_number == 0 || retry_number > ORX_MAX_RETRIES {
        return None;
    }
    let base = Duration::from_secs(1 << (retry_number - 1));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    turn_id.hash(&mut hasher);
    retry_number.hash(&mut hasher);
    let unit = (hasher.finish() % 10_001) as f64 / 10_000.0;
    let jittered = base.mul_f64(0.75 + unit * 0.5);
    let delay = explicit.unwrap_or(jittered);
    (delay <= ORX_RETRY_BUDGET).then_some(delay)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
}

#[derive(Debug)]
pub(crate) struct SetupFailure {
    pub reason: &'static str,
    message: String,
}

impl SetupFailure {
    pub(crate) fn tag(reason: &'static str, error: system::error::Error) -> system::error::Error {
        let message = error.to_string();
        error.context(Self { reason, message })
    }
}

impl std::fmt::Display for SetupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug)]
pub struct TurnFailure {
    pub kind: &'static str,
    pub message: String,
    pub delivery: DeliveryState,
}

#[derive(Debug)]
pub struct SignedOut(pub String);

impl std::fmt::Display for SignedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignedOut {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FailureCause {
    SignIn,
    UsageLimit,
    Credits,
    ModelUnavailable,
    ContextFull,
    Overloaded,
    Network,
}

pub(crate) fn failure_cause(kind: &str, message: &str) -> Option<FailureCause> {
    match kind {
        "claude_signed_out" => return Some(FailureCause::SignIn),
        "claude_usage_limit" => return Some(FailureCause::UsageLimit),
        "server_overloaded" => return Some(FailureCause::Overloaded),
        _ => {}
    }
    let text = message.to_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
    let api_key = says(&[
        "invalid api key",
        "incorrect api key",
        "invalid_api_key",
        "x-api-key",
    ]);
    let signs_in = ["claude_", "codex_", "cursor_"]
        .iter()
        .any(|agent| kind.starts_with(agent));
    if signs_in
        && !api_key
        && says(&[
            "please run /login",
            "oauth token has expired",
            "authentication_error",
            "\"httpstatuscode\":401",
            "401 unauthorized",
            "\"unauthorized\"",
            "sign in again",
            "signing in again",
            "log in again",
            "not logged in",
            "authentication required",
        ])
    {
        Some(FailureCause::SignIn)
    } else if says(&[
        "credit balance is too low",
        "insufficient_quota",
        "insufficient credits",
        "insufficient balance",
    ]) {
        Some(FailureCause::Credits)
    } else if says(&[
        "usagelimitexceeded",
        "hit your usage limit",
        "hit your session limit",
        "usage limit reached",
    ]) {
        Some(FailureCause::UsageLimit)
    } else if says(&[
        "named models unavailable",
        "zcode turn failed: 1113",
        "issue with the selected model",
        "model_not_found",
        "model is not supported",
        "does not have access to model",
    ]) {
        Some(FailureCause::ModelUnavailable)
    } else if says(&[
        "prompt is too long",
        "context_length_exceeded",
        "contextwindowexceeded",
        "maximum context length",
    ]) {
        Some(FailureCause::ContextFull)
    } else if says(&[
        "overloaded_error",
        "serveroverloaded",
        "server is overloaded",
        "currently overloaded",
        "ratelimitexceeded",
        "rate_limit_error",
        "too many requests",
    ]) {
        Some(FailureCause::Overloaded)
    } else if says(&[
        "connection to the api was lost",
        "responsestreamdisconnected",
        "httpconnectionfailed",
        "econnreset",
        "etimedout",
        "enotfound",
        "eai_again",
        "socket hang up",
        "typeerror: fetch failed",
    ]) {
        Some(FailureCause::Network)
    } else {
        None
    }
}

impl TurnFailure {
    pub fn adapter(error: system::error::Error, delivery: DeliveryState) -> Self {
        Self {
            kind: "adapter_error",
            message: error.to_string(),
            delivery,
        }
    }
}

impl std::fmt::Display for TurnFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TurnFailure {}

pub type TurnResult = std::result::Result<TurnOutcome, TurnFailure>;

pub enum ResumeAction {
    SendMessage {
        text: String,
        mode: Option<PermissionMode>,
        plan_mode: Option<bool>,
    },
    Handled {
        plan_mode: Option<bool>,
    },
    Nothing,
}

#[derive(Debug, Clone)]
pub struct Adoption {
    pub keep_id: String,
    pub session_id: String,
    pub state: serde_json::Value,
    pub resume_at: Option<u64>,
    pub commands: Vec<(String, String, serde_json::Value)>,
}

#[async_trait]
#[allow(clippy::double_must_use)]
pub trait Harness: Send + Sync {
    fn id(&self) -> &str;

    fn name(&self) -> &str;

    fn supports_chat(&self) -> bool {
        false
    }

    fn agent(&self) -> Option<&dyn api::Agent> {
        None
    }

    fn requires_model(&self) -> bool {
        self.agent()
            .is_some_and(|agent| agent.spec().caps.requires_model)
    }

    fn fresh_branches(&self) -> bool {
        self.agent()
            .is_some_and(|agent| agent.spec().caps.fresh_branches)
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
            delivery: DeliveryState::Rejected,
        })
    }

    fn supports_steering(&self) -> bool {
        false
    }

    fn supports_resume(&self) -> bool {
        false
    }

    async fn adopt(
        &self,
        _chat: &Arc<crate::local::chat::ChatHost>,
        _adoption: Adoption,
    ) -> Result<()> {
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
        let model = if self.requires_model() {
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

pub fn service_tier_for<'a>(harness_id: &str, id: &'a str) -> Option<&'a str> {
    (harness_id == "codex" && matches!(id, "default" | "priority")).then_some(id)
}

pub(crate) enum Waited<T> {
    Event(T),
    Steer(SteerMessage),
    Flush,
}

pub(crate) async fn next_steer(steering: &mut Option<SteerReceiver>) -> SteerMessage {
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
    registry_with_acp(crate::local::acp::registered_definitions())
}

fn registry_with_acp(definitions: Vec<crate::local::acp::Definition>) -> Vec<Box<dyn Harness>> {
    let mut harnesses: Vec<Box<dyn Harness>> = vec![
        Box::new(claude::ClaudeCode),
        Box::new(codex::Codex),
        Box::new(opencode::OpenCode),
        Box::new(cursor::Cursor),
        Box::new(antigravity::Antigravity),
    ];
    harnesses.extend(
        definitions
            .into_iter()
            .map(|definition| Box::new(acp::Acp::new(definition)) as Box<dyn Harness>),
    );
    harnesses
}

pub fn builtin_agents() -> [&'static dyn api::Agent; 5] {
    [
        &claude::ClaudeCode,
        &codex::Codex,
        &cursor::Cursor,
        &opencode::OpenCode,
        &antigravity::Antigravity,
    ]
}

pub static ONE_SHOTS: std::sync::LazyLock<OneShots> = std::sync::LazyLock::new(OneShots::new);

pub struct OneShots {
    running: tokio::sync::watch::Sender<usize>,
    ended: tokio::sync::watch::Sender<bool>,
}

impl OneShots {
    const GRACE: Duration = Duration::from_secs(5);

    fn new() -> Self {
        Self {
            running: tokio::sync::watch::Sender::new(0),
            ended: tokio::sync::watch::Sender::new(false),
        }
    }

    async fn run(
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
        crate::local::acp::stop_one_shots().await;
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OneShot<'a> {
    pub profile: Option<&'a str>,
    pub system: &'a str,
    pub prompt: &'a str,
    pub quality: OneShotQuality,
    pub model: Option<&'a str>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OneShotReply {
    pub text: String,
    pub usage: Option<OneShotUsage>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneShotUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
}

pub(crate) fn sign_in_revision(harness: &str, profile: Option<&str>) -> Result<String> {
    use crate::local::native_store::{claude_config_file, claude_home, codex_home, NativeStore};

    use sha2::{Digest, Sha256};

    let mut vars: Vec<&str> = match harness {
        "claude-code" => claude::CLAUDE_CREDENTIAL_VARS.into(),
        "codex" => vec!["OPENAI_API_KEY", "CODEX_API_KEY"],
        _ => Vec::new(),
    };
    let custom_key;
    let files = match (harness, profile) {
        ("claude-code", None) => vec![
            claude_home(NativeStore::Legacy).join(".credentials.json"),
            claude_config_file(),
        ],
        ("claude-code", Some(id)) => {
            let home = crate::local::agent_profiles::home(id, harness)?;
            vec![home.join(".credentials.json"), home.join(".claude.json")]
        }
        ("codex", profile) => {
            let home = profile
                .map(|id| crate::local::agent_profiles::home(id, harness))
                .transpose()?
                .unwrap_or_else(|| codex_home(NativeStore::Legacy));
            let config = home.join("config.toml");
            custom_key = codex::provider_env_key(&config);
            vars.extend(custom_key.as_deref());
            vec![home.join("auth.json"), config]
        }
        _ => Vec::new(),
    };
    let mut times = Vec::new();
    for file in files {
        match std::fs::metadata(&file).and_then(|metadata| metadata.modified()) {
            Ok(time) => times.push(Some(time)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => times.push(None),
            Err(error) => return Err(anyhow!("Couldn't inspect {}: {error}", file.display())),
        }
    }
    let configured: Vec<_> = vars.into_iter().map(detect::api_key).collect();
    let revision = serde_json::to_vec(&(times, configured))?;
    Ok(format!("{:x}", Sha256::digest(revision)))
}

#[derive(Debug)]
pub(crate) struct OneShotAuthError;

impl std::fmt::Display for OneShotAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sign-in was refused")
    }
}

impl std::error::Error for OneShotAuthError {}

fn one_shot_request_error(detail: &str) -> Error {
    let lower = detail.trim().to_ascii_lowercase();
    if lower.starts_with("not logged in")
        || lower.starts_with("invalid api key")
        || lower.starts_with("api error: 401")
        || lower.contains("unexpected status 401")
        || lower.contains("refresh token was already used")
    {
        OneShotAuthError.into()
    } else {
        anyhow!("{detail}")
    }
}

pub(crate) fn one_shot_exit_error(status: std::process::ExitStatus, outputs: &[&[u8]]) -> Error {
    outputs
        .iter()
        .map(|bytes| one_line(&String::from_utf8_lossy(bytes), 300))
        .find(|text| !text.is_empty())
        .map_or_else(|| anyhow!("{status}"), |text| anyhow!("{text}"))
}

pub(crate) fn one_line(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &flat[..end]),
        None => flat,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OneShotQuality {
    Cheap,
    Standard,
}

pub(crate) fn compaction_snapshot(session_id: &str) -> Result<String> {
    native_recovery_snapshot(session_id, "")
}

pub struct CompactCtx {
    pub profile: Option<String>,
    pub host: Arc<crate::local::chat::ChatHost>,
    pub session_id: String,
    pub native_session_id: Option<String>,
    pub model: Option<String>,
    pub project: store::LocalProject,
    pub permission_mode: Option<PermissionMode>,
    pub plan_mode: bool,
    pub service_tier: Option<String>,
    pub reasoning_level: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CompactOutcome {
    Native,
    Fallback,
}

pub(crate) fn child_path() -> Option<std::ffi::OsString> {
    let mut path = orx_bin_dir()?.into_os_string();
    if let Some(existing) = system::shell_env::search_path().filter(|p| !p.is_empty()) {
        path.push(system::shell_env::PATH_LIST_SEPARATOR);
        path.push(existing);
    }
    Some(path)
}

pub(crate) fn prepare_env(cmd: &mut tokio::process::Command) {
    if let Some(path) = child_path() {
        cmd.env("PATH", path);
    }
    system::shell_env::restore_host_gui_env(cmd.as_std_mut());
    for (key, value) in crate::config::list_synced_env() {
        if system::shell_env::var(&key).is_none() {
            cmd.env(key, value);
        }
    }
    remote::ssh::prepare_sharing_env(cmd);
    cmd.env("DISABLE_AUTOUPDATER", "1");
    cmd.env_remove("ORX_INVOCATION_CONTEXT");
}

pub(crate) fn orx_bin_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // A rebuild under a live `orx up` leaves current_exe unresolvable on Linux;
    // the un-canonicalized path still names the right directory.
    let exe = system::paths::canonicalize(&exe).unwrap_or(exe);
    exe.parent()
        .filter(|dir| {
            dir.is_absolute()
                && !dir
                    .to_string_lossy()
                    .contains(system::shell_env::PATH_LIST_SEPARATOR)
        })
        .map(std::path::Path::to_path_buf)
}

pub fn chat_harness(id: &str) -> Option<Box<dyn Harness>> {
    registry()
        .into_iter()
        .find(|h| h.id() == id && h.supports_chat())
}

pub fn resolve(
    id: &str,
    launch: Option<crate::local::acp::Definition>,
) -> Option<Box<dyn Harness>> {
    match launch {
        Some(launch) => {
            (launch.id == id).then(|| Box::new(acp::Acp::new(launch)) as Box<dyn Harness>)
        }
        None if id.starts_with("acp:") => None,
        None => chat_harness(id),
    }
}

pub async fn end_session(session_id: &str, why: api::EndReason) {
    for agent in builtin_agents() {
        agent.end_session(session_id, why).await;
    }
}

pub async fn shutdown() {
    futures::future::join_all(builtin_agents().map(api::Agent::shutdown)).await;
}

pub fn is_chat_harness(id: &str) -> bool {
    registry().iter().any(|h| h.id() == id && h.supports_chat())
}

pub(crate) fn free_models_offered() -> bool {
    match store::Store::open().and_then(|store| store.ui_state()) {
        Ok(state) => state.opencode_free_models,
        Err(error) => {
            eprintln!("orx up: could not read whether free models are offered: {error:#}");
            true
        }
    }
}

pub(crate) async fn detect_one(harness: &dyn Harness, snapshot: bool) -> Option<HarnessInfo> {
    let timing = detect::detect_timing();
    let start = std::time::Instant::now();
    let detected = match harness.agent() {
        Some(agent) => {
            agent
                .detect(&api::DetectInput {
                    snapshot,
                    offer_free_models: free_models_offered,
                })
                .await
        }
        None if snapshot => harness.detect_snapshot().await,
        None => harness.detect().await,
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
    registry_with_acp(crate::local::acp::catalog_definitions())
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

pub(crate) fn xdg_config_home() -> PathBuf {
    // Ignore an unset *or* empty value — a set-but-empty XDG_CONFIG_HOME would
    // otherwise resolve to a relative `opencode/` path under the cwd.
    system::config::test_contained(
        system::shell_env::var("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                system::config::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".config")
            }),
    )
}

pub(super) const CLAUDE_SKILL: &str = r#"---
name: orx
description: Drive ML research with OpenResearch's `orx` CLI. Use whenever the user works on or asks about an OpenResearch project, runs experiments or auto-research, or mentions orx or OpenResearch.
---

# OpenResearch (`orx`)

You drive OpenResearch through the `orx` command-line tool. The authoritative
operating manual is bundled inside the CLI, so **load it at the start of every
session** instead of relying on this file or prior memory.

## 1. Load the bundled guide

```bash
orx skill
```

This prints the current manual followed by a **bundled index of modules**, each
with when to load it. Read it before taking any action, then run
`orx skill <name>` for the module that matches the task (e.g.
`orx skill experiment-tree`, `orx skill compute`).

## 2. Carry out the user's research goal

Follow the auto-research loop from the guide: create the baseline experiment
first when the project is empty, branch variants off it, fill the user's available
GPU capacity with useful parallel runs, wait on completions, and analyze each result before deciding
to repair, refill, promote, or stop.

Local research commands do not require an OpenResearch login. If a managed
compute or account command reports `Not logged in`, ask the user to run
`orx login`.
"#;

pub(super) const CODEX_PROMPT: &str = r#"Drive automated ML research on OpenResearch using the `orx` CLI.

Start by running `orx skill` to load the current operating manual and its
bundled index of modules. Always read it
at the start of a session rather than relying on memory. Pull up a
module's detail with `orx skill <name>` (e.g. `orx skill experiment-tree`,
`orx skill compute`).

Then carry out the user's research goal, following the auto-research loop from that
guide: create the baseline experiment first when the project is empty, branch
variants off it, fill the available GPU capacity with useful parallel runs, wait on completions, and
analyze each result before deciding to repair, refill, promote, or stop.

Local research commands do not require an OpenResearch login. If a managed
compute or account command reports `Not logged in`, ask the user to run
`orx login`.

Research goal:
$ARGUMENTS
"#;
