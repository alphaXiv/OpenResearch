use std::path::Path;
use std::time::Duration;

use futures::StreamExt;

use system::error::{anyhow, Result};

use crate::detect::{HarnessAuthState, HarnessInfo};
use crate::kit::OneShot;
use crate::native_store::{newest_modified, remove_session_path, SessionFiles};
use crate::options::{HarnessOptions, PermissionMode, PlanActivation};
use crate::{acp, antigravity, api, claude, codex, cursor, detect, hooks, opencode, title};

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
    (builtin(harness_id).is_some_and(|agent| agent.spec().caps.service_tiers)
        && matches!(id, "default" | "priority"))
    .then_some(id)
}

pub fn supports_steering(harness_id: &str) -> bool {
    get(harness_id).is_some_and(|agent| agent.spec().caps.steering)
}

pub fn resets_plan(harness_id: &str) -> bool {
    builtin(harness_id).is_some_and(|agent| agent.spec().caps.plan_reset)
}

pub fn supports_command_plan(harness_id: &str) -> bool {
    get(harness_id).and_then(|agent| (agent.spec().options)().plan_activation)
        == Some(PlanActivation::Command)
}

pub fn permission_id_for_mode(harness_id: &str, mode: PermissionMode) -> Option<String> {
    permission_options(harness_id)?
        .permission_modes
        .into_iter()
        .find(|choice| PermissionMode::from_id(&choice.id) == Some(mode))
        .map(|choice| choice.id)
}

pub fn install(hooks: &'static dyn hooks::Hooks) {
    hooks::install_hooks(hooks);
    acp::spec::install_copies(crate::managed::product);
    crate::kit::profiles::install_owners(builtin_agents().map(api::Agent::spec));
}

pub fn registry() -> Vec<Box<dyn api::Agent>> {
    registry_with_acp(crate::acp::registered_definitions())
}

fn registry_with_acp(definitions: Vec<crate::acp::Definition>) -> Vec<Box<dyn api::Agent>> {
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

pub fn builtin(id: &str) -> Option<&'static dyn api::Agent> {
    builtin_agents()
        .into_iter()
        .find(|agent| agent.spec().id == id)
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
        crate::acp::stop_one_shots().await;
    }
}

