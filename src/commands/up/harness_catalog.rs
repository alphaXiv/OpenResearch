use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use agents::{HarnessAuthState, HarnessInfo};

use super::*;

const HARNESS_CACHE_TTL: Duration = Duration::from_secs(60);
const FILL_RETRY_FLOOR: Duration = Duration::from_secs(5);
const CACHE_VERSION: u32 = 1;
const CACHE_FILE: &str = "harness-catalog.json";

type Key = (String, Option<String>);

fn entry_key(info: &HarnessInfo) -> Key {
    (info.id.clone(), info.profile.as_ref().map(|p| p.id.clone()))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DiskCache {
    version: u32,
    #[serde(default)]
    entries: Vec<HarnessInfo>,
}

fn load_disk_cache() -> BTreeMap<Key, HarnessInfo> {
    let path = system::data_dir::data_dir().join(CACHE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(e) => {
            eprintln!(
                "orx up: could not read harness cache {}: {e}",
                path.display()
            );
            return BTreeMap::new();
        }
    };
    match serde_json::from_slice::<DiskCache>(&bytes) {
        Ok(cache) if cache.version == CACHE_VERSION => cache
            .entries
            .into_iter()
            .filter(|e| e.agent_ready && !e.catalog_pending)
            .map(|e| (entry_key(&e), e))
            .collect(),
        Ok(cache) => {
            eprintln!(
                "orx up: ignoring harness cache {} (version {})",
                path.display(),
                cache.version
            );
            BTreeMap::new()
        }
        Err(e) => {
            eprintln!(
                "orx up: could not parse harness cache {}: {e}",
                path.display()
            );
            BTreeMap::new()
        }
    }
}

fn same_account(prev: &HarnessInfo, fresh: &HarnessInfo) -> bool {
    (prev.auth_method.is_none()
        || fresh.auth_method.is_none()
        || prev.auth_method == fresh.auth_method)
        && (prev.auth_provider.is_none()
            || fresh.auth_provider.is_none()
            || prev.auth_provider == fresh.auth_provider)
        && (prev.account.is_none() || fresh.account.is_none() || prev.account == fresh.account)
}

fn merge(previous: Option<&HarnessInfo>, mut fresh: HarnessInfo) -> HarnessInfo {
    let Some(prev) = previous.filter(|p| p.agent_ready && !p.catalog_pending) else {
        return fresh;
    };
    let down = !fresh.installed
        || fresh.install_broken
        || fresh.adapter_missing
        || fresh.needs_config_repair
        || matches!(
            fresh.auth_state,
            HarnessAuthState::NeedsLogin | HarnessAuthState::Unsupported
        )
        || (fresh.id.starts_with("acp:")
            && prev.bin_path.is_some()
            && fresh.bin_path.is_some()
            && prev.bin_path != fresh.bin_path);
    if down {
        return fresh;
    }
    if !same_account(prev, &fresh) {
        return fresh;
    }
    if fresh.catalog_pending
        || (!fresh.agent_ready && fresh.auth_state == HarnessAuthState::Unknown)
    {
        if !fresh.catalog_pending {
            eprintln!(
                "orx up: keeping cached {} catalog: {}",
                fresh.id,
                fresh.agent_note.as_deref().unwrap_or("probe failed")
            );
        }
        fresh.bin_path = fresh.bin_path.or_else(|| prev.bin_path.clone());
        fresh.version = fresh.version.or_else(|| prev.version.clone());
        fresh.logo = fresh.logo.or_else(|| prev.logo.clone());
        fresh.authenticated = prev.authenticated;
        fresh.auth_state = prev.auth_state;
        fresh.auth_method = fresh.auth_method.or(prev.auth_method);
        fresh.auth_provider = fresh.auth_provider.or_else(|| prev.auth_provider.clone());
        fresh.agent_ready = true;
        fresh.auth_check_failed = false;
        fresh.models_failed = false;
        fresh.catalog_pending = false;
        fresh.catalog_empty = prev.catalog_empty;
        fresh.supports_steering = prev.supports_steering && agents::supports_steering(&fresh.id);
        fresh.models = prev.models.clone();
        if fresh.id == "opencode" {
            for prev_fp in &prev.found_providers {
                if let Some(existing) = fresh
                    .found_providers
                    .iter_mut()
                    .find(|fp| fp.id == prev_fp.id)
                {
                    for source in &prev_fp.sources {
                        if !existing.sources.contains(source) {
                            existing.sources.push(source.clone());
                        }
                    }
                    for var in &prev_fp.env {
                        if !existing.env.contains(var) {
                            existing.env.push(var.clone());
                        }
                    }
                } else {
                    fresh.found_providers.push(prev_fp.clone());
                }
            }
        }
        if !fresh.disconnected_providers.is_empty() {
            fresh.models.retain(|model| {
                let Some((provider, _)) = model.id.split_once('/') else {
                    return true;
                };
                if !fresh.disconnected_providers.iter().any(|p| p == provider) {
                    return true;
                }
                provider == "opencode" && model.is_free()
            });
            fresh
                .found_providers
                .retain(|fp| !fresh.disconnected_providers.iter().any(|p| p == &fp.id));
            if fresh.models.is_empty() && !prev.models.is_empty() {
                fresh.authenticated = false;
                fresh.agent_ready = false;
                fresh.auth_state = HarnessAuthState::NeedsLogin;
                fresh.default_model = None;
                return fresh;
            }
        }
        fresh.agent_note = None;
        let preferred = prev
            .default_model
            .as_deref()
            .filter(|id| fresh.models.iter().any(|model| model.id == *id));
        agents::resolve_model(&mut fresh, preferred);
    }
    if !fresh.agent_ready {
        return fresh;
    }
    if fresh.models_failed && !prev.models.is_empty() {
        eprintln!(
            "orx up: keeping cached {} models: {}",
            fresh.id,
            fresh.agent_note.as_deref().unwrap_or("unavailable")
        );
        let preferred = fresh
            .default_model
            .clone()
            .or_else(|| prev.default_model.clone());
        fresh.models = prev.models.clone();
        agents::resolve_model(&mut fresh, preferred.as_deref());
        fresh.agent_note = None;
    }
    if fresh.auth_check_failed
        && fresh.auth_state == HarnessAuthState::Unknown
        && prev.auth_state == HarnessAuthState::Ready
    {
        fresh.auth_state = HarnessAuthState::Ready;
        fresh.auth_check_failed = false;
        fresh.agent_note = None;
    }
    fresh.account = fresh.account.or_else(|| prev.account.clone());
    fresh.account_name = fresh.account_name.or_else(|| prev.account_name.clone());
    fresh.org = fresh.org.or_else(|| prev.org.clone());
    fresh.plan = fresh.plan.or_else(|| prev.plan.clone());
    fresh
}

struct FillGuard(Arc<AtomicBool>);
impl Drop for FillGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

struct CatalogState {
    seeded: bool,
    dirty: bool,
    refreshed_at: Option<std::time::Instant>,
    entries: BTreeMap<Key, HarnessInfo>,
    entry_seq: HashMap<Key, u64>,
    rejected_profiles: HashMap<Key, HarnessAuthState>,
    last_saved: Option<(PathBuf, Vec<u8>)>,
    published: Arc<std::sync::Mutex<Option<Value>>>,
    moving: Arc<AtomicBool>,
}

fn apply_profile_rejection(info: &mut HarnessInfo, state: HarnessAuthState) {
    info.authenticated = false;
    info.agent_ready = false;
    info.auth_state = state;
    info.models.clear();
    info.default_model = None;
    info.agent_note = Some("Sign in to this account again, then re-check this agent.".to_string());
}

impl CatalogState {
    fn is_stale(&self, key: &Key, seq: u64) -> bool {
        self.entry_seq
            .get(key)
            .is_some_and(|&current| current > seq)
            || (key.1.is_some()
                && self
                    .entry_seq
                    .get(&(key.0.clone(), None))
                    .is_some_and(|&current| current > seq))
    }

    fn put(&mut self, seq: u64, info: HarnessInfo, model_override: Option<&str>) -> bool {
        let key = entry_key(&info);
        if self.is_stale(&key, seq) {
            return false;
        }
        if seq > 0 {
            self.entry_seq.insert(key.clone(), seq);
        }
        let mut merged = merge(self.entries.get(&key), info);
        if let Some(&rejected_state) = self.rejected_profiles.get(&key) {
            if merged.installed && !merged.install_broken && !merged.needs_config_repair {
                apply_profile_rejection(&mut merged, rejected_state);
            }
        }
        if key.1.is_none() && merged.id == "opencode" {
            if let Some(model) = model_override {
                agents::resolve_model(&mut merged, Some(model));
            }
        }
        let claude_base = key.1.is_none() && key.0 == "claude-code";
        self.entries.insert(key, merged);
        if claude_base {
            self.sync_claude_auth();
        }
        true
    }

    fn sync_claude_auth(&mut self) {
        let auth = agents::claude::host().auth_snapshot();
        if auth.runtime_rejected
            || auth.credential_conflict
            || matches!(
                auth.state,
                HarnessAuthState::NeedsLogin | HarnessAuthState::Unsupported
            )
        {
            if let Some(info) = self.entries.get_mut(&("claude-code".to_string(), None)) {
                let was_ready = info.agent_ready;
                agents::claude::overlay_auth(info, &auth);
                if was_ready && !info.agent_ready {
                    self.persist();
                }
            }
        }
    }

    fn persist(&mut self) {
        if self.moving.load(Ordering::Acquire) {
            self.dirty = true;
            return;
        }
        let path = system::data_dir::data_dir().join(CACHE_FILE);
        let entries: Vec<HarnessInfo> = self
            .entries
            .values()
            .filter(|e| e.agent_ready && !e.catalog_pending)
            .cloned()
            .collect();
        let Ok(bytes) = serde_json::to_vec(&DiskCache {
            version: CACHE_VERSION,
            entries,
        })
        .map_err(|e| eprintln!("orx up: could not serialize harness cache: {e}")) else {
            return;
        };
        if self
            .last_saved
            .as_ref()
            .is_some_and(|(p, b)| *p == path && *b == bytes)
        {
            self.dirty = false;
            return;
        }
        let write = || -> system::error::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            system::atomic_write_with_mode(&path, &bytes, Some(0o600))
        };
        match write() {
            Ok(()) => {
                self.dirty = false;
                self.last_saved = Some((path, bytes));
            }
            Err(e) => eprintln!(
                "orx up: could not write harness cache {}: {e}",
                path.display()
            ),
        }
    }

    fn retain_valid(&mut self, seq: u64, prune_harnesses: bool) {
        let valid_ids: Option<HashSet<String>> =
            prune_harnesses.then(|| agents::catalog_harness_ids().into_iter().collect());
        let valid_profiles: Option<HashSet<String>> = agents::profiles::list()
            .ok()
            .map(|list| list.into_iter().map(|p| p.identity.id).collect());
        let before = self.entries.len();
        self.entries.retain(|key, _| {
            let keep = valid_ids.as_ref().is_none_or(|ids| ids.contains(&key.0))
                && valid_profiles
                    .as_ref()
                    .is_none_or(|ids| key.1.as_deref().is_none_or(|id| ids.contains(id)));
            if !keep {
                self.entry_seq.insert(key.clone(), seq);
                self.rejected_profiles.remove(key);
            }
            keep
        });
        if self.entries.len() != before {
            self.persist();
        }
    }

    fn render(&self) -> Value {
        let mut claude_auth = agents::claude::host().auth_snapshot();
        let mut list = Vec::new();
        for id in agents::catalog_harness_ids() {
            let Some(mut info) = self.entries.get(&(id, None)).cloned() else {
                continue;
            };
            if info.id == "claude-code" {
                if claude_auth.state == HarnessAuthState::Ready
                    && (!info.installed || info.install_broken)
                {
                    agents::claude::host().defer_auth_verification(claude_auth.generation);
                    claude_auth = agents::claude::host().auth_snapshot();
                }
                agents::claude::overlay_auth(&mut info, &claude_auth);
            }
            list.push(json!(info));
        }
        for profile in agents::profiles::list().unwrap_or_default() {
            if let Some(base) = self.entries.get(&(profile.harness.clone(), None)) {
                let key = (profile.harness.clone(), Some(profile.identity.id.clone()));
                let mut info = self
                    .entries
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| agents::profiles::snapshot_entry(base, &profile, false));
                info.profile = Some(profile.identity);
                list.push(json!(info));
            }
        }
        let mut payload = json!({ "harnesses": list });
        if let Err(e) = agents::profiles::attach_labels(&mut payload) {
            eprintln!("orx up: agent labels: {e}");
        }
        payload
    }

    fn publish(&self) -> Value {
        let payload = self.render();
        *self.published.lock().unwrap() = Some(payload.clone());
        payload
    }
}

