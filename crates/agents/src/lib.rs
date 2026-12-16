pub mod acp;
pub mod antigravity;
pub mod api;
pub mod claude;
pub mod codex;
pub mod commands;
pub mod cursor;
mod detect;
pub mod hooks;
mod kit;
pub mod lifecycle;
pub mod local_models;
pub mod managed;
pub mod model_routes;
pub mod native_chats;
pub mod native_store;
pub mod opencode;
mod options;
mod plan_gate;
pub mod prices;
pub mod profiles;
mod selection;
pub mod title;
pub mod usage;

use std::time::Duration;

use futures::StreamExt;

use system::error::{anyhow, Result};

pub use claude::question_prompt;
pub use codex::codex_luna;
pub use detect::{detect_spawn_output_timed, spawn_retrying_busy, unique as unique_bins};
pub use detect::{CursorStatusError, HarnessAuthState, HarnessInfo, ModelInfo, ModelView};
pub use kit::{
    child_path, one_line, one_shot_exit_error, orx_bin_dir, orx_retry_delay, prepare_env,
    should_synthesize_plan, synthesize_resume, xdg_config_home, Adoption, CompactOutcome, OneShot,
    OneShotAuthError, OneShotQuality, OneShotReply, OneShotUsage, ResumeAction, SetupFailure,
    SignedOut, TurnFailure, TurnOutcome, TurnResult, Waited, CLAUDE_SKILL, CODEX_PROMPT,
    ORX_MAX_ATTEMPTS, ORX_MAX_RETRIES, ORX_RETRY_BUDGET, PLAYBOOK_REL, SKIPPED_QUESTION_MESSAGE,
    TURN_WATCHDOG,
};
pub use options::{HarnessOptions, PermissionMode, PlanActivation, REASONING_DEFAULT_ID};
pub use plan_gate::command_is_readonly;
pub use plan_gate::decide as plan_gate_decide;
pub use plan_gate::subcommand as plan_gate_subcommand;
pub use selection::{
    catalog_default, catalog_entry, concrete_model, resolve_model, resolve_models, selected_model,
    ModelSelectionError, StarterAgent,
};
pub use system::settings::HarnessId;

pub const BUILTIN_HARNESSES: [&str; 5] =
    ["claude-code", "codex", "opencode", "cursor", "antigravity"];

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

