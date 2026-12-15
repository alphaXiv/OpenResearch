use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;

use super::cards::{
    approval_card, has_error_part, json_key, plan_card, request_part_id, resolve_card,
    user_input_card,
};
use super::config::find_codex;
use super::events::{apply_notification, reconcile_turn_items};
use super::subagents::{
    classify_event_thread, register_sub_threads_from, route_sub_event, settle_running_subagents,
    EventScope, SubThread,
};
use super::usage::{capture_token_notification, record_unowned};
use super::Codex;
use crate::api::{
    next_steer, ContextUsage, DeliveryState, FlushDue, OrxTools, SessionEvents, SteerMessage,
    Steering, TurnInput, TurnSink, WirePart,
};
use crate::codex::host::{host, CodexClient, JsonRpcError, ServerReqKind, TurnEvent};
use crate::detect::{bin_version, jwt_payload, parse_version, read_json};
use crate::native_store::{self, NativeStore};
use crate::options::{PermissionMode, REASONING_DEFAULT_ID};
use crate::{Harness, Waited, ORX_MAX_ATTEMPTS, TURN_WATCHDOG};
use remote::keep::KeptHandle;
use system::error::{anyhow, Result};

pub(super) const MIN_APP_SERVER_VERSION: (u64, u64, u64) = (0, 144, 0);

pub(super) async fn app_server_supported() -> bool {
    static SUPPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SUPPORTED.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let supported = match find_codex() {
        Some(bin) => bin_version(&bin)
            .await
            .as_deref()
            .and_then(parse_version)
            .is_some_and(|v| v >= MIN_APP_SERVER_VERSION),
        None => false,
    };
    if supported {
        SUPPORTED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    supported
}

fn codex_policies(
    mode: Option<PermissionMode>,
    auto_review_supported: bool,
) -> (&'static str, &'static str, &'static str) {
    match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Bypass => ("danger-full-access", "never", "user"),
        PermissionMode::Plan => ("workspace-write", "on-request", "user"),
        PermissionMode::Auto if auto_review_supported => {
            ("workspace-write", "on-request", "auto_review")
        }
        _ => ("workspace-write", "on-request", "user"),
    }
}

pub(super) fn config_supports_auto_review(response: &Value) -> bool {
    let Some(config) = response.get("config").and_then(Value::as_object) else {
        return false;
    };
    let first_party_provider = match config.get("model_provider") {
        Some(Value::Null) => true,
        Some(Value::String(provider)) => provider == "openai",
        _ => false,
    };
    let first_party_url = match config.get("openai_base_url") {
        Some(Value::Null) => true,
        Some(Value::String(url)) => url.trim().is_empty(),
        _ => false,
    };
    first_party_provider && first_party_url
}

pub(super) async fn codex_turn_config(client: &CodexClient, workspace: &Path) -> Result<Value> {
    client
        .request(
            "config/read",
            serde_json::json!({
                "cwd": workspace.to_string_lossy(),
                "includeLayers": false,
            }),
        )
        .await
        .map_err(|error| anyhow!("Could not read Codex sandbox configuration: {error}"))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexWorkspaceWrite {
    writable_roots: Vec<String>,
    exclude_tmpdir_env_var: bool,
    exclude_slash_tmp: bool,
}

fn workspace_write_policy(config: &Value, managed_roots: Vec<String>) -> Result<Value> {
    let config = config
        .get("config")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow!("Codex config/read returned no configuration object"))?;
    let mut settings = match config.get("sandbox_workspace_write") {
        None | Some(Value::Null) => CodexWorkspaceWrite::default(),
        Some(settings) => serde_json::from_value::<CodexWorkspaceWrite>(settings.clone())
            .map_err(|error| anyhow!("Invalid Codex workspace-write configuration: {error}"))?,
    };
    settings.writable_roots.extend(managed_roots);
    Ok(serde_json::json!({
        "type": "workspaceWrite",
        "writableRoots": settings.writable_roots,
        "networkAccess": true,
        "excludeTmpdirEnvVar": settings.exclude_tmpdir_env_var,
        "excludeSlashTmp": settings.exclude_slash_tmp,
    }))
}

async fn sandbox_policy_json(
    mode: Option<PermissionMode>,
    workspace: &Path,
    config: &Value,
) -> Result<Value> {
    Ok(match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Bypass => serde_json::json!({ "type": "dangerFullAccess" }),
        _ => {
            let mut roots: Vec<String> = Vec::new();
            roots.extend(ensure_orx_data_dir().map(|p| p.to_string_lossy().into_owned()));
            roots.push(
                ensure_orx_lifecycle_lock_dir()?
                    .to_string_lossy()
                    .into_owned(),
            );
            roots.extend(
                shared_git_dir(workspace)
                    .await
                    .map(|p| p.to_string_lossy().into_owned()),
            );
            workspace_write_policy(config, roots)?
        }
    })
}

fn collaboration_mode_json(mode: &str, model: &str, effort: Option<&str>) -> Value {
    let mut settings = serde_json::Map::new();
    settings.insert("model".to_string(), Value::String(model.to_string()));
    if let Some(effort) = effort {
        settings.insert(
            "reasoning_effort".to_string(),
            Value::String(effort.to_string()),
        );
    }
    settings.insert("developer_instructions".to_string(), Value::Null);
    serde_json::json!({ "mode": mode, "settings": Value::Object(settings) })
}

fn collaboration_mask_mode(
    plan_mode: bool,
    reset_pending: bool,
    last_mode: Option<&str>,
) -> Option<&'static str> {
    if plan_mode {
        Some("plan")
    } else if reset_pending || last_mode == Some("plan") {
        Some("default")
    } else {
        None
    }
}

