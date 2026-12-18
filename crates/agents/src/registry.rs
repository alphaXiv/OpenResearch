use futures::StreamExt;

use system::error::{anyhow, Result};

use agents_contract::options::HarnessOptions;
use agents_contract::{Agent, Driver, FailureCause, Harness};
use agents_contract::{HarnessAuthState, HarnessInfo};

pub fn telemetry_harness(harness: &Harness) -> account::telemetry::Harness<'static> {
    use account::telemetry::Harness as Wire;
    if harness.is_acp() {
        return agents_acp::telemetry_id(harness).map_or_else(Wire::custom_acp, Wire::wire);
    }
    Wire::wire(harness.to_string())
}

pub const ORIGIN_MARKERS: [(&str, Harness); 4] = [
    ("CLAUDECODE", Harness::ClaudeCode),
    ("CODEX_THREAD_ID", Harness::Codex),
    ("OPENCODE", Harness::OpenCode),
    ("CURSOR_AGENT", Harness::Cursor),
];

pub fn known_origin(origin: &str) -> bool {
    origin == "unknown"
        || origin
            .parse()
            .is_ok_and(|origin: Harness| ORIGIN_MARKERS.iter().any(|(_, known)| *known == origin))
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

pub fn harness_options(harness_id: &Harness) -> Option<HarnessOptions> {
    if harness_id.is_acp() {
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

fn registry_with_acp(definitions: Vec<agents_acp::Definition>) -> Vec<Box<dyn Agent>> {
    let mut harnesses: Vec<Box<dyn Agent>> = vec![
        Box::new(agents_claude::ClaudeCode),
        Box::new(agents_codex::Codex),
        Box::new(agents_opencode::OpenCode),
        Box::new(agents_cursor::Cursor),
        Box::new(agents_antigravity::Antigravity),
    ];
    harnesses.extend(definitions.into_iter().filter_map(|definition| {
        match agents_acp::Acp::new(definition, crate::managed::product) {
            Ok(acp) => Some(Box::new(acp) as Box<dyn Agent>),
            Err(error) => {
                eprintln!("orx: skipping a saved ACP agent: {error:#}");
                None
            }
        }
    }));
    harnesses
}

pub fn builtin_agents() -> [&'static dyn Driver; 5] {
    builtin_harnesses().map(|harness| harness as &dyn Driver)
}

pub(crate) fn builtin_harnesses() -> [&'static dyn Agent; 5] {
    [
        &agents_claude::ClaudeCode,
        &agents_codex::Codex,
        &agents_cursor::Cursor,
        &agents_opencode::OpenCode,
        &agents_antigravity::Antigravity,
    ]
}

pub fn sign_in_revision(harness: &Harness, profile: Option<&str>) -> Result<String> {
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

pub fn agent(id: &Harness) -> Option<Box<dyn Driver>> {
    lookup(id).map(|harness| harness as Box<dyn Driver>)
}

pub fn require(id: &Harness) -> Result<Box<dyn Driver>> {
    agent(id).ok_or_else(|| unknown_agent(id))
}

pub fn require_requested(id: &Harness) -> Result<Box<dyn Driver>> {
    agent(id.requested()?).ok_or_else(|| anyhow!("unknown agent `{id}`"))
}

pub fn unknown_agent(id: &Harness) -> system::error::Error {
    match id.known() {
        Err(unknown) => unknown.into(),
        Ok(_) => anyhow!("unknown agent `{id}`"),
    }
}

pub(crate) fn lookup(id: &Harness) -> Option<Box<dyn Agent>> {
    let definitions = if id.is_acp() {
        agents_acp::registered_definitions()
    } else {
        Vec::new()
    };
    registry_with_acp(definitions)
        .into_iter()
        .find(|agent| agent.spec().id == *id)
}

pub fn launched(id: &Harness, launch: agents_acp::Definition) -> Result<Option<Box<dyn Driver>>> {
    if agents_acp::harness(&launch)? != *id {
        return Ok(None);
    }
    let acp = agents_acp::Acp::new(launch, crate::managed::product)?;
    Ok(Some(Box::new(acp) as Box<dyn Driver>))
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

pub async fn detect(id: &Harness, depth: Depth) -> Option<HarnessInfo> {
    detect_with(lookup(id)?.as_ref(), depth).await
}

pub async fn detect_launched(
    launch: agents_acp::Definition,
    depth: Depth,
) -> Result<Option<HarnessInfo>> {
    let acp = agents_acp::Acp::new(launch, crate::managed::product)?;
    Ok(detect_with(&acp, depth).await)
}

async fn detect_with(agent: &dyn Agent, depth: Depth) -> Option<HarnessInfo> {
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

fn catalog_harnesses() -> impl Iterator<Item = Box<dyn Agent>> {
    registry_with_acp(agents_acp::catalog_definitions(crate::managed::product)).into_iter()
}

pub fn catalog_harness_ids() -> Vec<Harness> {
    catalog_harnesses()
        .map(|agent| agent.spec().id.clone())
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
    #[schemars(with = "String")]
    pub harness: Harness,
    pub model: Option<String>,
}

impl StarterAgent {
    pub fn missing_opencode_model(&self) -> bool {
        self.harness == Harness::OpenCode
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

pub fn skips_saved_env(harness: &Harness, key: &str) -> bool {
    match harness {
        Harness::ClaudeCode => agents_claude::sign_in_vars().any(|var| var == key),
        Harness::Codex => matches!(key, "CODEX_API_KEY" | "OPENAI_BASE_URL"),
        _ => false,
    }
}
