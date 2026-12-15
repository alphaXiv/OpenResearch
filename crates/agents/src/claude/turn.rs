use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::cards::should_synthesize_plan;
use super::config::{find_claude, launch_settings, login_eligible_state};
use super::events::{apply_event, TurnState};
use super::session_files;
use crate::api::{
    find_part_mut, next_steer, upsert_preserving_children, ContextUsage, DeliveryState, FlushDue,
    MessagePhase, OrxTools, SteerMessage, Steering, TurnInput, TurnSink, WirePart, WirePrompt,
};
use crate::claude::host::{
    host, started_command, starts_segment, SpawnConfig, SpawnSpec, TurnEvent,
};
use crate::detect::HarnessAuthState;
use crate::native_store::{self, NativeStore};
use crate::options::{PermissionMode, REASONING_DEFAULT_ID};
use crate::{Waited, ORX_MAX_ATTEMPTS};
use remote::keep::KeptHandle;
use system::error::{anyhow, Result};

pub fn claude_permission_mode(mode: Option<PermissionMode>) -> &'static str {
    match mode.unwrap_or(PermissionMode::Auto) {
        PermissionMode::Ask => "manual",
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Plan => "plan",
        PermissionMode::Auto => "auto",
        PermissionMode::Bypass => "bypassPermissions",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullAccess {
    Allowed,
    NeedsRootConsent,
    RootConsented,
}

pub fn full_access() -> FullAccess {
    if !runs_as_root() {
        FullAccess::Allowed
    } else if system::settings::claude_root_full_access() {
        FullAccess::RootConsented
    } else {
        FullAccess::NeedsRootConsent
    }
}

#[derive(Debug)]
pub struct RootBypassUnconfirmed;

impl std::fmt::Display for RootBypassUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Bypass permissions needs your confirmation on this machine because OpenResearch \
             runs as root. Choose Bypass permissions in the permissions menu to confirm, or pick \
             another mode.",
        )
    }
}

impl std::error::Error for RootBypassUnconfirmed {}

pub fn check_full_access(mode: Option<PermissionMode>) -> Result<()> {
    if mode == Some(PermissionMode::Bypass) && full_access() == FullAccess::NeedsRootConsent {
        return Err(RootBypassUnconfirmed.into());
    }
    Ok(())
}

fn runs_as_root() -> bool {
    // SAFETY: getuid has no failure mode. Claude checks the real uid too.
    #[cfg(unix)]
    return unsafe { libc::getuid() } == 0;
    #[cfg(not(unix))]
    false
}

pub fn uses_permission_bridge(mode: Option<PermissionMode>) -> bool {
    matches!(
        mode.unwrap_or(PermissionMode::Auto),
        PermissionMode::Ask
            | PermissionMode::AcceptEdits
            | PermissionMode::Plan
            | PermissionMode::Auto
            | PermissionMode::Bypass
    )
}

const MCP_CONFIG_DIR_REL: &str = ".openresearch/agent";

const UNRENDERED_SKILLS: &[&str] = &[
    "artifact-design",
    "artifact-diagramming",
    "artifact-capabilities",
    "anthropic-skills:morning",
];

pub(super) fn chat_settings(plan: bool, tools: &OrxTools, profile: bool) -> Result<String> {
    let orx = system::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve orx binary path for native hooks: {e}"))?;
    let hook = serde_json::json!([{
        "type": "command",
        "command": format!(
            "{} plan-gate",
            remote::ssh::sh_quote(&orx.to_string_lossy())
        ),
    }]);
    let mut hooks = Vec::new();
    if plan {
        hooks.push(serde_json::json!({"matcher":"Bash","hooks":hook}));
        hooks.push(serde_json::json!({"matcher":"ExitPlanMode","hooks":hook}));
    }
    let allow: Vec<_> = tools
        .alphaxiv_read_tools
        .iter()
        .map(|name| format!("mcp__alphaxiv__{name}"))
        .collect();
    let ask: Vec<_> = tools
        .alphaxiv_write_tools
        .iter()
        .map(|name| format!("mcp__alphaxiv__{name}"))
        .collect();
    let mut settings = launch_settings(profile);
    settings["hooks"] = json!({"PreToolUse": hooks});
    settings["permissions"] = json!({"allow": allow, "ask": ask});
    settings["skillOverrides"] = UNRENDERED_SKILLS
        .iter()
        .map(|name| ((*name).to_owned(), json!("off")))
        .collect::<serde_json::Map<_, _>>()
        .into();
    if cfg!(debug_assertions) {
        if let Ok(checkout) =
            system::paths::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        {
            let checkout = checkout.to_string_lossy();
            settings["claudeMdExcludes"] =
                serde_json::json!([format!("{checkout}/*"), format!("{checkout}/.claude/**")]);
        }
    }
    Ok(settings.to_string())
}

