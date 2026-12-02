use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/model-feed", get(model_feed::model_feed))
        .route("/api/harnesses", get(list_harnesses))
        .route("/api/usage", get(usage::usage))
        .route("/api/usage/refresh", post(usage::refresh))
        .route("/api/usage/reset", post(usage::reset))
        .route("/api/agents/{key}", axum::routing::patch(edit_agent))
        .route("/api/agent-profiles", post(create_agent_profile))
        .route(
            "/api/agent-profiles/{id}",
            axum::routing::delete(delete_agent_profile),
        )
        .route(
            "/api/harnesses/acp",
            get(list_acp_harnesses).post(create_acp_harness),
        )
        .route("/api/harnesses/acp/test", post(test_acp_harness))
        .route("/api/harnesses/acp/presets", get(list_acp_presets))
        .route(
            "/api/harnesses/acp/{id}",
            axum::routing::put(update_acp_harness).delete(delete_acp_harness),
        )
        .route("/api/harnesses/{id}/snapshot", get(harness_snapshot))
        .route(
            "/api/harnesses/claude-code/root-full-access",
            post(allow_claude_root_full_access),
        )
        .route(
            "/api/harnesses/{id}/install",
            axum::routing::delete(remove_harness_install),
        )
        .route(
            "/api/harnesses/setup/commands",
            get(harness_setup::commands),
        )
        .route("/api/harnesses/setup", get(harness_setup::connect))
        .route("/api/agent/status", get(agent_status))
}

const HARNESS_CACHE_TTL: Duration = Duration::from_secs(60);

const FILL_RETRY_FLOOR: Duration = Duration::from_secs(5);

#[derive(Deserialize, Default)]
pub(super) struct HarnessQuery {
    pub(super) refresh: Option<u8>,
    pub(super) retry: Option<u8>,
    pub(super) harness: Option<String>,
}