pub(super) struct HarnessCatalog {
    inner: std::sync::Mutex<CatalogState>,
    seed_lock: tokio::sync::Mutex<()>,
    filling: Arc<AtomicBool>,
    probe_seq: AtomicU64,
}

impl HarnessCatalog {
    pub(super) fn new(
        published: Arc<std::sync::Mutex<Option<Value>>>,
        moving: Arc<AtomicBool>,
    ) -> Self {
        Self {
            inner: std::sync::Mutex::new(CatalogState {
                seeded: false,
                dirty: false,
                refreshed_at: None,
                entries: BTreeMap::new(),
                entry_seq: HashMap::new(),
                rejected_profiles: HashMap::new(),
                last_saved: None,
                published,
                moving,
            }),
            seed_lock: tokio::sync::Mutex::new(()),
            filling: Arc::new(AtomicBool::new(false)),
            probe_seq: AtomicU64::new(1),
        }
    }

    pub(super) fn wait_persist_idle(&self) {
        drop(self.inner.lock().unwrap());
    }

    pub(super) fn flush_disk_cache(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.seeded && inner.dirty {
            inner.persist();
        }
    }

    pub(super) fn cached_payload(&self) -> Option<Value> {
        let inner = self.inner.lock().unwrap();
        inner.seeded.then(|| inner.render())
    }

