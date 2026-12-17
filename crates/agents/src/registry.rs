use futures::StreamExt;

use system::error::{anyhow, Result};

use agents_contract::options::HarnessOptions;
use agents_contract::{Driver, FailureCause, Harness};
use agents_contract::{HarnessAuthState, HarnessInfo};

pub const BUILTIN_HARNESSES: [&str; 5] =
    ["claude-code", "codex", "opencode", "cursor", "antigravity"];

pub fn known_telemetry_harness(id: &str) -> Option<account::telemetry::Harness<'_>> {
    use account::telemetry::Harness;
    if id.starts_with("acp:") {
        return Some(match agents_acp::telemetry_id(id) {
            Some(wire) => Harness::wire(wire),
            None => Harness::unlisted(id),
        });
    }
    BUILTIN_HARNESSES
        .into_iter()
        .find(|known| *known == id)
        .map(Harness::wire)
}

pub fn telemetry_harness(id: &str) -> account::telemetry::Harness<'_> {
    known_telemetry_harness(id).unwrap_or_else(|| account::telemetry::Harness::unlisted(id))
}

pub fn known_origin(origin: &str) -> bool {
    ["claude-code", "codex", "opencode", "cursor", "unknown"].contains(&origin)
}

pub fn failure_cause(kind: &str, message: &str) -> Option<FailureCause> {
    let specs = builtin_agents().map(Driver::spec);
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
            agents_shared::failure::from_message(message, signs_in)
        })
}

pub fn harness_options(harness_id: &str) -> Option<HarnessOptions> {
    if harness_id.starts_with("acp:") {
        Some((agents_contract::specs::ACP.options)())
    } else {
        Some((agent(harness_id)?.spec().options)())
    }
}

pub fn all() -> Vec<Box<dyn Driver>> {
    registry_with_acp(agents_acp::registered_definitions())
        .into_iter()
        .map(|harness| harness as Box<dyn Driver>)
        .collect()
}

fn registry_with_acp(definitions: Vec<agents_acp::Definition>) -> Vec<Box<dyn Harness>> {
    let mut harnesses: Vec<Box<dyn Harness>> = vec![
        Box::new(agents_claude::ClaudeCode),
        Box::new(agents_codex::Codex),
        Box::new(agents_opencode::OpenCode),
        Box::new(agents_cursor::Cursor),
        Box::new(agents_antigravity::Antigravity),
    ];
    harnesses.extend(definitions.into_iter().map(|definition| {
        Box::new(agents_acp::Acp::new(definition, crate::managed::product)) as Box<dyn Harness>
    }));
    harnesses
}

pub fn builtin_agents() -> [&'static dyn Driver; 5] {
    builtin_harnesses().map(|harness| harness as &dyn Driver)
}

pub(crate) fn builtin_harnesses() -> [&'static dyn Harness; 5] {
    [
        &agents_claude::ClaudeCode,
        &agents_codex::Codex,
        &agents_cursor::Cursor,
        &agents_opencode::OpenCode,
        &agents_antigravity::Antigravity,
    ]
}

pub fn sign_in_revision(harness: &str, profile: Option<&str>) -> Result<String> {
    use sha2::{Digest, Sha256};

    let (files, vars) = match lookup(harness) {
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
    let configured: Vec<_> = vars
        .iter()
        .map(|var| agents_shared::detect::api_key(var))
        .collect();
    let revision = serde_json::to_vec(&(times, configured))?;
    Ok(format!("{:x}", Sha256::digest(revision)))
}

pub fn agent(id: &str) -> Option<Box<dyn Driver>> {
    lookup(id).map(|harness| harness as Box<dyn Driver>)
}

pub(crate) fn lookup(id: &str) -> Option<Box<dyn Harness>> {
    let definitions = if id.starts_with("acp:") {
        agents_acp::registered_definitions()
    } else {
        Vec::new()
    };
    registry_with_acp(definitions)
        .into_iter()
        .find(|agent| agent.spec().id == id)
}

pub fn launched(id: &str, launch: agents_acp::Definition) -> Option<Box<dyn Driver>> {
    (launch.id == id)
        .then(|| Box::new(agents_acp::Acp::new(launch, crate::managed::product)) as Box<dyn Driver>)
}

pub fn start_hosts(model_override: Option<String>) {
    let host = agents_opencode::host();
    host.set_model_override(model_override);
    host.start_reaper();
}

pub fn start(catalog: &std::sync::Arc<crate::catalog::Catalog>) {
    agents_claude::host().start(catalog.clone());
    agents_codex::host().start_reaper();
}

pub async fn end_session(session_id: &str, why: agents_contract::EndReason) {
    for agent in builtin_agents() {
        agent.end_session(session_id, why).await;
    }
}

pub async fn shutdown() {
    futures::future::join_all(builtin_agents().map(Driver::shutdown)).await;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Snapshot,
    Full,
}

pub async fn detect(id: &str, depth: Depth) -> Option<HarnessInfo> {
    detect_with(lookup(id)?.as_ref(), depth).await
}

pub async fn detect_launched(launch: agents_acp::Definition, depth: Depth) -> Option<HarnessInfo> {
    detect_with(
        &agents_acp::Acp::new(launch, crate::managed::product),
        depth,
    )
    .await
}

async fn detect_with(agent: &dyn Harness, depth: Depth) -> Option<HarnessInfo> {
    let snapshot = depth == Depth::Snapshot;
    let timing = agents_shared::detect::detect_timing();
    let start = std::time::Instant::now();
    let spec = agent.spec();
    let detected = agent
        .detect(&agents_contract::DetectInput {
            snapshot,
            offer_free_models: agents_opencode::local_models::free_models_offered,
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
        agents_shared::models::selection::resolve_model(
            &spec.caps,
            &mut info,
            configured.as_deref(),
        );
        info
    })
}

fn catalog_harnesses() -> impl Iterator<Item = Box<dyn Harness>> {
    registry_with_acp(agents_acp::catalog_definitions(crate::managed::product)).into_iter()
}

pub fn catalog_harness_ids() -> Vec<String> {
    catalog_harnesses()
        .map(|agent| agent.spec().id.to_string())
        .collect()
}

pub fn detect_all(depth: Depth) -> impl futures::Stream<Item = (usize, HarnessInfo)> {
    catalog_harnesses()
        .enumerate()
        .map(|(i, h)| async move { detect_with(h.as_ref(), depth).await.map(|info| (i, info)) })
        .collect::<futures::stream::FuturesUnordered<_>>()
        .filter_map(std::future::ready)
}

pub fn resolve_model(info: &mut HarnessInfo, configured: Option<&str>) {
    let caps = agent(&info.id)
        .map(|agent| agent.spec().caps)
        .unwrap_or_default();
    agents_shared::models::selection::resolve_model(&caps, info, configured);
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
            agent(&self.harness).is_some_and(|agent| agent.spec().caps.one_shot_honours_model);
        honours.then_some(self.model.as_deref()).flatten()
    }
}

pub fn skips_saved_env(harness: &str, key: &str) -> bool {
    match harness {
        "claude-code" => agents_claude::sign_in_vars().any(|var| var == key),
        "codex" => matches!(key, "CODEX_API_KEY" | "OPENAI_BASE_URL"),
        _ => false,
    }
}