pub fn write_mcp_config(
    repo: &std::path::Path,
    session_id: &str,
    agent_token: &str,
    gate: Option<(u16, &str)>,
) -> Result<PathBuf> {
    let orx = system::paths::spawnable_exe()
        .map_err(|e| anyhow!("cannot resolve orx binary path for the mcp bridge: {e}"))?;
    let orx = orx.to_string_lossy();
    let mut config = serde_json::json!({"mcpServers": {
        "alphaxiv": {"type":"stdio", "command":orx, "args":["alphaxiv-mcp"]}
    }});
    if let Some((up_port, token)) = gate {
        config["mcpServers"]["orx"] = serde_json::json!({
            "type": "stdio",
            "command": orx,
            "args": ["mcp"],
            "alwaysLoad": true,
            "env": {
                "ORX_UP_PORT": up_port.to_string(),
                "ORX_SESSION_ID": session_id,
                "ORX_GATE_TOKEN": token,
                "ORX_AGENT_TOKEN": agent_token,
            },
        });
    }
    let path = repo
        .join(MCP_CONFIG_DIR_REL)
        .join(format!("claude-mcp-{session_id}.json"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow!("cannot create {}: {e}", parent.display()))?;
    }
    system::atomic_write_with_mode(
        &path,
        &serde_json::to_vec_pretty(&config).unwrap(),
        Some(0o600),
    )
    .map_err(|e| anyhow!("cannot protect {}: {e}", path.display()))?;
    Ok(path)
}