pub(super) enum TurnEnd {
    Done { interrupted: bool },
    Failed(String),
}

pub(super) struct Turn<'a> {
    pub(super) input: TurnInput,
    pub(super) sink: &'a mut dyn TurnSink,
    pub(super) steering: Option<Steering>,
}

impl std::ops::Deref for Turn<'_> {
    type Target = TurnInput;

    fn deref(&self) -> &TurnInput {
        &self.input
    }
}

impl std::ops::DerefMut for Turn<'_> {
    fn deref_mut(&mut self) -> &mut TurnInput {
        &mut self.input
    }
}

impl Turn<'_> {
    pub(super) fn parts(&mut self) -> &mut Vec<WirePart> {
        self.sink.parts()
    }

    fn flush_at(&mut self, keeper: &KeptHandle, offset: u64, state: &impl Serialize) -> Result<()> {
        let state = serde_json::to_value(state)?;
        self.sink.checkpoint(keeper, offset, &state)
    }

    fn maybe_flush_at(&mut self, keeper: &KeptHandle, offset: u64, state: &impl Serialize) {
        match serde_json::to_value(state) {
            Ok(state) => self.sink.maybe_checkpoint(keeper, offset, &state),
            Err(error) => eprintln!("orx up: could not save turn {}: {error:#}", self.turn_id),
        }
    }

    fn flush_due(&self) -> FlushDue {
        self.sink.flush_due()
    }

    pub(super) fn delivery_state(&self) -> DeliveryState {
        self.sink.delivery()
    }

    pub(super) fn mark_delivery(&mut self, delivery: DeliveryState) {
        self.sink.mark_delivery(delivery);
    }

    fn persist_delivery(&mut self, delivery: DeliveryState) -> Result<()> {
        self.sink.persist_delivery(delivery)
    }

    pub(super) fn mark_terminal_failure(&mut self, kind: &str, message: impl Into<String>) {
        self.sink.fail(kind, message.into());
    }

    fn mark_setup_failure(&mut self, kind: &'static str, error: &system::error::Error) {
        self.sink.fail_setup(kind, error);
    }

    pub(super) fn upsert_part(&mut self, part: WirePart) {
        self.sink.upsert(part);
    }

    pub(super) fn append_part_text(&mut self, part_id: &str, delta: &str) {
        self.sink.append(part_id, delta);
    }

    pub(super) fn push_error(&mut self, message: String) {
        self.sink.push_error(message);
    }

    pub(super) fn report_usage(&mut self, usage: ContextUsage) {
        self.sink.context_usage(usage);
    }

    pub(super) fn show_retry_status(
        &mut self,
        owner: &str,
        reason: &str,
        attempt: i64,
        max_attempts: Option<i64>,
        next_retry_at: Option<i64>,
    ) {
        self.sink
            .show_retry(owner, reason, attempt, max_attempts, next_retry_at);
    }

    pub(super) fn clear_retry_status(&mut self) {
        self.sink.clear_retry();
    }

    pub(super) fn mark_native_retry_exhausted(&mut self) {
        self.sink.native_retry_exhausted();
    }

    fn schedule_orx_retry(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        self.sink.schedule_retry(explicit)
    }

    fn orx_retry_remaining(&self) -> Option<Duration> {
        self.sink.retry_remaining()
    }

    fn record_steer(&mut self, steer: &SteerMessage) {
        self.sink.record_steer(steer);
    }

    fn set_native_session_id(&mut self, native_id: &str) {
        self.input.native_session_id = Some(native_id.to_string());
        self.sink.native_session(Some(native_id));
    }

    fn forget_native_session(&mut self) {
        self.input.native_session_id = None;
        self.sink.native_session(None);
    }

    fn release_steers(&mut self) {
        self.steering = None;
        self.sink.release_steers();
    }
}

async fn finish_completed_turn(
    ctx: &mut Turn<'_>,
    client: &CodexClient,
    thread_id: &str,
    plan_card_wanted: bool,
    state: &mut AppTurnState,
    offset: u64,
) -> Result<()> {
    sweep_open_requests(ctx, client, &mut state.open_requests).await;
    reconcile_turn_items(ctx, client, thread_id, state.turn_id.as_deref()).await;
    settle_running_subagents(ctx.parts());
    if plan_card_wanted {
        let message_id = ctx.sink.message_id().to_string();
        if let Some(part) = plan_card(ctx.parts(), &message_id) {
            ctx.upsert_part(part);
        }
    }
    state.finished = true;
    ctx.flush_at(client.keeper(), offset, state)?;
    client.saved_through(offset)
}

const DRAIN_QUIET_SETTLE: Duration = Duration::from_secs(180);

fn turn_phase_quiet(parent_done: bool) -> Duration {
    if parent_done {
        DRAIN_QUIET_SETTLE
    } else {
        TURN_WATCHDOG
    }
}

fn append_native_recovery_context(ctx: &mut Turn<'_>, setup: &mut Value) -> Result<()> {
    let Some(recovery) = ctx.sink.recovery_context("Codex thread")? else {
        return Ok(());
    };
    let instructions = setup
        .get("developerInstructions")
        .and_then(Value::as_str)
        .unwrap_or_default();
    setup["developerInstructions"] = Value::String(format!("{instructions}\n\n{recovery}"));
    Ok(())
}

