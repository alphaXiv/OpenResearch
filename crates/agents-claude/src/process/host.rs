use agents_contract::SessionNote;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot, Mutex, Notify};

use super::auth::AuthProbe;
use super::auth::{
    auth_barrier_sequence, auth_recovery_note, current_auth_state, login_eligible_state,
};
use crate::process::native::{
    chat_settings, check_full_access, claude_permission_mode, full_access, uses_permission_bridge,
    write_mcp_config, FullAccess, CLAUDE_ENTRYPOINT, SPEC,
};
use agents_contract::options::PermissionMode;
use agents_contract::transcript::SteerMessage;
use agents_contract::HarnessAuthState;
use agents_contract::SetupFailure;
use agents_contract::{BackgroundTasks, EndReason, HeldReply, HostEvents, OrxTools, SessionHost};
use agents_shared::agent_home::AgentHome;
use agents_shared::lifecycle::{IdlePolicy, REAPER_INTERVAL};
use keep::{self, KeptHandle, KeptLines, KeptStdin};
use system::error::{anyhow, Result};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
const TERMINATION_TIMEOUT: Duration = Duration::from_secs(5);

const STALE_AFTER: Duration = Duration::from_secs(90 * 60);

const TASK_REPORT_GRACE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LifecycleStopReason {
    IdleExpired,
    IdleLimit,
    Stale,
    Exited,
}

impl LifecycleStopReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::IdleExpired => "idle-expired",
            Self::IdleLimit => "idle-limit",
            Self::Stale => "stale",
            Self::Exited => "exited",
        }
    }
}

struct TurnSlot {
    sender: Option<mpsc::UnboundedSender<TurnEvent>>,
    idle_since: Instant,
    served: bool,
    background: BTreeMap<String, String>,
    background_since: Option<i64>,
    unclaimed: Option<Vec<(Value, u64)>>,
    held_from: u64,
    position: u64,
    abandoned: bool,
    recording: bool,
    task_finished_at: Option<Instant>,
}

impl TurnSlot {
    fn new(now: Instant, position: u64) -> Self {
        Self {
            sender: None,
            idle_since: now,
            served: false,
            background: BTreeMap::new(),
            background_since: None,
            unclaimed: None,
            held_from: position,
            position,
            abandoned: false,
            recording: false,
            task_finished_at: None,
        }
    }

    fn stop_reason(
        &self,
        started_at: Instant,
        now: Instant,
        idle_timeout: Duration,
    ) -> Option<LifecycleStopReason> {
        if !self.idle(now) {
            return None;
        }
        let settled = now.saturating_duration_since(self.idle_since) >= REAPER_INTERVAL;
        if now.duration_since(started_at) >= STALE_AFTER && settled {
            return Some(LifecycleStopReason::Stale);
        }
        if now.duration_since(self.idle_since) >= idle_timeout {
            return Some(LifecycleStopReason::IdleExpired);
        }
        None
    }

    fn idle(&self, now: Instant) -> bool {
        let resuming = self
            .task_finished_at
            .is_some_and(|at| now.saturating_duration_since(at) < TASK_REPORT_GRACE);
        self.sender.is_none() && self.background.is_empty() && self.unclaimed.is_none() && !resuming
    }

    fn register(&mut self, sender: mpsc::UnboundedSender<TurnEvent>) -> (bool, u64) {
        let start = match self.unclaimed.take() {
            Some(lines) => {
                for (line, offset) in lines {
                    let _ = sender.send(TurnEvent::Line(line, offset));
                }
                self.held_from
            }
            None => self.position,
        };
        self.recording = false;
        self.abandoned = false;
        self.sender = Some(sender);
        (self.served, start)
    }

    fn release(&mut self, sender: &mpsc::UnboundedSender<TurnEvent>, now: Instant) -> bool {
        if !self
            .sender
            .as_ref()
            .is_some_and(|current| current.same_channel(sender))
        {
            return false;
        }
        self.sender = None;
        self.idle_since = now;
        self.served = true;
        true
    }

    fn track_background(&mut self, event: &Value, now: Instant) -> bool {
        if event.get("type").and_then(Value::as_str) != Some("system") {
            return false;
        }
        let was_empty = self.background.is_empty();
        let text =
            |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        let task_id = text(event, "task_id");
        let changed = match event.get("subtype").and_then(Value::as_str) {
            Some("task_started") => {
                if event["task_type"] == "local_bash" && event["is_backgrounded"] == false {
                    return false;
                }
                let Some(id) = task_id else { return false };
                let description = text(event, "description").unwrap_or_default();
                if self.background.get(&id) == Some(&description) {
                    return false;
                }
                self.background.insert(id, description);
                true
            }
            Some("task_updated") => {
                let description = event
                    .get("patch")
                    .and_then(|patch| text(patch, "description"));
                let (Some(id), Some(description)) = (task_id, description) else {
                    return false;
                };
                let Some(known) = self.background.get_mut(&id) else {
                    return false;
                };
                if *known == description {
                    return false;
                }
                *known = description;
                true
            }
            Some("task_notification") => {
                self.task_finished_at = Some(now);
                task_id.is_some_and(|id| self.background.remove(&id).is_some())
            }
            Some("background_tasks_changed") => {
                let Some(tasks) = event.get("tasks").and_then(Value::as_array) else {
                    return false;
                };
                let updated = tasks
                    .iter()
                    .filter_map(|task| {
                        let id = text(task, "task_id")?;
                        let description = text(task, "description")
                            .or_else(|| self.background.get(&id).cloned())
                            .unwrap_or_default();
                        Some((id, description))
                    })
                    .collect();
                if self.background == updated {
                    return false;
                }
                self.background = updated;
                true
            }
            _ => return false,
        };
        if self.background.is_empty() {
            self.background_since = None;
        } else if was_empty {
            self.background_since = Some(system::now_ms());
        }
        changed
    }

