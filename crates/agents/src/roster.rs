use futures::StreamExt;

use system::error::{anyhow, Result};

use crate::api::FailureCause;
use crate::api::{HarnessAuthState, HarnessInfo};
use crate::options::HarnessOptions;
use crate::{acp, antigravity, api, claude, codex, cursor, detect, hooks, opencode};

pub const BUILTIN_HARNESSES: [&str; 5] =
    ["claude-code", "codex", "opencode", "cursor", "antigravity"];

pub fn known_origin(origin: &str) -> bool {
    ["claude-code", "codex", "opencode", "cursor", "unknown"].contains(&origin)
}

pub fn failure_cause(kind: &str, message: &str) -> Option<FailureCause> {
    let specs = builtin_agents().map(api::Agent::spec);
    specs
        .iter()
        .flat_map(|spec| spec.failure_kinds)
        .find(|(known, _)| *known == kind)
        .map(|(_, cause)| *cause)
        .or_else(|| {
            let signs_in = specs.iter().any(|spec| {
                spec.failure_kind_prefix
                    .is_some_and(|prefix| kind.starts_with(prefix))
            });
            crate::kit::failure::from_message(message, signs_in)
        })
}

pub fn harness_options(harness_id: &str) -> Option<HarnessOptions> {
    if harness_id.starts_with("acp:") {
        Some(acp::approval_options())
    } else {
        Some((get(harness_id)?.spec().options)())
    }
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
    harnesses.extend(definitions.into_iter().map(|definition| {
        Box::new(acp::Acp::new(definition, crate::managed::product)) as Box<dyn api::Agent>
    }));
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
        Some(launch) => (launch.id == id).then(|| {
            Box::new(acp::Acp::new(launch, crate::managed::product)) as Box<dyn api::Agent>
        }),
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
    registry_with_acp(crate::acp::catalog_definitions(crate::managed::product)).into_iter()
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