async fn ensure_codex_pre_accept(
    ctx: &mut Turn<'_>,
    native_store: NativeStore,
) -> Result<Arc<CodexClient>> {
    loop {
        let ensure = host().ensure(
            &ctx.session_id,
            native_store,
            ctx.profile.as_deref(),
            ctx.events.clone(),
        );
        let result = match ctx.orx_retry_remaining() {
            Some(remaining) => tokio::time::timeout(remaining, ensure)
                .await
                .map_err(|_| anyhow!("Codex setup exceeded the ORX retry budget"))?,
            None => ensure.await,
        };
        match result {
            Ok(client) => {
                ctx.clear_retry_status();
                return Ok(client);
            }
            Err(error) => {
                host().kill_session(&ctx.session_id).await;
                let detail = error.to_string();
                let retryable = !["JSON-RPC -32600", "JSON-RPC -32601", "JSON-RPC -32602"]
                    .iter()
                    .any(|code| detail.contains(code));
                let retry = retryable.then(|| ctx.schedule_orx_retry(None)).flatten();
                let Some((retry_number, delay)) = retry else {
                    ctx.mark_setup_failure("codex_setup", &error);
                    return Err(error);
                };
                eprintln!(
                    "orx up: Codex setup for turn {} failed, retrying: {error:#}",
                    ctx.turn_id
                );
                ctx.show_retry_status(
                    "orx",
                    "Restarting Codex app-server",
                    retry_number as i64 + 1,
                    Some(ORX_MAX_ATTEMPTS as i64),
                    Some(system::now_ms() + delay.as_millis() as i64),
                );
                tokio::time::sleep(delay).await;
            }
        }
    }
}

pub(super) async fn codex_playbook(events: &dyn SessionEvents) -> Result<(PathBuf, String)> {
    events.playbook(Codex.session_skills_dir()).await
}

pub(super) fn has_chatgpt_oauth(native_store: NativeStore, profile: Option<&str>) -> bool {
    let home = match profile {
        Some(id) => match crate::profiles::home(id, "codex") {
            Ok(home) => home,
            Err(_) => return false,
        },
        None => native_store::codex_home(native_store),
    };
    let Some(auth) = read_json(home.join("auth.json")) else {
        return false;
    };
    if matches!(
        auth.get("auth_mode").and_then(Value::as_str),
        Some("apikey" | "api_key")
    ) {
        return false;
    }
    auth.get("tokens")
        .and_then(|t| t.get("id_token"))
        .and_then(Value::as_str)
        .and_then(jwt_payload)
        .is_some()
}

const UNRENDERED_SKILLS: &[&str] = &["visualize:visualize"];

pub(super) fn add_orx_servers(
    setup: &mut Value,
    codex_config: &Value,
    tools: &OrxTools,
    chatgpt_auth: bool,
) -> Result<()> {
    setup["config"] = json!({
        "mcp_servers": crate::codex::host::alphaxiv_config(
            &codex_config["config"]["mcp_servers"],
            &tools.alphaxiv_write_tools,
        )?,
        "skills": {"config": UNRENDERED_SKILLS
            .iter()
            .map(|name| json!({"name": name, "enabled": false}))
            .collect::<Vec<_>>()},
    });
    let config = &mut setup["config"];
    let mut features = serde_json::Map::new();
    if let Some(server) = &tools.mcp {
        let env: serde_json::Map<String, Value> = server
            .env
            .iter()
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect();
        config["mcp_servers"]["orx"] = serde_json::json!({
            "command": server.command,
            "args": server.args,
            "env": env,
            "default_tools_approval_mode": "approve",
            "tool_timeout_sec": server.tool_timeout_secs as f64,
        });
        features.insert("multi_agent".into(), Value::Bool(false));
        features.insert("multi_agent_v2".into(), Value::Bool(false));
    }
    if chatgpt_auth {
        let apps_enabled = codex_config
            .pointer("/config/features/apps")
            .and_then(Value::as_bool)
            == Some(true);
        let video_disabled = codex_config
            .pointer("/config/apps/connector_openai_video_tool/enabled")
            .and_then(Value::as_bool)
            == Some(false);
        if !video_disabled {
            let mut apps = serde_json::Map::new();
            if !apps_enabled {
                features.insert("apps".into(), Value::Bool(true));
                apps.insert("_default".into(), serde_json::json!({ "enabled": false }));
            }
            apps.insert(
                "connector_openai_video_tool".into(),
                serde_json::json!({ "enabled": true }),
            );
            config["apps"] = Value::Object(apps);
        }
    }
    if !features.is_empty() {
        config["features"] = Value::Object(features);
    }
    Ok(())
}