    fn starts_continuation(&mut self, event: &Value, offset: u64) -> bool {
        if !self.served || !starts_segment(event) {
            return false;
        }
        self.held_from = self.position;
        self.unclaimed = Some(vec![(event.clone(), offset)]);
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpawnConfig {
    pub permission_mode: Option<PermissionMode>,
    pub effort: Option<String>,
    pub model: Option<String>,
    #[serde(rename = "nativeStore")]
    pub agent_home: AgentHome,
    pub profile: Option<String>,
    #[serde(default)]
    pub alphaxiv_signed_in: bool,
    #[serde(default)]
    pub bridge_active: bool,
    pub bin: Option<PathBuf>,
}

#[derive(Clone)]
pub struct SpawnSpec {
    pub events: Arc<dyn SessionHost>,
    pub session_id: String,
    pub repo: PathBuf,
    pub playbook: PathBuf,
    pub resume: Option<String>,
    pub fork_at: Option<String>,
    pub config: SpawnConfig,
    pub skills: Option<u64>,
    pub tools: OrxTools,
}

pub type ClaudeContinuation = (TurnRoute, mpsc::UnboundedReceiver<TurnEvent>);

#[derive(Debug)]
pub enum TurnEvent {
    Line(Value, u64),
    Closed,
}

#[derive(Debug, PartialEq)]
pub enum ClaudeLine {
    ControlResponse {
        request_id: String,
        result: Result<Value, String>,
    },
    Event(Value),
    Junk,
}

pub fn classify_line(line: &str) -> ClaudeLine {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return ClaudeLine::Junk;
    };
    match msg.get("type").and_then(Value::as_str) {
        Some("control_response") => {
            let response = msg.get("response").unwrap_or(&Value::Null);
            let Some(request_id) = response
                .get("request_id")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                return ClaudeLine::Junk;
            };
            let result = match response.get("subtype").and_then(Value::as_str) {
                Some("success") => Ok(response.get("response").cloned().unwrap_or(Value::Null)),
                _ => Err(response
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("claude control request failed")
                    .to_string()),
            };
            ClaudeLine::ControlResponse { request_id, result }
        }
        Some("control_request") | None => ClaudeLine::Junk,
        Some(_) => ClaudeLine::Event(msg),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    config: SpawnConfig,
    #[serde(default)]
    gate: Option<String>,
    #[serde(default)]
    auth: AuthIdentity,
    #[serde(default)]
    generation: u64,
    #[serde(default)]
    started_at_ms: i64,
    #[serde(default)]
    background: BTreeMap<String, String>,
    #[serde(default)]
    invocation_model: Option<String>,
    #[serde(default)]
    skills: Option<u64>,
}

impl Record {
    fn owner(&self, session_id: &str) -> Value {
        keep::Owner::Agent {
            harness: crate::process::native::SPEC.id.to_string(),
            session_id: session_id.to_string(),
            state: serde_json::to_value(self).expect("Claude records serialize"),
        }
        .to_value()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthIdentity {
    method: Option<String>,
    provider: Option<String>,
}

impl AuthIdentity {
    fn of(auth: &AuthSnapshot) -> Self {
        Self {
            method: auth.method.map(str::to_string),
            provider: auth.provider.clone(),
        }
    }
}

const UNBOUND: u64 = u64::MAX;

pub struct ClaudeClient {
    events: Arc<dyn SessionHost>,
    session_id: String,
    keeper: KeptHandle,
    stdin: Mutex<Option<KeptStdin>>,
    generation: u64,
    next_id: AtomicI64,
    pending: std::sync::Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    turn: std::sync::Mutex<TurnSlot>,
    config: std::sync::Mutex<SpawnConfig>,
    invocation_model: Option<String>,
    skills: Option<u64>,
    gate: Option<String>,
    auth: AuthIdentity,
    auth_generation: AtomicU64,
    started_at: Instant,
    started_at_ms: i64,
    terminated: AtomicBool,
    steers: std::sync::Mutex<Vec<String>>,
}

impl ClaudeClient {
    fn new(
        events: Arc<dyn SessionHost>,
        session_id: &str,
        mut kept: keep::Kept,
        record: Record,
        auth_generation: u64,
        resume_at: Option<u64>,
    ) -> Result<(Arc<Self>, KeptLines)> {
        let keeper = kept.handle();
        let stdin = kept
            .take_stdin()
            .ok_or_else(|| anyhow!("Claude Code's keeper has no stdin"))?;
        let mut lines = kept
            .take_stdout()
            .ok_or_else(|| anyhow!("Claude Code's keeper has no output"))?
            .lines();
        let now = Instant::now();
        let age = system::now_ms().saturating_sub(record.started_at_ms).max(0) as u64;
        let mut turn = TurnSlot::new(now, resume_at.unwrap_or(keeper.start()));
        turn.background = record.background;
        if !turn.background.is_empty() {
            turn.background_since = Some(system::now_ms());
        }
        if let Some(offset) = resume_at {
            lines.skip_to(offset).map_err(|error| {
                anyhow!("Claude Code's turn cannot resume from its checkpoint: {error}")
            })?;
            turn.unclaimed = Some(Vec::new());
            turn.recording = true;
        }
        turn.served = record.generation > 0;
        let client = Arc::new(Self {
            events,
            session_id: session_id.to_string(),
            keeper,
            stdin: Mutex::new(Some(stdin)),
            generation: record.generation,
            next_id: AtomicI64::new(1),
            pending: std::sync::Mutex::new(HashMap::new()),
            turn: std::sync::Mutex::new(turn),
            config: std::sync::Mutex::new(record.config),
            invocation_model: record.invocation_model,
            skills: record.skills,
            gate: record.gate,
            auth: record.auth,
            auth_generation: AtomicU64::new(auth_generation),
            started_at: now.checked_sub(Duration::from_millis(age)).unwrap_or(now),
            started_at_ms: record.started_at_ms,
            terminated: AtomicBool::new(false),
            steers: std::sync::Mutex::new(Vec::new()),
        });
        Ok((client, lines))
    }

    fn record(&self) -> Value {
        Record {
            config: self.config(),
            gate: self.gate.clone(),
            auth: self.auth.clone(),
            generation: self.generation,
            started_at_ms: self.started_at_ms,
            background: self.turn.lock().unwrap().background.clone(),
            invocation_model: self.invocation_model.clone(),
            skills: self.skills,
        }
        .owner(&self.session_id)
    }

    fn publish_record(&self) {
        if let Err(error) = self.keeper.set_owner(&self.record()) {
            eprintln!(
                "orx up: could not update Claude worker session={}: {error}",
                self.session_id
            );
        }
    }

    pub fn keeper(&self) -> &KeptHandle {
        &self.keeper
    }

    fn release_output(&self, offset: u64) {
        let mut turn = self.turn.lock().unwrap();
        turn.position = turn.position.max(offset);
        if turn.sender.is_none() && turn.unclaimed.is_none() && !turn.abandoned {
            self.keeper.ack(offset);
        }
    }

    fn matches_auth(&self, auth: &AuthSnapshot) -> bool {
        let bound = self.auth_generation.load(Ordering::Acquire);
        if bound != UNBOUND {
            return bound == auth.generation;
        }
        if auth.state != HarnessAuthState::Ready || AuthIdentity::of(auth) != self.auth {
            return false;
        }
        match self.auth_generation.compare_exchange(
            UNBOUND,
            auth.generation,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => true,
            Err(current) => current == auth.generation,
        }
    }

    pub fn claim_continuation(&self) -> bool {
        let mut turn = self.turn.lock().unwrap();
        let claimable = turn.sender.is_none() && turn.unclaimed.is_some() && !turn.recording;
        turn.recording |= claimable;
        claimable
    }

    pub fn config(&self) -> SpawnConfig {
        self.config.lock().unwrap().clone()
    }

    pub fn auth_generation(&self) -> u64 {
        self.auth_generation.load(Ordering::Acquire)
    }

    pub async fn switch_model(&self, model: &str) -> Result<()> {
        self.change_setting(json!({ "subtype": "set_model", "model": model }))
            .await?;
        self.config.lock().unwrap().model = Some(model.to_string());
        self.publish_record();
        Ok(())
    }

    pub async fn switch_effort(&self, effort: Option<String>) -> Result<()> {
        let settings = json!({ "effortLevel": effort });
        self.change_setting(json!({ "subtype": "apply_flag_settings", "settings": settings }))
            .await?;
        self.config.lock().unwrap().effort = effort;
        self.publish_record();
        Ok(())
    }

    async fn change_setting(&self, request: Value) -> Result<()> {
        self.control_request(request)
            .await?
            .map(drop)
            .map_err(|refusal| anyhow!(refusal))
    }

    pub async fn send_steer(&self, steer: &SteerMessage) -> Result<()> {
        {
            let mut steers = self.steers.lock().unwrap();
            steers.retain(|id| self.events.steer_pending(id));
            steers.push(steer.id.clone());
        }
        self.send_user_message(&steer.text, &steer_uuid(steer))
            .await
    }

    pub fn background_shell(
        self: &Arc<Self>,
        tool_use_id: String,
        results: tokio::sync::mpsc::UnboundedSender<(String, bool)>,
    ) {
        let client = self.clone();
        tokio::spawn(async move {
            let request = json!({ "subtype": "background_tasks", "tool_use_id": tool_use_id });
            let (backgrounded, error) = match client.control_request(request).await {
                Ok(Ok(reply)) if reply.get("backgrounded") == Some(&Value::Bool(true)) => {
                    (true, None)
                }
                Ok(Ok(reply)) if reply.get("backgrounded") == Some(&Value::Bool(false)) => (
                    false,
                    Some("Claude Code declined to background the shell".to_string()),
                ),
                Ok(Ok(_)) => (
                    false,
                    Some("Claude Code returned no background confirmation".to_string()),
                ),
                Ok(Err(reason)) => (false, Some(reason)),
                Err(error) => (false, Some(error.to_string())),
            };
            if let Some(error) = error {
                eprintln!("orx up: Claude Code could not move Bash to the background: {error}");
            }
            let _ = results.send((tool_use_id, backgrounded));
        });
    }

    pub fn hold_steers(&self, steers: &[SteerMessage]) {
        let mut held = self.steers.lock().unwrap();
        held.extend(steers.iter().map(|steer| steer.id.clone()));
    }

    pub async fn send_user_message(&self, text: &str, uuid: &str) -> Result<()> {
        let msg = json!({
            "type": "user",
            "uuid": uuid,
            "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
        });
        self.write_line(&msg).await
    }

    pub async fn control_request(&self, request: Value) -> Result<Result<Value, String>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let request_id = format!("req_{}_{id}", self.generation);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id.clone(), tx);
        let sent = self
            .write_line(&json!({
                "type": "control_request",
                "request_id": request_id,
                "request": request,
            }))
            .await;
        if let Err(e) = sent {
            self.pending.lock().unwrap().remove(&request_id);
            return Err(e);
        }
        match tokio::time::timeout(CONTROL_TIMEOUT, rx).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(_)) => Err(anyhow!("claude closed during control request")),
            Err(_) => {
                self.pending.lock().unwrap().remove(&request_id);
                Err(anyhow!(
                    "claude did not answer the control request within {}s",
                    CONTROL_TIMEOUT.as_secs()
                ))
            }
        }
    }

    pub async fn compact(
        self: &Arc<Self>,
        mut rx: mpsc::UnboundedReceiver<TurnEvent>,
        timeout: Duration,
    ) -> Result<()> {
        let command = uuid::Uuid::new_v4().to_string();
        self.send_user_message("/compact", &command).await?;
        let settle = async {
            let mut started = false;
            let mut saw_compacting = false;
            let mut compact_outcome: Option<Result<(), String>> = None;
            while let Some(event) = rx.recv().await {
                match event {
                    TurnEvent::Line(line, _) => {
                        let system = line.get("type").and_then(Value::as_str) == Some("system");
                        let subtype = line.get("subtype").and_then(Value::as_str);
                        if system
                            && subtype == Some("status")
                            && line.get("status").and_then(Value::as_str) == Some("compacting")
                        {
                            saw_compacting = true;
                        }
                        if !saw_compacting && !started {
                            started = started_command(&line) == Some(command.as_str());
                            continue;
                        }
                        if system && subtype == Some("status") {
                            match line.get("compact_result").and_then(Value::as_str) {
                                Some("success") => compact_outcome = Some(Ok(())),
                                Some("failed") => {
                                    compact_outcome = Some(Err(line
                                        .get("compact_error")
                                        .and_then(Value::as_str)
                                        .unwrap_or("compaction failed")
                                        .to_string()))
                                }
                                _ => {}
                            }
                        } else if system && subtype == Some("compact_boundary") {
                            compact_outcome.get_or_insert(Ok(()));
                        }
                        if line.get("type").and_then(Value::as_str) != Some("result") {
                            continue;
                        }
                        let subtype = line.get("subtype").and_then(Value::as_str);
                        let failed = line
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(subtype != Some("success"));
                        return if failed {
                            Err(anyhow!(
                                "claude /compact failed: {}",
                                subtype.unwrap_or("no result status")
                            ))
                        } else {
                            // Local commands can return result.success even when compact_result failed.
                            compact_outcome
                                .unwrap_or_else(|| {
                                    if started {
                                        Ok(())
                                    } else {
                                        Err("Claude did not confirm compaction".to_string())
                                    }
                                })
                                .map_err(|error| anyhow!("claude /compact failed: {error}"))
                        };
                    }
                    TurnEvent::Closed => return Err(anyhow!("claude closed during /compact")),
                }
            }
            Err(anyhow!("claude stopped reporting during /compact"))
        };
        tokio::time::timeout(timeout, settle).await.map_err(|_| {
            anyhow!(
                "claude did not finish /compact within {}s",
                timeout.as_secs()
            )
        })?
    }

    async fn write_line(&self, msg: &Value) -> Result<()> {
        let mut stdin = self.stdin.lock().await;
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| anyhow!("claude stdin: closed to stop Claude Code"))?;
        stdin
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .map_err(|e| anyhow!("claude stdin: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| anyhow!("claude stdin: {e}"))?;
        Ok(())
    }

    fn register_turn(
        self: &Arc<Self>,
        tx: mpsc::UnboundedSender<TurnEvent>,
        reaper_notify: Arc<Notify>,
    ) -> TurnRoute {
        let (served, start) = self.turn.lock().unwrap().register(tx.clone());
        if self.terminated.load(Ordering::Acquire) {
            let _ = tx.send(TurnEvent::Closed);
        }
        TurnRoute {
            client: self.clone(),
            tx,
            reaper_notify,
            served,
            start,
        }
    }

    fn stop_reason(&self, now: Instant, idle_timeout: Duration) -> Option<LifecycleStopReason> {
        self.turn
            .lock()
            .unwrap()
            .stop_reason(self.started_at, now, idle_timeout)
    }

    fn age_and_idle(&self, now: Instant) -> (Duration, Option<Duration>) {
        let turn = self.turn.lock().unwrap();
        (
            now.duration_since(self.started_at),
            turn.sender
                .is_none()
                .then(|| now.duration_since(turn.idle_since)),
        )
    }
}

