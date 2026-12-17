use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::commands::HarnessQuery;
use agents_contract::{Harness, HarnessAuthState, HarnessInfo, HostEvents};

const HARNESS_CACHE_TTL: Duration = Duration::from_secs(60);
const FILL_RETRY_FLOOR: Duration = Duration::from_secs(5);
const CACHE_VERSION: u32 = 1;
const CACHE_FILE: &str = "harness-catalog.json";

type Key = (Harness, Option<String>);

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
    let path = system::paths::data_dir().join(CACHE_FILE);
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
        || (fresh.id.is_acp()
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
        fresh.supports_steering = prev.supports_steering
            && crate::registry::agent(&fresh.id).is_some_and(|agent| agent.spec().caps.steering);
        fresh.models = prev.models.clone();
        if fresh.id == Harness::OpenCode {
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
        crate::registry::resolve_model(&mut fresh, preferred);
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
        crate::registry::resolve_model(&mut fresh, preferred.as_deref());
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
        if key.1.is_none() && merged.id == Harness::OpenCode {
            if let Some(model) = model_override {
                crate::registry::resolve_model(&mut merged, Some(model));
            }
        }
        let claude_base = key.1.is_none() && key.0 == Harness::ClaudeCode;
        self.entries.insert(key, merged);
        if claude_base {
            self.sync_claude_auth();
        }
        true
    }

    fn sync_claude_auth(&mut self) {
        let auth = agents_claude::host().auth_snapshot();
        if auth.runtime_rejected
            || auth.credential_conflict
            || matches!(
                auth.state,
                HarnessAuthState::NeedsLogin | HarnessAuthState::Unsupported
            )
        {
            if let Some(info) = self.entries.get_mut(&(Harness::ClaudeCode, None)) {
                let was_ready = info.agent_ready;
                agents_claude::overlay_auth(info, &auth);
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
        let path = system::paths::data_dir().join(CACHE_FILE);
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
            system::paths::atomic_write_with_mode(&path, &bytes, Some(0o600))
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
        let valid_ids: Option<HashSet<Harness>> =
            prune_harnesses.then(|| crate::registry::catalog_harness_ids().into_iter().collect());
        let valid_profiles: Option<HashSet<String>> = crate::profiles::list()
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
        let mut claude_auth = agents_claude::host().auth_snapshot();
        let mut list = Vec::new();
        for id in crate::registry::catalog_harness_ids() {
            let Some(mut info) = self.entries.get(&(id, None)).cloned() else {
                continue;
            };
            if info.id == Harness::ClaudeCode {
                if claude_auth.state == HarnessAuthState::Ready
                    && (!info.installed || info.install_broken)
                {
                    agents_claude::host().defer_auth_verification(claude_auth.generation);
                    claude_auth = agents_claude::host().auth_snapshot();
                }
                agents_claude::overlay_auth(&mut info, &claude_auth);
            }
            list.push(json!(info));
        }
        for profile in crate::profiles::list().unwrap_or_default() {
            if let Some(base) = self.entries.get(&(profile.harness.clone(), None)) {
                let key = (profile.harness.clone(), Some(profile.identity.id.clone()));
                let mut info = self
                    .entries
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| crate::profiles::snapshot_entry(base, &profile, false));
                info.profile = Some(profile.identity);
                list.push(json!(info));
            }
        }
        let mut payload = json!({ "harnesses": list });
        if let Err(e) = crate::profiles::attach_labels(&mut payload) {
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

pub struct Catalog {
    inner: std::sync::Mutex<CatalogState>,
    seed_lock: tokio::sync::Mutex<()>,
    filling: Arc<AtomicBool>,
    probe_seq: AtomicU64,
    notify: Notify,
}

type Notify = Arc<dyn Fn(CatalogChange<'_>) + Send + Sync>;

pub enum CatalogChange<'a> {
    Catalog,
    Auth {
        harness: &'a Harness,
        state: HarnessAuthState,
    },
    Usage,
    Detected(DetectReport),
    Settled(&'a Value),
}

pub struct DetectReport {
    pub fill: uuid::Uuid,
    pub depth: &'static str,
    pub ms: u64,
    pub first_ready_ms: Option<u64>,
    pub installed: usize,
    pub ready: usize,
}

impl Catalog {
    pub fn new(
        published: Arc<std::sync::Mutex<Option<Value>>>,
        moving: Arc<AtomicBool>,
        notify: impl Fn(CatalogChange<'_>) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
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
            notify: Arc::new(notify),
        })
    }

    pub fn wait_persist_idle(&self) {
        drop(self.inner.lock().unwrap());
    }

    pub fn flush_disk_cache(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.seeded && inner.dirty {
            inner.persist();
        }
    }

    pub fn cached_payload(&self) -> Option<Value> {
        let inner = self.inner.lock().unwrap();
        inner.seeded.then(|| inner.render())
    }

    pub fn republish(&self) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.seeded {
            return;
        }
        inner.sync_claude_auth();
        inner.retain_valid(self.probe_seq.fetch_add(1, Ordering::SeqCst), false);
        inner.publish();
    }

    pub fn mark_profile_auth(&self, harness: &Harness, profile: &str, state: HarnessAuthState) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.seeded {
            return;
        }
        if matches!(
            state,
            HarnessAuthState::NeedsLogin | HarnessAuthState::Unsupported
        ) {
            let key = (harness.clone(), Some(profile.to_string()));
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

    fn clear_profile_rejections(&self, harness: Option<&Harness>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.rejected_profiles.len();
        match harness {
            Some(id) => inner.rejected_profiles.retain(|(h, _), _| h != id),
            None => inner.rejected_profiles.clear(),
        }
        inner.rejected_profiles.len() != before
    }
}

impl Catalog {
    pub async fn recheck_local_models(self: &Arc<Self>) {
        refresh_harness(self, &Harness::OpenCode, false).await;
    }

    pub async fn prune_provider(self: &Arc<Self>, provider: &str, model: Option<&str>) {
        prune_opencode_provider(self, provider, model).await;
    }

    pub async fn refresh(self: &Arc<Self>, id: &Harness, reset: bool) {
        refresh_harness(self, id, reset).await;
    }

    pub async fn detected(self: &Arc<Self>, q: &HarnessQuery) -> Value {
        detected_harnesses(self, q).await
    }

    pub async fn payload(self: &Arc<Self>, q: &HarnessQuery) -> Value {
        let mut payload = detected_harnesses(self, q).await;
        crate::commands::model_feed::annotate_models(&mut payload);
        payload
    }

    pub async fn publish(self: &Arc<Self>, info: &HarnessInfo) {
        publish_harness(self, info).await;
    }

    pub fn fresh(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .refreshed_at
            .is_some_and(|at| at.elapsed() < HARNESS_CACHE_TTL)
    }

    pub async fn redetect(self: &Arc<Self>, id: &Harness) {
        detect_and_publish_one(self, id).await;
    }

    pub fn changed(&self) {
        self.republish();
        (self.notify)(CatalogChange::Catalog);
    }
}

impl HostEvents for Catalog {
    fn auth_changed(&self, harness: &Harness, auth_state: HarnessAuthState) {
        self.republish();
        (self.notify)(CatalogChange::Auth {
            harness,
            state: auth_state,
        });
    }

    fn catalog_changed(&self) {
        self.changed();
    }

    fn catalog_filling(&self) -> bool {
        self.filling.load(Ordering::Acquire)
    }
}

async fn prune_opencode(state: &Arc<Catalog>, remove: impl FnOnce(&mut HarnessInfo) -> bool) {
    seed_catalog(state, None).await;
    let changed = {
        let mut inner = state.inner.lock().unwrap();
        let key = (Harness::OpenCode, None);
        let seq = state.probe_seq.fetch_add(1, Ordering::SeqCst);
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
                    crate::registry::resolve_model(info, current.as_deref());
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
        (state.notify)(CatalogChange::Catalog);
    }
}

async fn prune_opencode_provider(state: &Arc<Catalog>, provider: &str, model: Option<&str>) {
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
    refresh_harness(state, &Harness::OpenCode, false).await;
}

async fn refresh_harness(state: &Arc<Catalog>, id: &Harness, reset: bool) {
    let snapshot = if reset {
        crate::registry::detect(id, crate::registry::Depth::Snapshot).await
    } else {
        None
    };
    let (probe_id, needs_fill) = {
        let mut inner = state.inner.lock().unwrap();
        if !inner.seeded {
            (true, false)
        } else {
            if reset {
                let seq = state.probe_seq.fetch_add(1, Ordering::SeqCst);
                inner.entry_seq.insert((id.clone(), None), seq);
                inner.rejected_profiles.retain(|(h, _), _| h != id);
                inner.entries.retain(|(h, _), _| h != id);
                if let Some(info) = snapshot.clone() {
                    inner.entries.insert((id.clone(), None), info);
                }
                inner.persist();
            }
            let has_missing = crate::registry::catalog_harness_ids()
                .into_iter()
                .any(|c| !inner.entries.contains_key(&(c, None)));
            (snapshot.is_some() || !reset, has_missing)
        }
    };
    if reset || needs_fill {
        state.republish();
        (state.notify)(CatalogChange::Catalog);
    }
    if needs_fill {
        spawn_catalog_fill(state.clone(), uuid::Uuid::new_v4());
    }
    if probe_id {
        let (state, id) = (state.clone(), id.clone());
        tokio::spawn(async move { detect_and_publish_one(&state, &id).await });
    }
}

async fn detected_harnesses(state: &Arc<Catalog>, q: &HarnessQuery) -> Value {
    let retried = q.retry == Some(1)
        && (agents_claude::host().clear_runtime_rejection()
            | state.clear_profile_rejections(q.harness.as_ref()));
    if let (Some(1), Some(id)) = (q.refresh, q.harness.as_ref()) {
        seed_catalog(state, None).await;
        detect_and_publish_one(state, id).await;
        return state
            .cached_payload()
            .unwrap_or_else(|| json!({ "harnesses": [] }));
    }
    if q.refresh == Some(1) || retried {
        let payload = refresh_all_now(state).await;
        crate::usage::PLANS.accounts_changed();
        (state.notify)(CatalogChange::Usage);
        return payload;
    }
    let cached = {
        let inner = state.inner.lock().unwrap();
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

async fn seed_catalog(state: &Arc<Catalog>, telemetry_fill: Option<uuid::Uuid>) -> Value {
    let _seeding = state.seed_lock.lock().await;
    if let Some(payload) = state.cached_payload() {
        return payload;
    }
    let started = std::time::Instant::now();
    let snapshots: Vec<_> = futures::StreamExt::collect::<Vec<_>>(crate::registry::detect_all(
        crate::registry::Depth::Snapshot,
    ))
    .await
    .into_iter()
    .map(|(_, info)| info)
    .collect();
    let installed = snapshots.iter().filter(|h| h.installed).count();
    let payload = {
        let mut inner = state.inner.lock().unwrap();
        inner.entries = load_disk_cache();
        for snapshot in snapshots {
            inner.put(0, snapshot, agents_opencode::host().model_override());
        }
        for profile in crate::profiles::list().unwrap_or_default() {
            if let Some(base) = inner.entries.get(&(profile.harness.clone(), None)).cloned() {
                inner.put(
                    0,
                    crate::profiles::snapshot_entry(&base, &profile, true),
                    None,
                );
            }
        }
        inner.seeded = true;
        if let Some(claude) = inner
            .entries
            .get(&(Harness::ClaudeCode, None))
            .filter(|info| info.agent_ready && info.auth_state == HarnessAuthState::Ready)
        {
            agents_claude::host()
                .seed_cached_auth(claude.auth_method, claude.auth_provider.clone());
        }
        inner.publish()
    };
    let fill_id = telemetry_fill.unwrap_or_else(uuid::Uuid::new_v4);
    if telemetry_fill.is_some() {
        let ms = started.elapsed().as_millis() as u64;
        let notify = state.notify.clone();
        tokio::task::spawn_blocking(move || {
            notify(CatalogChange::Detected(DetectReport {
                fill: fill_id,
                depth: "snapshot",
                ms,
                first_ready_ms: None,
                installed,
                ready: 0,
            }));
        });
    }
    spawn_catalog_fill(state.clone(), fill_id);
    payload
}

fn apply_base(state: &Arc<Catalog>, seq: u64, info: HarnessInfo) -> (bool, Option<HarnessInfo>) {
    let key = entry_key(&info);
    let id = info.id.clone();
    let mut inner = state.inner.lock().unwrap();
    if inner.is_stale(&key, seq) {
        return (false, None);
    }
    if id == Harness::ClaudeCode {
        let switched = !info.agent_ready
            && inner
                .entries
                .get(&key)
                .is_some_and(|prev| prev.agent_ready && !same_account(prev, &info));
        if switched {
            let auth = agents_claude::host().auth_snapshot();
            agents_claude::host().defer_auth_verification(auth.generation);
        } else {
            agents_claude::observe_detection(&info);
        }
    }
    if !inner.put(seq, info, agents_opencode::host().model_override()) {
        return (false, None);
    }
    inner.persist();
    inner.publish();
    let profiles =
        crate::registry::agent(&id).is_some_and(|agent| agent.spec().profile_prefix.is_some());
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

async fn detect_profiles(state: &Arc<Catalog>, seq: u64, base: HarnessInfo) {
    let profiles: Vec<_> = crate::profiles::list()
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
            .map(|p| crate::profiles::detect_entry(&base, p)),
    )
    .await;
    {
        let mut inner = state.inner.lock().unwrap();
        for entry in detected {
            inner.put(seq, entry, None);
        }
        inner.persist();
        inner.publish();
    }
    (state.notify)(CatalogChange::Catalog);
}

async fn apply_entry(state: &Arc<Catalog>, seq: u64, info: HarnessInfo) {
    if let (_, Some(base)) = apply_base(state, seq, info) {
        detect_profiles(state, seq, base).await;
    }
}

async fn detect_and_publish_one(state: &Arc<Catalog>, id: &Harness) {
    seed_catalog(state, None).await;
    let seq = state.probe_seq.fetch_add(1, Ordering::SeqCst);
    if *id == Harness::ClaudeCode {
        agents_claude::host().reserve_auth_check();
    }
    let detected = crate::registry::detect(id, crate::registry::Depth::Full).await;
    if let Some(info) = detected {
        apply_entry(state, seq, info).await;
    }
    (state.notify)(CatalogChange::Catalog);
}

async fn publish_harness(state: &Arc<Catalog>, info: &HarnessInfo) {
    seed_catalog(state, None).await;
    state
        .inner
        .lock()
        .unwrap()
        .rejected_profiles
        .remove(&entry_key(info));
    let seq = state.probe_seq.fetch_add(1, Ordering::SeqCst);
    apply_entry(state, seq, info.clone()).await;
    (state.notify)(CatalogChange::Catalog);
}

fn finish_full_refresh(state: &Arc<Catalog>) -> Value {
    let seq = state.probe_seq.fetch_add(1, Ordering::SeqCst);
    let payload = {
        let mut inner = state.inner.lock().unwrap();
        inner.retain_valid(seq, true);
        inner.seeded = true;
        inner.refreshed_at = Some(std::time::Instant::now());
        inner.persist();
        inner.publish()
    };
    (state.notify)(CatalogChange::Settled(&payload));
    let snap = agents_claude::host().auth_snapshot();
    if agents_claude::host().claim_auth_announcement(snap.generation) {
        (state.notify)(CatalogChange::Auth {
            harness: &Harness::ClaudeCode,
            state: snap.state,
        });
    }
    (state.notify)(CatalogChange::Catalog);
    payload
}

async fn refresh_all_now(state: &Arc<Catalog>) -> Value {
    seed_catalog(state, None).await;
    let seq = state.probe_seq.fetch_add(1, Ordering::SeqCst);
    agents_claude::host().reserve_auth_check();
    futures::future::join_all(
        futures::StreamExt::collect::<Vec<_>>(crate::registry::detect_all(
            crate::registry::Depth::Full,
        ))
        .await
        .into_iter()
        .map(|(_, info)| info)
        .filter_map(|info| apply_base(state, seq, info).1)
        .map(|base| detect_profiles(state, seq, base)),
    )
    .await;
    finish_full_refresh(state)
}

fn spawn_catalog_fill(state: Arc<Catalog>, fill_id: uuid::Uuid) {
    if state.filling.swap(true, Ordering::SeqCst) {
        return;
    }
    let _fill = FillGuard(state.filling.clone());
    agents_claude::host().reserve_auth_check();
    let seq = state.probe_seq.fetch_add(1, Ordering::SeqCst);
    tokio::spawn(async move {
        let _fill = _fill;
        let started = std::time::Instant::now();
        let mut stream = std::pin::pin!(crate::registry::detect_all(crate::registry::Depth::Full));
        let mut first_ready_ms = None;
        let mut profile_tasks = tokio::task::JoinSet::new();
        while let Some((_, info)) = futures::StreamExt::next(&mut stream).await {
            let ready = info.agent_ready;
            let (applied, profile_base) = apply_base(&state, seq, info);
            if applied {
                if first_ready_ms.is_none() && ready {
                    first_ready_ms = Some(started.elapsed().as_millis() as u64);
                }
                (state.notify)(CatalogChange::Catalog);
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
        let notify = state.notify.clone();
        tokio::task::spawn_blocking(move || {
            notify(CatalogChange::Detected(DetectReport {
                fill: fill_id,
                depth: "full",
                ms,
                first_ready_ms,
                installed,
                ready,
            }));
        });
    });
}

pub fn payload_is_provisional(payload: &Value) -> bool {
    payload["harnesses"]
        .as_array()
        .is_some_and(|all| all.iter().any(|h| h["catalogPending"] == true))
}