pub(super) fn codex_thread_setup(
    repo: &Path,
    playbook_md: &str,
    permission_mode: Option<PermissionMode>,
    auto_review_supported: bool,
    model: Option<&str>,
    service_tier: Option<&str>,
) -> Result<Value> {
    let (sandbox_mode, approval_policy, approvals_reviewer) =
        codex_policies(permission_mode, auto_review_supported);
    let mut setup = serde_json::json!({
        "cwd": repo.to_string_lossy(),
        "sandbox": sandbox_mode,
        "approvalPolicy": approval_policy,
        "approvalsReviewer": approvals_reviewer,
        "developerInstructions": playbook_md,
    });
    if let Some(service_tier) = service_tier {
        setup["serviceTier"] = Value::String(service_tier.to_string());
    }
    if let Some(model) = model {
        setup["model"] = Value::String(model.to_string());
    }
    Ok(setup)
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct AppTurnState {
    turn_id: Option<String>,
    open_requests: HashMap<String, (Value, ServerReqKind)>,
    sub_threads: HashMap<String, SubThread>,
    parent_done: bool,
    finished: bool,
}

pub(super) async fn run_turn_app_server(ctx: &mut Turn<'_>) -> Result<()> {
    let (client, thread_id, mut turn_id, mut rx, _route, mut state, mut offset) =
        if let Some(resume) = ctx.resume.clone() {
            let client = host()
                .resume_client(&ctx.session_id, &resume.keep_id)
                .await
                .ok_or_else(|| anyhow!("Codex resumed session has no adopted client"))?;
            let state: AppTurnState = serde_json::from_value(resume.state.clone())?;
            let thread_id = client
                .resumed_thread()
                .ok_or_else(|| anyhow!("Codex resumed session has no thread"))?;
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let route = client.register_turn(tx);
            let turn_id = state.turn_id.clone().or_else(|| client.active_turn());
            if turn_id.is_none() && !client.awaiting_turn_start() {
                ctx.mark_delivery(DeliveryState::NotSent);
                return Err(anyhow!(
                    "Codex turn was not sent before the server restarted. Retry the message."
                ));
            }
            (client, thread_id, turn_id, rx, route, state, resume.offset)
        } else {
            ctx.sink.resolve_stale_prompts()?;
            let (repo, playbook_md) = codex_playbook(ctx.events.as_ref()).await?;

            let native_session = match ctx.native_session_id.as_deref() {
                Some(id) => codex_native_session(id, ctx.profile.is_some()).await?,
                None => None,
            };
            let preferred_store = native_session
                .as_ref()
                .map(|session| session.store)
                .unwrap_or(NativeStore::Isolated);
            let mut client = ensure_codex_pre_accept(ctx, preferred_store).await?;
            let config_client = client.clone();
            let mut config = match codex_turn_config(&client, &repo).await {
                Err(_) if ctx.permission_mode == Some(PermissionMode::Bypass) => Value::Null,
                config => config?,
            };
            let auto_review_supported = config_supports_auto_review(&config)
                && crate::detect::api_key("OPENAI_BASE_URL").is_none();
            let chatgpt_auth = auto_review_supported
                && has_chatgpt_oauth(client.native_store(), ctx.profile.as_deref());
            let (_, approval_policy, approvals_reviewer) =
                codex_policies(ctx.permission_mode, auto_review_supported);

            let mut thread_setup = codex_thread_setup(
                &repo,
                &playbook_md,
                ctx.permission_mode,
                auto_review_supported,
                ctx.model.as_deref(),
                ctx.service_tier.as_deref(),
            )?;
            add_orx_servers(&mut thread_setup, &config, &ctx.tools, chatgpt_auth)?;
            if ctx.reset_native_model {
                append_native_recovery_context(ctx, &mut thread_setup)?;
                ctx.forget_native_session();
            }
            let thread_id = match (ctx.native_session_id.clone(), native_session.as_ref()) {
                (Some(id), _) if client.resumed_thread().as_deref() == Some(id.as_str()) => id,
                (Some(_), None) => {
                    append_native_recovery_context(ctx, &mut thread_setup)?;
                    start_thread(ctx, &client, thread_setup).await?
                }
                (Some(id), Some(session)) => {
                    let mut params = thread_setup.clone();
                    params["threadId"] = Value::String(id.clone());
                    params["path"] = Value::String(session.path.to_string_lossy().into_owned());
                    let (resume_client, resumed) =
                        codex_resume_thread(ctx, client.clone(), params).await?;
                    client = resume_client;
                    match resumed {
                        Ok(resumed) => {
                            client.set_thread_model(resumed.get("model").and_then(Value::as_str));
                            client.set_resumed_thread(&id);
                            id
                        }
                        Err(err) => {
                            if codex_native_session(&id, ctx.profile.is_some())
                                .await?
                                .is_some()
                            {
                                ctx.mark_terminal_failure("json_rpc", err.to_string());
                                return Err(anyhow!("codex thread/resume failed: {err}"));
                            }
                            if client.native_store() != NativeStore::Isolated {
                                host().kill_session(&ctx.session_id).await;
                                client =
                                    ensure_codex_pre_accept(ctx, NativeStore::Isolated).await?;
                            }
                            append_native_recovery_context(ctx, &mut thread_setup)?;
                            start_thread(ctx, &client, thread_setup).await?
                        }
                    }
                }
                (None, _) => start_thread(ctx, &client, thread_setup).await?,
            };

            if ctx.permission_mode != Some(PermissionMode::Bypass)
                && !Arc::ptr_eq(&client, &config_client)
            {
                config = codex_turn_config(&client, &repo).await?;
            }

            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let _route = client.register_turn(tx);

            let mut turn_params = serde_json::json!({
                "threadId": thread_id,
                "input": [{ "type": "text", "text": ctx.text }],
                "approvalPolicy": approval_policy,
                "approvalsReviewer": approvals_reviewer,
                "sandboxPolicy": sandbox_policy_json(ctx.permission_mode, &repo, &config).await?,
            });
            if let Some(service_tier) = &ctx.service_tier {
                turn_params["serviceTier"] = Value::String(service_tier.clone());
            }
            if let Some(model) = &ctx.model {
                turn_params["model"] = Value::String(model.clone());
            }
            let effort = codex_reasoning(ctx.reasoning_level.as_deref());
            if let Some(effort) = effort {
                turn_params["effort"] = Value::String(effort.to_string());
            }

            let plan_turn = ctx.plan_mode;
            let mask_mode = collaboration_mask_mode(
                plan_turn,
                ctx.plan_reset_pending,
                client.last_collab_mode(),
            );
            let mut applied_mask_mode = None;
            if let Some(mode) = mask_mode {
                let collab_model = ctx.model.clone().or_else(|| client.thread_model());
                match collab_model {
                    Some(model) => {
                        turn_params["collaborationMode"] =
                            collaboration_mode_json(mode, &model, effort);
                        client.set_last_collab_mode(mode);
                        applied_mask_mode = Some(mode);
                    }
                    None if plan_turn => {
                        return Err(anyhow!(
                            "codex did not report a model — cannot enter plan mode"
                        ));
                    }
                    None => {
                        eprintln!(
                        "orx up: codex reported no model — skipping the plan-mode un-stick mask"
                    );
                    }
                }
            }

            client.preparing_turn()?;
            ctx.flush_at(
                client.keeper(),
                client.checkpoint_offset(),
                &AppTurnState::default(),
            )?;
            let started =
                codex_pre_accept_request(ctx, &client, "turn/start", turn_params, true).await?;
            if applied_mask_mode == Some("default") && ctx.plan_reset_pending {
                ctx.sink.plan_reset_applied()?;
                ctx.plan_reset_pending = false;
            }
            let turn_id = started
                .get("turn")
                .and_then(|t| t.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if turn_id.is_some() {
                ctx.mark_delivery(DeliveryState::Accepted);
            } else {
                ctx.mark_delivery(DeliveryState::Unknown);
                return Err(anyhow!("codex turn/start returned no turn id"));
            }
            // Arm the native interrupt now rather than on `turn/started` — an
            // interrupt landing before that notification would otherwise no-op.
            if let Some(turn_id) = turn_id.as_deref() {
                client.set_active_turn(turn_id);
            }

            let state = AppTurnState {
                turn_id: turn_id.clone(),
                ..Default::default()
            };
            let offset = client.checkpoint_offset();
            (client, thread_id, turn_id, rx, _route, state, offset)
        };
    let plan_turn = ctx.plan_mode;
    ctx.flush_at(client.keeper(), offset, &state)?;
    client.saved_through(offset)?;
    if state.finished {
        return Ok(());
    }
    if state.parent_done {
        ctx.release_steers();
    }
    let mut deadline = tokio::time::Instant::now() + TURN_WATCHDOG;
    loop {
        let waited = {
            let flush_due = ctx.flush_due();
            let steering = &mut ctx.steering;
            let event = async {
                if state.open_requests.is_empty() {
                    tokio::time::timeout_at(deadline, rx.recv()).await
                } else {
                    Ok(rx.recv().await)
                }
            };
            let can_steer = turn_id.is_some() && !state.parent_done;
            tokio::select! {
                event = event => Waited::Event(event),
                steer = async {
                    if can_steer {
                        next_steer(steering).await
                    } else {
                        std::future::pending().await
                    }
                } => Waited::Steer(steer),
                _ = flush_due => Waited::Flush,
            }
        };
        let event = match waited {
            Waited::Flush => {
                ctx.flush_at(client.keeper(), offset, &state)?;
                client.saved_through(offset)?;
                continue;
            }
            Waited::Steer(steer) => {
                steer_turn(
                    ctx,
                    &client,
                    &thread_id,
                    turn_id.as_deref(),
                    steer,
                    &state,
                    offset,
                )
                .await?;
                continue;
            }
            Waited::Event(Ok(event)) => {
                deadline = tokio::time::Instant::now() + turn_phase_quiet(state.parent_done);
                event
            }
            Waited::Event(Err(_)) if state.parent_done => {
                let stuck: Vec<&str> = state
                    .sub_threads
                    .iter()
                    .filter(|(_, s)| s.live)
                    .map(|(tid, _)| tid.as_str())
                    .collect();
                eprintln!(
                    "orx up: codex sub-agent drain settled after {}s of silence \
                     (threads without a terminal event: {stuck:?})",
                    DRAIN_QUIET_SETTLE.as_secs()
                );
                finish_completed_turn(ctx, &client, &thread_id, plan_turn, &mut state, offset)
                    .await?;
                return Ok(());
            }
            Waited::Event(Err(_)) => {
                client.interrupt_active_turn().await;
                let message = format!(
                    "codex produced no output for {} minutes — turn interrupted",
                    TURN_WATCHDOG.as_secs() / 60
                );
                ctx.mark_terminal_failure("codex_watchdog", message.clone());
                ctx.push_error(message);
                settle_running_subagents(ctx.parts());
                state.finished = true;
                ctx.flush_at(client.keeper(), offset, &state)?;
                client.saved_through(offset)?;
                return Ok(());
            }
        };
        let Some(event) = event else {
            settle_running_subagents(ctx.parts());
            ctx.flush_at(client.keeper(), offset, &state)?;
            client.saved_through(offset)?;
            return Err(anyhow!("codex app-server event stream ended mid-turn"));
        };
        let event = match event {
            TurnEvent::At { offset: end, event } => {
                offset = end;
                *event
            }
            event => event,
        };
        let server_request = matches!(&event, TurnEvent::Request { .. });
        match event {
            TurnEvent::At { .. } => unreachable!("nested Codex event offset"),
            TurnEvent::StartResult(result) => {
                let started = result
                    .map_err(|error| anyhow!("Codex turn/start failed after restart: {error}"))?;
                if turn_id.is_none() {
                    turn_id = started
                        .pointer("/turn/id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    state.turn_id = turn_id.clone();
                    ctx.mark_delivery(DeliveryState::Accepted);
                }
            }

            TurnEvent::Notification { method, params } => {
                if turn_id.is_none()
                    && params.get("threadId").and_then(Value::as_str) == Some(&thread_id)
                    && method == "turn/started"
                {
                    turn_id = event_turn_id(&params).map(str::to_string);
                    state.turn_id = turn_id.clone();
                }
                let scope = classify_event_thread(turn_id.as_deref(), &state.sub_threads, &params);
                if matches!(scope, EventScope::Stale) || method == "turn/completed" {
                    record_unowned(ctx.events.as_ref(), client.turn_models(), &method, &params);
                }
                match scope {
                    EventScope::Stale => continue,
                    EventScope::SubAgent(tid) => {
                        capture_token_notification(ctx, client.turn_models(), &method, &params);
                        route_sub_event(
                            ctx,
                            &mut state.sub_threads,
                            &thread_id,
                            &tid,
                            &method,
                            &params,
                        );
                        ctx.maybe_flush_at(client.keeper(), offset, &state);
                        if state.parent_done && !state.sub_threads.values().any(|s| s.live) {
                            finish_completed_turn(
                                ctx, &client, &thread_id, plan_turn, &mut state, offset,
                            )
                            .await?;
                            return Ok(());
                        }
                        continue;
                    }
                    EventScope::Parent => {}
                }
                capture_token_notification(ctx, client.turn_models(), &method, &params);
                if method == "serverRequest/resolved" {
                    if let Some(request_id) = params.get("requestId") {
                        let part_id = request_part_id(turn_id.as_deref(), request_id);
                        if state.open_requests.remove(&part_id).is_some() {
                            resolve_card(ctx, &part_id);
                            ctx.flush_at(client.keeper(), offset, &state)?;
                            client.saved_through(offset)?;
                        }
                    }
                }
                register_sub_threads_from(&thread_id, &method, &params, &mut state.sub_threads);
                match apply_notification(ctx, &method, &params) {
                    Some(TurnEnd::Done { interrupted }) => {
                        if !interrupted && state.sub_threads.values().any(|s| s.live) {
                            state.parent_done = true;
                            ctx.release_steers();
                            deadline =
                                tokio::time::Instant::now() + turn_phase_quiet(state.parent_done);
                            ctx.flush_at(client.keeper(), offset, &state)?;
                            client.saved_through(offset)?;
                            continue;
                        }
                        finish_completed_turn(
                            ctx,
                            &client,
                            &thread_id,
                            plan_turn && !interrupted,
                            &mut state,
                            offset,
                        )
                        .await?;
                        return Ok(());
                    }
                    Some(TurnEnd::Failed(message)) => {
                        sweep_open_requests(ctx, &client, &mut state.open_requests).await;
                        settle_running_subagents(ctx.parts());
                        if !has_error_part(ctx, &message) {
                            ctx.push_error(message);
                        }
                        state.finished = true;
                        ctx.flush_at(client.keeper(), offset, &state)?;
                        client.saved_through(offset)?;
                        return Ok(());
                    }
                    None => {}
                }
            }
            TurnEvent::Request { id, method, params } => {
                let kind = crate::codex::host::server_req_kind(&method);
                if event_turn_mismatch(turn_id.as_deref(), &params) {
                    settle_request(&client, &id, kind).await;
                } else {
                    match kind {
                        ServerReqKind::Approval | ServerReqKind::McpApproval => {
                            let card = approval_card(turn_id.as_deref(), &method, &id, &params);
                            if let Some((part_id, part)) = card {
                                if matches!(ctx.permission_mode, Some(PermissionMode::Bypass)) {
                                    let _ =
                                        client.respond(&id, client.approval_reply(&id, true)).await;
                                } else {
                                    state.open_requests.insert(part_id, (id, kind));
                                    ctx.upsert_part(part);
                                    ctx.flush_at(client.keeper(), offset, &state)?;
                                    client.saved_through(offset)?;
                                }
                            } else {
                                let _ = client.respond_decline(&id).await;
                            }
                        }
                        ServerReqKind::UserInput => {
                            if let Some(swarm_answer) = ctx.swarm_answer.clone() {
                                let mut answers = serde_json::Map::new();
                                if let Some(questions) =
                                    params.get("questions").and_then(Value::as_array)
                                {
                                    for q in questions {
                                        if let Some(qid) = q.get("id") {
                                            answers.insert(
                                                json_key(qid),
                                                serde_json::json!({
                                                    "answers": [swarm_answer]
                                                }),
                                            );
                                        }
                                    }
                                }
                                client
                                    .respond(&id, serde_json::json!({ "answers": answers }))
                                    .await?;
                            } else {
                                match user_input_card(turn_id.as_deref(), &id, &params) {
                                    Some((part_id, part)) => {
                                        state.open_requests.insert(part_id, (id, kind));
                                        ctx.upsert_part(part);
                                        ctx.flush_at(client.keeper(), offset, &state)?;
                                        client.saved_through(offset)?;
                                    }
                                    None => {
                                        let _ = client
                                            .respond(&id, serde_json::json!({ "answers": {} }))
                                            .await;
                                    }
                                }
                            }
                        }
                        ServerReqKind::Other => {
                            let _ = client.respond_method_unsupported(&id).await;
                        }
                    }
                }
            }
            TurnEvent::Closed => {
                for part_id in std::mem::take(&mut state.open_requests).into_keys() {
                    resolve_card(ctx, &part_id);
                }
                settle_running_subagents(ctx.parts());
                ctx.flush_at(client.keeper(), offset, &state)?;
                client.saved_through(offset)?;
                return Err(anyhow!(
                    "codex app-server exited mid-turn; see {}",
                    system::data_dir::data_dir()
                        .join("agent-codex.log")
                        .display()
                ));
            }
        }
        if server_request {
            ctx.flush_at(client.keeper(), offset, &state)?;
            client.saved_through(offset)?;
        } else {
            ctx.maybe_flush_at(client.keeper(), offset, &state);
        }
    }
}

async fn sweep_open_requests(
    ctx: &mut Turn<'_>,
    client: &CodexClient,
    open: &mut HashMap<String, (Value, ServerReqKind)>,
) {
    for (part_id, (rpc_id, kind)) in open.drain() {
        resolve_card(ctx, &part_id);
        settle_request(client, &rpc_id, kind).await;
    }
}

async fn settle_request(client: &CodexClient, id: &Value, kind: ServerReqKind) {
    match kind {
        ServerReqKind::Approval | ServerReqKind::McpApproval => {
            let _ = client.respond_decline(id).await;
        }
        ServerReqKind::UserInput => {
            let _ = client
                .respond(id, serde_json::json!({ "answers": {} }))
                .await;
        }
        ServerReqKind::Other => {
            let _ = client.respond_method_unsupported(id).await;
        }
    }
}

pub(super) fn event_turn_mismatch(expected: Option<&str>, params: &Value) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    event_turn_id(params).is_some_and(|t| t != expected)
}

pub(super) fn event_turn_id(params: &Value) -> Option<&str> {
    params.get("turnId").and_then(Value::as_str).or_else(|| {
        params
            .get("turn")
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
    })
}

fn retry_after(error: &JsonRpcError) -> Option<Duration> {
    let data = error.data.as_ref()?;
    data.get("retryAfterMs")
        .and_then(Value::as_u64)
        .map(Duration::from_millis)
        .or_else(|| {
            data.get("retryAfter")
                .and_then(Value::as_u64)
                .map(Duration::from_secs)
        })
}

async fn codex_pre_accept_request(
    ctx: &mut Turn<'_>,
    client: &CodexClient,
    method: &str,
    params: Value,
    ambiguous_transport: bool,
) -> Result<Value> {
    loop {
        if ambiguous_transport {
            ctx.persist_delivery(DeliveryState::Unknown)?;
        }
        let request = client.try_request(method, params.clone());
        let result = match ctx.orx_retry_remaining() {
            Some(remaining) => tokio::time::timeout(remaining, request)
                .await
                .map_err(|_| anyhow!("codex {method} exceeded the ORX retry budget"))?,
            None => request.await,
        };
        match result {
            Ok(Ok(value)) => {
                ctx.clear_retry_status();
                return Ok(value);
            }
            Ok(Err(error)) if error.code == -32001 => {
                ctx.mark_delivery(DeliveryState::Rejected);
                let Some((retry_number, delay)) = ctx.schedule_orx_retry(retry_after(&error))
                else {
                    ctx.mark_terminal_failure("server_overloaded", error.to_string());
                    return Err(anyhow!("codex {method} failed: {error}"));
                };
                let next_retry_at = system::now_ms() + delay.as_millis() as i64;
                ctx.show_retry_status(
                    "orx",
                    "Codex app-server is overloaded",
                    retry_number as i64 + 1,
                    Some(ORX_MAX_ATTEMPTS as i64),
                    Some(next_retry_at),
                );
                tokio::time::sleep(delay).await;
            }
            Ok(Err(error)) => {
                ctx.mark_delivery(DeliveryState::Rejected);
                ctx.mark_terminal_failure("json_rpc", error.to_string());
                return Err(anyhow!("codex {method} failed: {error}"));
            }
            Err(error) => {
                ctx.mark_delivery(if ambiguous_transport {
                    DeliveryState::Unknown
                } else {
                    DeliveryState::NotSent
                });
                return Err(error);
            }
        }
    }
}

async fn codex_resume_thread(
    ctx: &mut Turn<'_>,
    mut client: Arc<CodexClient>,
    params: Value,
) -> Result<(Arc<CodexClient>, std::result::Result<Value, JsonRpcError>)> {
    loop {
        let request = client.try_request("thread/resume", params.clone());
        let result = match ctx.orx_retry_remaining() {
            Some(remaining) => tokio::time::timeout(remaining, request)
                .await
                .map_err(|_| anyhow!("codex thread/resume exceeded the ORX retry budget"))?,
            None => request.await,
        };
        match result {
            Ok(Ok(value)) => {
                ctx.clear_retry_status();
                return Ok((client, Ok(value)));
            }
            Ok(Err(error)) if error.code == -32001 => {
                ctx.mark_delivery(DeliveryState::Rejected);
                let Some((retry_number, delay)) = ctx.schedule_orx_retry(retry_after(&error))
                else {
                    ctx.mark_terminal_failure("server_overloaded", error.to_string());
                    return Err(anyhow!("codex thread/resume failed: {error}"));
                };
                ctx.show_retry_status(
                    "orx",
                    "Codex app-server is overloaded",
                    retry_number as i64 + 1,
                    Some(ORX_MAX_ATTEMPTS as i64),
                    Some(system::now_ms() + delay.as_millis() as i64),
                );
                tokio::time::sleep(delay).await;
            }
            Ok(Err(error)) => {
                ctx.mark_delivery(DeliveryState::Rejected);
                return Ok((client, Err(error)));
            }
            Err(error) => {
                let Some((retry_number, delay)) = ctx.schedule_orx_retry(None) else {
                    ctx.mark_delivery(DeliveryState::NotSent);
                    ctx.mark_terminal_failure("codex_resume", error.to_string());
                    return Err(error);
                };
                eprintln!(
                    "orx up: resuming the Codex thread for turn {} failed, retrying: {error:#}",
                    ctx.turn_id
                );
                ctx.show_retry_status(
                    "orx",
                    "Reconnecting to Codex",
                    retry_number as i64 + 1,
                    Some(ORX_MAX_ATTEMPTS as i64),
                    Some(system::now_ms() + delay.as_millis() as i64),
                );
                host().kill_session(&ctx.session_id).await;
                tokio::time::sleep(delay).await;
                let native_store = client.native_store();
                client = ensure_codex_pre_accept(ctx, native_store).await?;
            }
        }
    }
}

const STEER_TIMEOUT: Duration = Duration::from_secs(5);

async fn steer_turn(
    ctx: &mut Turn<'_>,
    client: &CodexClient,
    thread_id: &str,
    turn_id: Option<&str>,
    steer: SteerMessage,
    state: &AppTurnState,
    offset: u64,
) -> Result<()> {
    let Some(turn_id) = turn_id else {
        ctx.sink.release_steer(&steer.id);
        return Ok(());
    };
    if !ctx.sink.steer_pending(&steer.id) {
        return Ok(());
    }
    let answered = client
        .try_request_with_timeout(
            "turn/steer",
            serde_json::json!({
                "threadId": thread_id,
                "input": [{ "type": "text", "text": steer.text }],
                "expectedTurnId": turn_id,
            }),
            STEER_TIMEOUT,
        )
        .await;
    match answered {
        Ok(Ok(_)) => ctx.record_steer(&steer),
        Ok(Err(_)) => {
            ctx.sink.release_steer(&steer.id);
            return Ok(());
        }
        Err(error) => {
            ctx.record_steer(&steer);
            ctx.push_error(format!(
                "codex did not confirm the steering message ({error})"
            ));
        }
    }
    ctx.flush_at(client.keeper(), offset, state)?;
    client.saved_through(offset)?;
    Ok(())
}

async fn start_thread(ctx: &mut Turn<'_>, client: &CodexClient, params: Value) -> Result<String> {
    let result = codex_pre_accept_request(ctx, client, "thread/start", params, false).await?;
    let thread_id = result
        .get("thread")
        .and_then(|t| t.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("thread/start returned no thread id"))?
        .to_string();
    client.set_thread_model(result.get("model").and_then(Value::as_str));
    ctx.set_native_session_id(&thread_id);
    client.set_resumed_thread(&thread_id);
    Ok(thread_id)
}

/// The workspace's git dir (`git rev-parse --git-common-dir`), canonicalized.
/// Codex's `workspace-write` sandbox denies every git metadata write: it marks
/// each writable root's `.git` read-only, and a *worktree's* real metadata
/// (refs, objects, `FETCH_HEAD` under `.git/worktrees/<id>/`) lives in the
/// parent clone, outside the workspace entirely — orx session repos are always
/// worktrees of the hub clone. Interactively both denials escalate to approval
/// prompts; `codex exec` has none, so `git fetch`/`commit` just dies with
/// "Operation not permitted". Declaring the common dir as an explicit writable
/// root fixes both shapes — an explicit root beats the built-in `.git`
/// protection (verified against codex-cli 0.144 via `codex sandbox`, plain
/// clone and worktree). Canonicalized because codex requires absolute roots
/// and seatbelt matches real paths (`/var` vs `/private/var`).
async fn shared_git_dir(workspace: &Path) -> Option<PathBuf> {
    let out = Command::from(system::git::command())
        .args(["rev-parse", "--git-common-dir"])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if line.is_empty() {
        return None;
    }
    absolute_git_dir(workspace, Path::new(&line))
}

fn absolute_git_dir(workspace: &Path, dir: &Path) -> Option<PathBuf> {
    system::paths::canonicalize(workspace.join(dir)).ok()
}

pub fn ensure_orx_data_dir() -> Option<PathBuf> {
    let dir = system::data_dir::data_dir();
    std::fs::create_dir_all(&dir).ok()?;
    system::paths::canonicalize(&dir).ok()
}

fn ensure_orx_lifecycle_lock_dir() -> Result<PathBuf> {
    ensure_orx_lifecycle_lock_dir_in(&system::config::config_dir())
}

fn ensure_orx_lifecycle_lock_dir_in(config_dir: &Path) -> Result<PathBuf> {
    let lock = system::data_dir::open_lifecycle_lock_in(config_dir)?;
    drop(lock);
    let path = system::data_dir::lifecycle_lock_path_in(config_dir);
    let unavailable = || {
        anyhow!(
            "Codex sandbox cannot access the lifecycle lock: its dedicated directory at {} is unavailable; check config filesystem hard-link support and directory permissions",
            path.display()
        )
    };
    let root = system::paths::canonicalize(path.parent().ok_or_else(unavailable)?)
        .map_err(|_| unavailable())?;
    let file = system::paths::canonicalize(&path).map_err(|_| unavailable())?;
    if file.parent() != Some(root.as_path()) {
        return Err(unavailable());
    }
    Ok(root)
}

fn codex_reasoning(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
}

pub(super) async fn codex_native_session(
    native_id: &str,
    profile: bool,
) -> Result<Option<native_store::NativeSessionLocation>> {
    let native_id = native_id.to_string();
    tokio::task::spawn_blocking(move || {
        native_store::codex_session(&native_id).map(|session| {
            session.filter(|location| !profile || location.store == NativeStore::Isolated)
        })
    })
    .await
    .map_err(|error| anyhow!("codex rollout lookup failed: {error}"))?
}