pub struct TurnRoute {
    client: Arc<ClaudeClient>,
    tx: mpsc::UnboundedSender<TurnEvent>,
    reaper_notify: Arc<Notify>,
    served: bool,
    start: u64,
}

impl TurnRoute {
    pub fn client(&self) -> &Arc<ClaudeClient> {
        &self.client
    }

    pub fn served(&self) -> bool {
        self.served
    }

    pub fn start(&self) -> u64 {
        self.start
    }

    pub fn end(&self, rx: &mut mpsc::UnboundedReceiver<TurnEvent>) -> Option<TurnEvent> {
        let mut turn = self.client.turn.lock().unwrap();
        if let Ok(event) = rx.try_recv() {
            return Some(event);
        }
        if turn.release(&self.tx, Instant::now()) {
            drop(turn);
            self.reaper_notify.notify_one();
        }
        None
    }
}

impl Drop for TurnRoute {
    fn drop(&mut self) {
        let mut turn = self.client.turn.lock().unwrap();
        if turn.release(&self.tx, Instant::now()) {
            turn.abandoned = true;
            drop(turn);
            self.reaper_notify.notify_one();
        }
    }
}

pub fn starts_segment(event: &Value) -> bool {
    event.get("type").and_then(Value::as_str) == Some("system")
        && event.get("subtype").and_then(Value::as_str) == Some("init")
}

pub fn started_command(event: &Value) -> Option<&str> {
    if event.get("type").and_then(Value::as_str) != Some("command_lifecycle")
        || event.get("state").and_then(Value::as_str) != Some("started")
    {
        return None;
    }
    event.get("command_uuid").and_then(Value::as_str)
}