pub(super) fn claude_effort(level: Option<&str>) -> Option<&str> {
    level.filter(|l| *l != REASONING_DEFAULT_ID)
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

    pub(super) fn delivery_state(&self) -> DeliveryState {
        self.sink.delivery()
    }

    pub(super) fn mark_terminal_failure(&mut self, kind: &str, message: impl Into<String>) {
        self.sink.fail(kind, message.into());
    }

    fn mark_setup_failure(&mut self, kind: &'static str, error: &system::error::Error) {
        self.sink.fail_setup(kind, error);
    }

    fn mark_delivery(&mut self, delivery: DeliveryState) {
        self.sink.mark_delivery(delivery);
    }

    fn persist_delivery(&mut self, delivery: DeliveryState) -> Result<()> {
        self.sink.persist_delivery(delivery)
    }

    fn flush_due(&self) -> FlushDue {
        self.sink.flush_due()
    }

    pub(super) fn push_error(&mut self, message: String) {
        self.sink.push_error(message);
    }

    pub(super) fn report_usage(&mut self, usage: ContextUsage) {
        self.sink.context_usage(usage);
    }

    pub(super) fn pending_steer(
        &self,
        sent: impl Fn(&SteerMessage) -> bool,
    ) -> Option<SteerMessage> {
        self.sink.pending_steer(&sent)
    }

    pub(super) fn record_steer(&mut self, steer: &SteerMessage) {
        self.sink.record_steer(steer);
    }

    fn schedule_orx_retry(&mut self, explicit: Option<Duration>) -> Option<(u32, Duration)> {
        self.sink.schedule_retry(explicit)
    }

    fn orx_retry_remaining(&self) -> Option<Duration> {
        self.sink.retry_remaining()
    }

    fn show_retry_status(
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

    fn clear_retry_status(&mut self) {
        self.sink.clear_retry();
    }

    pub(super) fn upsert_part(&mut self, part: WirePart) {
        self.sink.upsert(part);
    }

    pub(super) fn append_part_text(&mut self, part_id: &str, delta: &str) {
        self.sink.append(part_id, delta);
    }

    pub(super) fn upsert_child(&mut self, parent_id: &str, part: WirePart) {
        self.sink.clear_retry();
        if let Some(parent) = find_part_mut(self.parts(), parent_id) {
            upsert_preserving_children(&mut parent.children, part);
        }
    }

    pub(super) fn append_child_text(
        &mut self,
        parent_id: &str,
        child_id: &str,
        delta: &str,
        make: impl FnOnce() -> WirePart,
    ) {
        self.sink.clear_retry();
        let Some(parent) = find_part_mut(self.parts(), parent_id) else {
            return;
        };
        if !parent.children.iter().any(|p| p.id == child_id) {
            parent.children.push(make());
        }
        if let Some(child) = parent.children.iter_mut().find(|p| p.id == child_id) {
            child.text.get_or_insert_with(String::new).push_str(delta);
        }
    }

    pub(super) fn mark_final_text(&mut self, matches: impl Fn(&WirePart) -> bool) {
        for part in self.parts() {
            if part.kind == "text" {
                part.phase = Some(if matches(part) {
                    MessagePhase::FinalAnswer
                } else {
                    MessagePhase::Commentary
                });
            }
        }
    }

    fn set_native_session_id(&mut self, native_id: &str) {
        self.input.native_session_id = Some(native_id.to_string());
        self.input.native_fork_at = None;
        self.sink.native_session(Some(native_id));
    }

    pub(super) fn usage_prefix(&self) -> String {
        format!("claude-{}:", self.sink.usage_attempt())
    }
}

fn commit_attempt_session(ctx: &mut Turn<'_>, state: &TurnState) {
    if !state.auth_failed || state.had_activity {
        if let Some(sid) = state.native_session_id.as_deref() {
            ctx.set_native_session_id(sid);
        }
        if state.native_message_id.is_some() {
            if let Some(id) = state.native_message_id.as_deref() {
                ctx.sink.native_message(id);
            }
        }
    }
}

fn spawn_config(ctx: &mut Turn<'_>, native_store: NativeStore) -> SpawnConfig {
    SpawnConfig {
        permission_mode: ctx.permission_mode,
        effort: claude_effort(ctx.reasoning_level.as_deref()).map(str::to_string),
        model: ctx.model.clone(),
        native_store,
        profile: ctx.profile.clone(),
        alphaxiv_signed_in: account::alphaxiv::signed_in(),
        bridge_active: uses_permission_bridge(ctx.permission_mode)
            && ctx.events.up_port().is_some(),
        bin: find_claude(),
    }
}

const FIRST_EVENT_TIMEOUT: Duration = Duration::from_secs(120);

const BACKGROUND_RESUME_GRACE: Duration = Duration::from_secs(3);

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Progress {
    turn: TurnState,
    #[serde(rename = "sawUserEcho")]
    accepted: bool,
    saw_event: bool,
    #[serde(rename = "foldsBeforeEcho")]
    folds_before_start: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_uuid: Option<String>,
    finishing: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steers: Vec<SteerMessage>,
}

fn checkpoint(
    ctx: &mut Turn<'_>,
    keeper: &remote::keep::KeptHandle,
    applied: u64,
    progress: &Progress,
) {
    if let Err(error) = ctx.flush_at(keeper, applied, progress) {
        eprintln!("orx up: could not save turn {}: {error:#}", ctx.turn_id);
    }
}

async fn run_attempt(ctx: &mut Turn<'_>, spec: SpawnSpec) -> Result<(TurnState, u64)> {
    let resume = ctx.input.resume.take();
    let resumed_alone = ctx.continuation;
    let forking = spec.fork_at.is_some();
    let (route, mut rx, progress) = match resume {
        Some(resume) => {
            let mut progress: Progress = serde_json::from_value(resume.state).map_err(|error| {
                anyhow!("Claude Code's checkpoint for this turn is unreadable: {error}")
            })?;
            progress.accepted |= progress.prompt_uuid.is_none();
            progress.turn.last_text = ctx
                .parts()
                .iter()
                .rev()
                .filter(|part| part.kind == "text")
                .find_map(|part| part.text.clone().filter(|text| !text.trim().is_empty()))
                .unwrap_or_default();
            let (route, rx) = host()
                .resume_turn(&ctx.session_id, &resume.keep_id)
                .await
                .ok_or_else(|| anyhow!("Claude Code stopped before this turn could resume"))?;
            let sent = std::mem::take(&mut progress.steers);
            match ctx.sink.hold_steers(sent) {
                Ok(held) => progress.steers = held,
                Err(error) => eprintln!(
                    "orx up: could not hold the steers turn {} sent before the restart: {error:#}",
                    ctx.turn_id
                ),
            }
            route.client().hold_steers(&progress.steers);
            (route, rx, Some(progress))
        }
        None if resumed_alone => {
            let (route, rx) = host()
                .take_continuation(&ctx.session_id)
                .await
                .ok_or_else(|| {
                    anyhow!("Claude Code stopped before what it wrote on its own could be recorded")
                })?;
            (route, rx, None)
        }
        None => loop {
            let settling = std::time::Instant::now();
            host().settle_auth(&spec).await;
            ctx.sink.pause_retry_budget(settling.elapsed());
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let acquire = host().acquire_turn(spec.clone(), tx);
            let result = match ctx.orx_retry_remaining() {
                Some(remaining) => tokio::time::timeout(remaining, acquire)
                    .await
                    .map_err(|_| anyhow!("Claude Code setup exceeded the ORX retry budget"))?,
                None => acquire.await,
            };
            match result {
                Ok(route) => {
                    ctx.clear_retry_status();
                    break (route, rx, None);
                }
                Err(error) => {
                    host().kill_session(&ctx.session_id).await;
                    let signed_out = error.downcast_ref::<crate::SignedOut>().is_some();
                    let refused = error.downcast_ref::<RootBypassUnconfirmed>().is_some();
                    let retry = (!signed_out && !refused)
                        .then(|| ctx.schedule_orx_retry(None))
                        .flatten();
                    let Some((retry_number, delay)) = retry else {
                        let kind = if signed_out {
                            "claude_signed_out"
                        } else {
                            "claude_setup"
                        };
                        ctx.mark_setup_failure(kind, &error);
                        return Err(error);
                    };
                    eprintln!(
                        "orx up: Claude Code setup for turn {} failed, retrying: {error:#}",
                        ctx.turn_id
                    );
                    ctx.show_retry_status(
                        "orx",
                        "Restarting Claude Code",
                        retry_number as i64 + 1,
                        Some(ORX_MAX_ATTEMPTS as i64),
                        Some(system::now_ms() + delay.as_millis() as i64),
                    );
                    tokio::time::sleep(delay).await;
                }
            }
        },
    };
    let client = route.client();
    let keeper = client.keeper();
    let mut applied = route.start();
    let auth_generation = client.auth_generation();
    let resumed = progress.is_some();
    let mut progress = progress.unwrap_or_else(|| Progress {
        turn: TurnState {
            bridge_active: client.config().bridge_active,
            ..Default::default()
        },
        accepted: resumed_alone,
        folds_before_start: route.served() && !resumed_alone,
        prompt_uuid: (!resumed_alone).then(|| uuid::Uuid::new_v4().to_string()),
        ..Default::default()
    });
    if !resumed {
        let prefix = ctx.usage_prefix();
        ctx.sink.begin_usage_attempt(&prefix)?;
    }
    if let Some(prompt_uuid) = progress.prompt_uuid.as_deref().filter(|_| !resumed) {
        ctx.persist_delivery(DeliveryState::Unknown)?;
        if let Err(e) = client.send_user_message(&ctx.text, prompt_uuid).await {
            host().kill_session(&ctx.session_id).await;
            let log = system::data_dir::data_dir().join("agent-claude.log");
            if forking {
                return Err(abandon_fork(ctx, &spec, &log));
            }
            return Err(anyhow!(
                "claude stdin write failed: {e}; see {}",
                log.display()
            ));
        }
        checkpoint(ctx, keeper, applied, &progress);
    }

    let mut deadline = tokio::time::Instant::now()
        + if progress.saw_event {
            crate::TURN_WATCHDOG
        } else {
            FIRST_EVENT_TIMEOUT
        };
    let mut queued: Option<TurnEvent> = None;
    loop {
        if progress.finishing {
            let grace = progress.turn.saw_background_task && !progress.turn.turn_errored;
            if grace {
                checkpoint(ctx, keeper, applied, &progress);
            }
            let until = tokio::time::Instant::now()
                + if grace {
                    BACKGROUND_RESUME_GRACE
                } else {
                    Duration::ZERO
                };
            let next_segment = loop {
                let event = match tokio::time::timeout_at(until, rx.recv()).await {
                    Ok(event) => event,
                    Err(_) => {
                        checkpoint(ctx, keeper, applied, &progress);
                        route.end(&mut rx)
                    }
                };
                match event {
                    Some(TurnEvent::Line(line, offset)) if starts_segment(&line) => {
                        break Some(TurnEvent::Line(line, offset))
                    }
                    Some(TurnEvent::Line(line, offset)) => {
                        apply_event(ctx, &mut progress.turn, &line);
                        applied = offset;
                    }
                    Some(TurnEvent::Closed) => {
                        host().kill_session(&ctx.session_id).await;
                        break None;
                    }
                    None => break None,
                }
            };
            let Some(init) = next_segment else {
                break;
            };
            progress.finishing = false;
            queued = Some(init);
        }
        let waited = match queued.take() {
            Some(event) => Waited::Event(Ok(Some(event))),
            None => {
                let flush_due = ctx.flush_due();
                let steering = &mut ctx.steering;
                tokio::select! {
                    event = tokio::time::timeout_at(deadline, rx.recv()) => Waited::Event(event),
                    steer = next_steer(steering) => Waited::Steer(steer),
                    _ = flush_due => Waited::Flush,
                }
            }
        };
        let event = match waited {
            Waited::Flush => {
                checkpoint(ctx, keeper, applied, &progress);
                continue;
            }
            Waited::Steer(steer) => {
                if ctx.sink.steer_pending(&steer.id) {
                    progress
                        .steers
                        .retain(|sent| ctx.sink.steer_pending(&sent.id));
                    progress.steers.push(steer.clone());
                    checkpoint(ctx, keeper, applied, &progress);
                    if client.send_steer(&steer).await.is_err() {
                        ctx.sink.release_steer(&steer.id);
                        progress.steers.retain(|sent| sent.id != steer.id);
                    }
                }
                continue;
            }
            Waited::Event(Ok(event)) => {
                deadline = tokio::time::Instant::now() + crate::TURN_WATCHDOG;
                event
            }
            Waited::Event(Err(_)) if ctx.sink.permission_pending() => {
                deadline = tokio::time::Instant::now()
                    + if progress.saw_event {
                        crate::TURN_WATCHDOG
                    } else {
                        FIRST_EVENT_TIMEOUT
                    };
                continue;
            }
            Waited::Event(Err(_)) => {
                commit_attempt_session(ctx, &progress.turn);
                host().interrupt_session(&ctx.session_id).await;
                let _ = ctx.sink.save();
                let (what, hint) = if progress.saw_event {
                    (
                        format!(
                            "went quiet for {} minutes",
                            crate::TURN_WATCHDOG.as_secs() / 60
                        ),
                        "",
                    )
                } else {
                    (
                        format!("produced no output for {}s", FIRST_EVENT_TIMEOUT.as_secs()),
                        " (check Claude Code in Agents settings)",
                    )
                };
                return Err(anyhow!(
                    "claude {what} — killed the wedged child{hint}. Sending another message \
                     resumes the session; see {}",
                    system::data_dir::data_dir()
                        .join("agent-claude.log")
                        .display()
                ));
            }
        };
        let Some(event) = event else {
            break;
        };
        match event {
            TurnEvent::Line(value, offset) => {
                let belongs = progress.accepted;
                let accepted_now = !progress.accepted
                    && progress
                        .prompt_uuid
                        .as_deref()
                        .is_some_and(|uuid| started_command(&value) == Some(uuid));
                if accepted_now {
                    progress.accepted = true;
                    ctx.mark_delivery(DeliveryState::Accepted);
                }
                if accepted_now && progress.folds_before_start {
                    progress.turn.turn_errored = false;
                    progress.turn.usage_limited = false;
                    progress.turn.model_limited = false;
                    *ctx.sink.usage_resets() = Default::default();
                    progress.turn.auth_failed = false;
                    ctx.sink.clear_failure();
                }
                let folded = progress.folds_before_start && !accepted_now;
                progress.saw_event = true;
                applied = offset;
                if !belongs && !folded {
                    if starts_segment(&value) {
                        if let Some(sid) = value.get("session_id").and_then(Value::as_str) {
                            progress.turn.native_session_id = Some(sid.to_string());
                        }
                    }
                    continue;
                }
                progress.finishing =
                    apply_event(ctx, &mut progress.turn, &value) && progress.accepted;
                if progress.turn.had_activity {
                    commit_attempt_session(ctx, &progress.turn);
                }
                progress.turn.saw_prompt |= ctx.sink.prompted();
                ctx.maybe_flush_at(keeper, applied, &progress);
            }
            TurnEvent::Closed => {
                commit_attempt_session(ctx, &progress.turn);
                host().kill_session(&ctx.session_id).await;
                let _ = ctx.sink.save();
                let log = system::data_dir::data_dir().join("agent-claude.log");
                if forking && !progress.accepted {
                    return Err(abandon_fork(ctx, &spec, &log));
                }
                return Err(anyhow!("claude exited mid-turn; see {}", log.display()));
            }
        }
    }

    let state = progress.turn;
    if !state.saw_result {
        commit_attempt_session(ctx, &state);
        host().kill_session(&ctx.session_id).await;
        let _ = ctx.sink.save();
        return Err(anyhow!(
            "claude ended the turn without a result; see {}",
            system::data_dir::data_dir()
                .join("agent-claude.log")
                .display()
        ));
    }

    if state.auth_failed && !progress.accepted {
        ctx.mark_delivery(DeliveryState::Rejected);
    }
    commit_attempt_session(ctx, &state);
    if !state.turn_errored {
        report_compact_at(ctx, client).await;
    }
    Ok((state, auth_generation))
}

async fn report_compact_at(ctx: &mut Turn<'_>, client: &crate::claude::host::ClaudeClient) {
    let request = client.control_request(json!({ "subtype": "get_context_usage" }));
    let Ok(Ok(Ok(context))) = tokio::time::timeout(Duration::from_secs(2), request).await else {
        return;
    };
    if let Some(compact_at) = compact_at(&context) {
        ctx.sink.compact_at(compact_at);
    }
}

fn compact_at(context: &Value) -> Option<Option<u64>> {
    let enabled = context.get("isAutoCompactEnabled")?.as_bool()?;
    Some(
        enabled
            .then(|| context.get("autoCompactThreshold")?.as_u64())
            .flatten(),
    )
}

fn abandon_fork(ctx: &mut Turn<'_>, spec: &SpawnSpec, log: &Path) -> system::error::Error {
    eprintln!(
        "orx up: Claude could not branch session={} native={:?} at={:?}",
        ctx.session_id, spec.resume, spec.fork_at
    );
    ctx.sink.mark_delivery(DeliveryState::Rejected);
    ctx.input.native_session_id = None;
    ctx.input.native_fork_at = None;
    match ctx.sink.forget_native_session() {
        Ok(()) => anyhow!(
            "Claude Code could not resume this branch from its saved session. Retry to start \
             a new Claude session from this branch's conversation; Claude's error is in {}",
            log.display()
        ),
        Err(error) => anyhow!(
            "Claude Code could not resume this branch, and orx could not set its saved \
             session aside: {error}"
        ),
    }
}

pub(super) async fn run_turn(ctx: &mut Turn<'_>) -> Result<()> {
    let (skills, (repo, playbook)) = session_files(ctx.events.as_ref()).await?;

    let plan_mode = ctx.permission_mode == Some(PermissionMode::Plan);
    let _ = ctx.sink.take_prompted();
    if ctx.resume.is_none() {
        let _ = ctx.sink.resolve_stale_prompts();
    }

    let native_session = match ctx.native_session_id.clone() {
        Some(id) => tokio::task::spawn_blocking(move || native_store::claude_session(&id))
            .await
            .map_err(|error| anyhow!("Claude session lookup failed: {error}"))??,
        None => None,
    };
    let native_session = native_session
        .filter(|session| ctx.profile.is_none() || session.store == NativeStore::Isolated);
    let native_store = native_session
        .as_ref()
        .map(|session| session.store)
        .unwrap_or(NativeStore::Isolated);
    let resume = ctx
        .native_session_id
        .clone()
        .filter(|_| native_session.is_some());
    let fork_at = ctx.native_fork_at.clone().filter(|_| resume.is_some());
    if ctx.native_session_id.is_some() && resume.is_none() && ctx.resume.is_none() {
        if let Some(recovery) = ctx.sink.recovery_context("Claude Code")? {
            ctx.text = format!("{recovery}\n\n{}", ctx.text);
        }
    }
    let base_spec = SpawnSpec {
        events: ctx.events.clone(),
        session_id: ctx.session_id.clone(),
        repo,
        playbook,
        resume: resume.clone(),
        fork_at,
        config: spawn_config(ctx, native_store),
        skills,
        tools: ctx.tools.clone(),
    };
    let mut retry_count = 0;
    let mut state;
    let mut signed_out = false;
    loop {
        // Always resume from the last known-good session id. An auth-failed
        // process can emit a synthetic init id that has no persisted history.
        let mut spec = base_spec.clone();
        spec.resume = resume.clone();
        let (attempt, failed_generation) = run_attempt(ctx, spec).await?;
        if !attempt.auth_failed {
            state = attempt;
            break;
        }
        if let Some(profile) = ctx.profile.as_deref() {
            signed_out = true;
            ctx.events
                .auth_changed(Some(profile), HarnessAuthState::NeedsLogin);
            ctx.push_error(
                "Claude Code is signed out of this account. Sign in to it again, then retry this message."
                    .to_string(),
            );
            state = attempt;
            break;
        }

        let auth = if retry_count == 0 {
            host()
                .recover_auth_failure(&ctx.session_id, failed_generation)
                .await
        } else {
            host()
                .reject_auth_generation(&ctx.session_id, failed_generation)
                .await
        };
        let snapshot = host().auth_snapshot();
        if host().claim_auth_announcement(snapshot.generation) {
            ctx.events.auth_changed(None, snapshot.state);
        }
        if auth == HarnessAuthState::Ready
            && !attempt.had_activity
            && retry_count == 0
            && ctx.delivery_state() == DeliveryState::Rejected
        {
            retry_count += 1;
            let Some((retry_number, delay)) = ctx.schedule_orx_retry(None) else {
                state = attempt;
                ctx.mark_terminal_failure(
                    "claude_auth",
                    "Claude Code authentication recovery exhausted the ORX retry budget",
                );
                break;
            };
            ctx.show_retry_status(
                "orx",
                "Claude Code authentication recovered",
                retry_number as i64 + 1,
                Some(ORX_MAX_ATTEMPTS as i64),
                Some(system::now_ms() + delay.as_millis() as i64),
            );
            tokio::time::sleep(delay).await;
            continue;
        }

        signed_out = login_eligible_state(
            snapshot.state,
            snapshot.method,
            snapshot.provider.as_deref(),
            snapshot.credential_conflict,
        );
        let detail = match auth {
            HarnessAuthState::NeedsLogin if signed_out => {
                "Claude Code is signed out. Sign in with `claude auth login`, then retry this message."
            }
            HarnessAuthState::NeedsLogin => {
                "Claude Code authentication needs attention. Check `claude auth status`, then retry this message."
            }
            HarnessAuthState::Unknown => {
                "Claude Code authentication could not be verified. Run `claude auth status`, then re-check the agent."
            }
            _ => "Claude Code authentication failed. Re-check the agent, then retry this message.",
        };
        ctx.push_error(detail.to_string());
        state = attempt;
        break;
    }

    let saw_prompt = state.saw_prompt || ctx.sink.take_prompted();
    if should_synthesize_plan(plan_mode, saw_prompt, state.turn_errored, &state.last_text) {
        ctx.upsert_part(WirePart::prompt(
            format!("plan-synth-{}", ctx.sink.message_id()),
            WirePrompt {
                kind: "plan".into(),
                plan: Some(std::mem::take(&mut state.last_text)),
                synthesized: true,
                ..Default::default()
            },
        ));
    }
    if state.turn_errored && !state.usage_limited {
        let message = ctx
            .parts()
            .iter()
            .rev()
            .find_map(|part| part.state.as_ref()?.error.clone())
            .unwrap_or_else(|| "Claude Code reported a terminal turn error".into());
        let kind = if signed_out {
            "claude_signed_out"
        } else {
            "claude_terminal"
        };
        ctx.mark_terminal_failure(kind, message);
    }
    let _ = ctx.sink.save();
    Ok(())
}