pub fn failure_cause(kind: &str, message: &str) -> Option<FailureCause> {
    match kind {
        "claude_signed_out" => return Some(FailureCause::SignIn),
        "claude_model_credits" => return Some(FailureCause::ModelUnavailable),
        "claude_usage_limit" | "claude_model_limit" => return Some(FailureCause::UsageLimit),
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

pub async fn generate_name(
    agent: &dyn api::Agent,
    prompt: &str,
    model: Option<&str>,
    profile: Option<&str>,
) -> Option<String> {
    let model = if agent.spec().caps.requires_model {
        Some(model.filter(|model| !model.trim().is_empty())?)
    } else {
        None
    };
    let request = OneShot {
        profile,
        model,
        ..title::title_request(prompt)
    };
    let raw = one_shot(agent, request).await.ok()?;
    title::sanitize_title(&raw)
}

pub async fn one_shot(agent: &dyn api::Agent, request: OneShot<'_>) -> Result<String> {
    ONE_SHOTS
        .run(&agent.spec().name, async {
            Ok(agent.one_shot(request, true).await?.text)
        })
        .await
}

fn permission_options(harness_id: &str) -> Option<HarnessOptions> {
    if harness_id.starts_with("acp:") {
        Some(acp::approval_options())
    } else {
        Some((get(harness_id)?.spec().options)())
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
    options.default_permission_mode
}

pub fn service_tier_for<'a>(harness_id: &str, id: &'a str) -> Option<&'a str> {
    (harness_id == "codex" && matches!(id, "default" | "priority")).then_some(id)
}

pub fn supports_steering(harness_id: &str) -> bool {
    get(harness_id).is_some_and(|agent| agent.spec().caps.steering)
}

pub fn supports_command_plan(harness_id: &str) -> bool {
    get(harness_id).and_then(|agent| (agent.spec().options)().plan_activation)
        == Some(options::PlanActivation::Command)
}

pub fn permission_id_for_mode(harness_id: &str, mode: PermissionMode) -> Option<String> {
    permission_options(harness_id)?
        .permission_modes
        .into_iter()
        .find(|choice| PermissionMode::from_id(&choice.id) == Some(mode))
        .map(|choice| choice.id)
}

pub fn registry() -> Vec<Box<dyn api::Agent>> {
    registry_with_acp(crate::acp::runtime::registered_definitions())
}

fn registry_with_acp(
    definitions: Vec<crate::acp::runtime::Definition>,
) -> Vec<Box<dyn api::Agent>> {
    let mut harnesses: Vec<Box<dyn api::Agent>> = vec![
        Box::new(claude::ClaudeCode),
        Box::new(codex::Codex),
        Box::new(opencode::OpenCode),
        Box::new(cursor::Cursor),
        Box::new(antigravity::Antigravity),
    ];
    harnesses.extend(
        definitions
            .into_iter()
            .map(|definition| Box::new(acp::Acp::new(definition)) as Box<dyn api::Agent>),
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
        crate::acp::runtime::stop_one_shots().await;
    }
}

pub fn sign_in_revision(harness: &str, profile: Option<&str>) -> Result<String> {
    use crate::native_store::{claude_config_file, claude_home, codex_home, NativeStore};

    use sha2::{Digest, Sha256};

    let mut vars: Vec<&str> = match harness {
        "claude-code" if profile.is_none() => claude::CLAUDE_CREDENTIAL_VARS.into(),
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
            let home = crate::profiles::home(id, harness)?;
            vec![home.join(".credentials.json"), home.join(".claude.json")]
        }
        ("codex", profile) => {
            let home = profile
                .map(|id| crate::profiles::home(id, harness))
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

pub fn get(id: &str) -> Option<Box<dyn api::Agent>> {
    registry().into_iter().find(|agent| agent.spec().id == id)
}

pub fn resolve(
    id: &str,
    launch: Option<crate::acp::runtime::Definition>,
) -> Option<Box<dyn api::Agent>> {
    match launch {
        Some(launch) => {
            (launch.id == id).then(|| Box::new(acp::Acp::new(launch)) as Box<dyn api::Agent>)
        }
        None if id.starts_with("acp:") => None,
        None => get(id),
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

pub async fn detect_one(agent: &dyn api::Agent, snapshot: bool) -> Option<HarnessInfo> {
    let timing = detect::detect_timing();
    let start = std::time::Instant::now();
    let spec = agent.spec();
    let detected = agent
        .detect(&api::DetectInput {
            snapshot,
            offer_free_models: || hooks::hooks().free_models_offered(),
        })
        .await;
    if timing {
        eprintln!(
            "orx detect: {} ({}): {}ms",
            spec.id,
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
        info.options = (spec.options)();
        info.supports_compaction = spec.caps.compaction;
        info.supports_steering &= spec.caps.steering;
        let configured = info.configured_model.take();
        resolve_model(&mut info, configured.as_deref());
        info
    })
}

pub async fn detect_harness(id: &str) -> Option<HarnessInfo> {
    detect_one(get(id)?.as_ref(), false).await
}

pub async fn detect_harness_snapshot(id: &str) -> Option<HarnessInfo> {
    detect_one(get(id)?.as_ref(), true).await
}

pub async fn detect_harnesses() -> Vec<HarnessInfo> {
    detect_all(false).await
}

fn catalog_harnesses() -> impl Iterator<Item = Box<dyn api::Agent>> {
    registry_with_acp(crate::acp::runtime::catalog_definitions()).into_iter()
}

pub fn catalog_harness_ids() -> Vec<String> {
    catalog_harnesses()
        .map(|agent| agent.spec().id.to_string())
        .collect()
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