pub fn steer_uuid(steer: &SteerMessage) -> String {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, steer.id.as_bytes()).to_string()
}

fn reported_permission_mode(event: &Value) -> Option<PermissionMode> {
    if event.get("type").and_then(Value::as_str) != Some("system") {
        return None;
    }
    match event.get("subtype").and_then(Value::as_str) {
        Some("init" | "status") => match event.get("permissionMode").and_then(Value::as_str)? {
            "default" | "manual" => Some(PermissionMode::Ask),
            "auto" => Some(PermissionMode::Auto),
            "acceptEdits" => Some(PermissionMode::AcceptEdits),
            "plan" => Some(PermissionMode::Plan),
            "bypassPermissions" => Some(PermissionMode::Bypass),
            _ => None,
        },
        _ => None,
    }
}

async fn read_loop(client: Arc<ClaudeClient>, mut lines: KeptLines) {
    loop {
        let (line, offset) = match lines.next_line().await {
            Ok(Some(next)) => next,
            Ok(None) => break,
            Err(error) => {
                eprintln!(
                    "orx up: could not read Claude worker session={}: {error}",
                    client.session_id
                );
                break;
            }
        };
        let value = match classify_line(&line) {
            ClaudeLine::ControlResponse { request_id, result } => {
                if let Some(tx) = client.pending.lock().unwrap().remove(&request_id) {
                    let _ = tx.send(result);
                }
                client.release_output(offset);
                continue;
            }
            ClaudeLine::Junk => {
                client.release_output(offset);
                continue;
            }
            ClaudeLine::Event(value) => value,
        };
        if let Some(mode) = reported_permission_mode(&value) {
            let previous = {
                let mut config = client.config.lock().unwrap();
                let previous = config.permission_mode.unwrap_or(PermissionMode::Auto);
                config.permission_mode = Some(mode);
                previous
            };
            if previous != mode && !client.terminated.load(Ordering::Acquire) {
                client.publish_record();
                if let Err(error) = client.events.permission_mode_changed(previous, mode).await {
                    eprintln!("orx up: could not synchronize Claude permission mode: {error}");
                }
            }
        }
        let (background_changed, dropped) = {
            let mut turn = client.turn.lock().unwrap();
            let background_changed = turn.track_background(&value, Instant::now());
            let dropped = if let Some(tx) = turn.sender.as_ref() {
                let _ = tx.send(TurnEvent::Line(value, offset));
                false
            } else if let Some(lines) = turn.unclaimed.as_mut() {
                lines.push((value, offset));
                false
            } else if turn.starts_continuation(&value, offset) {
                client.events.notify(SessionNote::Continuation);
                false
            } else {
                true
            };
            turn.position = offset;
            (background_changed, dropped)
        };
        if background_changed {
            client.publish_record();
            client.events.notify(SessionNote::BackgroundChanged);
        }
        if dropped {
            client.release_output(offset);
        }
    }
    terminate_client(&client).await;
    for (_, tx) in client.pending.lock().unwrap().drain() {
        let _ = tx.send(Err("claude exited".into()));
    }
    let delivered = client
        .turn
        .lock()
        .unwrap()
        .sender
        .as_ref()
        .is_some_and(|tx| tx.send(TurnEvent::Closed).is_ok());
    if !delivered {
        release_steers(&client);
    }
}

pub async fn terminate_client(client: &Arc<ClaudeClient>) {
    end_client(client, false).await;
}

async fn end_client(client: &Arc<ClaudeClient>, interrupt: bool) {
    let client = client.clone();
    let ended = tokio::spawn(async move { end_detached(&client, interrupt).await });
    if let Err(error) = ended.await {
        eprintln!("orx up: stopping a Claude worker failed: {error}");
    }
}

async fn end_detached(client: &ClaudeClient, interrupt: bool) {
    if client.terminated.swap(true, Ordering::AcqRel) || keep::handing_off() {
        return;
    }
    let abandoned = {
        let mut turn = client.turn.lock().unwrap();
        turn.background_since = None;
        !std::mem::take(&mut turn.background).is_empty()
    };
    if abandoned {
        client.events.notify(SessionNote::BackgroundChanged);
    }
    let input_closed = client
        .stdin
        .try_lock()
        .map(|mut stdin| stdin.take())
        .is_ok();
    if client
        .keeper
        .end_agent(input_closed && !interrupt, TERMINATION_TIMEOUT)
        .await
        .is_none()
        && !keep::handing_off()
    {
        eprintln!(
            "orx up: timed out stopping Claude worker session={}",
            client.session_id
        );
    }
}

async fn stop_client(client: Arc<ClaudeClient>, reason: &str) {
    stop_client_at(client, reason, Instant::now(), false).await;
}

async fn stop_client_at(client: Arc<ClaudeClient>, reason: &str, now: Instant, interrupt: bool) {
    let (age, idle) = client.age_and_idle(now);
    eprintln!(
        "orx up: stopping Claude worker session={} reason={} age_s={} idle_s={}",
        client.session_id,
        reason,
        age.as_secs(),
        idle.map(|duration| duration.as_secs().to_string())
            .unwrap_or_else(|| "active".to_string())
    );
    end_client(&client, interrupt).await;
    release_steers(&client);
}

fn release_steers(client: &ClaudeClient) {
    let steers = std::mem::take(&mut *client.steers.lock().unwrap());
    for id in steers {
        client.events.notify(SessionNote::SteerReleased(&id));
    }
}