pub fn sign_in_revision(harness: &str, profile: Option<&str>) -> Result<String> {
    use sha2::{Digest, Sha256};

    let (files, vars) = match builtin(harness) {
        Some(agent) => agent.sign_in_sources(profile)?,
        None => Default::default(),
    };
    let mut times = Vec::new();
    for file in files {
        match std::fs::metadata(&file).and_then(|metadata| metadata.modified()) {
            Ok(time) => times.push(Some(time)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => times.push(None),
            Err(error) => return Err(anyhow!("Couldn't inspect {}: {error}", file.display())),
        }
    }
    let configured: Vec<_> = vars.iter().map(|var| detect::api_key(var)).collect();
    let revision = serde_json::to_vec(&(times, configured))?;
    Ok(format!("{:x}", Sha256::digest(revision)))
}

pub fn get(id: &str) -> Option<Box<dyn api::Agent>> {
    registry().into_iter().find(|agent| agent.spec().id == id)
}

pub fn resolve(id: &str, launch: Option<crate::acp::Definition>) -> Option<Box<dyn api::Agent>> {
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
        crate::kit::selection::resolve_model(&spec.caps, &mut info, configured.as_deref());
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
    registry_with_acp(crate::acp::catalog_definitions()).into_iter()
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

pub fn resolve_model(info: &mut HarnessInfo, configured: Option<&str>) {
    let caps = builtin(&info.id)
        .map(|agent| agent.spec().caps)
        .unwrap_or_default();
    crate::kit::selection::resolve_model(&caps, info, configured);
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize, schemars::JsonSchema)]
pub struct StarterAgent {
    pub profile: Option<String>,
    pub harness: String,
    pub model: Option<String>,
}

impl StarterAgent {
    pub fn missing_opencode_model(&self) -> bool {
        self.harness == "opencode"
            && self
                .model
                .as_deref()
                .is_none_or(|model| model.trim().is_empty())
    }

    pub fn effective_model(&self) -> Option<&str> {
        let honours =
            get(&self.harness).is_some_and(|agent| agent.spec().caps.one_shot_honours_model);
        honours.then_some(self.model.as_deref()).flatten()
    }
}

pub fn delete_isolated_sessions(
    ids: &std::collections::BTreeSet<String>,
    surviving: &std::collections::HashSet<String>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    remove_isolated_sessions(&system::data_dir::data_dir().join("agents"), ids, surviving)
}

fn remove_isolated_sessions(
    agents: &Path,
    ids: &std::collections::BTreeSet<String>,
    surviving: &std::collections::HashSet<String>,
) -> Result<()> {
    let mut deleting = ids
        .iter()
        .filter(|id| !surviving.contains(*id))
        .cloned()
        .collect::<std::collections::HashSet<_>>();
    let codex = agents.join("codex");
    if let (Ok(spawned), Ok(kept)) = (
        codex::codex_spawned_threads(&codex, &deleting),
        codex::codex_spawned_threads(&codex, surviving),
    ) {
        deleting = spawned
            .into_iter()
            .filter(|id| !kept.contains(id))
            .collect();
    }
    let files = isolated_session_files(agents)?;
    for id in &deleting {
        for path in files.get(id).into_iter().flatten() {
            remove_session_path(path)?;
        }
    }
    Ok(())
}

const ISOLATED_HOMES: [fn(&Path) -> Result<SessionFiles>; 3] = [
    claude::isolated_session_files,
    codex::isolated_session_files,
    cursor::isolated_session_files,
];

#[derive(Clone, Copy)]
enum SweepTarget {
    Claude,
    Codex,
    Cursor,
    OpenCode,
}

const SWEEP_ORDER: [SweepTarget; 4] = [
    SweepTarget::Claude,
    SweepTarget::Codex,
    SweepTarget::Cursor,
    SweepTarget::OpenCode,
];

static NEXT_SWEEP_TARGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn sweep_isolated_sessions(
    agents: &Path,
    mut referenced: std::collections::HashSet<String>,
    settle: std::time::Duration,
    budget: std::time::Duration,
) -> Result<bool> {
    let deadline = std::time::Instant::now() + budget;
    let codex_readable = match codex::codex_spawned_threads(&agents.join("codex"), &referenced) {
        Ok(spawned) => {
            referenced.extend(spawned);
            true
        }
        Err(_) => false,
    };
    let first = NEXT_SWEEP_TARGET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut failure = None;
    for step in 0..SWEEP_ORDER.len() {
        if std::time::Instant::now() >= deadline {
            return Ok(true);
        }
        let swept = match SWEEP_ORDER[(first + step) % SWEEP_ORDER.len()] {
            SweepTarget::Codex if !codex_readable => Ok(false),
            SweepTarget::Claude => sweep_isolated_home(
                agents,
                claude::isolated_session_files,
                &referenced,
                settle,
                deadline,
            ),
            SweepTarget::Codex => sweep_isolated_home(
                agents,
                codex::isolated_session_files,
                &referenced,
                settle,
                deadline,
            ),
            SweepTarget::Cursor => sweep_isolated_home(
                agents,
                cursor::isolated_session_files,
                &referenced,
                settle,
                deadline,
            ),
            SweepTarget::OpenCode => {
                opencode::sweep_opencode(agents, &referenced, settle).map(|()| false)
            }
        };
        match swept {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    failure.map_or(Ok(false), Err)
}

fn sweep_isolated_home(
    agents: &Path,
    home: fn(&Path) -> Result<SessionFiles>,
    referenced: &std::collections::HashSet<String>,
    settle: std::time::Duration,
    deadline: std::time::Instant,
) -> Result<bool> {
    for (id, paths) in home(agents)? {
        if referenced.contains(&id)
            || !paths.iter().all(|path| {
                newest_modified(path).is_some_and(|at| at.elapsed().unwrap_or_default() >= settle)
            })
        {
            continue;
        }
        for path in &paths {
            let _ = remove_session_path(path);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(true);
        }
    }
    Ok(false)
}

fn isolated_session_files(agents: &Path) -> Result<SessionFiles> {
    let mut sessions = SessionFiles::new();
    for home in ISOLATED_HOMES {
        for (id, paths) in home(agents)? {
            sessions.entry(id).or_default().extend(paths);
        }
    }
    Ok(sessions)
}