    pub(super) fn republish(&self) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.seeded {
            return;
        }
        inner.sync_claude_auth();
        inner.retain_valid(self.probe_seq.fetch_add(1, Ordering::SeqCst), false);
        inner.publish();
    }

    pub(super) fn mark_profile_auth(&self, harness: &str, profile: &str, state: HarnessAuthState) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.seeded {
            return;
        }
        if matches!(
            state,
            HarnessAuthState::NeedsLogin | HarnessAuthState::Unsupported
        ) {
            let key = (harness.to_string(), Some(profile.to_string()));
            let seq = self.probe_seq.fetch_add(1, Ordering::SeqCst);
            inner.entry_seq.insert(key.clone(), seq);
            inner.rejected_profiles.insert(key.clone(), state);
            if let Some(info) = inner.entries.get_mut(&key) {
                apply_profile_rejection(info, state);
                inner.persist();
            }
        }
        inner.publish();
    }

    fn clear_profile_rejections(&self, harness: Option<&str>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.rejected_profiles.len();
        match harness {
            Some(id) => inner.rejected_profiles.retain(|(h, _), _| h != id),
            None => inner.rejected_profiles.clear(),
        }
        inner.rejected_profiles.len() != before
    }
}

pub(super) fn spawn_agent_updates(state: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            update_agents(&state, |harness| {
                harness_setup::keep_current(harness, &state.agent)
            })
            .await;
            tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
        }
    });
}