async fn spawn_client(
    spec: &SpawnSpec,
    auth: &AuthSnapshot,
    invocation_model: Option<String>,
) -> Result<Arc<ClaudeClient>> {
    let bin = spec.config.bin.clone().ok_or_else(|| {
        SetupFailure::tag(
            "claude_setup_binary",
            anyhow!(
                "claude not found on PATH — install Claude Code and run `claude` once to sign in"
            ),
        )
    })?;
    check_full_access(spec.config.permission_mode)?;
    let access = full_access();

    let mut cmd = system::process::tokio_command(&bin);
    cmd.args([
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--include-partial-messages",
        "--replay-user-messages",
        "--verbose",
        "--permission-mode",
        claude_permission_mode(spec.config.permission_mode),
    ])
    .arg("--append-system-prompt-file")
    .arg(&spec.playbook)
    .current_dir(&spec.repo);
    if let Some(model) = &spec.config.model {
        cmd.args(["--model", model]);
    }
    if let Some(effort) = spec.config.effort.as_deref() {
        cmd.args(["--effort", effort]);
    }
    if let Some(native_id) = &spec.resume {
        cmd.args(["--resume", native_id]);
        if let Some(message_id) = &spec.fork_at {
            cmd.args(["--resume-session-at", message_id, "--fork-session"]);
        }
    }

    let mut config = spec.config.clone();
    let settings = chat_settings(
        spec.config.permission_mode == Some(PermissionMode::Plan),
        &spec.tools,
        spec.config.profile.is_some(),
    )?;
    cmd.arg("--settings").arg(settings);
    let gate = if uses_permission_bridge(spec.config.permission_mode) {
        spec.events.provisions().up_port.map(|port| {
            let token = spec.events.mint_gate(
                spec.config.permission_mode == Some(PermissionMode::Plan),
                spec.config.permission_mode == Some(PermissionMode::Bypass),
            );
            (port, token)
        })
    } else {
        None
    };
    config.bridge_active = false;
    let gate_config = gate.as_ref().map(|(port, token)| (*port, token.as_str()));
    let agent_token = spec.events.provisions().agent_token;
    match write_mcp_config(&spec.repo, &spec.session_id, &agent_token, gate_config) {
        Ok(path) => {
            cmd.arg("--mcp-config").arg(path);
            config.bridge_active = gate.is_some();
        }
        Err(e) => eprintln!(
            "orx up: MCP config not written, alphaXiv tools are unavailable and gray-area tools will be denied: {e}"
        ),
    }
    // A held approval gets an hour before the CLI abandons the tool call; orx denies at 55 min.
    cmd.env(
        "MCP_TOOL_TIMEOUT",
        if config.bridge_active {
            "3600000"
        } else {
            "300000"
        },
    );
    if config.bridge_active {
        cmd.args(["--permission-prompt-tool", "mcp__orx__approve"]);
        cmd.args(["--disallowedTools", "Agent,Task,Workflow"]);
        cmd.args(["--allowedTools", "mcp__orx"]);
    }
    // Claude exits at launch on this flag as root without `IS_SANDBOX`.
    if access != FullAccess::NeedsRootConsent {
        cmd.arg("--allow-dangerously-skip-permissions");
    }
    agents_shared::prepare_env(&mut cmd);
    if access == FullAccess::RootConsented {
        cmd.env("IS_SANDBOX", "1");
    }
    cmd.env("CLAUDE_CODE_ENTRYPOINT", CLAUDE_ENTRYPOINT);
    if let Some(ttl) = spec
        .events
        .delegated()
        .then(delegate_prompt_cache_ttl)
        .flatten()
    {
        cmd.env("CLAUDE_CODE_PROMPT_CACHE_TTL", ttl);
    }
    if let Some(profile) = spec.config.profile.as_deref() {
        super::home::profile_home(profile)?;
        cmd.envs(super::home::added_account_env(profile)?);
    } else {
        let agent_home = spec.config.agent_home;
        let config_home =
            tokio::task::spawn_blocking(move || super::home::prepare_claude(agent_home))
                .await
                .map_err(|error| anyhow!("Claude config preparation failed: {error}"))??;
        cmd.env("CLAUDE_CONFIG_DIR", config_home);
        cmd.env(
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            crate::process::native::claude_secure_storage_config_dir(),
        );
    }
    spec.events.prepare_command(&mut cmd).await?;
    if let Some(model) = &invocation_model {
        cmd.env(
            "ORX_INVOCATION_CONTEXT",
            spec.events.invocation_context(model)?,
        );
    }
    let record = Record {
        config,
        gate: gate.map(|(_, token)| token),
        auth: AuthIdentity::of(auth),
        generation: 0,
        started_at_ms: system::now_ms(),
        background: BTreeMap::new(),
        invocation_model,
        skills: spec.skills,
    };
    let kept = keep::spawn(keep::Keep {
        command: cmd.as_std(),
        io: keep::Io::Pipes {
            stderr: Some(system::paths::data_dir().join("agent-claude.log")),
        },
        retain: keep::LOSSLESS,
        owner: record.owner(&spec.session_id),
    })
    .await
    .map_err(|e| {
        SetupFailure::tag(
            "claude_setup_spawn",
            anyhow!("Could not spawn {}: {}", bin.display(), e),
        )
    })?;
    let (client, lines) = ClaudeClient::new(
        spec.events.clone(),
        &spec.session_id,
        kept,
        record,
        auth.generation,
        None,
    )?;
    tokio::spawn(read_loop(client.clone(), lines));
    Ok(client)
}

fn delegate_prompt_cache_ttl() -> Option<String> {
    let var = |key: &str| {
        system::shell_env::var(key)
            .map(|value| value.to_string_lossy().into_owned())
            .or_else(|| {
                system::shell_env::list_synced_env()
                    .into_iter()
                    .find_map(|(name, value)| (name == key).then_some(value))
            })
    };
    if var("CLAUDE_CODE_PROMPT_CACHE_TTL").is_some() {
        return None;
    }
    Some(
        var("CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL").unwrap_or_else(|| {
            let one_hour = var("ENABLE_PROMPT_CACHING_1H").is_some_and(|v| v == "1" || v == "true");
            if one_hour { "1h" } else { "5m" }.to_string()
        }),
    )
}

static HOST: std::sync::LazyLock<Arc<ClaudeHost>> =
    std::sync::LazyLock::new(|| Arc::new(ClaudeHost::new()));

pub fn host() -> &'static Arc<ClaudeHost> {
    &HOST
}

impl HeldReply for ClaudeClient {
    fn claim(&self) -> bool {
        self.claim_continuation()
    }
}

pub struct ClaudeHost {
    spawn_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    spawn_epochs: Mutex<HashMap<String, u64>>,
    inner: Mutex<HashMap<String, Arc<ClaudeClient>>>,
    auth: std::sync::RwLock<AuthSnapshot>,
    auth_recovery_lock: Mutex<()>,
    announced_generation: AtomicU64,
    next_spawn_epoch: AtomicU64,
    reaper_notify: Arc<Notify>,
    forgotten_sessions: Mutex<HashSet<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSnapshot {
    pub state: HarnessAuthState,
    pub generation: u64,
    pub runtime_rejected: bool,
    pub method: Option<&'static str>,
    pub provider: Option<String>,
    pub credential_conflict: bool,
    pub auth_check_failed: bool,
    pub(crate) sequence: u64,
}

impl Default for ClaudeHost {
    fn default() -> Self {
        Self::new()
    }
}

impl ClaudeHost {
    pub fn new() -> Self {
        Self {
            spawn_locks: Mutex::new(HashMap::new()),
            spawn_epochs: Mutex::new(HashMap::new()),
            inner: Mutex::new(HashMap::new()),
            auth: std::sync::RwLock::new(AuthSnapshot {
                state: HarnessAuthState::Unknown,
                generation: 0,
                runtime_rejected: false,
                method: None,
                provider: None,
                credential_conflict: false,
                auth_check_failed: false,
                sequence: 0,
            }),
            auth_recovery_lock: Mutex::new(()),
            announced_generation: AtomicU64::new(0),
            next_spawn_epoch: AtomicU64::new(1),
            reaper_notify: Arc::new(Notify::new()),
            forgotten_sessions: Mutex::new(HashSet::new()),
        }
    }

    pub fn start(self: &Arc<Self>, events: Arc<dyn HostEvents>) {
        let claude = self.clone();
        claude.start_reaper();
        tokio::spawn(async move {
            let mut delay = std::time::Duration::from_secs(5);
            let mut observed_generation = claude.auth_snapshot().generation;
            loop {
                tokio::time::sleep(system::clock::paced(delay)).await;
                let before = claude.auth_snapshot();
                if before.generation != observed_generation {
                    observed_generation = before.generation;
                    if claude.claim_auth_announcement(before.generation) {
                        events.auth_changed(&SPEC.id, before.state);
                    }
                }
                if events.catalog_filling()
                    || before.runtime_rejected
                    || matches!(
                        before.state,
                        HarnessAuthState::Ready | HarnessAuthState::Unsupported
                    ) && !before.auth_check_failed
                {
                    delay = std::time::Duration::from_secs(5);
                    continue;
                }
                let probe = current_auth_state().await;
                let changed = claude.observe_auth_probe(&probe);
                let after = claude.auth_snapshot();
                if after.generation != observed_generation {
                    observed_generation = after.generation;
                    if claude.claim_auth_announcement(after.generation) {
                        events.auth_changed(&SPEC.id, after.state);
                    }
                } else if changed {
                    events.catalog_changed();
                }
                delay = if after.auth_check_failed {
                    (delay * 2).min(std::time::Duration::from_secs(60))
                } else {
                    std::time::Duration::from_secs(5)
                };
            }
        });
    }