fn overlay_claude_auth(payload: &mut Value, snapshot: &local::claude::AuthSnapshot) {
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
            && local::harness::claude::login_eligible_state(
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
        if snapshot.state != local::harness::HarnessAuthState::Ready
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
    if snapshot.state == local::harness::HarnessAuthState::Ready {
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
        local::harness::claude::auth_recovery_note(snapshot.method, snapshot.provider.as_deref())
    } else {
        match snapshot.state {
            local::harness::HarnessAuthState::NeedsLogin => {
                if local::harness::claude::login_eligible_state(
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
            local::harness::HarnessAuthState::Unknown => {
                "Open a terminal and run `claude auth status`, then re-check this agent."
            }
            local::harness::HarnessAuthState::Unsupported => {
                "Update Claude Code to 2.1.211 or newer, then re-check this agent."
            }
            local::harness::HarnessAuthState::Ready => unreachable!(),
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

fn claude_catalog_request(
    harnesses: &[local::harness::HarnessInfo],
) -> Option<ClaudeCatalogRequest> {
    let claude = harnesses
        .iter()
        .find(|h| h.id == "claude-code" && h.agent_ready)?;
    if !local::harness::claude::external_provider(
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
                local::harness::claude::external_model_catalog(request.bin, request.ultracode)
                    .await;
            let empty = models.is_empty();
            let mut cache = state.harnesses.lock().await;
            let Some((at, payload)) = cache.as_mut() else {
                continue;
            };
            if *at != cached_at {
                continue;
            }
            let auth = state.claude.auth_snapshot();
            if auth.state != local::harness::HarnessAuthState::Ready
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
            local::harness::resolve_entry(claude, default_model.as_deref())
                .expect("harness models");
            if empty {
                claude["agentNote"] = json!(
                    "Could not load Claude Code models. Re-check this agent or update Claude Code."
                );
            } else if let Some(object) = claude.as_object_mut() {
                object.remove("agentNote");
            }
            drop(cache);
            state.chat.emit_event("harness.catalog", json!({}));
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

async fn harness_snapshot(Path(id): Path<String>) -> ApiResult {
    let info = local::harness::detect_harness_snapshot(&id)
        .await
        .ok_or_else(|| not_found("harness"))?;
    Ok(Json(json!(info)))
}

async fn list_harnesses(State(state): State<AppState>, Query(q): Query<HarnessQuery>) -> ApiResult {
    let mut payload = harnesses_payload(&state, &q).await;
    let store = Store::open()?;
    let hidden = store.ui_state()?.hidden_agents;
    let used = store.chat_agents_used()?;
    for entry in payload["harnesses"].as_array_mut().into_iter().flatten() {
        entry["off"] = json!(local::model_routes::turned_off(entry, &hidden));
        let profile = entry["profile"]["id"].as_str();
        entry["hasChats"] = json!(used
            .iter()
            .any(|(harness, used)| entry["id"] == harness.as_str() && used.as_deref() == profile));
        if entry["id"] == "opencode" && entry["profile"].is_null() {
            entry["offProviders"] = json!(local::model_routes::off_providers(entry, &hidden));
        }
        let harness = entry["id"].as_str().unwrap_or_default().to_string();
        local::model_routes::name_models(&harness, &mut entry["models"]);
        if harness == "claude-code" {
            entry["fullAccessNeedsRootConsent"] = json!(
                local::harness::claude::full_access()
                    == local::harness::claude::FullAccess::NeedsRootConsent
            );
        }
    }
    Ok(Json(payload))
}

async fn allow_claude_root_full_access(State(state): State<AppState>) -> ApiResult {
    crate::telemetry::set_claude_root_full_access(true)
        .map_err(|e| anyhow!("could not save the full access confirmation: {e}"))?;
    state.chat.emit_event("harness.catalog", json!({}));
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct CreateAgentProfileReq {
    harness: String,
    name: String,
    icon: Option<Value>,
}

async fn create_agent_profile(
    State(state): State<AppState>,
    Json(req): Json<CreateAgentProfileReq>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let id = tokio::task::spawn_blocking(move || {
        local::agent_profiles::create(&req.harness, &req.name, req.icon)
    })
    .await
    .map_err(|e| anyhow!("Agent account creation failed: {e}"))?
    .map_err(bad_request)?;
    state.chat.emit_event("harness.catalog", json!({}));
    Ok(Json(json!({"id": id})))
}

async fn remove_harness_install(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> std::result::Result<StatusCode, ApiError> {
    local::harness::managed::removable_key(&id).map_err(bad_request)?;
    let _data = state.data_dir_gate.lock().await;
    reject_if_moving(&state)?;
    let _setup = local::harness::managed::lock_installations()
        .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
    if !state
        .chat
        .remove_harness_install(Store::open()?, &id, async {
            let result = local::harness::managed::uninstall(&id).await;

            *state.harnesses.lock().await = None;
            state.chat.emit_event("harness.catalog", json!({}));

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
    Ok(StatusCode::NO_CONTENT)
}

async fn edit_agent(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Json(edit): Json<local::agent_profiles::Edit>,
) -> ApiResult {
    reject_if_moving(&state)?;
    let relabels = tokio::task::spawn_blocking(move || local::agent_profiles::edit(&key, &edit))
        .await
        .map_err(|e| anyhow!("Agent update failed: {e}"))?
        .map_err(bad_request)?;
    if relabels {
        recheck_opencode(&state).await;
    } else {
        state.chat.emit_event("harness.catalog", json!({}));
    }
    Ok(Json(json!({})))
}

async fn delete_agent_profile(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    reject_if_moving(&state)?;
    let harness = local::agent_profiles::harness_of(&id)
        .ok_or_else(|| bad_request("Choose an existing agent account"))?;
    if let Ok(env) = local::agent_profiles::login_env(&id) {
        let bin = if harness == "claude-code" {
            local::harness::claude::find_claude()
        } else {
            local::harness::codex::find_codex()
        };
        if let Some(bin) = bin {
            let mut command = crate::process::tokio_command(bin);
            if harness == "claude-code" {
                command.args(["auth", "logout"]);
            } else {
                command.arg("logout");
            }
            local::chat::prepare_env(&mut command);
            command
                .envs(env)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(10), command.status()).await;
        }
    }
    tokio::task::spawn_blocking(move || local::agent_profiles::remove(&id))
        .await
        .map_err(|e| anyhow!("Agent account removal failed: {e}"))?
        .map_err(bad_request)?;
    state.chat.emit_event("harness.catalog", json!({}));
    Ok(Json(json!({"ok": true})))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcpHarnessInput {
    name: String,
    executable: String,
    #[serde(default)]
    arguments: Vec<String>,
}

impl AcpHarnessInput {
    fn definition(self, id: String) -> local::acp::Definition {
        local::acp::Definition {
            id,
            name: self.name,
            executable: self.executable,
            arguments: self.arguments,
            unknown: Default::default(),
        }
    }
}

async fn list_acp_harnesses() -> Json<Value> {
    Json(json!(local::acp::definitions()))
}

async fn list_acp_presets() -> Json<Value> {
    Json(json!(local::acp::presets()))
}

async fn create_acp_harness(
    State(state): State<AppState>,
    Json(input): Json<AcpHarnessInput>,
) -> ApiResult {
    let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
    local::acp::save(definition.clone(), true).map_err(bad_request)?;
    *state.harnesses.lock().await = None;
    Ok(Json(json!(definition)))
}

async fn update_acp_harness(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<AcpHarnessInput>,
) -> ApiResult {
    let definition = input.definition(id);
    local::acp::save(definition.clone(), false).map_err(bad_request)?;
    *state.harnesses.lock().await = None;
    Ok(Json(json!(definition)))
}

async fn delete_acp_harness(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult {
    local::acp::remove(&id).map_err(bad_request)?;
    *state.harnesses.lock().await = None;
    Ok(Json(json!({"ok": true})))
}

async fn test_acp_harness(Json(input): Json<AcpHarnessInput>) -> ApiResult {
    let definition = input.definition(format!("acp:{}", uuid::Uuid::new_v4()));
    let mut result = local::acp::test_connection(&definition)
        .await
        .map_err(bad_request)?;
    result["harnessId"] = json!(local::acp::registered_definitions()
        .iter()
        .find(|registered| local::acp::same_launch(registered, &definition))
        .map(|registered| &registered.id));
    Ok(Json(result))
}

pub(super) async fn harnesses_payload(state: &AppState, q: &HarnessQuery) -> Value {
    let mut payload = detected_harnesses(state, q).await;
    model_feed::annotate_models(&mut payload);
    payload
}

pub(super) async fn selected_chat_model(
    state: &AppState,
    harness: &str,
    profile: Option<&str>,
    model: Option<&str>,
) -> Result<Option<String>> {
    let payload = harnesses_payload(state, &HarnessQuery::default()).await;
    local::harness::selected_model(&payload, harness, profile, model)
}

pub(super) async fn detected_harnesses(state: &AppState, q: &HarnessQuery) -> Value {
    let retried = q.retry == Some(1) && state.claude.clear_runtime_rejection();
    if let (Some(1), Some(id)) = (q.refresh, q.harness.as_deref()) {
        if !state
            .harness_fill_in_flight
            .load(std::sync::atomic::Ordering::Acquire)
        {
            if let Some(info) = local::harness::detect_harness(id).await {
                publish_harness(state, &info).await;
            }
        }
    } else if q.refresh == Some(1) || retried {
        state.claude.reserve_auth_check();
        let harnesses = local::harness::detect_harnesses().await;
        let catalog = claude_catalog_request(&harnesses);
        let (mut payload, announce) = finish_harnesses_payload(state, harnesses, false).await;
        let cached_at = std::time::Instant::now();
        spawn_cursor_account_details(state, &mut payload, cached_at);
        *state.harnesses.lock().await = Some((cached_at, payload.clone()));
        if let Some(catalog) = catalog {
            enqueue_claude_catalog(state.clone(), cached_at, catalog);
        }
        emit_auth_announcement(state, announce);
        return payload;
    }
    let mut cache = state.harnesses.lock().await;
    if let Some((at, payload)) = cache.as_ref() {
        let auth = state.claude.auth_snapshot();
        let promotable = auth.state == local::harness::HarnessAuthState::Ready
            && !payload_has_ready_claude(payload);
        let wants_fill = payload_is_provisional(payload) || promotable;
        if at.elapsed() >= HARNESS_CACHE_TTL || (wants_fill && at.elapsed() >= FILL_RETRY_FLOOR) {
            spawn_catalog_fill(state.clone(), *at, uuid::Uuid::new_v4());
        }
        let mut out = payload.clone();
        drop(cache);
        overlay_claude_auth(&mut out, &auth);
        if let Err(error) = local::agent_profiles::reconcile(&mut out) {
            eprintln!("orx up: agent profiles: {error}");
        }
        return out;
    }
    seed_harnesses_locked(state, &mut cache).await
}

pub(super) async fn publish_harness(state: &AppState, info: &local::harness::HarnessInfo) {
    let mut info = info.clone();
    apply_model_override(state, &mut info);
    if info.id == "claude-code" {
        if let Some(probe) = info.auth_observation.as_ref() {
            state.claude.observe_auth_probe(probe);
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
    match local::agent_profiles::entries(&base).await {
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
    state.chat.emit_event("harness.catalog", json!({}));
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
        if let Some(info) = local::harness::detect_harness("opencode").await {
            publish_harness(&state, &info).await;
        }
        state.chat.emit_event("harness.catalog", json!({}));
    });
}

async fn seed_harnesses_locked(
    state: &AppState,
    cache: &mut Option<(std::time::Instant, Value)>,
) -> Value {
    let started = std::time::Instant::now();
    let harnesses = local::harness::detect_harnesses_snapshot().await;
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
            Vec::new(),
        );
    });
    spawn_catalog_fill(state.clone(), cached_at, fill_id);
    payload
}

fn apply_model_override(state: &AppState, info: &mut local::harness::HarnessInfo) {
    if info.id == "opencode" {
        if let Some(model) = state.agent.model_override.as_deref() {
            local::harness::resolve_model(info, Some(model));
        }
    }
}

async fn finish_harnesses_payload(
    state: &AppState,
    harnesses: Vec<local::harness::HarnessInfo>,
    provisional: bool,
) -> (Value, Option<local::claude::AuthSnapshot>) {
    if !provisional {
        if let Some(probe) = harnesses
            .iter()
            .find(|h| h.id == "claude-code")
            .and_then(|h| h.auth_observation.as_ref())
        {
            state.claude.observe_auth_probe(probe);
        }
    }
    let mut harnesses = harnesses;
    for info in &mut harnesses {
        apply_model_override(state, info);
    }
    let mut payload = json!({ "harnesses": harnesses });
    let mut snapshot = state.claude.auth_snapshot();
    if snapshot.state == local::harness::HarnessAuthState::Ready && claude_unspawnable(&payload) {
        state.claude.defer_auth_verification(snapshot.generation);
        snapshot = state.claude.auth_snapshot();
    }
    let announce = (!provisional).then_some(snapshot.clone());
    overlay_claude_auth(&mut payload, &snapshot);
    if let Some(base) = payload["harnesses"].as_array() {
        match local::agent_profiles::entries(base).await {
            Ok(profiles) => {
                let all = payload["harnesses"].as_array_mut().unwrap();
                all.extend(profiles);
            }
            Err(error) => {
                eprintln!("orx up: agent profiles: {error}");
            }
        }
    }
    if let Err(error) = local::agent_profiles::reconcile(&mut payload) {
        eprintln!("orx up: agent profiles: {error}");
    }
    if !provisional {
        crate::telemetry::harness::capture_initial(&payload);
    }
    (payload, announce)
}

fn emit_auth_announcement(state: &AppState, announce: Option<local::claude::AuthSnapshot>) {
    if let Some(snap) = announce {
        if state.claude.claim_auth_announcement(snap.generation) {
            state.chat.emit_event(
                "harness.auth",
                json!({ "harness": "claude-code", "authState": snap.state }),
            );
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
                let details = local::harness::cursor::account_details(&bin).await;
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
    state.claude.reserve_auth_check();
    let probe_timings = local::harness::ProbeTimingSink::default();
    tokio::spawn(local::harness::probe_timing_scope(
        probe_timings.clone(),
        async move {
            let _fill = FillGuard(state.harness_fill_in_flight.clone());
            let started = std::time::Instant::now();
            let mut stream = std::pin::pin!(local::harness::detect_harnesses_each());
            let mut ordered = Vec::new();
            let mut first_ready_ms = None;
            while let Some((index, mut info)) = futures::StreamExt::next(&mut stream).await {
                apply_model_override(&state, &mut info);
                if info.id == "claude-code" {
                    if let Some(probe) = info.auth_observation.as_ref() {
                        state.claude.observe_auth_probe(probe);
                    }
                }
                let mut published = false;
                {
                    let mut cache = state.harnesses.lock().await;
                    if let Some((at, payload)) = cache.as_mut() {
                        if *at == snapshot_at {
                            if let Some(slot) =
                                payload["harnesses"].as_array_mut().and_then(|all| {
                                    all.iter_mut().find(|h| {
                                        h["id"].as_str() == Some(info.id.as_str())
                                            && h.get("profile").is_none()
                                    })
                                })
                            {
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
                state.chat.emit_event("harness.catalog", json!({}));
                if first_ready_ms.is_none()
                    && info.agent_ready
                    && (info.id != "claude-code"
                        || state.claude.auth_snapshot().state
                            == local::harness::HarnessAuthState::Ready)
                {
                    first_ready_ms = Some(started.elapsed().as_millis() as u64);
                }
                ordered.push((index, info));
            }
            ordered.sort_by_key(|(index, _)| *index);
            let harnesses: Vec<local::harness::HarnessInfo> =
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
            let timings = std::mem::take(
                &mut *probe_timings
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            let duration_ms = started.elapsed().as_millis() as u64;
            tokio::task::spawn_blocking(move || {
                crate::telemetry::harness::capture_detect(
                    fill_id,
                    "full",
                    duration_ms,
                    first_ready_ms,
                    installed,
                    ready,
                    timings,
                );
            });
            if !committed {
                return;
            }
            if let (Some(catalog), Some(at)) = (catalog, catalog_at) {
                enqueue_claude_catalog(state.clone(), at, catalog);
            }
            state.chat.emit_event("harness.catalog", json!({}));
            emit_auth_announcement(&state, announce);
        },
    ));
}

struct FillGuard(Arc<std::sync::atomic::AtomicBool>);

impl Drop for FillGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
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
    F: std::future::Future<Output = crate::error::Result<bool>>,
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

    for harness in local::harness::managed::harnesses() {
        let auth_states: Vec<&Value> = entries
            .iter()
            .filter(|entry| {
                entry["id"].as_str().is_some_and(|id| {
                    let agent = local::harness::managed::key(id);
                    agent == harness || local::harness::managed::runtime(&agent) == Some(harness)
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
                if let Some(info) = local::harness::detect_harness(harness).await {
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

pub(super) fn spawn_claude_auth_monitor(
    chat: Arc<ChatHost>,
    claude: Arc<local::claude::ClaudeHost>,
    fill_in_flight: Arc<std::sync::atomic::AtomicBool>,
) {
    tokio::spawn(async move {
        let mut delay = Duration::from_secs(5);
        let mut observed_generation = claude.auth_snapshot().generation;
        loop {
            tokio::time::sleep(delay).await;
            let before = claude.auth_snapshot();
            if before.generation != observed_generation {
                observed_generation = before.generation;
                if claude.claim_auth_announcement(before.generation) {
                    chat.emit_event(
                        "harness.auth",
                        json!({ "harness": "claude-code", "authState": before.state }),
                    );
                }
            }
            if fill_in_flight.load(std::sync::atomic::Ordering::Acquire)
                || before.runtime_rejected
                || matches!(
                    before.state,
                    local::harness::HarnessAuthState::Ready
                        | local::harness::HarnessAuthState::Unsupported
                ) && !before.auth_check_failed
            {
                delay = Duration::from_secs(5);
                continue;
            }
            let probe = local::harness::claude::current_auth_state().await;
            let changed = claude.observe_auth_probe(&probe);
            let after = claude.auth_snapshot();
            if after.generation != observed_generation {
                observed_generation = after.generation;
                if claude.claim_auth_announcement(after.generation) {
                    chat.emit_event(
                        "harness.auth",
                        json!({ "harness": "claude-code", "authState": after.state }),
                    );
                }
            } else if changed {
                chat.emit_event("harness.catalog", json!({}));
            }
            delay = if after.auth_check_failed {
                (delay * 2).min(Duration::from_secs(60))
            } else {
                Duration::from_secs(5)
            };
        }
    });
}

async fn agent_status(State(state): State<AppState>) -> Json<Value> {
    let agents = state.agent.status().await;
    Json(json!({ "running": !agents.is_empty(), "agents": agents }))
}