async fn update_agents<F>(state: &AppState, keep_current: impl Fn(&'static str) -> F)
where
    F: std::future::Future<Output = system::error::Result<bool>>,
{
    let fresh = state
        .harnesses
        .inner
        .lock()
        .unwrap()
        .refreshed_at
        .is_some_and(|at| at.elapsed() < HARNESS_CACHE_TTL);
    let payload = harnesses_payload(
        state,
        &HarnessQuery {
            refresh: (!fresh).then_some(1),
            ..Default::default()
        },
    )
    .await;
    let entries = payload["harnesses"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for harness in agents::managed::harnesses() {
        let auth_states: Vec<&Value> = entries
            .iter()
            .filter(|e| {
                e["id"].as_str().is_some_and(|id| {
                    let agent = agents::managed::key(id);
                    agent == harness || agents::managed::runtime(&agent) == Some(harness)
                })
            })
            .map(|e| &e["authState"])
            .collect();
        if harness != "opencode"
            && !auth_states.is_empty()
            && auth_states.iter().all(|s| *s == "needsLogin")
        {
            continue;
        }
        match keep_current(harness).await {
            Ok(false) => {}
            Ok(true) => detect_and_publish_one(state, harness).await,
            Err(error) => eprintln!("orx up: could not update {harness}: {error:#}"),
        }
    }
}

pub(super) fn spawn_agent_preflight(state: AppState) {
    tokio::spawn(async move {
        let payload = harnesses_payload(&state, &HarnessQuery::default()).await;
        let line: Vec<String> = payload["harnesses"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| {
                let name = h["name"].as_str().unwrap_or("agent");
                if h["agentReady"].as_bool() == Some(true) {
                    match h["account"].as_str() {
                        Some(acct) => format!("{name} ✓ ({acct})"),
                        None => format!("{name} ✓"),
                    }
                } else if h["installBroken"].as_bool() == Some(true) {
                    format!("{name} — installed but failed to run")
                } else if h["catalogPending"].as_bool() == Some(true) {
                    format!("{name} — checking…")
                } else if h["installed"].as_bool() == Some(true) {
                    format!(
                        "{name} — {}",
                        h["agentNote"].as_str().unwrap_or("not ready")
                    )
                } else {
                    format!("{name} — not installed")
                }
            })
            .collect();
        eprintln!("orx up: agents: {}", line.join(" · "));
        let mut settled = payload;
        for _ in 0..45 {
            if !payload_is_provisional(&settled) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            settled = harnesses_payload(&state, &HarnessQuery::default()).await;
        }
        let any_ready = settled["harnesses"]
            .as_array()
            .is_some_and(|all| all.iter().any(|h| h["agentReady"].as_bool() == Some(true)));
        if !payload_is_provisional(&settled) && !any_ready {
            eprintln!("orx up: warning: no coding agent ready — install Claude Code, Codex, OpenCode, Cursor or Antigravity, then connect a local model or sign in.");
        }
    });
}

pub(super) struct AgentHostEvents {
    pub(super) events: UiEvents,
    pub(super) catalog: Arc<HarnessCatalog>,
}

impl agents::api::HostEvents for AgentHostEvents {
    fn auth_changed(&self, harness: &str, auth_state: HarnessAuthState) {
        self.catalog.republish();
        self.events.emit(UiEvent::HarnessAuth {
            harness: harness.to_string(),
            auth_state,
        });
    }

    fn catalog_changed(&self) {
        self.catalog.republish();
        self.events.emit(UiEvent::HarnessCatalog {});
    }

    fn catalog_filling(&self) -> bool {
        self.catalog.filling.load(Ordering::Acquire)
    }
}

pub(super) async fn recheck_opencode(state: &AppState) {
    refresh_harness(state, "opencode", false).await;
}

async fn prune_opencode(state: &AppState, remove: impl FnOnce(&mut HarnessInfo) -> bool) {
    seed_catalog(state, None).await;
    let changed = {
        let mut inner = state.harnesses.inner.lock().unwrap();
        let key = ("opencode".to_string(), None);
        let seq = state.harnesses.probe_seq.fetch_add(1, Ordering::SeqCst);
        inner.entry_seq.insert(key.clone(), seq);
        let changed = if let Some(info) = inner.entries.get_mut(&key) {
            if remove(info) {
                if info.models.is_empty() {
                    info.agent_ready = false;
                    info.default_model = None;
                    info.auth_state = HarnessAuthState::Unknown;
                } else {
                    let current = info
                        .default_model
                        .take()
                        .filter(|id| info.models.iter().any(|model| model.id == *id));
                    agents::resolve_model(info, current.as_deref());
                }
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            inner.persist();
            inner.publish();
        }
        changed
    };
    if changed {
        state.events.emit(UiEvent::HarnessCatalog {});
    }
}

pub(super) async fn prune_opencode_provider(state: &AppState, provider: &str, model: Option<&str>) {
    prune_opencode(state, |info| {
        let before = (info.models.len(), info.found_providers.len());
        let prefix = format!("{provider}/");
        match model {
            Some(model) => {
                let target = format!("{prefix}{model}");
                info.models.retain(|m| m.id != target);
            }
            None => {
                info.models.retain(|m| !m.id.starts_with(&prefix));
                info.found_providers.retain(|fp| fp.id != provider);
            }
        }
        (info.models.len(), info.found_providers.len()) != before
    })
    .await;
    refresh_harness(state, "opencode", false).await;
}

pub(super) async fn prune_opencode_env(state: &AppState, key: &str) {
    prune_opencode(state, |info| {
        let removed: HashSet<String> = info
            .found_providers
            .iter()
            .filter(|fp| {
                !fp.sources.is_empty()
                    && fp.sources.iter().all(|s| s == "env")
                    && fp.env.iter().any(|var| var == key)
            })
            .map(|fp| fp.id.clone())
            .collect();
        if removed.is_empty() {
            return false;
        }
        info.models.retain(|m| {
            m.id.split_once('/')
                .is_none_or(|(provider, _)| !removed.contains(provider))
        });
        info.found_providers.retain(|fp| !removed.contains(&fp.id));
        true
    })
    .await;
    refresh_harness(state, "opencode", false).await;
}

pub(super) async fn refresh_harness(state: &AppState, id: &str, reset: bool) {
    let snapshot = if reset {
        agents::detect_harness_snapshot(id).await
    } else {
        None
    };
    let (probe_id, needs_fill) = {
        let mut inner = state.harnesses.inner.lock().unwrap();
        if !inner.seeded {
            (true, false)
        } else {
            if reset {
                let seq = state.harnesses.probe_seq.fetch_add(1, Ordering::SeqCst);
                inner.entry_seq.insert((id.to_string(), None), seq);
                inner.rejected_profiles.retain(|(h, _), _| h != id);
                inner.entries.retain(|(h, _), _| h != id);
                if let Some(info) = snapshot.clone() {
                    inner.entries.insert((id.to_string(), None), info);
                }
                inner.persist();
            }
            let has_missing = agents::catalog_harness_ids()
                .into_iter()
                .any(|c| !inner.entries.contains_key(&(c, None)));
            (snapshot.is_some() || !reset, has_missing)
        }
    };
    if reset || needs_fill {
        state.harnesses.republish();
        state.events.emit(UiEvent::HarnessCatalog {});
    }
    if needs_fill {
        spawn_catalog_fill(state.clone(), uuid::Uuid::new_v4());
    }
    if probe_id {
        let (state, id) = (state.clone(), id.to_string());
        tokio::spawn(async move { detect_and_publish_one(&state, &id).await });
    }
}

pub(super) async fn remove_harness_install(
    state: AppState,
    id: String,
) -> std::result::Result<(), ApiError> {
    agents::managed::removable_key(&id).map_err(bad_request)?;
    let _data = state.data_dir_gate.lock().await;
    reject_if_moving(&state)?;
    let _setup = agents::managed::lock_installations()
        .map_err(|e| ApiError(StatusCode::CONFLICT, e.to_string()))?;
    if !state
        .chat
        .remove_harness_install(Store::open()?, &id, async {
            let result = agents::managed::uninstall(&id).await;
            refresh_harness(&state, &id, true).await;
            result
        })
        .await?
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Wait for this agent’s running chats to finish or stop them, then remove it again."
                .into(),
        ));
    }
    Ok(())
}

pub(super) async fn harnesses_payload(state: &AppState, q: &HarnessQuery) -> Value {
    let mut payload = detected_harnesses(state, q).await;
    model_feed::annotate_models(&mut payload);
    payload
}

pub(super) async fn detected_harnesses(state: &AppState, q: &HarnessQuery) -> Value {
    let retried = q.retry == Some(1)
        && (agents::claude::host().clear_runtime_rejection()
            | state
                .harnesses
                .clear_profile_rejections(q.harness.as_deref()));
    if let (Some(1), Some(id)) = (q.refresh, q.harness.as_deref()) {
        seed_catalog(state, None).await;
        detect_and_publish_one(state, id).await;
        return state
            .harnesses
            .cached_payload()
            .unwrap_or_else(|| json!({ "harnesses": [] }));
    }
    if q.refresh == Some(1) || retried {
        let payload = refresh_all_now(state).await;
        agents::usage::PLANS.accounts_changed();
        state.events.emit(UiEvent::UsageChanged {});
        return payload;
    }
    let cached = {
        let inner = state.harnesses.inner.lock().unwrap();
        inner.seeded.then(|| {
            let age = inner
                .refreshed_at
                .map(|at| at.elapsed())
                .unwrap_or(HARNESS_CACHE_TTL);
            let pending = inner.entries.values().any(|e| e.catalog_pending);
            (
                inner.render(),
                age >= HARNESS_CACHE_TTL || (pending && age >= FILL_RETRY_FLOOR),
            )
        })
    };
    if let Some((payload, needs_refresh)) = cached {
        if needs_refresh {
            spawn_catalog_fill(state.clone(), uuid::Uuid::new_v4());
        }
        return payload;
    }
    seed_catalog(state, Some(uuid::Uuid::new_v4())).await
}

async fn seed_catalog(state: &AppState, telemetry_fill: Option<uuid::Uuid>) -> Value {
    let _seeding = state.harnesses.seed_lock.lock().await;
    if let Some(payload) = state.harnesses.cached_payload() {
        return payload;
    }
    let started = std::time::Instant::now();
    let snapshots = agents::detect_harnesses_snapshot().await;
    let installed = snapshots.iter().filter(|h| h.installed).count();
    let payload = {
        let mut inner = state.harnesses.inner.lock().unwrap();
        inner.entries = load_disk_cache();
        for snapshot in snapshots {
            inner.put(0, snapshot, state.agent.model_override());
        }
        for profile in agents::profiles::list().unwrap_or_default() {
            if let Some(base) = inner.entries.get(&(profile.harness.clone(), None)).cloned() {
                inner.put(
                    0,
                    agents::profiles::snapshot_entry(&base, &profile, true),
                    None,
                );
            }
        }
        inner.seeded = true;
        if let Some(claude) = inner
            .entries
            .get(&("claude-code".to_string(), None))
            .filter(|info| info.agent_ready && info.auth_state == HarnessAuthState::Ready)
        {
            agents::claude::host()
                .seed_cached_auth(claude.auth_method, claude.auth_provider.clone());
        }
        inner.publish()
    };
    let fill_id = telemetry_fill.unwrap_or_else(uuid::Uuid::new_v4);
    if telemetry_fill.is_some() {
        let ms = started.elapsed().as_millis() as u64;
        tokio::task::spawn_blocking(move || {
            crate::telemetry::harness::capture_detect(fill_id, "snapshot", ms, None, installed, 0);
        });
    }
    spawn_catalog_fill(state.clone(), fill_id);
    payload
}

fn apply_base(state: &AppState, seq: u64, info: HarnessInfo) -> (bool, Option<HarnessInfo>) {
    let key = entry_key(&info);
    let id = info.id.clone();
    let mut inner = state.harnesses.inner.lock().unwrap();
    if inner.is_stale(&key, seq) {
        return (false, None);
    }
    if id == "claude-code" {
        let switched = !info.agent_ready
            && inner
                .entries
                .get(&key)
                .is_some_and(|prev| prev.agent_ready && !same_account(prev, &info));
        if switched {
            let auth = agents::claude::host().auth_snapshot();
            agents::claude::host().defer_auth_verification(auth.generation);
        } else if let Some(probe) = info.auth_observation.as_ref() {
            agents::claude::host().observe_auth_probe(probe);
        }
    }
    if !inner.put(seq, info, state.agent.model_override()) {
        return (false, None);
    }
    inner.persist();
    inner.publish();
    let profiles = agents::builtin(&id).is_some_and(|agent| agent.spec().profile_prefix.is_some());
    let base = (key.1.is_none() && profiles)
        .then(|| {
            inner
                .entries
                .get(&(id, None))
                .filter(|b| !b.catalog_pending)
                .cloned()
        })
        .flatten();
    (true, base)
}

async fn detect_profiles(state: &AppState, seq: u64, base: HarnessInfo) {
    let profiles: Vec<_> = agents::profiles::list()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.harness == base.id)
        .collect();
    if profiles.is_empty() {
        return;
    }
    let detected = futures::future::join_all(
        profiles
            .iter()
            .map(|p| agents::profiles::detect_entry(&base, p)),
    )
    .await;
    {
        let mut inner = state.harnesses.inner.lock().unwrap();
        for entry in detected {
            inner.put(seq, entry, None);
        }
        inner.persist();
        inner.publish();
    }
    state.events.emit(UiEvent::HarnessCatalog {});
}

