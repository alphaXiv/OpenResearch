use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chat::TurnHost;
use crate::event::UiEvent;
use orx_store::api_error::ApiError;
use orx_system::command::{ErrorBody, IntoErrorBody, StatusCode, Unlisted};

pub trait HarnessTelemetry: Send + Sync {
    fn capture_detect(
        &self,
        fill_id: uuid::Uuid,
        pass: &'static str,
        duration_ms: u64,
        first_ready_ms: Option<u64>,
        installed: usize,
        ready: usize,
    );
    fn capture_initial(&self, harnesses: &Value);
}

pub struct Harnesses {
    pub turns: Arc<TurnHost>,
    pub fill_in_flight: Arc<std::sync::atomic::AtomicBool>,
    pub claude_catalog_queue: std::sync::Mutex<ClaudeCatalogQueue>,
    pub telemetry: Arc<dyn HarnessTelemetry>,
}

impl Harnesses {
    pub fn new(turns: Arc<TurnHost>, telemetry: Arc<dyn HarnessTelemetry>) -> Self {
        Self {
            turns,
            fill_in_flight: Arc::default(),
            claude_catalog_queue: std::sync::Mutex::default(),
            telemetry,
        }
    }
}

pub enum OpenCodeError {
    Unlisted(&'static str, String),
    Api(ApiError),
}

impl IntoErrorBody for OpenCodeError {
    fn into_error_body(self) -> (StatusCode, ErrorBody) {
        match self {
            Self::Unlisted(code, error) => (
                StatusCode::BAD_REQUEST,
                ErrorBody::Unlisted(Unlisted { error, code }),
            ),
            Self::Api(error) => error.into_error_body(),
        }
    }
}

impl From<crate::error::Error> for OpenCodeError {
    fn from(error: crate::error::Error) -> Self {
        Self::Api(error.into())
    }
}

impl From<ApiError> for OpenCodeError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

pub async fn recheck_opencode(state: &Arc<Harnesses>) {
    if let Some(opencode) = state
        .turns
        .harnesses
        .lock()
        .await
        .as_mut()
        .and_then(|(_, payload)| payload["harnesses"].as_array_mut())
        .and_then(|all| all.iter_mut().find(|h| h["id"] == "opencode"))
    {
        opencode["catalogPending"] = json!(true);
    }
    let state = state.clone();
    tokio::spawn(async move {
        if let Some(info) = crate::harness::detect_harness("opencode").await {
            publish_harness(&state, &info).await;
        }
        state.turns.emit_event(UiEvent::HarnessCatalog {});
    });
}

pub const HARNESS_CACHE_TTL: Duration = Duration::from_secs(60);

pub const FILL_RETRY_FLOOR: Duration = Duration::from_secs(5);

#[derive(Deserialize, Serialize, Default, schemars::JsonSchema)]
pub struct HarnessQuery {
    pub refresh: Option<u8>,
    pub retry: Option<u8>,
    pub harness: Option<String>,
}

pub fn overlay_claude_auth(payload: &mut Value, snapshot: &crate::claude::AuthSnapshot) {
    const FAILED_RECHECK_NOTE: &str = "Could not re-check Claude Code. The last verified configuration is still in use; re-check this agent.";
    let Some(harnesses) = payload.get_mut("harnesses").and_then(Value::as_array_mut) else {
        return;
    };
    let Some(claude) = harnesses.iter_mut().find(|h| {
        h.get("id").and_then(Value::as_str) == Some("claude-code") && h.get("profile").is_none()
    }) else {
        return;
    };
    if claude.get("installed").and_then(Value::as_bool) == Some(false)
        || entry_install_broken(claude)
    {
        return;
    }
    if claude.get("catalogPending").and_then(Value::as_bool) == Some(true) {
        return;
    }
    let entry_was_ready = claude.get("authState").and_then(Value::as_str) == Some("ready");
    claude["authState"] = json!(snapshot.state);
    claude["needsConfigRepair"] = json!(snapshot.credential_conflict);
    claude["authCheckFailed"] = json!(snapshot.auth_check_failed);
    claude["loginEligible"] = json!(
        !snapshot.auth_check_failed
            && !snapshot.runtime_rejected
            && crate::harness::claude::login_eligible_state(
                snapshot.state,
                snapshot.method,
                snapshot.provider.as_deref(),
                snapshot.credential_conflict,
            )
    );
    if let Some(object) = claude.as_object_mut() {
        match snapshot.method {
            Some(method) => {
                object.insert("authMethod".into(), json!(method));
            }
            None => {
                object.remove("authMethod");
            }
        }
        match &snapshot.provider {
            Some(provider) => {
                object.insert("authProvider".into(), json!(provider));
            }
            None => {
                object.remove("authProvider");
            }
        }
        if snapshot.state != crate::harness::HarnessAuthState::Ready
            || snapshot.method != Some("oauth")
            || snapshot
                .provider
                .as_deref()
                .is_some_and(|provider| provider != "firstParty")
            || !entry_was_ready
        {
            object.remove("account");
            object.remove("accountName");
            object.remove("org");
            object.remove("plan");
        }
    }
    if snapshot.state == crate::harness::HarnessAuthState::Ready {
        claude["authenticated"] = json!(true);
        claude["agentReady"] = json!(true);
        if snapshot.auth_check_failed {
            claude["agentNote"] = json!(FAILED_RECHECK_NOTE);
        } else if !entry_was_ready
            || claude.get("agentNote").and_then(Value::as_str) == Some(FAILED_RECHECK_NOTE)
        {
            if let Some(object) = claude.as_object_mut() {
                object.remove("agentNote");
            }
        }
        return;
    }
    claude["authenticated"] = json!(false);
    claude["agentReady"] = json!(false);
    claude["models"] = json!([]);
    claude.as_object_mut().unwrap().remove("defaultModel");
    if snapshot.credential_conflict {
        claude["agentNote"] = json!("Claude Code reports a subscription login while an Anthropic environment credential is set. Fix or unset that credential, then re-check this agent.");
        return;
    }
    claude["agentNote"] = json!(if snapshot.runtime_rejected {
        crate::harness::claude::auth_recovery_note(snapshot.method, snapshot.provider.as_deref())
    } else {
        match snapshot.state {
            crate::harness::HarnessAuthState::NeedsLogin => {
                if crate::harness::claude::login_eligible_state(
                    snapshot.state,
                    snapshot.method,
                    snapshot.provider.as_deref(),
                    false,
                ) {
                    "Sign in with `claude auth login`, then re-check this agent."
                } else {
                    "Check the configured Claude Code provider with `claude auth status`, then re-check this agent."
                }
            }
            crate::harness::HarnessAuthState::Unknown => {
                "Open a terminal and run `claude auth status`, then re-check this agent."
            }
            crate::harness::HarnessAuthState::Unsupported => {
                "Update Claude Code to 2.1.211 or newer, then re-check this agent."
            }
            crate::harness::HarnessAuthState::Ready => unreachable!(),
        }
    });
}

pub struct ClaudeCatalogRequest {
    pub bin: std::path::PathBuf,
    pub ultracode: bool,
    pub method: Option<&'static str>,
    pub provider: Option<String>,
}

#[derive(Default)]
pub struct ClaudeCatalogQueue {
    pub running: bool,
    pub latest: Option<(std::time::Instant, ClaudeCatalogRequest)>,
}

pub fn claude_catalog_request(
    harnesses: &[crate::harness::HarnessInfo],
) -> Option<ClaudeCatalogRequest> {
    let claude = harnesses
        .iter()
        .find(|h| h.id == "claude-code" && h.agent_ready)?;
    if !crate::harness::claude::external_provider(
        claude.auth_method,
        claude.auth_provider.as_deref(),
    ) {
        return None;
    }
    Some(ClaudeCatalogRequest {
        bin: claude.bin_path.as_ref()?.into(),
        ultracode: claude.claude_ultracode,
        method: claude.auth_method,
        provider: claude.auth_provider.clone(),
    })
}

pub fn enqueue_claude_catalog(
    state: Arc<Harnesses>,
    cached_at: std::time::Instant,
    request: ClaudeCatalogRequest,
) {
    let mut queue = state.claude_catalog_queue.lock().unwrap();
    queue.latest = Some((cached_at, request));
    if queue.running {
        return;
    }
    queue.running = true;
    drop(queue);
    tokio::spawn(async move {
        loop {
            let next = {
                let mut queue = state.claude_catalog_queue.lock().unwrap();
                match queue.latest.take() {
                    Some(next) => next,
                    None => {
                        queue.running = false;
                        return;
                    }
                }
            };
            let (cached_at, request) = next;
            let (models, default_model) =
                crate::harness::claude::external_model_catalog(request.bin, request.ultracode)
                    .await;
            let empty = models.is_empty();
            let mut cache = state.turns.harnesses.lock().await;
            let Some((at, payload)) = cache.as_mut() else {
                continue;
            };
            if *at != cached_at {
                continue;
            }
            let auth = state.turns.claude.auth_snapshot();
            if auth.state != crate::harness::HarnessAuthState::Ready
                || auth.runtime_rejected
                || auth.method != request.method
                || auth.provider != request.provider
            {
                continue;
            }
            let Some(claude) = payload["harnesses"].as_array_mut().and_then(|all| {
                all.iter_mut()
                    .find(|h| h["id"] == "claude-code" && h["agentReady"] == true)
            }) else {
                continue;
            };
            claude["models"] = json!(models);
            crate::harness::resolve_entry(claude, default_model.as_deref())
                .expect("harness models");
            if empty {
                claude["agentNote"] = json!(
                    "Could not load Claude Code models. Re-check this agent or update Claude Code."
                );
            } else if let Some(object) = claude.as_object_mut() {
                object.remove("agentNote");
            }
            drop(cache);
            state.turns.emit_event(UiEvent::HarnessCatalog {});
        }
    });
}

pub fn claude_entry(payload: &Value) -> Option<&Value> {
    payload.get("harnesses")?.as_array()?.iter().find(|h| {
        h.get("id").and_then(Value::as_str) == Some("claude-code") && h.get("profile").is_none()
    })
}

pub fn entry_install_broken(entry: &Value) -> bool {
    entry.get("installBroken").and_then(Value::as_bool) == Some(true)
}

pub fn claude_unspawnable(payload: &Value) -> bool {
    claude_entry(payload).is_none_or(|claude| {
        entry_install_broken(claude)
            || claude.get("installed").and_then(Value::as_bool) != Some(true)
    })
}

pub fn payload_has_ready_claude(payload: &Value) -> bool {
    claude_entry(payload)
        .and_then(|claude| claude.get("agentReady"))
        .and_then(Value::as_bool)
        == Some(true)
}

pub async fn harnesses_payload(state: &Arc<Harnesses>, q: &HarnessQuery) -> Value {
    let mut payload = detected_harnesses(state, q).await;
    crate::model_feed::annotate_models(&mut payload);
    payload
}

pub async fn detected_harnesses(state: &Arc<Harnesses>, q: &HarnessQuery) -> Value {
    let retried = q.retry == Some(1) && state.turns.claude.clear_runtime_rejection();
    if let (Some(1), Some(id)) = (q.refresh, q.harness.as_deref()) {
        if !state
            .fill_in_flight
            .load(std::sync::atomic::Ordering::Acquire)
        {
            if let Some(info) = crate::harness::detect_harness(id).await {
                publish_harness(state, &info).await;
            }
        }
    } else if q.refresh == Some(1) || retried {
        state.turns.claude.reserve_auth_check();
        let harnesses = crate::harness::detect_harnesses().await;
        let catalog = claude_catalog_request(&harnesses);
        let (mut payload, announce) = finish_harnesses_payload(state, harnesses, false).await;
        let cached_at = std::time::Instant::now();
        spawn_cursor_account_details(state, &mut payload, cached_at);
        *state.turns.harnesses.lock().await = Some((cached_at, payload.clone()));
        if let Some(catalog) = catalog {
            enqueue_claude_catalog(state.clone(), cached_at, catalog);
        }
        emit_auth_announcement(state, announce);
        return payload;
    }
    let mut cache = state.turns.harnesses.lock().await;
    if let Some((at, payload)) = cache.as_ref() {
        let auth = state.turns.claude.auth_snapshot();
        let promotable = auth.state == crate::harness::HarnessAuthState::Ready
            && !payload_has_ready_claude(payload);
        let wants_fill = payload_is_provisional(payload) || promotable;
        if at.elapsed() >= HARNESS_CACHE_TTL || (wants_fill && at.elapsed() >= FILL_RETRY_FLOOR) {
            spawn_catalog_fill(state.clone(), *at, uuid::Uuid::new_v4());
        }
        let mut out = payload.clone();
        drop(cache);
        overlay_claude_auth(&mut out, &auth);
        if let Err(error) = crate::agent_profiles::reconcile(&mut out) {
            eprintln!("orx up: agent profiles: {error}");
        }
        return out;
    }
    seed_harnesses_locked(state, &mut cache).await
}

pub async fn publish_harness(state: &Arc<Harnesses>, info: &crate::harness::HarnessInfo) {
    let mut info = info.clone();
    apply_model_override(state, &mut info);
    if info.id == "claude-code" {
        if let Some(probe) = info.auth_observation.as_ref() {
            state.turns.claude.observe_auth_probe(probe);
        }
    }
    let catalog = claude_catalog_request(std::slice::from_ref(&info));
    let mut cache = state.turns.harnesses.lock().await;
    let claim = cache.is_some();
    if !claim {
        seed_harnesses_locked(state, &mut cache).await;
    }
    let Some((at, payload)) = cache.as_mut() else {
        return;
    };
    let Some(slot) = payload["harnesses"].as_array_mut().and_then(|all| {
        all.iter_mut()
            .find(|h| h["id"].as_str() == Some(info.id.as_str()) && h.get("profile").is_none())
    }) else {
        return;
    };
    *slot = json!(info);
    if claim {
        *at = std::time::Instant::now();
    }
    let cached_at = *at;
    let lookup_voided = claim
        && payload["harnesses"].as_array().is_some_and(|all| {
            all.iter()
                .any(|h| h["id"] == "cursor" && h["accountLoading"] == true)
        });
    if lookup_voided || info.id == "cursor" {
        spawn_cursor_account_details(state, payload, cached_at);
    }
    let base = payload["harnesses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry.get("profile").is_none())
        .cloned()
        .collect::<Vec<_>>();
    drop(cache);
    match crate::agent_profiles::entries(&base).await {
        Ok(profiles) => {
            let mut cache = state.turns.harnesses.lock().await;
            if let Some((at, payload)) = cache.as_mut() {
                if *at == cached_at {
                    if let Some(all) = payload["harnesses"].as_array_mut() {
                        all.retain(|entry| entry.get("profile").is_none());
                        all.extend(profiles);
                    }
                }
            }
        }
        Err(error) => eprintln!("orx up: agent profiles: {error}"),
    }
    if let Some(catalog) = catalog {
        enqueue_claude_catalog(state.clone(), cached_at, catalog);
    }
    state.turns.emit_event(UiEvent::HarnessCatalog {});
}

pub async fn seed_harnesses_locked(
    state: &Arc<Harnesses>,
    cache: &mut Option<(std::time::Instant, Value)>,
) -> Value {
    let started = std::time::Instant::now();
    let harnesses = crate::harness::detect_harnesses_snapshot().await;
    let installed = harnesses.iter().filter(|h| h.installed).count();
    let fill_id = uuid::Uuid::new_v4();
    let snapshot_ms = started.elapsed().as_millis() as u64;
    let (mut payload, _) = finish_harnesses_payload(state, harnesses, true).await;
    let cached_at = std::time::Instant::now();
    spawn_cursor_account_details(state, &mut payload, cached_at);
    *cache = Some((cached_at, payload.clone()));
    let telemetry = state.telemetry.clone();
    tokio::task::spawn_blocking(move || {
        telemetry.capture_detect(fill_id, "snapshot", snapshot_ms, None, installed, 0);
    });
    spawn_catalog_fill(state.clone(), cached_at, fill_id);
    payload
}

pub fn apply_model_override(state: &Arc<Harnesses>, info: &mut crate::harness::HarnessInfo) {
    if info.id == "opencode" {
        if let Some(model) = state.turns.opencode.model_override.as_deref() {
            crate::harness::resolve_model(info, Some(model));
        }
    }
}

pub async fn finish_harnesses_payload(
    state: &Arc<Harnesses>,
    harnesses: Vec<crate::harness::HarnessInfo>,
    provisional: bool,
) -> (Value, Option<crate::claude::AuthSnapshot>) {
    if !provisional {
        if let Some(probe) = harnesses
            .iter()
            .find(|h| h.id == "claude-code")
            .and_then(|h| h.auth_observation.as_ref())
        {
            state.turns.claude.observe_auth_probe(probe);
        }
    }
    let mut harnesses = harnesses;
    for info in &mut harnesses {
        apply_model_override(state, info);
    }
    let mut payload = json!({ "harnesses": harnesses });
    let mut snapshot = state.turns.claude.auth_snapshot();
    if snapshot.state == crate::harness::HarnessAuthState::Ready && claude_unspawnable(&payload) {
        state
            .turns
            .claude
            .defer_auth_verification(snapshot.generation);
        snapshot = state.turns.claude.auth_snapshot();
    }
    let announce = (!provisional).then_some(snapshot.clone());
    overlay_claude_auth(&mut payload, &snapshot);
    if let Some(base) = payload["harnesses"].as_array() {
        match crate::agent_profiles::entries(base).await {
            Ok(profiles) => {
                let all = payload["harnesses"].as_array_mut().unwrap();
                all.extend(profiles);
            }
            Err(error) => {
                eprintln!("orx up: agent profiles: {error}");
            }
        }
    }
    if let Err(error) = crate::agent_profiles::reconcile(&mut payload) {
        eprintln!("orx up: agent profiles: {error}");
    }
    if !provisional {
        state.telemetry.capture_initial(&payload);
    }
    (payload, announce)
}

pub fn emit_auth_announcement(
    state: &Arc<Harnesses>,
    announce: Option<crate::claude::AuthSnapshot>,
) {
    if let Some(snap) = announce {
        if state.turns.claude.claim_auth_announcement(snap.generation) {
            state.turns.emit_event(UiEvent::HarnessAuth {
                harness: "claude-code",
                auth_state: snap.state,
            });
        }
    }
}

pub fn payload_is_provisional(payload: &Value) -> bool {
    payload["harnesses"].as_array().is_some_and(|all| {
        all.iter()
            .any(|h| h["catalogPending"].as_bool() == Some(true))
    })
}

pub fn spawn_cursor_account_details(
    state: &Arc<Harnesses>,
    payload: &mut Value,
    cached_at: std::time::Instant,
) {
    let cursor = payload["harnesses"].as_array_mut().and_then(|items| {
        items.iter_mut().find(|h| {
            h["id"] == "cursor"
                && h["authenticated"] == true
                && h["catalogPending"].as_bool() != Some(true)
        })
    });
    if let Some(cursor) = cursor {
        if let Some(bin) = cursor["binPath"].as_str().map(std::path::PathBuf::from) {
            cursor["accountLoading"] = json!(true);
            let cache = state.turns.harnesses.clone();
            tokio::spawn(async move {
                let details = crate::harness::cursor::account_details(&bin).await;
                let mut cache = cache.lock().await;
                let Some((at, payload)) = cache.as_mut() else {
                    return;
                };
                if *at != cached_at {
                    return;
                }
                let Some(cursor) = payload["harnesses"]
                    .as_array_mut()
                    .and_then(|items| items.iter_mut().find(|h| h["id"] == "cursor"))
                else {
                    return;
                };
                cursor["accountLoading"] = json!(false);
                if let Some(details) = details {
                    for (source, target) in [("userEmail", "account"), ("subscriptionTier", "plan")]
                    {
                        if let Some(value) =
                            details[source].as_str().filter(|value| !value.is_empty())
                        {
                            cursor[target] = json!(value);
                        }
                    }
                }
            });
        }
    }
}

pub fn spawn_catalog_fill(
    state: Arc<Harnesses>,
    snapshot_at: std::time::Instant,
    fill_id: uuid::Uuid,
) {
    if state
        .fill_in_flight
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    state.turns.claude.reserve_auth_check();
    tokio::spawn(async move {
        let _fill = FillGuard(state.fill_in_flight.clone());
        let started = std::time::Instant::now();
        let mut stream = std::pin::pin!(crate::harness::detect_harnesses_each());
        let mut ordered = Vec::new();
        let mut first_ready_ms = None;
        while let Some((index, mut info)) = futures::StreamExt::next(&mut stream).await {
            apply_model_override(&state, &mut info);
            if info.id == "claude-code" {
                if let Some(probe) = info.auth_observation.as_ref() {
                    state.turns.claude.observe_auth_probe(probe);
                }
            }
            let mut published = false;
            {
                let mut cache = state.turns.harnesses.lock().await;
                if let Some((at, payload)) = cache.as_mut() {
                    if *at == snapshot_at {
                        if let Some(slot) = payload["harnesses"].as_array_mut().and_then(|all| {
                            all.iter_mut().find(|h| {
                                h["id"].as_str() == Some(info.id.as_str())
                                    && h.get("profile").is_none()
                            })
                        }) {
                            *slot = json!(info);
                            published = true;
                        }
                    }
                }
            }
            if !published {
                ordered.push((index, info));
                continue;
            }
            state.turns.emit_event(UiEvent::HarnessCatalog {});
            if first_ready_ms.is_none()
                && info.agent_ready
                && (info.id != "claude-code"
                    || state.turns.claude.auth_snapshot().state
                        == crate::harness::HarnessAuthState::Ready)
            {
                first_ready_ms = Some(started.elapsed().as_millis() as u64);
            }
            ordered.push((index, info));
        }
        ordered.sort_by_key(|(index, _)| *index);
        let harnesses: Vec<crate::harness::HarnessInfo> =
            ordered.into_iter().map(|(_, info)| info).collect();
        let catalog = claude_catalog_request(&harnesses);
        let (mut payload, announce) = finish_harnesses_payload(&state, harnesses, false).await;
        let installed = payload["harnesses"]
            .as_array()
            .map(|all| all.iter().filter(|h| h["installed"] == true).count())
            .unwrap_or(0);
        let ready = payload["harnesses"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter(|h| h["agentReady"] == true && h["catalogPending"] != true)
                    .count()
            })
            .unwrap_or(0);
        let mut catalog_at = None;
        let committed = {
            let mut cache = state.turns.harnesses.lock().await;
            if !matches!(cache.as_ref(), Some((at, _)) if *at == snapshot_at) {
                false
            } else {
                if first_ready_ms.is_none() && ready > 0 {
                    first_ready_ms = Some(started.elapsed().as_millis() as u64);
                }
                let filled_at = std::time::Instant::now();
                spawn_cursor_account_details(&state, &mut payload, filled_at);
                *cache = Some((filled_at, payload));
                catalog_at = Some(filled_at);
                true
            }
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        let telemetry = state.telemetry.clone();
        tokio::task::spawn_blocking(move || {
            telemetry.capture_detect(
                fill_id,
                "full",
                duration_ms,
                first_ready_ms,
                installed,
                ready,
            );
        });
        if !committed {
            return;
        }
        if let (Some(catalog), Some(at)) = (catalog, catalog_at) {
            enqueue_claude_catalog(state.clone(), at, catalog);
        }
        state.turns.emit_event(UiEvent::HarnessCatalog {});
        emit_auth_announcement(&state, announce);
    });
}

pub struct FillGuard(Arc<std::sync::atomic::AtomicBool>);

impl Drop for FillGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn preferred_permission_mode(harness: &str, mode: Option<String>) -> Option<String> {
    match mode.as_deref() {
        Some("plan") => crate::harness::effective_permission_id(harness, None),
        _ => mode,
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoredAgentSelectionReq {
    pub profile: Option<String>,
    #[schemars(with = "crate::harness::HarnessId")]
    pub harness: String,
    pub model: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub reasoning_level: Option<String>,
}

pub fn stored_agent_selection(
    selection: StoredAgentSelectionReq,
) -> crate::error::Result<crate::store::StoredAgentSelection> {
    if !crate::harness::is_chat_harness(&selection.harness) {
        return Err(crate::error::anyhow!(
            "unknown agent: {}",
            selection.harness
        ));
    }
    let nonempty = |value: Option<String>| value.filter(|item| !item.trim().is_empty());
    let permission_mode = nonempty(selection.permission_mode);
    let service_tier = nonempty(selection.service_tier);
    if permission_mode
        .as_deref()
        .is_some_and(|mode| crate::harness::permission_mode_for(&selection.harness, mode).is_none())
    {
        return Err(crate::error::anyhow!(
            "invalid permission mode for the selected agent"
        ));
    }
    if service_tier
        .as_deref()
        .is_some_and(|tier| crate::harness::service_tier_for(&selection.harness, tier).is_none())
    {
        return Err(crate::error::anyhow!(
            "invalid speed for the selected agent"
        ));
    }
    if let Some(id) = &selection.profile {
        crate::agent_profiles::home(id, &selection.harness)?;
    }
    Ok(crate::store::StoredAgentSelection {
        profile: selection.profile,
        harness: selection.harness.clone(),
        model: nonempty(selection.model),
        service_tier,
        permission_mode: preferred_permission_mode(&selection.harness, permission_mode),
        reasoning_level: nonempty(selection.reasoning_level),
    })
}

pub async fn selected_chat_model(
    state: &Arc<Harnesses>,
    harness: &str,
    profile: Option<&str>,
    model: Option<&str>,
) -> crate::error::Result<Option<String>> {
    let payload = harnesses_payload(state, &HarnessQuery::default()).await;
    crate::harness::selected_model(&payload, harness, profile, model)
}