    fn start_reaper(self: &Arc<Self>) {
        agents_shared::lifecycle::spawn_reaper(
            self,
            Some(self.reaper_notify.clone()),
            Self::reap_expired_at,
        );
    }

    async fn reap_expired_at(self: Arc<Self>, now: Instant, policy: IdlePolicy) {
        let clients = self
            .inner
            .lock()
            .await
            .iter()
            .map(|(session_id, client)| (session_id.clone(), client.clone()))
            .collect::<Vec<_>>();
        let mut idle = Vec::new();
        for (session_id, client) in clients {
            if client.terminated.load(Ordering::Acquire) {
                continue;
            }
            let exited = client.keeper.try_wait().is_some();
            let turn = client.turn.lock().unwrap();
            if turn.sender.is_some() || (!exited && !turn.idle(now)) {
                continue;
            }
            let idle_since = turn.idle_since;
            let reason = if exited {
                Some(LifecycleStopReason::Exited)
            } else {
                turn.stop_reason(client.started_at, now, policy.idle_timeout)
            };
            drop(turn);
            idle.push((session_id, client, idle_since, reason));
        }
        let idle_for = idle
            .iter()
            .map(|(_, _, idle_since, _)| now.duration_since(*idle_since))
            .collect::<Vec<_>>();
        let doomed = agents_shared::lifecycle::pick_idle_by(
            policy,
            &idle_for,
            |index| idle[index].3,
            LifecycleStopReason::IdleLimit,
        )
        .into_iter()
        .map(|(index, reason)| {
            let (session_id, client, idle_since, _) = idle[index].clone();
            (session_id, client, idle_since, reason)
        })
        .collect::<Vec<_>>();
        for (session_id, client, idle_since, reason) in doomed {
            let session_lock = {
                let mut locks = self.spawn_locks.lock().await;
                locks
                    .entry(session_id.clone())
                    .or_insert_with(|| Arc::new(Mutex::new(())))
                    .clone()
            };
            let _spawning = session_lock.lock().await;
            let expired = {
                let mut clients = self.inner.lock().await;
                let untouched = clients
                    .get(&session_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &client))
                    && {
                        let turn = client.turn.lock().unwrap();
                        let releasable = reason == LifecycleStopReason::Exited || turn.idle(now);
                        turn.sender.is_none() && releasable && turn.idle_since == idle_since
                    };
                if !untouched {
                    continue;
                }
                clients.remove(&session_id)
            };
            if let Some(client) = expired {
                stop_client_at(client, reason.as_str(), now, false).await;
            }
        }
    }

    pub fn auth_snapshot(&self) -> AuthSnapshot {
        self.auth.read().unwrap().clone()
    }

    pub fn seed_cached_auth(&self, method: Option<&'static str>, provider: Option<String>) {
        let mut auth = self.auth.write().unwrap();
        if auth.generation == 0
            && !auth.runtime_rejected
            && !auth.credential_conflict
            && auth.state == HarnessAuthState::Unknown
        {
            auth.state = HarnessAuthState::Ready;
            auth.method = method;
            auth.provider = provider;
            auth.auth_check_failed = true;
            auth.generation += 1;
        }
    }

    pub fn claim_auth_announcement(&self, generation: u64) -> bool {
        let mut announced = self.announced_generation.load(Ordering::Acquire);
        while generation > announced {
            match self.announced_generation.compare_exchange_weak(
                announced,
                generation,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(current) => announced = current,
            }
        }
        false
    }

    pub fn observe_auth_probe(&self, probe: &AuthProbe) -> bool {
        let mut auth = self.auth.write().unwrap();
        if probe.sequence <= auth.sequence || auth.runtime_rejected {
            return false;
        }
        auth.sequence = probe.sequence;
        let before = auth.clone();
        if probe.failed_check {
            auth.auth_check_failed = true;
            if auth.state == HarnessAuthState::Unknown {
                auth.method = probe.method;
                auth.provider = probe.provider.clone();
            }
        } else {
            let rotate = auth.state != probe.state
                || (auth.state == HarnessAuthState::Ready
                    && probe.state == HarnessAuthState::Ready
                    && (auth.method != probe.method || auth.provider != probe.provider));
            auth.state = probe.state;
            auth.method = probe.method;
            auth.provider = probe.provider.clone();
            auth.credential_conflict = probe.credential_conflict;
            auth.auth_check_failed = false;
            if rotate {
                auth.generation += 1;
            }
        }
        auth.state != before.state
            || auth.method != before.method
            || auth.provider != before.provider
            || auth.credential_conflict != before.credential_conflict
            || auth.auth_check_failed != before.auth_check_failed
            || auth.generation != before.generation
    }

    fn auth_barrier(auth: &mut AuthSnapshot) {
        auth.sequence = auth_barrier_sequence();
    }

    pub fn reserve_auth_check(&self) {
        let mut auth = self.auth.write().unwrap();
        Self::auth_barrier(&mut auth);
    }

    pub fn clear_runtime_rejection(&self) -> bool {
        let mut auth = self.auth.write().unwrap();
        if !auth.runtime_rejected {
            return false;
        }
        auth.runtime_rejected = false;
        auth.state = HarnessAuthState::Unknown;
        Self::auth_barrier(&mut auth);
        auth.auth_check_failed = false;
        auth.generation += 1;
        true
    }

    pub fn defer_auth_verification(&self, expected_generation: u64) -> bool {
        let mut auth = self.auth.write().unwrap();
        if auth.generation != expected_generation
            || auth.runtime_rejected
            || auth.state != HarnessAuthState::Ready
        {
            return false;
        }
        auth.state = HarnessAuthState::Unknown;
        Self::auth_barrier(&mut auth);
        auth.auth_check_failed = false;
        auth.generation += 1;
        true
    }

    pub async fn recover_auth_failure(&self, failed_generation: u64) -> HarnessAuthState {
        let _recovering = self.auth_recovery_lock.lock().await;
        for _ in 0..3 {
            let current = self.auth_snapshot();
            if current.generation > failed_generation
                || current.state == HarnessAuthState::NeedsLogin
            {
                return current.state;
            }

            let probe = current_auth_state().await;
            let mut auth = self.auth.write().unwrap();
            if auth.runtime_rejected {
                return auth.state;
            }
            if probe.sequence <= auth.sequence {
                continue;
            }

            Self::auth_barrier(&mut auth);
            auth.generation += 1;
            auth.state = probe.state;
            auth.method = probe.method;
            auth.provider = probe.provider;
            auth.credential_conflict = probe.credential_conflict;
            auth.auth_check_failed = probe.failed_check;
            return auth.state;
        }
        self.auth_snapshot().state
    }

    pub async fn reject_auth_generation(&self, failed_generation: u64) -> HarnessAuthState {
        let _recovering = self.auth_recovery_lock.lock().await;
        let mut auth = self.auth.write().unwrap();
        if auth.generation > failed_generation {
            return auth.state;
        }
        auth.state = HarnessAuthState::NeedsLogin;
        auth.runtime_rejected = true;
        Self::auth_barrier(&mut auth);
        auth.auth_check_failed = false;
        auth.generation += 1;
        auth.state
    }