async fn apply_entry(state: &AppState, seq: u64, info: HarnessInfo) {
    if let (_, Some(base)) = apply_base(state, seq, info) {
        detect_profiles(state, seq, base).await;
    }
}

async fn detect_and_publish_one(state: &AppState, id: &str) {
    seed_catalog(state, None).await;
    let seq = state.harnesses.probe_seq.fetch_add(1, Ordering::SeqCst);
    if id == "claude-code" {
        agents::claude::host().reserve_auth_check();
    }
    if let Some(info) = agents::detect_harness(id).await {
        apply_entry(state, seq, info).await;
    }
    state.events.emit(UiEvent::HarnessCatalog {});
}

pub(super) async fn publish_harness(state: &AppState, info: &HarnessInfo) {
    seed_catalog(state, None).await;
    state
        .harnesses
        .inner
        .lock()
        .unwrap()
        .rejected_profiles
        .remove(&entry_key(info));
    let seq = state.harnesses.probe_seq.fetch_add(1, Ordering::SeqCst);
    apply_entry(state, seq, info.clone()).await;
    state.events.emit(UiEvent::HarnessCatalog {});
}

fn finish_full_refresh(state: &AppState) -> Value {
    let seq = state.harnesses.probe_seq.fetch_add(1, Ordering::SeqCst);
    let payload = {
        let mut inner = state.harnesses.inner.lock().unwrap();
        inner.retain_valid(seq, true);
        inner.seeded = true;
        inner.refreshed_at = Some(std::time::Instant::now());
        inner.persist();
        inner.publish()
    };
    crate::telemetry::harness::capture_initial(&payload);
    let snap = agents::claude::host().auth_snapshot();
    if agents::claude::host().claim_auth_announcement(snap.generation) {
        state.events.emit(UiEvent::HarnessAuth {
            harness: "claude-code".to_string(),
            auth_state: snap.state,
        });
    }
    state.events.emit(UiEvent::HarnessCatalog {});
    payload
}

