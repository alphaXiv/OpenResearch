use super::*;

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
        .lock()
        .await
        .as_ref()
        .is_some_and(|(at, _)| at.elapsed() < HARNESS_CACHE_TTL);
    let query = HarnessQuery {
        refresh: (!fresh).then_some(1),
        ..Default::default()
    };
    let payload = harnesses_payload(state, &query).await;
    let entries = payload["harnesses"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();

    for harness in agents::managed::harnesses() {
        let auth_states: Vec<&Value> = entries
            .iter()
            .filter(|entry| {
                entry["id"].as_str().is_some_and(|id| {
                    let agent = agents::managed::key(id);
                    agent == harness || agents::managed::runtime(&agent) == Some(harness)
                })
            })
            .map(|entry| &entry["authState"])
            .collect();
        let signed_out = harness != "opencode"
            && !auth_states.is_empty()
            && auth_states.iter().all(|state| *state == "needsLogin");
        if signed_out {
            continue;
        }

        match keep_current(harness).await {
            Ok(false) => {}
            Ok(true) => {
                if let Some(info) = agents::detect_harness(harness).await {
                    publish_harness(state, &info).await;
                }
            }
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
            eprintln!(
                "orx up: warning: no coding agent ready — install Claude Code, Codex, OpenCode, Cursor or Antigravity, then connect a local model or sign in."
            );
        }
    });
}

pub(super) struct AgentHostEvents {
    pub(super) events: UiEvents,
    pub(super) fill_in_flight: Arc<std::sync::atomic::AtomicBool>,
}

impl agents::api::HostEvents for AgentHostEvents {
    fn auth_changed(&self, harness: &str, auth_state: agents::HarnessAuthState) {
        self.events.emit(UiEvent::HarnessAuth {
            harness: harness.to_string(),
            auth_state,
        });
    }

    fn catalog_changed(&self) {
        self.events.emit(UiEvent::HarnessCatalog {});
    }

    fn catalog_filling(&self) -> bool {
        self.fill_in_flight
            .load(std::sync::atomic::Ordering::Acquire)
    }
}

pub(super) async fn recheck_opencode(state: &AppState) {
    if let Some(opencode) = state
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
        if let Some(info) = agents::detect_harness("opencode").await {
            publish_harness(&state, &info).await;
        }
        state.events.emit(UiEvent::HarnessCatalog {});
    });
}

const HARNESS_CACHE_TTL: Duration = Duration::from_secs(60);

const FILL_RETRY_FLOOR: Duration = Duration::from_secs(5);

fn overlay_claude_auth(payload: &mut Value, snapshot: &agents::claude::AuthSnapshot) {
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
            && agents::claude::login_eligible_state(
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
        if snapshot.state != agents::HarnessAuthState::Ready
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
    if snapshot.state == agents::HarnessAuthState::Ready {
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
        agents::claude::auth_recovery_note(snapshot.method, snapshot.provider.as_deref())
    } else {
        match snapshot.state {
            agents::HarnessAuthState::NeedsLogin => {
                if agents::claude::login_eligible_state(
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
            agents::HarnessAuthState::Unknown => {
                "Open a terminal and run `claude auth status`, then re-check this agent."
            }
            agents::HarnessAuthState::Unsupported => {
                "Update Claude Code to 2.1.211 or newer, then re-check this agent."
            }
            agents::HarnessAuthState::Ready => unreachable!(),
        }
    });
}

struct ClaudeCatalogRequest {
    bin: std::path::PathBuf,
    ultracode: bool,
    method: Option<&'static str>,
    provider: Option<String>,
}

#[derive(Default)]
pub(super) struct ClaudeCatalogQueue {
    running: bool,
    latest: Option<(std::time::Instant, ClaudeCatalogRequest)>,
}

fn claude_catalog_request(harnesses: &[agents::HarnessInfo]) -> Option<ClaudeCatalogRequest> {
    let claude = harnesses
        .iter()
        .find(|h| h.id == "claude-code" && h.agent_ready)?;
    if !agents::claude::external_provider(claude.auth_method, claude.auth_provider.as_deref()) {
        return None;
    }
    Some(ClaudeCatalogRequest {
        bin: claude.bin_path.as_ref()?.into(),
        ultracode: claude.claude_ultracode,
        method: claude.auth_method,
        provider: claude.auth_provider.clone(),
    })
}

fn enqueue_claude_catalog(
    state: AppState,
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
                agents::claude::external_model_catalog(request.bin, request.ultracode).await;
            let empty = models.is_empty();
            let mut cache = state.harnesses.lock().await;
            let Some((at, payload)) = cache.as_mut() else {
                continue;
            };
            if *at != cached_at {
                continue;
            }
            let auth = agents::claude::host().auth_snapshot();
            if auth.state != agents::HarnessAuthState::Ready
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
            agents::resolve_entry(claude, default_model.as_deref()).expect("harness models");
            if empty {
                claude["agentNote"] = json!(
                    "Could not load Claude Code models. Re-check this agent or update Claude Code."
                );
            } else if let Some(object) = claude.as_object_mut() {
                object.remove("agentNote");
            }
            drop(cache);
            state.events.emit(UiEvent::HarnessCatalog {});
        }
    });
}