    pub async fn settle_auth(&self, spec: &SpawnSpec) {
        if spec.config.profile.is_some() {
            return;
        }
        let _recovering = self.auth_recovery_lock.lock().await;
        for _ in 0..3 {
            let current = self.auth_snapshot();
            if current.state != HarnessAuthState::Unknown || current.runtime_rejected {
                return;
            }
            let probe = current_auth_state().await;
            self.observe_auth_probe(&probe);
            if self.auth_snapshot().sequence == probe.sequence {
                return;
            }
        }
    }

    /// Acquire this session's resident child for one turn, reconciled to
    /// `spec`'s config. The turn route is registered while the per-session
    /// spawn lock is still held, so the lifecycle reaper cannot race the send.
    ///
    /// The spawn runs in a *detached* task: the calling turn task is abortable
    /// (interrupt / delete), and an aborted future would drop its `Arc` while
    /// the reader task keeps the child alive — an unregistered client would be
    /// unreachable by every kill path and leak the process for the rest of `orx
    /// up`'s life. Detached, the bring-up always runs to completion.
    ///
    /// A sign-in [`Self::settle_auth`] has not settled starts no child.
    pub async fn acquire_turn(
        self: &Arc<Self>,
        spec: SpawnSpec,
        tx: mpsc::UnboundedSender<TurnEvent>,
    ) -> Result<TurnRoute> {
        let selected = spec.config.model.as_deref();
        let resolved = match selected {
            Some(selected) => {
                spec.events
                    .resolved_model(spec.config.profile.as_deref(), selected)
                    .await
            }
            None => None,
        };
        let invocation_model = resolved.clone().or_else(|| selected.map(str::to_owned));
        let runs_selection = |live: &ClaudeClient| match (&live.invocation_model, &resolved) {
            (running, _) if running.as_deref() == selected => true,
            (_, None) => true,
            (running, Some(resolved)) => running.as_ref() == Some(resolved),
        };
        let session = spec.session_id.clone();
        let session_lock = {
            let mut locks = self.spawn_locks.lock().await;
            locks
                .entry(session.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _spawning = session_lock.lock().await;
        if self.forgotten_sessions.lock().await.contains(&session) {
            return Err(anyhow!("Claude session was deleted"));
        }
        let profile = spec.config.profile.is_some();
        if let Some(id) = spec.config.profile.as_deref() {
            super::home::prepare_profile(id)
                .map_err(|e| SetupFailure::tag("claude_setup_profile", e))?;
        }
        let mut auth = self.auth_snapshot();
        let unverified = !profile && auth.state == HarnessAuthState::Unknown;
        match if profile {
            HarnessAuthState::Ready
        } else {
            auth.state
        } {
            HarnessAuthState::NeedsLogin => {
                let note = auth_recovery_note(auth.method, auth.provider.as_deref());
                let error = if login_eligible_state(
                    auth.state,
                    auth.method,
                    auth.provider.as_deref(),
                    auth.credential_conflict,
                ) {
                    agents_shared::SignedOut(note.into()).into()
                } else {
                    anyhow!("{note}")
                };
                return Err(SetupFailure::tag("claude_setup_sign_in", error));
            }
            HarnessAuthState::Unsupported => {
                return Err(SetupFailure::tag(
                    "claude_setup_version",
                    anyhow!("Claude Code 2.1.211 or newer is required"),
                ));
            }
            HarnessAuthState::Unknown | HarnessAuthState::Ready => {}
        }
        let live = self.inner.lock().await.get(&session).cloned();
        if let Some(live) = live {
            let idle = live.turn.lock().unwrap().idle(Instant::now());
            if live.terminated.load(Ordering::Acquire) || live.keeper.try_wait().is_some() {
                self.inner.lock().await.remove(&session);
                stop_client(live, "exited").await;
            } else if let Some(reason) =
                live.stop_reason(Instant::now(), IdlePolicy::current().idle_timeout)
            {
                self.inner.lock().await.remove(&session);
                stop_client(live, reason.as_str()).await;
            } else if idle && !profile && !unverified && !live.matches_auth(&auth) {
                self.inner.lock().await.remove(&session);
                stop_client(live, "authentication-changed").await;
            } else if idle && agents_contract::playbook::skills_changed(live.skills, spec.skills) {
                self.inner.lock().await.remove(&session);
                stop_client(live, "skills-changed").await;
            } else if live.config() == spec.config && runs_selection(&live) {
                let latest = self.auth_snapshot();
                let unverified_match = unverified
                    && latest.state == HarnessAuthState::Unknown
                    && [UNBOUND, latest.generation].contains(&live.auth_generation());
                if !idle
                    || profile
                    || unverified_match
                    || (latest.state == HarnessAuthState::Ready && live.matches_auth(&latest))
                {
                    return Ok(live.register_turn(tx, self.reaper_notify.clone()));
                }
                self.inner.lock().await.remove(&session);
                stop_client(live, "authentication-changed").await;
            } else {
                self.inner.lock().await.remove(&session);
                stop_client(live, "configuration-changed").await;
            }
        }
        if unverified {
            return Err(SetupFailure::tag("claude_setup_auth_check", anyhow!(
                "Claude Code authentication could not be verified — run `claude auth status`, then re-check the agent"
            )));
        }
        auth = self.auth_snapshot();
        if !profile && auth.state != HarnessAuthState::Ready {
            return Err(anyhow!(
                "Claude Code authentication changed while preparing this session"
            ));
        }
        let spawn_epoch = self.next_spawn_epoch.fetch_add(1, Ordering::AcqRel);
        self.spawn_epochs
            .lock()
            .await
            .insert(session.clone(), spawn_epoch);
        let host = self.clone();
        let client = tokio::spawn(async move {
            let client = spawn_client(&spec, &auth, invocation_model).await?;
            {
                let mut guard = host.inner.lock().await;
                let latest = host.auth_snapshot();
                let latest_epoch = host
                    .spawn_epochs
                    .lock()
                    .await
                    .get(&session)
                    .copied()
                    .unwrap_or_default();
                if latest_epoch != spawn_epoch
                    || (!profile
                        && (latest.state != HarnessAuthState::Ready
                            || latest.generation != client.auth_generation()))
                {
                    drop(guard);
                    stop_client(client, "startup-superseded").await;
                    return Err(anyhow!("Claude Code authentication changed during startup"));
                }
                let duplicate = guard.insert(session.clone(), client.clone());
                drop(guard);
                if let Some(stale) = duplicate {
                    stop_client(stale, "duplicate-worker").await;
                }
            }
            Ok(client)
        })
        .await
        .map_err(|e| anyhow!("claude bring-up task failed: {e}"))??;
        Ok(client.register_turn(tx, self.reaper_notify.clone()))
    }

    pub async fn background_tasks(&self) -> Vec<BackgroundTasks> {
        let live: Vec<_> = self.inner.lock().await.values().cloned().collect();
        live.iter()
            .filter(|client| !client.terminated.load(Ordering::Acquire))
            .filter_map(|client| {
                let turn = client.turn.lock().unwrap();
                let since = turn
                    .background_since
                    .filter(|_| !turn.background.is_empty())?;
                let tasks = turn
                    .background
                    .iter()
                    .map(|(id, description)| (id.clone(), description.clone()))
                    .collect();
                Some(BackgroundTasks {
                    session_id: client.session_id.clone(),
                    tasks,
                    since,
                })
            })
            .collect()
    }

    pub async fn task_status(
        &self,
        session_id: &str,
        task_id: &str,
    ) -> Result<agents_contract::TaskStatus> {
        let client = self
            .live(session_id)
            .await
            .ok_or_else(|| anyhow!("Claude Code is disconnected."))?;
        let turn = client.turn.lock().unwrap();
        if client.terminated.load(Ordering::Acquire) {
            return Err(anyhow!(
                "Claude Code stopped before confirming the task status."
            ));
        }
        Ok(agents_contract::TaskStatus {
            owner: client.keeper.id().to_owned(),
            running: turn.background.contains_key(task_id),
        })
    }

    async fn task_owner(
        &self,
        session_id: &str,
        task_id: &str,
    ) -> Result<Option<Arc<ClaudeClient>>> {
        let client = self
            .live(session_id)
            .await
            .filter(|client| !client.terminated.load(Ordering::Acquire))
            .ok_or_else(|| anyhow!("Claude Code is disconnected."))?;
        let running = client.turn.lock().unwrap().background.contains_key(task_id);
        Ok(running.then_some(client))
    }

    pub async fn task_output(&self, session_id: &str, task_id: &str) -> Result<Option<String>> {
        let Some(client) = self.task_owner(session_id, task_id).await? else {
            return Ok(None);
        };
        let reply = client
            .control_request(json!({ "subtype": "get_task_output", "task_id": task_id }))
            .await?
            .map_err(|msg| anyhow!("Claude Code could not read the task output: {msg}"))?;
        let output = reply["output"]
            .as_str()
            .ok_or_else(|| anyhow!("Claude Code returned invalid task output."))?;
        let start = output.ceil_char_boundary(output.len().saturating_sub(8192));
        Ok(Some(output[start..].to_owned()))
    }

    pub async fn stop_task(&self, session_id: &str, task_id: &str) -> Result<bool> {
        let Some(client) = self.task_owner(session_id, task_id).await? else {
            return Ok(false);
        };
        client
            .control_request(json!({ "subtype": "stop_task", "task_id": task_id }))
            .await?
            .map_err(|msg| anyhow!("Claude Code could not stop the task: {msg}"))?;
        Ok(true)
    }

    pub async fn live(&self, session_id: &str) -> Option<Arc<ClaudeClient>> {
        self.inner.lock().await.get(session_id).cloned()
    }

    pub async fn take_continuation(&self, session_id: &str) -> Option<ClaudeContinuation> {
        let live = self.inner.lock().await.get(session_id).cloned()?;
        let held = {
            let turn = live.turn.lock().unwrap();
            turn.sender.is_none() && turn.unclaimed.is_some()
        };
        if !held {
            return None;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        Some((live.register_turn(tx, self.reaper_notify.clone()), rx))
    }

    pub async fn adopt(
        self: &Arc<Self>,
        adoption: agents_contract::Adoption,
        events: Arc<dyn SessionHost>,
    ) -> Result<()> {
        let session = adoption.session_id;
        let mut record: Record = serde_json::from_value(adoption.state).map_err(|error| {
            anyhow!(
                "The kept Claude Code agent of chat {session} has an unreadable record: {error}"
            )
        })?;
        record.generation += 1;
        let kept = keep::attach(&adoption.keep_id).await?;
        let (client, lines) = ClaudeClient::new(
            events.clone(),
            &session,
            kept,
            record,
            UNBOUND,
            adoption.resume_at,
        )?;
        client.keeper.set_owner(&client.record())?;
        if let Some(token) = &client.gate {
            let mode = client.config().permission_mode;
            events.notify(SessionNote::GateRestored {
                token,
                plan: mode == Some(PermissionMode::Plan),
                bypass: mode == Some(PermissionMode::Bypass),
            });
        }
        let session_lock = {
            let mut locks = self.spawn_locks.lock().await;
            locks
                .entry(session.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _spawning = session_lock.lock().await;
        if self.forgotten_sessions.lock().await.contains(&session) {
            return Err(anyhow!("Claude session was deleted"));
        }
        let replaced = self.inner.lock().await.insert(session, client.clone());
        if let Some(replaced) = replaced {
            stop_client(replaced, "adopted-duplicate").await;
        }
        tokio::spawn(read_loop(client, lines));
        Ok(())
    }

    pub async fn resume_turn(&self, session_id: &str, keep_id: &str) -> Option<ClaudeContinuation> {
        let live = self.inner.lock().await.get(session_id).cloned()?;
        if live.keeper.id() != keep_id {
            return None;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        Some((live.register_turn(tx, self.reaper_notify.clone()), rx))
    }

    pub async fn end_session(&self, session_id: &str, why: EndReason) {
        match why {
            EndReason::Deleted => self.forget_session(session_id).await,
            EndReason::Ended | EndReason::Moved => self.kill_session(session_id).await,
        }
    }

    pub async fn kill_session(&self, session_id: &str) {
        self.kill_session_for(session_id, "session-stop", false)
            .await;
    }

    pub async fn interrupt_session(&self, session_id: &str) {
        self.kill_session_for(session_id, "session-interrupted", true)
            .await;
    }

    pub async fn interrupt_background(&self, session_id: &str) -> bool {
        let Some(client) = self.live(session_id).await else {
            return false;
        };
        if client.turn.lock().unwrap().background.is_empty() {
            return false;
        }
        self.interrupt_session(session_id).await;
        true
    }

    pub async fn stop_idle(&self, session_id: &str) -> Result<()> {
        let live = self.inner.lock().await.get(session_id).cloned();
        let owes_reply = live.is_some_and(|client| {
            !client.terminated.load(Ordering::Acquire)
                && !client.turn.lock().unwrap().idle(Instant::now())
        });
        if owes_reply {
            return Err(anyhow!(
                "Claude is still finishing a background task. Wait for its reply, or ask Claude to stop the task."
            ));
        }
        self.kill_session_for(session_id, "stopped-idle", false)
            .await;
        Ok(())
    }

    async fn kill_session_for(&self, session_id: &str, reason: &str, interrupt: bool) {
        let epoch = self.next_spawn_epoch.fetch_add(1, Ordering::AcqRel);
        self.spawn_epochs
            .lock()
            .await
            .insert(session_id.to_string(), epoch);
        let client = self.inner.lock().await.remove(session_id);
        if let Some(client) = client {
            stop_client_at(client, reason, Instant::now(), interrupt).await;
        }
    }

    pub async fn compact_session(
        self: &Arc<Self>,
        spec: SpawnSpec,
        timeout: Duration,
    ) -> Result<()> {
        let session_id = spec.session_id.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        let result = tokio::time::timeout(timeout, async {
            self.settle_auth(&spec).await;
            let route = self.acquire_turn(spec, tx).await?;
            route.client().compact(rx, timeout).await
        })
        .await
        .map_err(|_| anyhow!("Claude Code compaction exceeded {}s", timeout.as_secs()))
        .and_then(|result| result);
        if let Err(error) = result {
            // The child is still mid-`/compact`; its trailing `result` would
            // otherwise land in whatever turn registers next.
            self.interrupt_session(&session_id).await;
            return Err(error);
        }
        Ok(())
    }

    pub async fn forget_session(&self, session_id: &str) {
        let session_lock = {
            let mut locks = self.spawn_locks.lock().await;
            locks
                .entry(session_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _spawning = session_lock.lock().await;
        self.forgotten_sessions
            .lock()
            .await
            .insert(session_id.to_string());
        self.kill_session_for(session_id, "session-deleted", false)
            .await;
        drop(_spawning);
        self.spawn_epochs.lock().await.remove(session_id);
        self.spawn_locks.lock().await.remove(session_id);
    }

    pub async fn shutdown(&self) {
        if keep::handing_off() {
            return;
        }
        let clients = std::mem::take(&mut *self.inner.lock().await);
        futures::future::join_all(
            clients
                .into_values()
                .map(|client| stop_client_at(client, "shutdown", Instant::now(), true)),
        )
        .await;
    }
}