async fn refresh_all_now(state: &AppState) -> Value {
    seed_catalog(state, None).await;
    let seq = state.harnesses.probe_seq.fetch_add(1, Ordering::SeqCst);
    agents::claude::host().reserve_auth_check();
    futures::future::join_all(
        agents::detect_harnesses()
            .await
            .into_iter()
            .filter_map(|info| apply_base(state, seq, info).1)
            .map(|base| detect_profiles(state, seq, base)),
    )
    .await;
    finish_full_refresh(state)
}

fn spawn_catalog_fill(state: AppState, fill_id: uuid::Uuid) {
    if state.harnesses.filling.swap(true, Ordering::SeqCst) {
        return;
    }
    let _fill = FillGuard(state.harnesses.filling.clone());
    agents::claude::host().reserve_auth_check();
    let seq = state.harnesses.probe_seq.fetch_add(1, Ordering::SeqCst);
    tokio::spawn(async move {
        let _fill = _fill;
        let started = std::time::Instant::now();
        let mut stream = std::pin::pin!(agents::detect_harnesses_each());
        let mut first_ready_ms = None;
        let mut profile_tasks = tokio::task::JoinSet::new();
        while let Some((_, info)) = futures::StreamExt::next(&mut stream).await {
            let ready = info.agent_ready;
            let (applied, profile_base) = apply_base(&state, seq, info);
            if applied {
                if first_ready_ms.is_none() && ready {
                    first_ready_ms = Some(started.elapsed().as_millis() as u64);
                }
                state.events.emit(UiEvent::HarnessCatalog {});
                if let Some(base) = profile_base {
                    let state = state.clone();
                    profile_tasks.spawn(async move {
                        detect_profiles(&state, seq, base).await;
                    });
                }
            }
        }
        while profile_tasks.join_next().await.is_some() {}
        let payload = finish_full_refresh(&state);
        let entries = payload["harnesses"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let installed = entries.iter().filter(|h| h["installed"] == true).count();
        let ready = entries
            .iter()
            .filter(|h| h["agentReady"] == true && h["catalogPending"] != true)
            .count();
        let first_ready_ms =
            first_ready_ms.or_else(|| (ready > 0).then(|| started.elapsed().as_millis() as u64));
        let ms = started.elapsed().as_millis() as u64;
        tokio::task::spawn_blocking(move || {
            crate::telemetry::harness::capture_detect(
                fill_id,
                "full",
                ms,
                first_ready_ms,
                installed,
                ready,
            );
        });
    });
}

pub(super) fn payload_is_provisional(payload: &Value) -> bool {
    payload["harnesses"]
        .as_array()
        .is_some_and(|all| all.iter().any(|h| h["catalogPending"] == true))
}