fn claude_entry(payload: &Value) -> Option<&Value> {
    payload.get("harnesses")?.as_array()?.iter().find(|h| {
        h.get("id").and_then(Value::as_str) == Some("claude-code") && h.get("profile").is_none()
    })
}

fn entry_install_broken(entry: &Value) -> bool {
    entry.get("installBroken").and_then(Value::as_bool) == Some(true)
}

fn claude_unspawnable(payload: &Value) -> bool {
    claude_entry(payload).is_none_or(|claude| {
        entry_install_broken(claude)
            || claude.get("installed").and_then(Value::as_bool) != Some(true)
    })
}

fn payload_has_ready_claude(payload: &Value) -> bool {
    claude_entry(payload)
        .and_then(|claude| claude.get("agentReady"))
        .and_then(Value::as_bool)
        == Some(true)
}

pub(super) async fn remove_harness_install(
    state: AppState,
    id: String,
) -> std::result::Result<(), ApiError> {
    agents::managed::removable_key(&id).map_err(bad_request)?;
    let _data = state.data_dir_gate.lock().await;
    reject_if_moving(&state)?;
    let _setup = agents::managed::lock_installations()
        .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
    if !state
        .chat
        .remove_harness_install(Store::open()?, &id, async {
            let result = agents::managed::uninstall(&id).await;

            *state.harnesses.lock().await = None;
            state.events.emit(UiEvent::HarnessCatalog {});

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
    let retried = q.retry == Some(1) && agents::claude::host().clear_runtime_rejection();
    if let (Some(1), Some(id)) = (q.refresh, q.harness.as_deref()) {
        if !state
            .harness_fill_in_flight
            .load(std::sync::atomic::Ordering::Acquire)
        {
            if let Some(info) = agents::detect_harness(id).await {
                publish_harness(state, &info).await;
            }
        }
    } else if q.refresh == Some(1) || retried {
        agents::claude::host().reserve_auth_check();
        let harnesses = agents::detect_harnesses().await;
        let catalog = claude_catalog_request(&harnesses);
        let (mut payload, announce) = finish_harnesses_payload(state, harnesses, false).await;
        let cached_at = std::time::Instant::now();
        spawn_cursor_account_details(state, &mut payload, cached_at);
        *state.harnesses.lock().await = Some((cached_at, payload.clone()));
        if let Some(catalog) = catalog {
            enqueue_claude_catalog(state.clone(), cached_at, catalog);
        }
        emit_auth_announcement(state, announce);
        agents::usage::PLANS.accounts_changed();
        state.events.emit(UiEvent::UsageChanged {});
        return payload;
    }
    let mut cache = state.harnesses.lock().await;
    if let Some((at, payload)) = cache.as_ref() {
        let auth = agents::claude::host().auth_snapshot();
        let promotable =
            auth.state == agents::HarnessAuthState::Ready && !payload_has_ready_claude(payload);
        let wants_fill = payload_is_provisional(payload) || promotable;
        if at.elapsed() >= HARNESS_CACHE_TTL || (wants_fill && at.elapsed() >= FILL_RETRY_FLOOR) {
            spawn_catalog_fill(state.clone(), *at, uuid::Uuid::new_v4());
        }
        let mut out = payload.clone();
        drop(cache);
        overlay_claude_auth(&mut out, &auth);
        if let Err(error) = agents::profiles::reconcile(&mut out) {
            eprintln!("orx up: agent profiles: {error}");
        }
        return out;
    }
    seed_harnesses_locked(state, &mut cache).await
}

pub(super) async fn publish_harness(state: &AppState, info: &agents::HarnessInfo) {
    let mut info = info.clone();
    apply_model_override(state, &mut info);
    if info.id == "claude-code" {
        if let Some(probe) = info.auth_observation.as_ref() {
            agents::claude::host().observe_auth_probe(probe);
        }
    }
    let catalog = claude_catalog_request(std::slice::from_ref(&info));
    let mut cache = state.harnesses.lock().await;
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
    match agents::profiles::entries(&base).await {
        Ok(profiles) => {
            let mut cache = state.harnesses.lock().await;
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
    state.events.emit(UiEvent::HarnessCatalog {});
}

async fn seed_harnesses_locked(
    state: &AppState,
    cache: &mut Option<(std::time::Instant, Value)>,
) -> Value {
    let started = std::time::Instant::now();
    let harnesses = agents::detect_harnesses_snapshot().await;
    let installed = harnesses.iter().filter(|h| h.installed).count();
    let fill_id = uuid::Uuid::new_v4();
    let snapshot_ms = started.elapsed().as_millis() as u64;
    let (mut payload, _) = finish_harnesses_payload(state, harnesses, true).await;
    let cached_at = std::time::Instant::now();
    spawn_cursor_account_details(state, &mut payload, cached_at);
    *cache = Some((cached_at, payload.clone()));
    tokio::task::spawn_blocking(move || {
        crate::telemetry::harness::capture_detect(
            fill_id,
            "snapshot",
            snapshot_ms,
            None,
            installed,
            0,
        );
    });
    spawn_catalog_fill(state.clone(), cached_at, fill_id);
    payload
}

fn apply_model_override(state: &AppState, info: &mut agents::HarnessInfo) {
    if info.id == "opencode" {
        if let Some(model) = state.agent.model_override() {
            agents::resolve_model(info, Some(model));
        }
    }
}

async fn finish_harnesses_payload(
    state: &AppState,
    harnesses: Vec<agents::HarnessInfo>,
    provisional: bool,
) -> (Value, Option<agents::claude::AuthSnapshot>) {
    if !provisional {
        if let Some(probe) = harnesses
            .iter()
            .find(|h| h.id == "claude-code")
            .and_then(|h| h.auth_observation.as_ref())
        {
            agents::claude::host().observe_auth_probe(probe);
        }
    }
    let mut harnesses = harnesses;
    for info in &mut harnesses {
        apply_model_override(state, info);
    }
    let mut payload = json!({ "harnesses": harnesses });
    let mut snapshot = agents::claude::host().auth_snapshot();
    if snapshot.state == agents::HarnessAuthState::Ready && claude_unspawnable(&payload) {
        agents::claude::host().defer_auth_verification(snapshot.generation);
        snapshot = agents::claude::host().auth_snapshot();
    }
    let announce = (!provisional).then_some(snapshot.clone());
    overlay_claude_auth(&mut payload, &snapshot);
    if let Some(base) = payload["harnesses"].as_array() {
        match agents::profiles::entries(base).await {
            Ok(profiles) => {
                let all = payload["harnesses"].as_array_mut().unwrap();
                all.extend(profiles);
            }
            Err(error) => {
                eprintln!("orx up: agent profiles: {error}");
            }
        }
    }
    if let Err(error) = agents::profiles::reconcile(&mut payload) {
        eprintln!("orx up: agent profiles: {error}");
    }
    if !provisional {
        crate::telemetry::harness::capture_initial(&payload);
    }
    (payload, announce)
}

fn emit_auth_announcement(state: &AppState, announce: Option<agents::claude::AuthSnapshot>) {
    if let Some(snap) = announce {
        if agents::claude::host().claim_auth_announcement(snap.generation) {
            state.events.emit(UiEvent::HarnessAuth {
                harness: "claude-code".to_string(),
                auth_state: snap.state,
            });
        }
    }
}

pub(super) fn payload_is_provisional(payload: &Value) -> bool {
    payload["harnesses"].as_array().is_some_and(|all| {
        all.iter()
            .any(|h| h["catalogPending"].as_bool() == Some(true))
    })
}

fn spawn_cursor_account_details(
    state: &AppState,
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
            let cache = state.harnesses.clone();
            tokio::spawn(async move {
                let details = agents::cursor::account_details(&bin).await;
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

fn spawn_catalog_fill(state: AppState, snapshot_at: std::time::Instant, fill_id: uuid::Uuid) {
    if state
        .harness_fill_in_flight
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    agents::claude::host().reserve_auth_check();
    tokio::spawn(async move {
        let _fill = FillGuard(state.harness_fill_in_flight.clone());
        let started = std::time::Instant::now();
        let mut stream = std::pin::pin!(agents::detect_harnesses_each());
        let mut ordered = Vec::new();
        let mut first_ready_ms = None;
        while let Some((index, mut info)) = futures::StreamExt::next(&mut stream).await {
            apply_model_override(&state, &mut info);
            if info.id == "claude-code" {
                if let Some(probe) = info.auth_observation.as_ref() {
                    agents::claude::host().observe_auth_probe(probe);
                }
            }
            let mut published = false;
            {
                let mut cache = state.harnesses.lock().await;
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
            state.events.emit(UiEvent::HarnessCatalog {});
            if first_ready_ms.is_none()
                && info.agent_ready
                && (info.id != "claude-code"
                    || agents::claude::host().auth_snapshot().state
                        == agents::HarnessAuthState::Ready)
            {
                first_ready_ms = Some(started.elapsed().as_millis() as u64);
            }
            ordered.push((index, info));
        }
        ordered.sort_by_key(|(index, _)| *index);
        let harnesses: Vec<agents::HarnessInfo> =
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
            let mut cache = state.harnesses.lock().await;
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
        tokio::task::spawn_blocking(move || {
            crate::telemetry::harness::capture_detect(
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
        state.events.emit(UiEvent::HarnessCatalog {});
        emit_auth_announcement(&state, announce);
    });
}

struct FillGuard(Arc<std::sync::atomic::AtomicBool>);

impl Drop for FillGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}
